//! Pointer smoothing filters.

/// One Euro filter (Casiez et al.): low jitter when slow, low lag when fast.
#[derive(Debug, Clone)]
pub struct OneEuro {
    pub min_cutoff: f32,
    pub beta: f32,
    pub d_cutoff: f32,
    x: Option<f32>,
    dx: f32,
}

fn alpha(cutoff: f32, dt: f32) -> f32 {
    let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff);
    1.0 / (1.0 + tau / dt)
}

impl OneEuro {
    pub fn new(min_cutoff: f32, beta: f32) -> Self {
        OneEuro {
            min_cutoff,
            beta,
            d_cutoff: 1.0,
            x: None,
            dx: 0.0,
        }
    }
    pub fn reset(&mut self) {
        self.x = None;
        self.dx = 0.0;
    }
    pub fn filter(&mut self, v: f32, dt: f32) -> f32 {
        let dt = dt.max(1e-3);
        match self.x {
            None => {
                self.x = Some(v);
                v
            }
            Some(prev) => {
                let d = (v - prev) / dt;
                let ad = alpha(self.d_cutoff, dt);
                self.dx = ad * d + (1.0 - ad) * self.dx;
                let cutoff = self.min_cutoff + self.beta * self.dx.abs();
                let a = alpha(cutoff, dt);
                let x = a * v + (1.0 - a) * prev;
                self.x = Some(x);
                x
            }
        }
    }
}

/// Exponential moving average with a frame-rate independent time constant.
#[derive(Debug, Clone)]
pub struct Ema {
    /// Per-frame weight at 30 fps.
    pub alpha: f32,
    x: Option<f32>,
}

impl Ema {
    pub fn new(alpha: f32) -> Self {
        Ema { alpha, x: None }
    }
    pub fn reset(&mut self) {
        self.x = None;
    }
    pub fn filter(&mut self, v: f32, dt: f32) -> f32 {
        let a = 1.0 - (1.0 - self.alpha.clamp(0.01, 1.0)).powf(dt * 30.0);
        let x = match self.x {
            None => v,
            Some(p) => a * v + (1.0 - a) * p,
        };
        self.x = Some(x);
        x
    }
}

#[derive(Debug, Clone)]
pub enum Filter2 {
    OneEuro(OneEuro, OneEuro),
    Ema(Ema, Ema),
}

impl Filter2 {
    pub fn from_config(p: &crate::config::Pointer) -> Filter2 {
        match p.filter {
            crate::config::FilterKind::OneEuro => {
                // smoothing 0 -> 4 Hz min cutoff (raw), 1 -> 0.3 Hz (very smooth)
                let mc = 4.0 * (1.0 - p.smoothing) + 0.3 * p.smoothing;
                let beta = p.one_euro_beta.max(0.0);
                Filter2::OneEuro(OneEuro::new(mc, beta), OneEuro::new(mc, beta))
            }
            crate::config::FilterKind::Ema => {
                let a = 1.0 - 0.9 * p.smoothing;
                Filter2::Ema(Ema::new(a), Ema::new(a))
            }
        }
    }
    pub fn reset(&mut self) {
        match self {
            Filter2::OneEuro(a, b) => {
                a.reset();
                b.reset();
            }
            Filter2::Ema(a, b) => {
                a.reset();
                b.reset();
            }
        }
    }
    pub fn filter(&mut self, x: f32, y: f32, dt: f32) -> (f32, f32) {
        match self {
            Filter2::OneEuro(a, b) => (a.filter(x, dt), b.filter(y, dt)),
            Filter2::Ema(a, b) => (a.filter(x, dt), b.filter(y, dt)),
        }
    }
}
