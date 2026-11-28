//! Locating bundled data (models, ONNX Runtime) and the headless benchmark.

use crate::engine::Paths;
use std::path::{Path, PathBuf};

fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = std::env::var_os("AIRMOUSE_DATA_DIR") {
        v.push(PathBuf::from(d));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin) = exe.parent() {
            v.push(bin.join("../share/airmouse"));
        }
    }
    if let Some(d) = dirs::data_dir() {
        v.push(d.join("airmouse"));
    }
    v.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    v
}

fn find_ort(dir: &Path) -> Option<PathBuf> {
    for rel in ["lib/libonnxruntime.so", "third_party/onnxruntime/lib/libonnxruntime.so"] {
        let p = dir.join(rel);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn resolve() -> anyhow::Result<Paths> {
    for dir in candidates() {
        let models = dir.join("models");
        if models.join("palm_detection_mediapipe_2023feb.onnx").exists() {
            if let Some(ort_lib) = find_ort(&dir) {
                return Ok(Paths {
                    model_dir: models.canonicalize().unwrap_or(models),
                    ort_lib: ort_lib.canonicalize().unwrap_or(ort_lib),
                });
            }
        }
    }
    anyhow::bail!(
        "could not find models/ and libonnxruntime.so; looked in {:?}. Set AIRMOUSE_DATA_DIR.",
        candidates()
    )
}

/// Headless check: camera + tracking for `secs` seconds, no mouse output.
pub fn bench(secs: u64) -> anyhow::Result<()> {
    use crate::input::{InputError, MouseBackend, MouseButton};
    use std::sync::atomic::Ordering;
    struct Null;
    impl MouseBackend for Null {
        fn move_pointer(&mut self, _: i32, _: i32) -> Result<(), InputError> {
            Ok(())
        }
        fn button_down(&mut self, _: MouseButton) -> Result<(), InputError> {
            Ok(())
        }
        fn button_up(&mut self, _: MouseButton) -> Result<(), InputError> {
            Ok(())
        }
        fn scroll(&mut self, _: i32, _: i32) -> Result<(), InputError> {
            Ok(())
        }
        fn pointer_position(&mut self) -> Option<(i32, i32)> {
            None
        }
        fn screen_size(&mut self) -> (i32, i32) {
            (1920, 1080)
        }
    }
    let paths = resolve()?;
    println!("models: {}\nort: {}", paths.model_dir.display(), paths.ort_lib.display());
    let mut cfg = crate::config::Config::load();
    cfg.general.start_paused = false;
    let shared = crate::shared::Shared::new(cfg);
    let (input, _) = crate::input::spawn(shared.clone(), Box::new(Null), None);
    crate::camera::spawn(shared.clone());
    crate::engine::spawn(shared.clone(), input, paths);
    for i in 0..secs {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let s = shared.snapshot.lock().clone();
        let hands: Vec<String> = s
            .hands
            .iter()
            .map(|h| {
                format!(
                    "{}{} conf={:.2} tip=({:.2},{:.2}) pinch=[{:.2} {:.2} {:.2} {:.2}] tuck={:.2} {}",
                    h.side.label(),
                    if h.is_owner { "*" } else { "" },
                    h.confidence,
                    h.landmarks[8][0],
                    h.landmarks[8][1],
                    h.ratios[0],
                    h.ratios[1],
                    h.ratios[2],
                    h.ratios[3],
                    h.ratios[4],
                    h.gesture_label
                )
            })
            .collect();
        println!(
            "[{i:>2}s] cam={:?} proc={:.1}fps detect={:.1}ms lm={:.1}ms frame={:.1}ms latency={:.1}ms err={:?} hands={:?}",
            s.camera, s.timings.process_fps, s.timings.detect_ms, s.timings.landmark_ms, s.timings.frame_ms, s.timings.latency_ms, s.error, hands
        );
    }
    shared.quit.store(true, Ordering::SeqCst);
    std::thread::sleep(std::time::Duration::from_millis(300));
    Ok(())
}

/// Read a binary PPM (P6, no comments) into (width, height, rgb).
pub fn read_ppm(path: &str) -> anyhow::Result<(usize, usize, Vec<u8>)> {
    let data = std::fs::read(path)?;
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while data[i].is_ascii_whitespace() {
            i += 1;
        }
        let s = i;
        while !data[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&data[s..i]).to_string());
    }
    anyhow::ensure!(fields[0] == "P6", "not a P6 ppm");
    let (w, h): (usize, usize) = (fields[1].parse()?, fields[2].parse()?);
    Ok((w, h, data[i + 1..i + 1 + w * h * 3].to_vec()))
}

/// Run the tracker on a still PPM (P6) image and print landmarks as JSON lines.
pub fn test_image(path: &str) -> anyhow::Result<()> {
    let (w, h, mut rgb) = read_ppm(path)?;
    if std::env::var("AIRMOUSE_ENHANCE").is_ok_and(|v| v == "1") {
        let mut e = crate::enhance::Enhancer::default();
        e.process(&mut rgb, crate::config::Enhance::On);
        if let Ok(out) = std::env::var("AIRMOUSE_ENHANCED_OUT") {
            let mut data = format!("P6\n{w} {h}\n255\n").into_bytes();
            data.extend_from_slice(&rgb);
            std::fs::write(out, data)?;
        }
    }
    let rgb = &rgb[..];
    let paths = resolve()?;
    let env = crate::vision::init_ort(&paths.ort_lib)?;
    let mut models = crate::vision::Models::load(env, &paths.model_dir, 2)?;
    let mut tracker = crate::vision::Tracker::default();
    let params = crate::vision::TrackParams {
        max_hands: 2,
        detection_confidence: std::env::var("AIRMOUSE_DET").ok().and_then(|v| v.parse().ok()).unwrap_or(0.5),
        hand_confidence: 0.5,
        detect_interval: 1,
    };
    for i in 0..8 {
        tracker.process(&mut models, rgb, w, h, &params)?;
        for t in &tracker.tracks {
            eprintln!(
                "iter {i}: id={} presence={:.3} roi=({:.0},{:.0}) size={:.0} rot={:.2}",
                t.id, t.landmarks.presence, t.roi.cx, t.roi.cy, t.roi.size, t.roi.rotation
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    for t in &tracker.tracks {
        let pts: Vec<String> = t.landmarks.image.iter().map(|p| format!("[{:.1},{:.1}]", p[0], p[1])).collect();
        let r = crate::gesture::compute_ratios(&t.landmarks.world);
        println!(
            "{{\"presence\":{:.3},\"right\":{:.3},\"roi\":[{:.1},{:.1},{:.1},{:.3}],\"pinch\":{:?},\"tuck\":{:.3},\"pts\":[{}],\"world\":{:?}}}",
            t.landmarks.presence, t.right_ema, t.roi.cx, t.roi.cy, t.roi.size, t.roi.rotation, r.pinch, r.tuck, pts.join(","), t.landmarks.world
        );
    }
    Ok(())
}
