//! Two-stage MediaPipe-style hand tracking with ONNX Runtime:
//! palm detection (192x192) -> rotated hand ROI -> 21-landmark model (224x224).
//! Subsequent frames re-use the ROI derived from the previous landmarks, and the
//! palm detector only runs when fewer than `max_hands` hands are tracked.

use anyhow::{anyhow, Context, Result};
use ort::session::Session;
use ort::value::TensorRef;
use std::f32::consts::PI;
use std::path::Path;
use std::time::Instant;

const PALM_IN: usize = 192;
const LM_IN: usize = 224;

fn ort_err<E: std::fmt::Display>(e: E) -> anyhow::Error {
    anyhow!("{e}")
}

/// A rotated square region of interest in image pixels.
#[derive(Debug, Clone, Copy)]
pub struct Roi {
    pub cx: f32,
    pub cy: f32,
    pub size: f32,
    /// Radians; 0 = fingers pointing up.
    pub rotation: f32,
}

impl Roi {
    /// Map ROI-local unit coords (u,v in 0..1) to image pixels.
    #[inline]
    fn to_image(&self, u: f32, v: f32) -> (f32, f32) {
        let (s, c) = self.rotation.sin_cos();
        let lx = (u - 0.5) * self.size;
        let ly = (v - 0.5) * self.size;
        (self.cx + lx * c - ly * s, self.cy + lx * s + ly * c)
    }
}

fn normalize_radians(a: f32) -> f32 {
    a - 2.0 * PI * ((a + PI) / (2.0 * PI)).floor()
}

#[derive(Debug, Clone)]
pub struct PalmDetection {
    pub score: f32,
    /// xmin, ymin, xmax, ymax in image pixels.
    pub bbox: [f32; 4],
    /// 7 keypoints in image pixels (0 = wrist, 2 = middle finger base).
    pub keypoints: [[f32; 2]; 7],
}

#[derive(Debug, Clone)]
pub struct HandLandmarks {
    /// Image-pixel landmarks (x, y, z-relative).
    pub image: [[f32; 3]; 21],
    /// Metric, hand-centred landmarks (rotation-invariant distances).
    pub world: [[f32; 3]; 21],
    pub presence: f32,
    /// Probability that this is a right hand (MediaPipe convention: mirrored input).
    pub right_score: f32,
}

/// Palm detector; runs on its own worker thread (see [`AsyncDetector`]).
pub struct PalmDetector {
    palm: Session,
    anchors: Vec<[f32; 2]>,
    palm_input: Vec<f32>,
    palm_tmp: Vec<f32>,
}

/// One landmark-model session with its own input buffer. There are two, so
/// two hands are processed in parallel.
pub struct LandmarkModel {
    session: Session,
    input: Vec<f32>,
}

pub struct Models {
    _env: ort::environment::Environment,
    lm: Vec<LandmarkModel>,
    pub detector: AsyncDetector,
}

struct DetectJob {
    rgb: Vec<u8>,
    w: usize,
    h: usize,
    min_score: f32,
}

struct DetectResult {
    palms: Result<Vec<PalmDetection>>,
    buf: Vec<u8>,
    ms: f32,
}

/// Runs palm detection off the tracking thread so a slow detection never
/// stalls per-frame landmark tracking of hands we already have.
pub struct AsyncDetector {
    tx: crossbeam_channel::Sender<DetectJob>,
    rx: crossbeam_channel::Receiver<DetectResult>,
    busy: bool,
    spare: Vec<u8>,
}

