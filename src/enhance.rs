//! Low-light / colour-cast correction applied to each frame before tracking.
//!
//! Hand models are trained on reasonably lit, natural-colour images. A dark room
//! lit by a coloured lamp or screen glow (e.g. strong green) hides the hand. We
//! apply gray-world white balance, a percentile contrast stretch and a gamma lift,
//! all through one 256-entry lookup table per channel (about 1 ms per frame).
//! Parameters are smoothed over time so the image does not flicker.

use crate::config::Enhance;

pub struct Enhancer {
    gains: [f32; 3],
    lo: f32,
    hi: f32,
    gamma: f32,
    initialised: bool,
    lut: [[u8; 256]; 3],
    /// Whether the last frame was enhanced (for the status display).
    pub active: bool,
}

impl Default for Enhancer {
    fn default() -> Self {
        let mut lut = [[0u8; 256]; 3];
        for c in lut.iter_mut() {
            for (i, v) in c.iter_mut().enumerate() {
                *v = i as u8;
            }
        }
        Enhancer {
            gains: [1.0; 3],
            lo: 0.0,
            hi: 255.0,
            gamma: 1.0,
            initialised: false,
            lut,
            active: false,
        }
    }
}

impl Enhancer {
    pub fn process(&mut self, rgb: &mut [u8], mode: Enhance) {
        if mode == Enhance::Off || rgb.len() < 3 {
            self.active = false;
            return;
        }
        // Sparse statistics.
        let mut sum = [0u64; 3];
        let mut n = 0u64;
        let mut hist = [0u32; 256];
        let step = 3 * 7;
        let mut i = 0;
        while i + 2 < rgb.len() {
            let (r, g, b) = (rgb[i] as f32, rgb[i + 1] as f32, rgb[i + 2] as f32);
            sum[0] += rgb[i] as u64;
            sum[1] += rgb[i + 1] as u64;
            sum[2] += rgb[i + 2] as u64;
            // Luma after the current white balance.
            let l = 0.299 * r * self.gains[0] + 0.587 * g * self.gains[1] + 0.114 * b * self.gains[2];
            hist[l.clamp(0.0, 255.0) as usize] += 1;
            n += 1;
            i += step;
        }
        if n == 0 {
            return;
        }
        let means = [sum[0] as f32 / n as f32, sum[1] as f32 / n as f32, sum[2] as f32 / n as f32];
        let luma = 0.299 * means[0] + 0.587 * means[1] + 0.114 * means[2];
        let maxm = means.iter().cloned().fold(0.0, f32::max);
        let minm = means.iter().cloned().fold(f32::MAX, f32::min).max(1.0);
        let cast = maxm / minm;
        let want = match mode {
            Enhance::On => true,
            Enhance::Auto => luma < 95.0 || cast > 1.35,
            Enhance::Off => false,
        };
        if !want {
            self.active = false;
            return;
        }
        self.active = true;

        // Targets.
        let gray = (means[0] + means[1] + means[2]) / 3.0;
        let tg = [
            (gray / means[0].max(1.0)).clamp(0.5, 3.0),
            (gray / means[1].max(1.0)).clamp(0.5, 3.0),
            (gray / means[2].max(1.0)).clamp(0.5, 3.0),
        ];
        let pct = |p: f32| -> f32 {
            let target = (n as f32 * p) as u32;
            let mut acc = 0u32;
            for (v, c) in hist.iter().enumerate() {
                acc += c;
                if acc >= target {
                    return v as f32;
                }
            }
            255.0
        };
        let mut tlo = pct(0.01);
        let mut thi = pct(0.995);
        if thi - tlo < 48.0 {
            let mid = (thi + tlo) / 2.0;
            tlo = (mid - 24.0).max(0.0);
            thi = (mid + 24.0).min(255.0);
        }
        let median = pct(0.5);
        let mnorm = ((median - tlo) / (thi - tlo)).clamp(0.02, 0.98);
        // Lift the midtones towards ~0.42 (but never darken).
        let tgamma = ((0.42f32).ln() / mnorm.ln()).clamp(0.45, 1.0);

        let k = if self.initialised { 0.12 } else { 1.0 };
        self.initialised = true;
        for c in 0..3 {
            self.gains[c] += (tg[c] - self.gains[c]) * k;
        }
        self.lo += (tlo - self.lo) * k;
        self.hi += (thi - self.hi) * k;
        self.gamma += (tgamma - self.gamma) * k;

        let span = (self.hi - self.lo).max(16.0);
        for c in 0..3 {
            for v in 0..256 {
                let x = ((v as f32 * self.gains[c] - self.lo) / span).clamp(0.0, 1.0);
                self.lut[c][v] = (x.powf(self.gamma) * 255.0 + 0.5) as u8;
            }
        }
        for px in rgb.chunks_exact_mut(3) {
            px[0] = self.lut[0][px[0] as usize];
            px[1] = self.lut[1][px[1] as usize];
            px[2] = self.lut[2][px[2] as usize];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_green_frame_is_balanced_and_brightened() {
        // A dim, green-tinted frame with some variation.
        let mut rgb = Vec::new();
        for i in 0..10_000u32 {
            let v = (i % 40) as u8;
            rgb.extend_from_slice(&[v / 3, 10 + v, v / 2]);
        }
        let mut e = Enhancer::default();
        e.process(&mut rgb, Enhance::Auto);
        assert!(e.active);
        let n = (rgb.len() / 3) as f32;
        let mean = |c: usize| rgb.iter().skip(c).step_by(3).map(|&x| x as f32).sum::<f32>() / n;
        let (r, g, b) = (mean(0), mean(1), mean(2));
        assert!(g / r < 1.4 && g / b < 1.4, "cast remains: {r} {g} {b}");
        assert!((r + g + b) / 3.0 > 70.0, "still dark: {r} {g} {b}");
    }

    #[test]
    fn normal_frame_untouched_in_auto() {
        let mut rgb: Vec<u8> = (0..30_000u32).map(|i| (60 + (i % 140)) as u8).collect();
        let before = rgb.clone();
        let mut e = Enhancer::default();
        e.process(&mut rgb, Enhance::Auto);
        assert!(!e.active);
        assert_eq!(rgb, before);
    }
}
