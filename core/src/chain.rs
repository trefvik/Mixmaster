//! The audio chain: click repair, feedback howl cuts, time-varying EQ and phase per channel (STFT with overlap-add), rumble filter,
//! level evening, static gain and limiter. The same code is used for playback and export.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::analysis::BLOCK_S;
use crate::clicks;
use crate::howl;
use crate::limiter::Limiter;
use crate::params::Derived;

pub const NFFT: usize = 4096;
pub const HOP: usize = 1024;

pub struct Chain {
    sr: f32,
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    win: Vec<f32>,
    inbuf: [Vec<f32>; 2],
    ola: [Vec<f32>; 2],
    band_pos: Vec<(usize, usize, f32)>,
    freqs: Vec<f32>,
    hp: Vec<f32>,
    hp_hz: f32,
    tin: Vec<f32>,
    spec: Vec<Complex<f32>>,
    tout: Vec<f32>,
    sf: Vec<Complex<f32>>,
    si: Vec<Complex<f32>>,
    gb: Vec<f32>,
    pb: Vec<f32>,
    pos: i64,
    limiter: Limiter,
    howl: howl::Bank,
    pre: Vec<f32>,
    last_gain: Option<f32>,
    /// Output peak per channel for the last hop, and the limiter gain. For the meters.
    pub peak: [f32; 2],
    pub limiter_gain: f32,
}

