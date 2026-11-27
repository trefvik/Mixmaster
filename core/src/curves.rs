//! From measured channel difference to correction curves: level (dB) and phase (radians) per block, band and channel.

use crate::analysis::{Analysis, BLOCK_S};

#[derive(Clone, Copy, Debug)]
pub struct CurveParams {
    /// Smoothing time in seconds. A median over time preserves abrupt switches between turntables.
    pub smooth_s: f32,
    /// Below this the correction is split evenly between the channels.
    pub small_db: f32,
    /// Above small_db + span_db only the weak channel is lifted.
    pub span_db: f32,
    pub max_db: f32,
    pub coh_low: f32,
    pub coh_span: f32,
}

impl Default for CurveParams {
    fn default() -> Self {
        Self { smooth_s: 45.0, small_db: 1.5, span_db: 3.0, max_db: 15.0, coh_low: 0.3, coh_span: 0.4 }
    }
}

pub struct Curves {
    pub blocks: usize,
    pub bands: usize,
    /// Smoothed difference left minus right in dB, [block][band].
    pub d: Vec<f32>,
    /// Level correction in dB, [block][band][channel].
    pub g: Vec<f32>,
    /// Phase correction in radians, [block][band][channel].
    pub ph: Vec<f32>,
}

fn db(x: f32) -> f32 {
    10.0 * x.max(1e-30).log10()
}

fn median_time(v: &mut [f32], blocks: usize, bands: usize, k: usize) {
    if k <= 1 || blocks == 0 {
        return;
    }
    let half = (k / 2) as isize;
    let mut col = vec![0f32; blocks];
    let mut win = vec![0f32; k];
    for b in 0..bands {
        for t in 0..blocks {
            col[t] = v[t * bands + b];
        }
        for t in 0..blocks {
            for (j, w) in win.iter_mut().enumerate() {
                let idx = (t as isize + j as isize - half).clamp(0, blocks as isize - 1) as usize;
                *w = col[idx];
            }
            win.sort_by(|a, c| a.partial_cmp(c).unwrap_or(std::cmp::Ordering::Equal));
            v[t * bands + b] = win[k / 2];
        }
    }
}

fn smooth_bands(v: &mut [f32], blocks: usize, bands: usize) {
    let mut row = vec![0f32; bands];
    for t in 0..blocks {
        row.copy_from_slice(&v[t * bands..(t + 1) * bands]);
        for b in 0..bands {
            let lo = row[b.saturating_sub(1)];
            let hi = row[(b + 1).min(bands - 1)];
            v[t * bands + b] = 0.25 * lo + 0.5 * row[b] + 0.25 * hi;
        }
    }
}

pub fn compute(a: &Analysis, p: &CurveParams) -> Curves {
    let (blocks, bands) = (a.blocks, a.bands());
    let mut k = (p.smooth_s as f64 / BLOCK_S).round().max(1.0) as usize;
    if k % 2 == 0 {
        k += 1;
    }

    // Silent blocks inherit the previous valid measurement.
    let totals: Vec<f32> = (0..blocks).map(|t| (0..bands).map(|b| a.pw_at(t, b, 0) + a.pw_at(t, b, 1)).sum()).collect();
    let mut sorted = totals.clone();
    sorted.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    let thr = sorted[sorted.len() / 2] * 0.01;

    let mut d = vec![0f32; blocks * bands];
    let mut re = vec![0f32; blocks * bands];
    let mut im = vec![0f32; blocks * bands];
    let mut last = vec![0f32; bands];
    for t in 0..blocks {
        let valid = totals[t] > thr;
        for b in 0..bands {
            let (l, r) = (a.pw_at(t, b, 0), a.pw_at(t, b, 1));
            if valid {
                last[b] = db(l) - db(r);
            }
            d[t * bands + b] = last[b];
            let (cr, ci) = a.cross_at(t, b);
            let n = (l * r).max(1e-30).sqrt();
            re[t * bands + b] = cr / n;
            im[t * bands + b] = ci / n;
        }
    }
    median_time(&mut d, blocks, bands, k);
    smooth_bands(&mut d, blocks, bands);
    median_time(&mut re, blocks, bands, k);
    median_time(&mut im, blocks, bands, k);

    let mut g = vec![0f32; blocks * bands * 2];
    let mut pc = vec![0f32; blocks * bands];
    for i in 0..blocks * bands {
        let dv = d[i];
        let share = ((dv.abs() - p.small_db) / p.span_db).clamp(0.0, 1.0);
        let weak = dv * (0.5 + 0.5 * share);
        let strong = -dv * (0.5 - 0.5 * share);
        let (gl, gr) = if dv > 0.0 { (strong, weak) } else { (-weak, -strong) };
        g[i * 2] = gl.clamp(-p.max_db, p.max_db);
        g[i * 2 + 1] = gr.clamp(-p.max_db, p.max_db);
        // Measured phase: right ahead of left is positive. Only used where the channels are coherent and the level error is large.
        let phi = im[i].atan2(re[i]);
        let trust = (((re[i] * re[i] + im[i] * im[i]).sqrt() - p.coh_low) / p.coh_span).clamp(0.0, 1.0);
        pc[i] = phi * trust * share;
    }
    smooth_bands(&mut pc, blocks, bands);
    let mut ph = vec![0f32; blocks * bands * 2];
    for i in 0..blocks * bands {
        if d[i] > 0.0 {
            ph[i * 2 + 1] = -pc[i];
        } else {
            ph[i * 2] = pc[i];
        }
    }
    Curves { blocks, bands, d, g, ph }
}

/// Mean difference (dB) per block within a frequency range, for the timeline.
pub fn band_mean(c: &Curves, centers: &[f32], lo: f32, hi: f32) -> Vec<f32> {
    let idx: Vec<usize> = centers.iter().enumerate().filter(|(_, &f)| f >= lo && f <= hi).map(|(i, _)| i).collect();
    (0..c.blocks)
        .map(|t| if idx.is_empty() { 0.0 } else { idx.iter().map(|&b| c.d[t * c.bands + b]).sum::<f32>() / idx.len() as f32 })
        .collect()
}
