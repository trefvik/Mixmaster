//! Clicks: finding them, and filling them in from the audio around them.
//!
//! Detection fits an autoregressive (LPC) model to each short block and looks at what it cannot predict.
//! A click shows up in the forward prediction error from its first sample, and in the backward error up
//! to its last sample. Taking the smaller of the two keeps only the samples of the click itself, so the
//! width comes out tight. Both are measured against the median error of the block, so the score says how
//! many times louder than the usual error the sample is.
//!
//! Repair is least-squares AR interpolation (Godsill and Rayner): the missing samples are chosen so the
//! model fitted to the audio around them predicts them as well as possible.
//!
//! The analysis keeps every event above a low floor. The sensitivity in the settings only picks among them,
//! so turning the knob never reads the audio again.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Model order for detection and repair.
pub const ORDER: usize = 32;
const BLOCK: usize = 4096;
/// Extra samples on each side of a block for fitting the model.
const PAD: usize = 512;
/// The lowest score the analysis keeps.
pub const MIN_SCORE: f32 = 8.0;
/// How much audio on each side of an event is used to judge its surroundings.
const SURROUND_S: f64 = 0.005;
/// A click ends where the score falls below this share of its threshold.
const HYST: f32 = 0.5;
/// Events closer than this in samples are one event.
const MERGE_GAP: usize = 4;
/// Longer events are not clicks, and are not kept.
pub const MAX_LEN_S: f64 = 0.004;
/// Audio on each side of a click used to fit the repair model.
const CTX: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Click {
    /// First frame of the click.
    pub frame: u64,
    pub len: u16,
    /// 0 is left, 1 is right.
    pub ch: u8,
    /// Highest score inside the click.
    pub score: f32,
    /// Highest score in the other channel over the same samples. Low means the click is in this channel only.
    pub other: f32,
    /// Correlation between the prediction errors of the two channels over the click, -1 to 1.
    /// Music is mostly in the middle and gives +1. Damage to the groove wall often gives 0 or -1.
    pub corr: f32,
    /// How unpredictable the audio is just before and just after the click, in units of the usual error in its
    /// block. About 1 in ordinary audio. A hi-hat or other noisy hit keeps the error high after its start.
    #[serde(default)]
    pub before: f32,
    #[serde(default)]
    pub after: f32,
}

impl Click {
    /// The score relative to the audio around the click. A click in ordinary audio keeps its score. One inside
    /// a noisy hit, such as a hi-hat, is weighed against how unpredictable that hit already is, so music that
    /// is merely sharp does not count as damage.
    pub fn strength(&self) -> f32 {
        self.score / self.before.max(self.after).max(1.0)
    }
}

/// Fits an LPC model with the autocorrelation method. Returns a[0..=order] with a[0] = 1, so that the
/// prediction error is e[n] = sum a[k] x[n-k].
pub fn lpc(r: &[f64], order: usize) -> Vec<f64> {
    let mut a = vec![0f64; order + 1];
    a[0] = 1.0;
    let mut err = r[0];
    if err <= 0.0 {
        return a;
    }
    let mut tmp = vec![0f64; order + 1];
    for i in 1..=order {
        let mut acc = r[i];
        for j in 1..i {
            acc += a[j] * r[i - j];
        }
        let k = -acc / err;
        tmp[..=i].copy_from_slice(&a[..=i]);
        for j in 1..i {
            a[j] = tmp[j] + k * tmp[i - j];
        }
        a[i] = k;
        err *= 1.0 - k * k;
        if err <= r[0] * 1e-12 {
            break;
        }
    }
    a
}

/// Adds the autocorrelation of `x`, Hann-windowed, to `r`.
fn autocorr_into(x: &[f32], r: &mut [f64]) {
    let n = x.len();
    if n < 2 {
        return;
    }
    let w: Vec<f64> = (0..n)
        .map(|i| x[i] as f64 * (0.5 - 0.5 * (2.0 * std::f64::consts::PI * (i as f64 + 0.5) / n as f64).cos()))
        .collect();
    for (lag, rv) in r.iter_mut().enumerate() {
        if lag >= n {
            break;
        }
        let mut s = 0f64;
        for i in lag..n {
            s += w[i] * w[i - lag];
        }
        *rv += s;
    }
}