impl Chain {
    pub fn new(sr: u32, centers: &[f32]) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(NFFT);
        let inv = planner.plan_fft_inverse(NFFT);
        let win: Vec<f32> = (0..NFFT)
            .map(|i| (0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / NFFT as f32).cos()).sqrt())
            .collect();
        let bins = NFFT / 2 + 1;
        let freqs: Vec<f32> = (0..bins).map(|k| k as f32 * sr as f32 / NFFT as f32).collect();
        let nb = centers.len();
        let lc: Vec<f32> = centers.iter().map(|c| c.ln()).collect();
        let band_pos = freqs
            .iter()
            .map(|&f| {
                let lf = f.max(1.0).ln();
                if nb < 2 || lf <= lc[0] {
                    (0, 0, 0.0)
                } else if lf >= lc[nb - 1] {
                    (nb - 1, nb - 1, 0.0)
                } else {
                    let i = lc.partition_point(|&v| v <= lf) - 1;
                    (i, i + 1, (lf - lc[i]) / (lc[i + 1] - lc[i]))
                }
            })
            .collect();
        Self {
            sr: sr as f32,
            sf: fwd.make_scratch_vec(),
            si: inv.make_scratch_vec(),
            tin: fwd.make_input_vec(),
            spec: fwd.make_output_vec(),
            tout: inv.make_output_vec(),
            fwd,
            inv,
            win,
            inbuf: [vec![0.0; NFFT], vec![0.0; NFFT]],
            ola: [vec![0.0; NFFT], vec![0.0; NFFT]],
            band_pos,
            freqs,
            hp: vec![1.0; bins],
            hp_hz: 0.0,
            gb: vec![0.0; nb * 2],
            pb: vec![0.0; nb * 2],
            pos: 0,
            limiter: Limiter::new(sr),
            howl: howl::Bank::new(sr),
            pre: vec![0.0; HOP * 2],
            last_gain: None,
            peak: [0.0; 2],
            limiter_gain: 1.0,
        }
    }

    /// Latency in frames from input to output.
    pub fn latency(&self) -> usize {
        self.howl.latency() + NFFT - HOP + self.limiter.delay()
    }

    /// Reset the state. `pos` is the frame index of the next hop to be fed in.
    pub fn reset(&mut self, pos: usize) {
        for ch in 0..2 {
            self.inbuf[ch].iter_mut().for_each(|v| *v = 0.0);
            self.ola[ch].iter_mut().for_each(|v| *v = 0.0);
        }
        self.limiter.reset();
        self.howl.reset();
        self.pos = pos as i64;
        self.last_gain = None;
    }

    fn gain_at(&self, d: &Derived, frame: i64) -> f32 {
        if d.gain_db.is_empty() {
            return 1.0;
        }
        let x = (frame.max(0) as f32 / (self.sr / 10.0) - 0.5).clamp(0.0, (d.gain_db.len() - 1) as f32);
        let i = (x as usize).min(d.gain_db.len().saturating_sub(2));
        let j = (i + 1).min(d.gain_db.len() - 1);
        let f = x - i as f32;
        10f32.powf((d.gain_db[i] * (1.0 - f) + d.gain_db[j] * f) / 20.0)
    }

    /// Processes one hop. `input` and `out` hold HOP frames, interleaved.
    pub fn process_hop(&mut self, input: &[f32], d: &Derived, out: &mut [f32]) {
        // Feedback howls are cut in the time domain first: they need a far narrower cut than the FFT can make.
        let mut pre = std::mem::take(&mut self.pre);
        pre.copy_from_slice(input);
        // Always through the bank, even without howls, so the delay through the chain never changes.
        self.howl.process(&d.notches, self.sr, self.pos, &mut pre, d.howl_listen);
        self.process_inner(&pre, d, out);
        self.pre = pre;
    }

    fn process_inner(&mut self, input: &[f32], d: &Derived, out: &mut [f32]) {
        let bins = NFFT / 2 + 1;
        let has_eq = !d.g.is_empty() && d.blocks > 0;
        let has_ph = !d.ph.is_empty() && d.blocks > 0;
        if d.rumble_hz != self.hp_hz {
            self.hp_hz = d.rumble_hz;
            for k in 0..bins {
                self.hp[k] = if d.rumble_hz > 0.0 {
                    1.0 / (1.0 + (d.rumble_hz / self.freqs[k].max(1e-3)).powi(8)).sqrt()
                } else {
                    1.0
                };
            }
        }
        if has_eq {
            // The audio here is the howl bank's delay behind the input.
            let center = self.pos - self.howl.latency() as i64 + HOP as i64 - (NFFT / 2) as i64;
            let t = center as f64 / self.sr as f64;
            let ti = (t / BLOCK_S - 0.5).clamp(0.0, (d.blocks - 1) as f64);
            let a = (ti as usize).min(d.blocks.saturating_sub(2));
            let a1 = (a + 1).min(d.blocks - 1);
            let fa = (ti - a as f64) as f32;
            let row = d.bands * 2;
            for i in 0..row {
                self.gb[i] = d.g[a * row + i] * (1.0 - fa) + d.g[a1 * row + i] * fa;
                self.pb[i] = if has_ph { d.ph[a * row + i] * (1.0 - fa) + d.ph[a1 * row + i] * fa } else { 0.0 };
            }
        }
        let rumble = d.rumble_hz > 0.0;
        let scale = 1.0 / (NFFT as f32 * 2.0);
        const LN10_20: f32 = std::f32::consts::LN_10 / 20.0;
        for ch in 0..2 {
            self.inbuf[ch].copy_within(HOP.., 0);
            for j in 0..HOP {
                self.inbuf[ch][NFFT - HOP + j] = input[j * 2 + ch];
            }
            for i in 0..NFFT {
                self.tin[i] = self.inbuf[ch][i] * self.win[i];
            }
            let _ = self.fwd.process_with_scratch(&mut self.tin, &mut self.spec, &mut self.sf);
            if has_eq || rumble {
                for k in 0..bins {
                    let mut m = self.hp[k];
                    let mut phase = 0f32;
                    if has_eq {
                        let (i0, i1, fr) = self.band_pos[k];
                        m *= ((self.gb[i0 * 2 + ch] * (1.0 - fr) + self.gb[i1 * 2 + ch] * fr) * LN10_20).exp();
                        if has_ph {
                            phase = self.pb[i0 * 2 + ch] * (1.0 - fr) + self.pb[i1 * 2 + ch] * fr;
                        }
                    }
                    if phase != 0.0 {
                        let (s, c) = phase.sin_cos();
                        self.spec[k] *= Complex::new(m * c, m * s);
                    } else {
                        self.spec[k] *= m;
                    }
                }
            }
            self.spec[0].im = 0.0;
            self.spec[bins - 1].im = 0.0;
            let _ = self.inv.process_with_scratch(&mut self.spec, &mut self.tout, &mut self.si);
            for i in 0..NFFT {
                self.ola[ch][i] += self.tout[i] * self.win[i] * scale;
            }
            for j in 0..HOP {
                out[j * 2 + ch] = self.ola[ch][j];
            }
            self.ola[ch].copy_within(HOP.., 0);
            self.ola[ch][NFFT - HOP..].iter_mut().for_each(|v| *v = 0.0);
        }

        // Gain (level evening and static gain) ramps linearly across the hop, then the limiter.
        let out_frame = self.pos - self.howl.latency() as i64 - (NFFT - HOP) as i64;
        let g1 = self.gain_at(d, out_frame + HOP as i64);
        let g0 = self.last_gain.unwrap_or(g1);
        self.last_gain = Some(g1);
        let mut peak = [0f32; 2];
        let mut lg = 1f32;
        for j in 0..HOP {
            let mut g = g0 + (g1 - g0) * (j as f32 / HOP as f32);
            if let Some(f) = &d.fade {
                g *= f.gain(out_frame + j as i64);
            }
            let (l, r) = self.limiter.process(out[j * 2] * g, out[j * 2 + 1] * g, d.ceiling, d.limiter_on);
            out[j * 2] = l;
            out[j * 2 + 1] = r;
            peak[0] = peak[0].max(l.abs());
            peak[1] = peak[1].max(r.abs());
            lg = lg.min(self.limiter.gain);
        }
        self.peak = peak;
        self.limiter_gain = lg;
        self.pos += HOP as i64;
    }
}

/// Reads one hop of input from the original file at frame `start`, zero-padded past the end, with the clicks
/// in `d` repaired. In listen mode it holds what the repair took away instead.
pub fn read_input(samples: &[f32], start: usize, d: &Derived, buf: &mut [f32]) {
    let frames = samples.len() / 2;
    let start = start.min(frames);
    let avail = (frames - start).min(buf.len() / 2);
    buf[..avail * 2].copy_from_slice(&samples[start * 2..(start + avail) * 2]);
    buf[avail * 2..].iter_mut().for_each(|v| *v = 0.0);
    if d.clicks.is_empty() {
        return;
    }
    clicks::apply(samples, &d.clicks, start, &mut buf[..avail * 2]);
    if d.click_listen {
        for i in 0..avail * 2 {
            buf[i] = samples[start * 2 + i] - buf[i];
        }
    }
}
