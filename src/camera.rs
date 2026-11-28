//! V4L2 camera capture on a dedicated thread.
//!
//! Frames are converted from YUYV to (optionally mirrored) RGB and published
//! into a single latest-frame slot, so inference always sees the newest frame
//! and nothing ever queues up.

use crate::shared::{CameraStatus, Frame, Shared};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use v4l::buffer::Type;
use v4l::io::traits::CaptureStream;
use v4l::prelude::*;
use v4l::video::Capture;
use v4l::{Format, FourCC};

#[derive(Debug, Clone)]
pub struct CameraInfo {
    pub path: String,
    pub name: String,
    /// Supported YUYV sizes.
    pub sizes: Vec<(u32, u32)>,
}

/// List capture-capable cameras that support YUYV.
pub fn list_cameras() -> Vec<CameraInfo> {
    let mut out = Vec::new();
    for node in v4l::context::enum_devices() {
        let path = node.path().to_string_lossy().to_string();
        let Ok(dev) = Device::with_path(&path) else { continue };
        let Ok(caps) = dev.query_caps() else { continue };
        if !caps
            .capabilities
            .contains(v4l::capability::Flags::VIDEO_CAPTURE)
        {
            continue;
        }
        let mut sizes = Vec::new();
        if let Ok(fs) = dev.enum_framesizes(FourCC::new(b"YUYV")) {
            for f in fs {
                for d in f.size.to_discrete() {
                    if !sizes.contains(&(d.width, d.height)) {
                        sizes.push((d.width, d.height));
                    }
                }
            }
        }
        if sizes.is_empty() {
            continue;
        }
        sizes.sort();
        out.push(CameraInfo {
            path,
            name: node.name().unwrap_or_else(|| caps.card.clone()),
            sizes,
        });
    }
    out
}

struct Params {
    device: String,
    width: u32,
    height: u32,
    fps: u32,
    mirror: bool,
    exposure: crate::config::Exposure,
}

fn current_params(shared: &Shared) -> Params {
    let c = shared.config();
    Params {
        device: c.camera.device.clone(),
        width: c.camera.width,
        height: c.camera.height,
        fps: c.camera.fps,
        mirror: c.pointer.mirror_camera,
        exposure: c.camera.exposure,
    }
}

fn resolve_device(want: &str) -> Option<String> {
    if want != "auto" && !want.is_empty() {
        return Some(want.to_string());
    }
    list_cameras().into_iter().next().map(|c| c.path)
}

pub fn spawn(shared: Arc<Shared>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("camera".into())
        .spawn(move || run(shared))
        .expect("spawn camera thread")
}

fn set_status(shared: &Shared, st: CameraStatus) {
    shared.update_snapshot(|s| s.camera = st);
}