fn fit(x: &[f32]) -> Vec<f64> {
    let mut r = vec![0f64; ORDER + 1];
    autocorr_into(x, &mut r);
    r[0] *= 1.0 + 1e-9; // a hair of white noise keeps the model stable on silence and pure tones
    lpc(&r, ORDER)
}

fn median_abs(v: &[f32]) -> f32 {
    let mut s: Vec<f32> = v.iter().map(|x| x.abs()).collect();
    let mid = s.len() / 2;
    *s.select_nth_unstable_by(mid, |a, b| a.partial_cmp(b).unwrap()).1
}

/// Forward and backward error per sample, in units of the usual error (signed), for one channel over `[start, start + len)`. `x` is the whole channel.
fn score_block(x: &[f32], start: usize, len: usize) -> (Vec<f32>, Vec<f32>) {
    let a0 = start.saturating_sub(PAD);
    let a1 = (start + len + PAD).min(x.len());
    let a: Vec<f32> = fit(&x[a0..a1]).iter().map(|&v| v as f32).collect();
    let at = |i: isize| -> f32 { if i < 0 || i as usize >= x.len() { 0.0 } else { x[i as usize] } };
    let mut ef = vec![0f32; len];
    let mut eb = vec![0f32; len];
    for j in 0..len {
        let n = (start + j) as isize;
        let (mut f, mut b) = (0f32, 0f32);
        for k in 0..=ORDER {
            f += a[k] * at(n - k as isize);
            b += a[k] * at(n + k as isize);
        }
        ef[j] = f;
        eb[j] = b;
    }
    // Median absolute error is about 0.67 σ for Gaussian error. The floor keeps digital silence from
    // turning rounding into clicks.
    let sf = (median_abs(&ef) * 1.4826).max(1e-6);
    let sb = (median_abs(&eb) * 1.4826).max(1e-6);
    ef.iter_mut().for_each(|v| *v /= sf);
    eb.iter_mut().for_each(|v| *v /= sb);
    (ef, eb)
}

/// Events in one block of both channels.
///
/// The forward error jumps at the first sample of a click and keeps ringing for up to ORDER samples after
/// it. The backward error does the same in reverse. So an event is a run where either is high, it starts
/// where the forward error first is high and ends where the backward error last is high, and its score is
/// the smaller of the two peaks: a real click is plain from both sides, a ringing tail only from one.
fn detect_block(ch: &[Vec<f32>; 2], start: usize, len: usize, sur: usize) -> Vec<Click> {
    // Scores are computed with `sur` extra samples on each side, so the surroundings of an event near the block
    // edge can be measured. Events are only looked for in the block itself.
    let x0 = start.saturating_sub(sur);
    let x1 = (start + len + sur).min(ch[0].len());
    let (lo_i, hi_i) = (start - x0, start - x0 + len);
    let sc = [score_block(&ch[0], x0, x1 - x0), score_block(&ch[1], x0, x1 - x0)];
    let lo = MIN_SCORE * HYST;
    let n = x1 - x0;
    let mut out = Vec::new();
    for c in 0..2 {
        let (f, b) = &sc[c];
        let (of, ob) = &sc[1 - c];
        let hi = |k: usize| f[k].abs().max(b[k].abs()) >= lo;
        let peak = |v: &[f32]| v.iter().fold(0f32, |m, x| m.max(x.abs()));
        let level = |v: &[f32]| if v.len() < 8 { 1.0 } else { median_abs(v) * 1.4826 };
        let mut j = lo_i;
        while j < hi_i {
            if !hi(j) {
                j += 1;
                continue;
            }
            let a = j;
            let mut e = j + 1;
            loop {
                while e < n && hi(e) {
                    e += 1;
                }
                match (e..(e + MERGE_GAP + 1).min(n)).find(|&k| hi(k)) {
                    Some(k) => e = k + 1,
                    None => break,
                }
            }
            j = e;
            let (pf, pb) = (peak(&f[a..e]), peak(&b[a..e]));
            let score = pf.min(pb);
            if score < MIN_SCORE {
                continue;
            }
            let s0 = (a..e).find(|&k| f[k].abs() >= lo).unwrap_or(a);
            let s1 = (a..e).rev().find(|&k| b[k].abs() >= lo).map(|k| k + 1).unwrap_or(e);
            let (s0, s1) = if s1 > s0 { (s0, s1) } else { (s0, s0 + 1) };
            let w0 = s0.saturating_sub(2);
            let w1 = (s1 + 2).min(n);
            let other = peak(&of[w0..w1]).min(peak(&ob[w0..w1]));
            let (mut xy, mut xx, mut yy) = (0f32, 0f32, 0f32);
            for k in s0..s1 {
                xy += f[k] * of[k];
                xx += f[k] * f[k];
                yy += of[k] * of[k];
            }
            let corr = if xx > 0.0 && yy > 0.0 { xy / (xx * yy).sqrt() } else { 0.0 };
            // Before the click the forward error is clean, after it the backward error is: each of the other
            // errors rings for ORDER samples on that side.
            let before = level(&f[s0.saturating_sub(sur)..s0.saturating_sub(2)]);
            let after = level(&b[(s1 + 2).min(n)..(s1 + sur).min(n)]);
            out.push(Click {
                frame: (x0 + s0) as u64,
                len: (s1 - s0) as u16,
                ch: c as u8,
                score,
                other,
                corr,
                before,
                after,
            });
        }
    }
    out
}

