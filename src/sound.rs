//! Mouse-click sounds.
//!
//! The click samples are synthesised at start-up (no sound files). They are
//! played through one long-lived, low-latency `pacat` stream (PulseAudio /
//! PipeWire), so a click is heard within a few milliseconds and no process is
//! started per click. The stream closes after a while without clicks, which
//! frees the audio device. Muting and volume come from the live config.

use crate::shared::Shared;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const RATE: u32 = 44_100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    /// Button pressed.
    Down,
    /// Button released.
    Up,
    /// A one-off sound regardless of mute (the "Test" button).
    Test,
}

#[derive(Clone)]
pub struct SoundHandle {
    tx: Sender<Sound>,
}

impl SoundHandle {
    pub fn play(&self, s: Sound) {
        let _ = self.tx.try_send(s);
    }
}

/// A short mechanical click: a noise transient plus two decaying resonances.
fn synth(pitch: f32, gain: f32) -> Vec<f32> {
    let n = (RATE as f32 * 0.018) as usize;
    let mut seed: u32 = 0x1234_5678;
    let mut out = Vec::with_capacity(n);
    let mut lp = 0.0f32;
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
        lp += (noise - lp) * 0.35;
        let transient = lp * (-t / 0.0009).exp();
        let body = (2.0 * std::f32::consts::PI * pitch * t).sin() * (-t / 0.0028).exp() * 0.55;
        let tick = (2.0 * std::f32::consts::PI * pitch * 2.37 * t).sin() * (-t / 0.0011).exp() * 0.3;
        out.push((transient + body + tick) * gain);
    }
    out
}

struct Stream {
    child: Child,
    stdin: ChildStdin,
}

fn open_stream() -> Option<Stream> {
    let mut child = Command::new("pacat")
        .args([
            "--playback",
            "--raw",
            "--format=s16le",
            &format!("--rate={RATE}"),
            "--channels=1",
            "--latency-msec=25",
            "--client-name=AirMouse",
            "--stream-name=Click sounds",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdin = child.stdin.take()?;
    Some(Stream { child, stdin })
}

pub fn spawn(shared: Arc<Shared>) -> SoundHandle {
    let (tx, rx) = crossbeam_channel::bounded(16);
    std::thread::Builder::new()
        .name("sound".into())
        .spawn(move || run(shared, rx))
        .expect("spawn sound thread");
    SoundHandle { tx }
}

fn run(shared: Arc<Shared>, rx: Receiver<Sound>) {
    let down = synth(2300.0, 0.9);
    let up = synth(3100.0, 0.55);
    // Pad so each write exceeds the stream's pre-buffer and starts playing at once.
    let pad = vec![0.0f32; (RATE as f32 * 0.03) as usize];
    let mut stream: Option<Stream> = None;
    let mut warned = false;
    loop {
        let s = match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(s) => s,
            Err(RecvTimeoutError::Timeout) => {
                // Idle: release the audio device.
                if let Some(mut st) = stream.take() {
                    drop(st.stdin);
                    let _ = st.child.wait();
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let cfg = shared.config();
        if !cfg.general.click_sounds && s != Sound::Test {
            continue;
        }
        let vol = cfg.general.click_volume.clamp(0.0, 1.0);
        let samples: Vec<f32> = match s {
            Sound::Down => down.clone(),
            Sound::Up => up.clone(),
            Sound::Test => {
                let mut v = down.clone();
                v.extend(std::iter::repeat_n(0.0, (RATE as f32 * 0.07) as usize));
                v.extend_from_slice(&up);
                v
            }
        };
        let mut bytes = Vec::with_capacity((samples.len() + pad.len()) * 2);
        for x in samples.iter().chain(pad.iter()) {
            let v = (x * vol * 32767.0).clamp(-32768.0, 32767.0) as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for attempt in 0..2 {
            if stream.is_none() {
                stream = open_stream();
                if stream.is_none() {
                    if !warned {
                        tracing::warn!("click sounds unavailable: could not start pacat");
                        warned = true;
                    }
                    break;
                }
            }
            let ok = stream.as_mut().is_some_and(|st| st.stdin.write_all(&bytes).and_then(|_| st.stdin.flush()).is_ok());
            if ok {
                break;
            }
            // Broken pipe (audio server restarted): reopen once.
            if let Some(mut st) = stream.take() {
                let _ = st.child.kill();
                let _ = st.child.wait();
            }
            let _ = attempt;
        }
    }
    if let Some(mut st) = stream.take() {
        drop(st.stdin);
        let _ = st.child.wait();
    }
}