fn run(shared: Arc<Shared>) {
    let mut buf = Frame::default();
    while !shared.quit.load(Ordering::SeqCst) {
        // While paused, optionally release the camera entirely.
        if shared.camera_should_release() {
            set_status(&shared, CameraStatus::Released);
            while shared.camera_should_release() && !shared.quit.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(100));
            }
            continue;
        }
        shared.restart_camera.store(false, Ordering::SeqCst);
        set_status(&shared, CameraStatus::Starting);
        match capture_session(&shared, &mut buf) {
            Ok(()) => {}
            Err(e) => {
                tracing::warn!("camera: {e:#}");
                set_status(&shared, CameraStatus::Unavailable(format!("{e:#}")));
                // Retry periodically: handles unplug/replug and busy devices.
                for _ in 0..20 {
                    if shared.quit.load(Ordering::SeqCst) || shared.restart_camera.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
    tracing::info!("camera thread exiting");
}

/// Developer aid: AIRMOUSE_FAKE_FRAME=/path/image.ppm replays a still image as the camera.
fn fake_session(shared: &Shared, buf: &mut Frame, path: &str) -> anyhow::Result<()> {
    let (w, h, rgb) = crate::paths::read_ppm(path)?;
    tracing::warn!("using fake camera frame {path} ({w}x{h})");
    let mut fps_t0 = Instant::now();
    loop {
        if shared.quit.load(Ordering::SeqCst) || shared.restart_camera.load(Ordering::SeqCst) || shared.camera_should_release() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(33));
        if shared.is_paused() {
            continue;
        }
        buf.width = w as u32;
        buf.height = h as u32;
        buf.rgb.clear();
        buf.rgb.extend_from_slice(&rgb);
        buf.captured_at = Some(Instant::now());
        shared.frames.publish(buf);
        if fps_t0.elapsed() > Duration::from_secs(1) {
            fps_t0 = Instant::now();
            set_status(shared, CameraStatus::Running { fps: 30.0, brightness: 128.0 });
        }
    }
}

/// Runs until the camera fails, settings change, pause-release, or quit.
fn capture_session(shared: &Shared, buf: &mut Frame) -> anyhow::Result<()> {
    if let Ok(p) = std::env::var("AIRMOUSE_FAKE_FRAME") {
        return fake_session(shared, buf, &p);
    }
    let params = current_params(shared);
    let path = resolve_device(&params.device)
        .ok_or_else(|| anyhow::anyhow!("no camera found"))?;
    let dev = Device::with_path(&path).map_err(|e| anyhow::anyhow!("open {path}: {e}"))?;
    let fmt = dev
        .set_format(&Format::new(params.width, params.height, FourCC::new(b"YUYV")))
        .map_err(|e| anyhow::anyhow!("set format: {e}"))?;
    if fmt.fourcc != FourCC::new(b"YUYV") {
        anyhow::bail!("camera does not support YUYV (got {})", fmt.fourcc);
    }
    let _ = dev.set_params(&v4l::video::capture::Parameters::with_fps(params.fps));
    // UVC "exposure_dynamic_framerate": on = the webcam may lower the frame rate
    // to expose longer (brighter image in a dark room), off = steady frame rate.
    use crate::config::Exposure;
    let set_long_exposure = |on: bool| {
        const V4L2_CID_EXPOSURE_AUTO_PRIORITY: u32 = 0x009a0903;
        if let Err(e) = dev.set_control(v4l::control::Control {
            id: V4L2_CID_EXPOSURE_AUTO_PRIORITY,
            value: v4l::control::Value::Boolean(on),
        }) {
            tracing::debug!("could not set dynamic framerate: {e}");
        }
    };
    let mut exposure = params.exposure;
    let mut long_exposure = matches!(exposure, Exposure::Brighter);
    set_long_exposure(long_exposure);
    let (w, h, stride) = (fmt.width, fmt.height, fmt.stride.max(fmt.width * 2));
    tracing::info!("camera {path}: {w}x{h} YUYV @ {} fps requested", params.fps);

    // Two buffers: one being filled by the driver, one being read.
    let mut stream = MmapStream::with_buffers(&dev, Type::VideoCapture, 2)
        .map_err(|e| anyhow::anyhow!("stream: {e}"))?;

    let cfg_version = shared.config_version.load(Ordering::SeqCst);
    let mut fps_t0 = Instant::now();
    let mut fps_n = 0u32;
    let mut mirror = params.mirror;

    loop {
        if shared.quit.load(Ordering::SeqCst) || shared.restart_camera.load(Ordering::SeqCst) {
            return Ok(());
        }
        if shared.camera_should_release() {
            return Ok(());
        }
        if shared.config_version.load(Ordering::SeqCst) != cfg_version {
            let p = current_params(shared);
            if p.device != params.device || p.width != params.width || p.height != params.height || p.fps != params.fps {
                tracing::info!("camera settings changed; reopening");
                return Ok(());
            }
            mirror = p.mirror;
            if p.exposure != exposure {
                exposure = p.exposure;
                long_exposure = matches!(exposure, Exposure::Brighter);
                set_long_exposure(long_exposure);
            }
        }

        let (data, _meta) = stream.next().map_err(|e| anyhow::anyhow!("capture: {e}"))?;
        let t = Instant::now();
        if shared.is_paused() {
            // Keep the camera warm but do no work.
            continue;
        }
        buf.width = w;
        buf.height = h;
        buf.rgb.resize((w * h * 3) as usize, 0);
        let brightness = yuyv_to_rgb(data, stride as usize, w as usize, h as usize, mirror, &mut buf.rgb);
        buf.captured_at = Some(t);
        shared.frames.publish(buf);

        fps_n += 1;
        let el = fps_t0.elapsed();
        if el >= Duration::from_secs(1) {
            let fps = fps_n as f32 / el.as_secs_f32();
            set_status(shared, CameraStatus::Running { fps, brightness });
            if exposure == Exposure::Auto {
                // Dark room: allow longer exposure; bright again: back to steady fps.
                let want = if long_exposure { brightness < 85.0 } else { brightness < 50.0 };
                if want != long_exposure {
                    long_exposure = want;
                    set_long_exposure(want);
                    tracing::info!("dim light ({brightness:.0}): long exposure {}", if want { "on" } else { "off" });
                }
            }
            shared.update_snapshot(|s| s.timings.capture_fps = fps);
            fps_t0 = Instant::now();
            fps_n = 0;
        }
    }
}

/// YUYV (BT.601 limited range) to RGB24. Returns median luma (0..255) sampled
/// sparsely (the median ignores a bright lamp in a dark room).
fn yuyv_to_rgb(src: &[u8], stride: usize, w: usize, h: usize, mirror: bool, dst: &mut [u8]) -> f32 {
    let mut hist = [0u32; 256];
    let mut luma_n: u32 = 0;
    #[inline(always)]
    fn px(y: i32, u: i32, v: i32, out: &mut [u8]) {
        let c = (y - 16).max(0) * 298;
        let d = u - 128;
        let e = v - 128;
        out[0] = ((c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
        out[1] = ((c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
        out[2] = ((c + 516 * d + 128) >> 8).clamp(0, 255) as u8;
    }
    for row in 0..h {
        let s = &src[row * stride..row * stride + w * 2];
        let d = &mut dst[row * w * 3..(row + 1) * w * 3];
        for pair in 0..w / 2 {
            let i = pair * 4;
            let (y0, u, y1, v) = (s[i] as i32, s[i + 1] as i32, s[i + 2] as i32, s[i + 3] as i32);
            let (x0, x1) = if mirror {
                (w - 1 - pair * 2, w - 2 - pair * 2)
            } else {
                (pair * 2, pair * 2 + 1)
            };
            px(y0, u, v, &mut d[x0 * 3..x0 * 3 + 3]);
            px(y1, u, v, &mut d[x1 * 3..x1 * 3 + 3]);
        }
        if row % 8 == 0 {
            for i in (0..w * 2).step_by(32) {
                hist[s[i] as usize] += 1;
                luma_n += 1;
            }
        }
    }
    let mut acc = 0;
    for (v, c) in hist.iter().enumerate() {
        acc += c;
        if acc * 2 >= luma_n {
            return v as f32;
        }
    }
    0.0
}