/// Finds click candidates in interleaved stereo `samples`. Sorted by frame, then channel.
pub fn detect(samples: &[f32], sr: u32, progress: &(dyn Fn(f32) + Sync)) -> Vec<Click> {
    let frames = samples.len() / 2;
    let ch: [Vec<f32>; 2] = [
        (0..frames).map(|i| samples[i * 2]).collect(),
        (0..frames).map(|i| samples[i * 2 + 1]).collect(),
    ];
    let max_len = (MAX_LEN_S * sr as f64) as usize;
    let sur = (SURROUND_S * sr as f64) as usize;
    let blocks = frames.div_ceil(BLOCK);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let mut all: Vec<Click> = (0..blocks)
        .into_par_iter()
        .flat_map_iter(|b| {
            let start = b * BLOCK;
            let len = BLOCK.min(frames - start);
            let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if d % 256 == 0 {
                progress(d as f32 / blocks as f32);
            }
            detect_block(&ch, start, len, sur)
        })
        .collect();
    all.sort_by_key(|c| (c.ch, c.frame));
    // Join events split by a block edge.
    let mut joined: Vec<Click> = Vec::with_capacity(all.len());
    for c in all {
        if let Some(p) = joined.last_mut() {
            let p_end = p.frame + p.len as u64;
            if p.ch == c.ch && c.frame <= p_end + MERGE_GAP as u64 {
                let end = (c.frame + c.len as u64).max(p_end);
                p.len = (end - p.frame).min(u16::MAX as u64) as u16;
                p.score = p.score.max(c.score);
                p.other = p.other.max(c.other);
                p.after = c.after;
                continue;
            }
        }
        joined.push(c);
    }
    joined.retain(|c| (c.len as usize) <= max_len);
    joined.sort_by_key(|c| (c.frame, c.ch));
    progress(1.0);
    joined
}

/// The highest model order used for repair. Wide gaps would want more (about 3 × the gap), but the cost and
/// the context needed grow with it.
pub const MAX_REPAIR_ORDER: usize = 256;

/// Model order for repairing a gap of `m` samples. About 3m + 2, which Veldhuis, Janssen and Vries found to
/// give no audible distortion in music for short gaps. A low order loses energy in the middle of a wide gap.
pub fn repair_order(m: usize) -> usize {
    (3 * m + 2).clamp(ORDER, MAX_REPAIR_ORDER)
}

/// Audio needed on each side of a gap to fit a model of order `p`.
fn context(p: usize) -> usize {
    (4 * p).max(CTX)
}

/// Solves `m x = b` where `m` is symmetric positive definite, Toeplitz and banded: m[i][j] = t[|i - j|] for
/// |i - j| <= bw, else 0. Banded Cholesky, about n·bw² operations. Returns false if `m` is not positive definite.
fn solve_banded_toeplitz(t: &[f64], bw: usize, b: &mut [f64]) -> bool {
    let n = b.len();
    let w = bw + 1;
    // l[i * w + d] holds L(i, i - d).
    let mut l = vec![0f64; n * w];
    for i in 0..n {
        let j0 = i.saturating_sub(bw);
        for j in j0..=i {
            let mut s = t[i - j];
            let k0 = j0.max(j.saturating_sub(bw));
            for k in k0..j {
                s -= l[i * w + (i - k)] * l[j * w + (j - k)];
            }
            if i == j {
                if s <= 0.0 {
                    return false;
                }
                l[i * w] = s.sqrt();
            } else {
                l[i * w + (i - j)] = s / l[j * w];
            }
        }
    }
    for i in 0..n {
        let mut s = b[i];
        for k in i.saturating_sub(bw)..i {
            s -= l[i * w + (i - k)] * b[k];
        }
        b[i] = s / l[i * w];
    }
    for i in (0..n).rev() {
        let mut s = b[i];
        for k in i + 1..(i + bw + 1).min(n) {
            s -= l[k * w + (k - i)] * b[k];
        }
        b[i] = s / l[i * w];
    }
    true
}

