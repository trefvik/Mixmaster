//! One pass over the whole file: power and cross-spectrum per channel in third-octave bands for each 5 s block,
//! K-weighted loudness per 100 ms, click candidates and feedback howl candidates. Everything else is derived from this without reading the audio again.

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
    let win: Vec<f32> =
        (0..NPERSEG).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / NPERSEG as f32).cos()).collect();
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(NPERSEG);
    let done = AtomicUsize::new(0);

    let rows: Vec<(Vec<f32>, Vec<f32>)> = (0..blocks)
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
                let d = done.fetch_add(1, Ordering::Relaxed);
                if d % 16 == 0 {
                    progress(0.45 + 0.55 * d as f32 / blocks as f32);
                }
                (pw, cr)
            },
        )
        .collect();

    let mut pw = Vec::with_capacity(blocks * nb * 2);
    let mut cross = Vec::with_capacity(blocks * nb * 2);
    for (p, c) in rows {
        pw.extend(p);
        cross.extend(c);
    }
    progress(1.0);
    Ok(Analysis {
        sr,
        frames,
        centers,
        blocks,
        pw,
        cross,
        integrated: loudness::integrated(&power),
        lra: loudness::lra(&power),
        ms100,
        peak,
        clicks,
        howls,
    })
}
