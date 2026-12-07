//! One pass over the whole file: power and cross-spectrum per channel in third-octave bands for each 5 s block,
//! the spectrum in 1/24-octave bands for each block (for the EQ's display), K-weighted loudness per 100 ms, click
//! candidates and feedback howl candidates. Everything else is derived from this without reading the audio again.

use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{anyhow, Result};
use rayon::prelude::*;
use realfft::RealFftPlanner;
use serde::{Deserialize, Serialize};

use crate::clicks::{self, Click};
use crate::howl::{self, Howls};
use crate::loudness;
use crate::pcm::Pcm;

pub const BLOCK_S: f64 = 5.0;
pub const NPERSEG: usize = 16384;
pub const CENTERS: [f32; 29] = [
    25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0, 800.0, 1000.0,
    1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0, 8000.0, 10000.0, 12500.0, 16000.0,
];

/// The fine spectrum: 1/24-octave bands from 20 Hz to 20 kHz.
pub const FINE_PER_OCT: f32 = 24.0;
pub const FINE_BANDS: usize = 241;

pub fn fine_hz(k: usize) -> f32 {
    20.0 * 2f32.powf(k as f32 / FINE_PER_OCT)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Analysis {
    pub sr: u32,
    pub frames: usize,
    pub centers: Vec<f32>,
    pub blocks: usize,
    /// Power per [block][band][channel].
    pub pw: Vec<f32>,
    /// Cross-spectrum conj(L)·R per [block][band][re, im].
    pub cross: Vec<f32>,
    /// Power of left plus right per [block][fine band], FINE_BANDS per block.
    #[serde(default)]
    pub fine: Vec<f32>,
    /// K-weighted mean power per channel per 100 ms.
    pub ms100: Vec<[f32; 2]>,
    pub peak: f32,
    pub integrated: f64,
    pub lra: f64,
    /// Click candidates, sorted by frame. The settings pick among them.
    #[serde(default)]
    pub clicks: Vec<Click>,
    /// Feedback howl candidates. The settings pick among them.
    #[serde(default)]
    pub howls: Howls,
}

impl Analysis {
    pub fn bands(&self) -> usize {
        self.centers.len()
    }
    pub fn pw_at(&self, block: usize, band: usize, ch: usize) -> f32 {
        self.pw[(block * self.bands() + band) * 2 + ch]
    }
    pub fn cross_at(&self, block: usize, band: usize) -> (f32, f32) {
        let i = (block * self.bands() + band) * 2;
        (self.cross[i], self.cross[i + 1])
    }

    /// The mean spectrum from `t0` to `t1` seconds in dB, one value per fine band. Bands above Nyquist are the
    /// lowest value.
    pub fn spectrum(&self, t0: f64, t1: f64) -> Vec<f32> {
        let n = FINE_BANDS;
        if self.fine.len() < n || self.blocks == 0 {
            return vec![-120.0; n];
        }
        let b0 = ((t0.max(0.0) / BLOCK_S).floor() as usize).min(self.blocks - 1);
        let b1 = ((t1.max(0.0) / BLOCK_S).ceil() as usize).clamp(b0 + 1, self.blocks);
        let mut sum = vec![0f64; n];
        for b in b0..b1 {
            for (k, v) in sum.iter_mut().enumerate() {
                *v += self.fine[b * n + k] as f64;
            }
        }
        let c = (b1 - b0) as f64;
        let db: Vec<f32> = sum.iter().map(|v| (10.0 * (v / c).max(1e-20).log10()) as f32).collect();
        let floor = db.iter().cloned().filter(|v| *v > -190.0).fold(f32::INFINITY, f32::min);
        db.iter().map(|&v| if v > -190.0 { v } else { floor }).collect()
    }
}

pub fn analyse(pcm: &Pcm, progress: &(dyn Fn(f32) + Sync)) -> Result<Analysis> {
    let sr = pcm.sr;
    let samples = pcm.samples();
    let frames = pcm.frames;
    if frames < NPERSEG {
        return Err(anyhow!("the recording is too short to analyse"));
    }
    let (ms100, peak) = loudness::ms100(samples, sr, &|p| progress(p * 0.2));
    let clicks = clicks::detect(samples, sr, &|p| progress(0.2 + p * 0.15));
    let howls = howl::detect(samples, sr, &|p| progress(0.35 + p * 0.1));
    let power = loudness::sum_power(&ms100);

    let centers: Vec<f32> = CENTERS.iter().copied().filter(|&c| c * 2f32.powf(1.0 / 6.0) < sr as f32 / 2.0).collect();
    let nb = centers.len();
    let blk = (sr as f64 * BLOCK_S) as usize;
    let mut blocks = frames / blk;
    if frames - blocks * blk >= NPERSEG || blocks == 0 {
        blocks += 1;
    }
    let bin_hz = sr as f32 / NPERSEG as f32;
    let edges: Vec<(usize, usize)> = centers
        .iter()
        .map(|&fc| {
            let lo = (fc / 2f32.powf(1.0 / 6.0) / bin_hz).ceil() as usize;
            let hi = (fc * 2f32.powf(1.0 / 6.0) / bin_hz).ceil() as usize;
            (lo, hi.max(lo + 1).min(NPERSEG / 2 + 1))
        })
        .collect();
    // Fine bands: the bins inside each, or, where a band is narrower than a bin (the low end), the power density
    // there interpolated between the two nearest bins and scaled to the band's width.
    let nyq_bin = NPERSEG / 2;
    let fine_map: Vec<FineBand> = (0..FINE_BANDS)
        .map(|k| {
            let fc = fine_hz(k);
            let (lo, hi) = (fc * 2f32.powf(-0.5 / FINE_PER_OCT), fc * 2f32.powf(0.5 / FINE_PER_OCT));
            if hi >= sr as f32 / 2.0 {
                return FineBand::Above;
            }
            let (b0, b1) = ((lo / bin_hz).ceil() as usize, ((hi / bin_hz).ceil() as usize).min(nyq_bin + 1));
            if b1 > b0 + 1 {
                FineBand::Bins(b0, b1)
            } else {
                let x = fc / bin_hz;
                let i = (x.floor() as usize).min(nyq_bin - 1);
                FineBand::Interp(i, x - i as f32, (hi - lo) / bin_hz)
            }
        })
        .collect();
    let win: Vec<f32> =
        (0..NPERSEG).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / NPERSEG as f32).cos()).collect();
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(NPERSEG);
    let done = AtomicUsize::new(0);

    let rows: Vec<(Vec<f32>, Vec<f32>, Vec<f32>)> = (0..blocks)
        .into_par_iter()
        .map_init(
            || (fft.make_input_vec(), fft.make_output_vec(), fft.make_output_vec(), fft.make_scratch_vec()),
            |(inp, sl, sr_, scratch), b| {
                let start = b * blk;
                let end = ((b + 1) * blk).min(frames);
                let bins = NPERSEG / 2 + 1;
                let mut pl = vec![0f64; bins];
                let mut pr = vec![0f64; bins];
                let mut cre = vec![0f64; bins];
                let mut cim = vec![0f64; bins];
                let mut pos = start;
                while pos + NPERSEG <= end {
                    for (ch, spec) in [(0usize, &mut *sl), (1usize, &mut *sr_)] {
                        let mut mean = 0f64;
                        for i in 0..NPERSEG {
                            mean += samples[(pos + i) * 2 + ch] as f64;
                        }
                        let mean = (mean / NPERSEG as f64) as f32;
                        for i in 0..NPERSEG {
                            inp[i] = (samples[(pos + i) * 2 + ch] - mean) * win[i];
                        }
                        let _ = fft.process_with_scratch(inp, spec, scratch);
                    }
                    for k in 0..bins {
                        let (a, c) = (sl[k], sr_[k]);
                        pl[k] += (a.re * a.re + a.im * a.im) as f64;
                        pr[k] += (c.re * c.re + c.im * c.im) as f64;
                        cre[k] += (a.re * c.re + a.im * c.im) as f64;
                        cim[k] += (a.re * c.im - a.im * c.re) as f64;
                    }
                    pos += NPERSEG / 2;
                }
                let mut pw = Vec::with_capacity(nb * 2);
                let mut cr = Vec::with_capacity(nb * 2);
                for &(lo, hi) in &edges {
                    pw.push(pl[lo..hi].iter().sum::<f64>() as f32);
                    pw.push(pr[lo..hi].iter().sum::<f64>() as f32);
                    cr.push(cre[lo..hi].iter().sum::<f64>() as f32);
                    cr.push(cim[lo..hi].iter().sum::<f64>() as f32);
                }
                let fine: Vec<f32> = fine_map
                    .iter()
                    .map(|m| match *m {
                        FineBand::Bins(a, b) => (a..b).map(|k| pl[k] + pr[k]).sum::<f64>() as f32,
                        FineBand::Interp(i, f, w) => {
                            let (p0, p1) = (pl[i] + pr[i], pl[i + 1] + pr[i + 1]);
                            ((p0 * (1.0 - f as f64) + p1 * f as f64) * w as f64) as f32
                        }
                        FineBand::Above => 0.0,
                    })
                    .collect();
                let d = done.fetch_add(1, Ordering::Relaxed);
                if d % 16 == 0 {
                    progress(0.45 + 0.55 * d as f32 / blocks as f32);
                }
                (pw, cr, fine)
            },
        )
        .collect();

    let mut pw = Vec::with_capacity(blocks * nb * 2);
    let mut cross = Vec::with_capacity(blocks * nb * 2);
    let mut fine = Vec::with_capacity(blocks * FINE_BANDS);
    for (p, c, f) in rows {
        pw.extend(p);
        cross.extend(c);
        fine.extend(f);
    }
    progress(1.0);
    Ok(Analysis {
        sr,
        frames,
        centers,
        blocks,
        pw,
        cross,
        fine,
        integrated: loudness::integrated(&power),
        lra: loudness::lra(&power),
        ms100,
        peak,
        clicks,
        howls,
    })
}

enum FineBand {
    Bins(usize, usize),
    Interp(usize, f32, f32),
    Above,
}