/// Fills `x[gap.0..gap.1]` in a single channel slice with AR interpolation from the audio around it.
pub fn repair(x: &mut [f32], gap: (usize, usize)) {
    repair_with_order(x, gap, repair_order(gap.1 - gap.0));
}

/// As `repair`, with a given model order. The order is lowered when there is too little audio around the gap,
/// and below 8 the gap is filled with a straight line.
pub fn repair_with_order(x: &mut [f32], gap: (usize, usize), order: usize) {
    let (g0, g1) = gap;
    let m = g1 - g0;
    if m == 0 {
        return;
    }
    let p = order.min(g0 / 2).min((x.len() - g1) / 2);
    if p < 8 {
        linear(x, gap);
        return;
    }
    let ctx = context(p);
    let mut r = vec![0f64; p + 1];
    autocorr_into(&x[g0.saturating_sub(ctx)..g0], &mut r);
    autocorr_into(&x[g1..(g1 + ctx).min(x.len())], &mut r);
    r[0] *= 1.0 + 1e-6;
    let a = lpc(&r, p);
    // The prediction errors e[n] = sum a[k] x[n-k] for n in g0..g1+p are linear in the missing samples.
    // Each missing sample appears in all p+1 terms, so the normal equations are Toeplitz with
    // m[i][j] = sum a[k] a[k + |i-j|], zero beyond |i-j| > p. The right side comes from the known samples.
    let mut c = vec![0f64; m + p];
    for (row, cv) in c.iter_mut().enumerate() {
        let n = g0 + row;
        for (k, &ak) in a.iter().enumerate() {
            let idx = n - k;
            if idx < g0 || idx >= g1 {
                *cv += ak * x[idx] as f64;
            }
        }
    }
    let bw = p.min(m - 1);
    let mut t: Vec<f64> = (0..=bw).map(|lag| (0..=p - lag).map(|k| a[k] * a[k + lag]).sum()).collect();
    t[0] *= 1.0 + 1e-9;
    let mut b: Vec<f64> = (0..m).map(|i| -(0..=p).map(|k| a[k] * c[i + k]).sum::<f64>()).collect();
    if solve_banded_toeplitz(&t, bw, &mut b) {
        for i in 0..m {
            x[g0 + i] = b[i] as f32;
        }
    } else {
        linear(x, gap);
    }
}

fn linear(x: &mut [f32], (g0, g1): (usize, usize)) {
    let a = if g0 > 0 { x[g0 - 1] } else { 0.0 };
    let b = if g1 < x.len() { x[g1] } else { a };
    let n = (g1 - g0 + 1) as f32;
    for i in g0..g1 {
        x[i] = a + (b - a) * ((i - g0 + 1) as f32 / n);
    }
}

/// Clicks that overlap `[start, start + n)`, in a list sorted by frame.
pub fn overlapping(clicks: &[Click], start: u64, n: u64) -> &[Click] {
    // No click is longer than u16::MAX, so a click overlapping the range starts at most that far before it.
    let a = clicks.partition_point(|c| c.frame + (u16::MAX as u64) < start);
    let b = clicks.partition_point(|c| c.frame < start + n);
    &clicks[a.min(b)..b]
}