impl AsyncDetector {
    fn spawn(mut det: PalmDetector) -> AsyncDetector {
        let (tx, jobs) = crossbeam_channel::bounded::<DetectJob>(1);
        let (res_tx, rx) = crossbeam_channel::bounded::<DetectResult>(1);
        std::thread::Builder::new()
            .name("palm-detect".into())
            .spawn(move || {
                for job in jobs {
                    let t0 = Instant::now();
                    let palms = det.detect_palms(&job.rgb, job.w, job.h, job.min_score);
                    let ms = t0.elapsed().as_secs_f32() * 1000.0;
                    if res_tx.send(DetectResult { palms, buf: job.rgb, ms }).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn palm detector");
        AsyncDetector { tx, rx, busy: false, spare: Vec::new() }
    }

    /// Submit a frame if the worker is idle. Returns true if submitted.
    pub fn submit(&mut self, rgb: &[u8], w: usize, h: usize, min_score: f32) -> bool {
        if self.busy {
            return false;
        }
        let mut buf = std::mem::take(&mut self.spare);
        buf.clear();
        buf.extend_from_slice(rgb);
        if self.tx.send(DetectJob { rgb: buf, w, h, min_score }).is_ok() {
            self.busy = true;
        }
        self.busy
    }

    /// Collect a finished detection, if any: (palms, milliseconds).
    pub fn poll(&mut self) -> Option<(Result<Vec<PalmDetection>>, f32)> {
        match self.rx.try_recv() {
            Ok(r) => {
                self.busy = false;
                self.spare = r.buf;
                Some((r.palms, r.ms))
            }
            Err(_) => None,
        }
    }
}

/// Load the ONNX Runtime shared library. Keep the returned environment alive.
pub fn init_ort(lib: &Path) -> Result<ort::environment::Environment> {
    ort::init_from(lib)
        .map_err(ort_err)
        .with_context(|| format!("loading ONNX Runtime from {}", lib.display()))?
        .with_name("airmouse")
        .build()
        .map_err(ort_err)
}

fn make_session(env: &ort::environment::Environment, path: &Path, threads: usize) -> Result<Session> {
    Session::builder(env)
        .map_err(ort_err)?
        .with_intra_threads(threads)
        .map_err(ort_err)?
        .with_inter_threads(1)
        .map_err(ort_err)?
        // Don't busy-wait between frames: on a loaded laptop spinning threads
        // steal CPU from everything else (including our own other model).
        .with_config_entry("session.intra_op.allow_spinning", "0")
        .map_err(ort_err)?
        .commit_from_file(path)
        .map_err(ort_err)
        .with_context(|| format!("loading model {}", path.display()))
}

fn palm_anchors() -> Vec<[f32; 2]> {
    let mut a = Vec::with_capacity(2016);
    for (stride, n) in [(8usize, 2usize), (16, 6)] {
        let g = PALM_IN / stride;
        for y in 0..g {
            for x in 0..g {
                for _ in 0..n {
                    a.push([(x as f32 + 0.5) / g as f32, (y as f32 + 0.5) / g as f32]);
                }
            }
        }
    }
    a
}

impl Models {
    pub fn load(env: ort::environment::Environment, model_dir: &Path, threads: usize) -> Result<Models> {
        // The palm detector runs asynchronously; one thread leaves cores free for
        // the latency-critical landmark model.
        let palm = make_session(&env, &model_dir.join("palm_detection_mediapipe_2023feb.onnx"), 1)?;
        let lm_path = model_dir.join("handpose_estimation_mediapipe_2023feb.onnx");
        let mut lm = Vec::new();
        for _ in 0..2 {
            lm.push(LandmarkModel {
                session: make_session(&env, &lm_path, threads)?,
                input: vec![0.0; LM_IN * LM_IN * 3],
            });
        }
        let detector = AsyncDetector::spawn(PalmDetector {
            palm,
            anchors: palm_anchors(),
            palm_input: vec![0.0; PALM_IN * PALM_IN * 3],
            palm_tmp: Vec::new(),
        });
        Ok(Models { _env: env, lm, detector })
    }
}

impl PalmDetector {

    /// Detect palms in an RGB image. Results are in image pixels.
    pub fn detect_palms(&mut self, rgb: &[u8], w: usize, h: usize, min_score: f32) -> Result<Vec<PalmDetection>> {
        // Letterbox into 192x192, keeping aspect ratio. Downscale with a separable
        // tent (antialiased bilinear) filter: it averages webcam sensor noise
        // away, which matters a lot in dim rooms. Measured on a real dim frame:
        // nearest-neighbour 0.44 vs tent 0.70 palm score for the same hand.
        let scale = PALM_IN as f32 / w.max(h) as f32;
        let sw = (w as f32 * scale).round() as usize;
        let sh = (h as f32 * scale).round() as usize;
        let pad_x = (PALM_IN - sw) / 2;
        let pad_y = (PALM_IN - sh) / 2;
        self.palm_input.fill(0.0);
        let inv = 1.0 / scale;
        let taps = |n_out: usize, n_in: usize| -> Vec<(usize, Vec<f32>)> {
            let support = inv.max(1.0);
            (0..n_out)
                .map(|o| {
                    let c = (o as f32 + 0.5) * inv - 0.5;
                    let lo = ((c - support).ceil().max(0.0)) as usize;
                    let hi = ((c + support).floor() as usize).min(n_in - 1);
                    let mut ws: Vec<f32> = (lo..=hi).map(|j| (1.0 - (j as f32 - c).abs() / support).max(0.0)).collect();
                    let sum: f32 = ws.iter().sum::<f32>().max(1e-6);
                    ws.iter_mut().for_each(|v| *v /= sum);
                    (lo, ws)
                })
                .collect()
        };
        let tx = taps(sw, w);
        let ty = taps(sh, h);
        // Horizontal pass: h rows x sw columns.
        self.palm_tmp.resize(h * sw * 3, 0.0);
        for y in 0..h {
            let row = &rgb[y * w * 3..(y + 1) * w * 3];
            for (x, (lo, ws)) in tx.iter().enumerate() {
                let mut acc = [0.0f32; 3];
                for (k, wt) in ws.iter().enumerate() {
                    let p = (lo + k) * 3;
                    acc[0] += row[p] as f32 * wt;
                    acc[1] += row[p + 1] as f32 * wt;
                    acc[2] += row[p + 2] as f32 * wt;
                }
                let o = (y * sw + x) * 3;
                self.palm_tmp[o..o + 3].copy_from_slice(&acc);
            }
        }
        // Vertical pass into the letterboxed input.
        for (y, (lo, ws)) in ty.iter().enumerate() {
            let out = &mut self.palm_input[((y + pad_y) * PALM_IN + pad_x) * 3..];
            for x in 0..sw {
                let mut acc = [0.0f32; 3];
                for (k, wt) in ws.iter().enumerate() {
                    let p = ((lo + k) * sw + x) * 3;
                    acc[0] += self.palm_tmp[p] * wt;
                    acc[1] += self.palm_tmp[p + 1] * wt;
                    acc[2] += self.palm_tmp[p + 2] * wt;
                }
                out[x * 3] = acc[0] * (1.0 / 255.0);
                out[x * 3 + 1] = acc[1] * (1.0 / 255.0);
                out[x * 3 + 2] = acc[2] * (1.0 / 255.0);
            }
        }
        let input = TensorRef::from_array_view(([1usize, PALM_IN, PALM_IN, 3], &self.palm_input[..])).map_err(ort_err)?;
        let outputs = self.palm.run(ort::inputs![input]).map_err(ort_err)?;
        let (_, boxes) = outputs[0].try_extract_tensor::<f32>().map_err(ort_err)?;
        let (_, scores) = outputs[1].try_extract_tensor::<f32>().map_err(ort_err)?;

        if std::env::var("AIRMOUSE_DEBUG_PALM").is_ok() {
            let mut top: Vec<f32> = scores.iter().map(|l| 1.0 / (1.0 + (-l).exp())).collect();
            top.sort_by(|a, b| b.total_cmp(a));
            eprintln!("palm top scores: {:?}", &top[..3]);
        }
        let logit_min = (min_score / (1.0 - min_score)).ln();
        let to_img = |nx: f32, ny: f32| -> [f32; 2] {
            [
                (nx * PALM_IN as f32 - pad_x as f32) * inv,
                (ny * PALM_IN as f32 - pad_y as f32) * inv,
            ]
        };
        let mut dets: Vec<PalmDetection> = Vec::new();
        for (i, &logit) in scores.iter().enumerate() {
            if logit < logit_min {
                continue;
            }
            let score = 1.0 / (1.0 + (-logit.clamp(-100.0, 100.0)).exp());
            let b = &boxes[i * 18..i * 18 + 18];
            let a = self.anchors[i];
            let cx = b[0] / PALM_IN as f32 + a[0];
            let cy = b[1] / PALM_IN as f32 + a[1];
            let bw = b[2] / PALM_IN as f32;
            let bh = b[3] / PALM_IN as f32;
            let p0 = to_img(cx - bw / 2.0, cy - bh / 2.0);
            let p1 = to_img(cx + bw / 2.0, cy + bh / 2.0);
            let mut kps = [[0.0f32; 2]; 7];
            for (k, kp) in kps.iter_mut().enumerate() {
                *kp = to_img(b[4 + k * 2] / PALM_IN as f32 + a[0], b[5 + k * 2] / PALM_IN as f32 + a[1]);
            }
            dets.push(PalmDetection {
                score,
                bbox: [p0[0], p0[1], p1[0], p1[1]],
                keypoints: kps,
            });
        }
        // Non-maximum suppression.
        dets.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut keep: Vec<PalmDetection> = Vec::new();
        for d in dets {
            if keep.iter().all(|k| iou(&k.bbox, &d.bbox) < 0.3) {
                keep.push(d);
            }
            if keep.len() >= 4 {
                break;
            }
        }
        Ok(keep)
    }

}

impl Models {
    /// Run the landmark model on several ROIs, in parallel when there are two or more.
    pub fn landmarks_batch(&mut self, rgb: &[u8], w: usize, h: usize, rois: &[Roi]) -> Vec<Result<HandLandmarks>> {
        if rois.len() <= 1 {
            return rois.iter().map(|r| self.lm[0].run(rgb, w, h, r)).collect();
        }
        let workers = self.lm.len().min(rois.len());
        let mut results: Vec<Option<Result<HandLandmarks>>> = (0..rois.len()).map(|_| None).collect();
        std::thread::scope(|sc| {
            let handles: Vec<_> = self
                .lm
                .iter_mut()
                .take(workers)
                .enumerate()
                .map(|(k, model)| {
                    sc.spawn(move || {
                        let mut out = Vec::new();
                        for (i, r) in rois.iter().enumerate().skip(k).step_by(workers) {
                            out.push((i, model.run(rgb, w, h, r)));
                        }
                        out
                    })
                })
                .collect();
            for hd in handles {
                if let Ok(v) = hd.join() {
                    for (i, r) in v {
                        results[i] = Some(r);
                    }
                }
            }
        });
        results
            .into_iter()
            .map(|r| r.unwrap_or_else(|| Err(anyhow!("landmark worker panicked"))))
            .collect()
    }
}

impl LandmarkModel {
    /// Run the landmark model on a rotated ROI.
    pub fn run(&mut self, rgb: &[u8], w: usize, h: usize, roi: &Roi) -> Result<HandLandmarks> {
        // Affine-sample the ROI into 224x224 with bilinear filtering.
        let step = 1.0 / LM_IN as f32;
        let (s, c) = roi.rotation.sin_cos();
        let k = roi.size * step;
        // d(image)/d(u) and d(image)/d(v) per output pixel.
        let (dux, duy) = (c * k, s * k);
        let (dvx, dvy) = (-s * k, c * k);
        let (ox, oy) = roi.to_image(0.5 * step, 0.5 * step);
        let wf = w as f32 - 1.0;
        let hf = h as f32 - 1.0;
        for v in 0..LM_IN {
            let mut x = ox + dvx * v as f32;
            let mut y = oy + dvy * v as f32;
            let out = &mut self.input[v * LM_IN * 3..(v + 1) * LM_IN * 3];
            for u in 0..LM_IN {
                let o = &mut out[u * 3..u * 3 + 3];
                if x < 0.0 || y < 0.0 || x > wf || y > hf {
                    o[0] = 0.0;
                    o[1] = 0.0;
                    o[2] = 0.0;
                } else {
                    let x0 = x as usize;
                    let y0 = y as usize;
                    let x1 = (x0 + 1).min(w - 1);
                    let y1 = (y0 + 1).min(h - 1);
                    let fx = x - x0 as f32;
                    let fy = y - y0 as f32;
                    let i00 = (y0 * w + x0) * 3;
                    let i10 = (y0 * w + x1) * 3;
                    let i01 = (y1 * w + x0) * 3;
                    let i11 = (y1 * w + x1) * 3;
                    for ch in 0..3 {
                        let top = rgb[i00 + ch] as f32 * (1.0 - fx) + rgb[i10 + ch] as f32 * fx;
                        let bot = rgb[i01 + ch] as f32 * (1.0 - fx) + rgb[i11 + ch] as f32 * fx;
                        o[ch] = (top * (1.0 - fy) + bot * fy) * (1.0 / 255.0);
                    }
                }
                x += dux;
                y += duy;
            }
        }
        let input = TensorRef::from_array_view(([1usize, LM_IN, LM_IN, 3], &self.input[..])).map_err(ort_err)?;
        let outputs = self.session.run(ort::inputs![input]).map_err(ort_err)?;
        let (_, lms) = outputs[0].try_extract_tensor::<f32>().map_err(ort_err)?;
        let (_, presence) = outputs[1].try_extract_tensor::<f32>().map_err(ort_err)?;
        let (_, handed) = outputs[2].try_extract_tensor::<f32>().map_err(ort_err)?;
        let (_, world) = outputs[3].try_extract_tensor::<f32>().map_err(ort_err)?;

        let mut image = [[0.0f32; 3]; 21];
        let mut wl = [[0.0f32; 3]; 21];
        for i in 0..21 {
            let u = lms[i * 3] / LM_IN as f32;
            let v = lms[i * 3 + 1] / LM_IN as f32;
            let (ix, iy) = roi.to_image(u, v);
            image[i] = [ix, iy, lms[i * 3 + 2] * roi.size / LM_IN as f32];
            wl[i] = [world[i * 3], world[i * 3 + 1], world[i * 3 + 2]];
        }
        Ok(HandLandmarks {
            image,
            world: wl,
            presence: presence[0],
            right_score: handed[0],
        })
    }
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let ix = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let iy = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = ix * iy;
    let ua = (a[2] - a[0]) * (a[3] - a[1]) + (b[2] - b[0]) * (b[3] - b[1]) - inter;
    if ua <= 0.0 {
        0.0
    } else {
        inter / ua
    }
}

/// MediaPipe RectTransformation: shift in the rotated frame, square, scale.
fn transform_rect(cx: f32, cy: f32, w: f32, h: f32, rotation: f32, scale: f32, shift_y: f32) -> Roi {
    let (s, c) = rotation.sin_cos();
    let dx = -h * shift_y * s;
    let dy = h * shift_y * c;
    Roi {
        cx: cx + dx,
        cy: cy + dy,
        size: w.max(h) * scale,
        rotation,
    }
}

pub fn roi_from_palm(d: &PalmDetection) -> Roi {
    let [x0, y0] = d.keypoints[0];
    let [x1, y1] = d.keypoints[2];
    let rotation = normalize_radians(PI / 2.0 - (-(y1 - y0)).atan2(x1 - x0));
    let cx = (d.bbox[0] + d.bbox[2]) / 2.0;
    let cy = (d.bbox[1] + d.bbox[3]) / 2.0;
    let w = d.bbox[2] - d.bbox[0];
    let h = d.bbox[3] - d.bbox[1];
    transform_rect(cx, cy, w, h, rotation, 3.2, -0.45)
}

pub fn roi_from_landmarks(lm: &[[f32; 3]; 21]) -> Roi {
    const PARTIAL: [usize; 12] = [0, 1, 2, 3, 5, 6, 9, 10, 13, 14, 17, 18];
    let (x0, y0) = (lm[0][0], lm[0][1]);
    let x1 = ((lm[5][0] + lm[13][0]) / 2.0 + lm[9][0]) / 2.0;
    let y1 = ((lm[5][1] + lm[13][1]) / 2.0 + lm[9][1]) / 2.0;
    let rotation = normalize_radians(PI / 2.0 - (-(y1 - y0)).atan2(x1 - x0));

    let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &i in &PARTIAL {
        minx = minx.min(lm[i][0]);
        maxx = maxx.max(lm[i][0]);
        miny = miny.min(lm[i][1]);
        maxy = maxy.max(lm[i][1]);
    }
    let acx = (minx + maxx) / 2.0;
    let acy = (miny + maxy) / 2.0;
    let (rs, rc) = (-rotation).sin_cos();
    let (mut pminx, mut pminy, mut pmaxx, mut pmaxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &i in &PARTIAL {
        let ox = lm[i][0] - acx;
        let oy = lm[i][1] - acy;
        let px = ox * rc - oy * rs;
        let py = ox * rs + oy * rc;
        pminx = pminx.min(px);
        pmaxx = pmaxx.max(px);
        pminy = pminy.min(py);
        pmaxy = pmaxy.max(py);
    }
    let pcx = (pminx + pmaxx) / 2.0;
    let pcy = (pminy + pmaxy) / 2.0;
    let (s, c) = rotation.sin_cos();
    let cx = pcx * c - pcy * s + acx;
    let cy = pcx * s + pcy * c + acy;
    transform_rect(cx, cy, pmaxx - pminx, pmaxy - pminy, rotation, 2.0, -0.1)
}

#[derive(Debug, Clone)]
pub struct Track {
    pub id: u64,
    pub roi: Roi,
    pub landmarks: HandLandmarks,
    /// Smoothed probability of being a right hand.
    pub right_ema: f32,
    pub age: u32,
}

pub struct TrackerTimings {
    pub detect_ms: f32,
    pub landmark_ms: f32,
}

pub struct Tracker {
    pub tracks: Vec<Track>,
    next_id: u64,
    frames_since_detect: u32,
    pending: Vec<PalmDetection>,
}

impl Default for Tracker {
    fn default() -> Self {
        Tracker {
            tracks: Vec::new(),
            next_id: 1,
            frames_since_detect: 1000,
            pending: Vec::new(),
        }
    }
}

pub struct TrackParams {
    pub max_hands: usize,
    pub detection_confidence: f32,
    pub hand_confidence: f32,
    /// Run the palm detector at most every N frames while some hand is tracked.
    pub detect_interval: u32,
}

impl Tracker {
    pub fn clear(&mut self) {
        self.tracks.clear();
        self.pending.clear();
        self.frames_since_detect = 1000;
    }

    pub fn process(&mut self, models: &mut Models, rgb: &[u8], w: usize, h: usize, p: &TrackParams) -> Result<TrackerTimings> {
        let mut detect_ms = 0.0;
        let mut landmark_ms = 0.0;

        // Candidate ROIs: one from each existing track, plus new palms if needed.
        let mut candidates: Vec<(Option<u64>, Roi)> = self.tracks.iter().map(|t| (Some(t.id), t.roi)).collect();
        self.frames_since_detect += 1;
        if let Some((palms, ms)) = models.detector.poll() {
            detect_ms = ms;
            let palms = palms?;
            // Only accept results that are still wanted.
            if self.tracks.len() < p.max_hands {
                self.pending.extend(palms);
            }
        }
        let need_detect = self.tracks.len() < p.max_hands
            && (self.tracks.is_empty() || self.frames_since_detect >= p.detect_interval);
        if need_detect && models.detector.submit(rgb, w, h, p.detection_confidence) {
            self.frames_since_detect = 0;
        }
        {
            let palms = std::mem::take(&mut self.pending);
            for palm in palms {
                let roi = roi_from_palm(&palm);
                let overlaps = candidates.iter().any(|(_, r)| {
                    let d = ((r.cx - roi.cx).powi(2) + (r.cy - roi.cy).powi(2)).sqrt();
                    d < 0.5 * r.size.min(roi.size)
                });
                // Check every new palm (up to 4): the landmark model rejects false
                // hits such as faces, and the best `max_hands` are kept below.
                if !overlaps && candidates.len() < 4 {
                    candidates.push((None, roi));
                }
            }
        }

        let mut next: Vec<Track> = Vec::with_capacity(candidates.len());
        let rois: Vec<Roi> = candidates.iter().map(|(_, r)| *r).collect();
        let t0 = Instant::now();
        let results = models.landmarks_batch(rgb, w, h, &rois);
        landmark_ms += t0.elapsed().as_secs_f32() * 1000.0;
        for ((id, roi), lm) in candidates.into_iter().zip(results) {
            let lm = lm?;
            if std::env::var("AIRMOUSE_DEBUG_PALM").is_ok() {
                eprintln!(
                    "candidate track={id:?} roi=({:.0},{:.0}) size={:.0} rot={:.2} presence={:.3}",
                    roi.cx, roi.cy, roi.size, roi.rotation, lm.presence
                );
            }
            if lm.presence < p.hand_confidence {
                continue;
            }
            let new_roi = roi_from_landmarks(&lm.image);
            match id.and_then(|id| self.tracks.iter().find(|t| t.id == id)) {
                Some(prev) => next.push(Track {
                    id: prev.id,
                    roi: new_roi,
                    right_ema: prev.right_ema * 0.8 + lm.right_score * 0.2,
                    landmarks: lm,
                    age: prev.age + 1,
                }),
                None => {
                    let id = self.next_id;
                    self.next_id += 1;
                    next.push(Track {
                        id,
                        roi: new_roi,
                        right_ema: lm.right_score,
                        landmarks: lm,
                        age: 0,
                    });
                }
            }
        }
        // Drop duplicate tracks that converged onto the same hand.
        let mut i = 0;
        while i < next.len() {
            let dup = (0..i).any(|j| {
                let a = &next[j].roi;
                let b = &next[i].roi;
                ((a.cx - b.cx).powi(2) + (a.cy - b.cy).powi(2)).sqrt() < 0.35 * a.size.min(b.size)
            });
            if dup {
                next.remove(i);
            } else {
                i += 1;
            }
        }
        // Keep established hands first, then the most confident new ones.
        next.sort_by(|a, b| (b.age > 0).cmp(&(a.age > 0)).then(b.landmarks.presence.total_cmp(&a.landmarks.presence)));
        next.truncate(p.max_hands);
        self.tracks = next;
        Ok(TrackerTimings { detect_ms, landmark_ms })
    }
}
