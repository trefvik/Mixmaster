//! Lookahead limiter with peaks measured at 4x oversampling.
//! Gain is computed from the oversampled peak level and applied to the delayed signal.

use std::collections::VecDeque;

const TAPS: usize = 12;
const PHASES: usize = 4;
const FIR_DELAY: usize = 6;
const MARGIN: f32 = 0.9828; // -0.15 dB

pub struct Limiter {
    coef: [[f32; TAPS]; PHASES],
    hist: [[f32; TAPS]; 2],
    hpos: usize,
    look: usize,
    delay: [Vec<f32>; 2],
    dpos: usize,
    env: f32,
    release: f32,
    minq: VecDeque<(u64, f32)>,
    boxbuf: Vec<f32>,
    boxsum: f64,
    bpos: usize,
    n: u64,
    /// Latest gain in linear scale, for the meter.
    pub gain: f32,
}

impl Limiter {
    pub fn new(sr: u32) -> Self {
        let n = TAPS * PHASES;
        let mut coef = [[0f32; TAPS]; PHASES];
        for p in 0..PHASES {
            let mut sum = 0f32;
            for k in 0..TAPS {
                let i = (k * PHASES + p) as f32;
                let x = (i - (n as f32 - 1.0) / 2.0) / PHASES as f32;
                let sinc = if x.abs() < 1e-6 { 1.0 } else { (std::f32::consts::PI * x).sin() / (std::f32::consts::PI * x) };
                let w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * (i + 0.5) / n as f32).cos();
                coef[p][k] = sinc * w;
                sum += coef[p][k];
            }
            for k in 0..TAPS {
                coef[p][k] /= sum;
            }
        }
        let look = ((sr as f32 * 0.005) as usize).max(16);
        let d = look - 1 + FIR_DELAY;
        Self {
            coef,
            hist: [[0.0; TAPS]; 2],
            hpos: 0,
            look,
            delay: [vec![0.0; d], vec![0.0; d]],
            dpos: 0,
            env: 1.0,
            release: (-1.0 / (0.1 * sr as f32)).exp(),
            minq: VecDeque::new(),
            boxbuf: vec![1.0; look],
            boxsum: look as f64,
            bpos: 0,
            n: 0,
            gain: 1.0,
        }
    }

    pub fn delay(&self) -> usize {
        self.delay[0].len()
    }

    pub fn reset(&mut self) {
        self.hist = [[0.0; TAPS]; 2];
        for d in self.delay.iter_mut() {
            d.iter_mut().for_each(|v| *v = 0.0);
        }
        self.env = 1.0;
        self.minq.clear();
        self.boxbuf.iter_mut().for_each(|v| *v = 1.0);
        self.boxsum = self.look as f64;
        self.gain = 1.0;
    }

    /// `active` off means a pure delay, so the latency is the same either way.
    pub fn process(&mut self, l: f32, r: f32, ceiling: f32, active: bool) -> (f32, f32) {
        let x = [l, r];
        let mut peak = 0f32;
        for ch in 0..2 {
            self.hist[ch][self.hpos] = x[ch];
            peak = peak.max(x[ch].abs());
            for p in 0..PHASES {
                let mut acc = 0f32;
                for k in 0..TAPS {
                    acc += self.hist[ch][(self.hpos + TAPS - k) % TAPS] * self.coef[p][k];
                }
                peak = peak.max(acc.abs());
            }
        }
        self.hpos = (self.hpos + 1) % TAPS;

        // A little margin, because the short interpolation filter underestimates the highest inter-sample peaks.
        let ceiling = ceiling * MARGIN;
        let req = if active && peak > ceiling { ceiling / peak } else { 1.0 };
        self.env = req.min(self.env * self.release + (1.0 - self.release));
        while let Some(&(_, v)) = self.minq.back() {
            if v >= self.env { self.minq.pop_back(); } else { break; }
        }
        self.minq.push_back((self.n, self.env));
        while let Some(&(i, _)) = self.minq.front() {
            if i + (self.look as u64) <= self.n { self.minq.pop_front(); } else { break; }
        }
        let m = self.minq.front().map(|v| v.1).unwrap_or(1.0);
        self.boxsum += m as f64 - self.boxbuf[self.bpos] as f64;
        self.boxbuf[self.bpos] = m;
        self.bpos = (self.bpos + 1) % self.look;
        self.n += 1;
        if self.n % 65536 == 0 {
            self.boxsum = self.boxbuf.iter().map(|&v| v as f64).sum();
        }
        let g = ((self.boxsum / self.look as f64) as f32).min(1.0);
        self.gain = g;

        let mut out = [0f32; 2];
        for ch in 0..2 {
            out[ch] = self.delay[ch][self.dpos] * g;
            self.delay[ch][self.dpos] = x[ch];
        }
        self.dpos = (self.dpos + 1) % self.delay[0].len();
        (out[0], out[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_ceiling_and_passes_quiet_signal() {
        let sr = 48000;
        let mut lim = Limiter::new(sr);
        let ceiling = 0.5f32;
        let mut max = 0f32;
        for i in 0..sr as usize {
            let t = i as f32 / sr as f32;
            let burst = if (0.3..0.5).contains(&t) { 1.4 } else { 0.2 };
            let v = burst * (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
            let (l, _) = lim.process(v, v, ceiling, true);
            max = max.max(l.abs());
        }
        assert!(max <= ceiling * 1.02, "peak {max}");
        // a quiet signal afterwards passes through unchanged
        let mut last = 0f32;
        for i in 0..sr as usize {
            let v = 0.2 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / sr as f32).sin();
            last = last.max(lim.process(v, v, ceiling, true).0.abs());
        }
        assert!(last > 0.19 && last < 0.21, "got {last}");
    }
}