/// Repairs the clicks in `clicks` that touch `out`, which holds interleaved stereo frames from `start`.
/// `samples` is the whole original file, used as context. Nearby clicks in the same channel are repaired
/// together, so the result for a click is the same whichever hop it falls in.
pub fn apply(samples: &[f32], clicks: &[Click], start: usize, out: &mut [f32]) {
    let n = out.len() / 2;
    let frames = samples.len() / 2;
    let hits = overlapping(clicks, start as u64, n as u64);
    for c in hits {
        let ch = c.ch as usize;
        let g0 = c.frame as usize;
        let g1 = (g0 + c.len as usize).min(frames);
        if g1 <= start {
            continue;
        }
        let ctx = context(repair_order(g1 - g0)) + MAX_REPAIR_ORDER;
        let w0 = g0.saturating_sub(ctx);
        let w1 = (g1 + ctx).min(frames);
        let mut x: Vec<f32> = (w0..w1).map(|i| samples[i * 2 + ch]).collect();
        repair(&mut x, (g0 - w0, g1 - w0));
        for f in g0.max(start)..g1.min(start + n) {
            out[(f - start) * 2 + ch] = x[f - w0];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Music-like test signal: a few tones with a slow envelope and some noise. Deterministic.
    fn music(frames: usize, sr: f32) -> Vec<f32> {
        let mut seed = 12345u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 - 0.5
        };
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / sr;
            let env = 0.6 + 0.4 * (t * 2.0 * std::f32::consts::PI * 0.5).sin();
            let v = env
                * (0.3 * (t * 2.0 * std::f32::consts::PI * 55.0).sin()
                    + 0.15 * (t * 2.0 * std::f32::consts::PI * 440.0).sin()
                    + 0.05 * (t * 2.0 * std::f32::consts::PI * 3150.0).sin());
            out.push(v + 0.01 * noise());
            out.push(v * 0.9 + 0.01 * noise());
        }
        out
    }

    #[test]
    fn finds_clicks_in_one_channel_and_nothing_else() {
        let sr = 48000.0;
        let mut s = music(48000 * 3, sr);
        let places = [(10_000usize, 0usize, 6usize), (50_000, 1, 12), (100_000, 0, 3)];
        for &(f, ch, w) in &places {
            for k in 0..w {
                s[(f + k) * 2 + ch] += if k % 2 == 0 { 0.3 } else { -0.25 };
            }
        }
        let found = detect(&s, 48000, &|_| {});
        assert_eq!(found.len(), places.len(), "{found:?}");
        for (c, &(f, ch, w)) in found.iter().zip(&places) {
            assert_eq!(c.ch as usize, ch);
            assert!((c.frame as i64 - f as i64).abs() <= 2, "{c:?}");
            assert!((c.len as i64 - w as i64).abs() <= 3, "{c:?}");
            assert!(c.other < MIN_SCORE, "{c:?}");
        }
    }

    #[test]
    fn repair_comes_close_to_the_original() {
        let sr = 48000.0;
        let clean = music(20_000, sr);
        let mut s = clean.clone();
        let (f, w) = (9_000usize, 20usize);
        for k in 0..w {
            s[(f + k) * 2] += 0.4;
        }
        let clicks = [Click { frame: f as u64, len: w as u16, ch: 0, score: 100.0, other: 0.0, corr: 0.0, before: 1.0, after: 1.0 }];
        let mut out = s[(f - 100) * 2..(f + 100) * 2].to_vec();
        apply(&s, &clicks, f - 100, &mut out);
        let err: f32 = (0..w).map(|k| (out[(100 + k) * 2] - clean[(f + k) * 2]).abs()).fold(0.0, f32::max);
        // The click was 0.4. What is left is near the noise floor of the test signal.
        assert!(err < 0.03, "max error {err}");
        // The other channel and the samples around the click are untouched.
        assert_eq!(out[1], s[(f - 100) * 2 + 1]);
        assert_eq!(out[0], s[(f - 100) * 2]);
    }

    #[test]
    fn a_click_across_a_hop_edge_is_repaired_the_same_way() {
        let mut s = music(20_000, 48000.0);
        let f = 9_000usize;
        for k in 0..10 {
            s[(f + k) * 2 + 1] -= 0.5;
        }
        let clicks = [Click { frame: f as u64, len: 10, ch: 1, score: 100.0, other: 0.0, corr: 0.0, before: 1.0, after: 1.0 }];
        let mut whole = s[(f - 10) * 2..(f + 20) * 2].to_vec();
        apply(&s, &clicks, f - 10, &mut whole);
        let mut a = s[(f - 10) * 2..(f + 5) * 2].to_vec();
        let mut b = s[(f + 5) * 2..(f + 20) * 2].to_vec();
        apply(&s, &clicks, f - 10, &mut a);
        apply(&s, &clicks, f + 5, &mut b);
        a.extend(b);
        assert_eq!(a, whole);
    }
}
