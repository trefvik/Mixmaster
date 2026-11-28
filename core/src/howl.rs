//! Howls: feedback where the loop from the speakers into the stylus takes off and sings on its own.
//!
//! A howl is a narrow tone that keeps its pitch, stands far above the spectrum around it, and often sits in one
//! channel, because the vibration lines up with one groove wall. Once it saturates it gets overtones at whole
//! multiples. Lab measurements put the tonearm, headshell and platter resonances that sing at 100–600 Hz.
//!
//! Detection runs over the whole file with a long window (about 0.34 s), so tones a few hertz apart can be told
//! apart. Narrow peaks are linked from frame to frame into tracks, and tracks at whole multiples of another track
//! at the same time are grouped as its overtones.

use rayon::prelude::*;
use realfft::RealFftPlanner;
use serde::{Deserialize, Serialize};

/// Lowest and highest fundamental looked for.
pub const F_MIN: f32 = 80.0;
pub const F_MAX: f32 = 1000.0;
/// Overtones are looked for up to this frequency.
const F_TOP: f32 = 3200.0;
/// A peak must stand this many dB above the median of the spectrum around it.
pub const MIN_PROMINENCE: f32 = 12.0;
/// Neighbours used for the prominence, in bins on each side: from INNER to OUTER.
const INNER: usize = 4;
const OUTER: usize = 20;
/// Shortest track kept, in seconds.
pub const MIN_DURATION_S: f32 = 0.75;
/// Once a howl is found it is followed backwards and forwards for as long as it stands this far above its
/// surroundings: a howl flickers while it builds up, before it is steady enough to be found on its own.
const FOLLOW_PROMINENCE: f32 = 6.0;
/// Frames in a row the howl may drop below that before following stops.
const FOLLOW_GAP: usize = 3;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Track {
    /// Frame index of the first frame, and the frame hop in seconds.
    pub start: u32,
    pub ch: u8,
    /// Per frame: frequency in Hz, level in dB, prominence in dB, and the level of the other channel at the same
    /// frequency in dB.
    pub freq: Vec<f32>,
    pub level: Vec<f32>,
    pub prom: Vec<f32>,
    pub other: Vec<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Howl {
    pub fundamental: Track,
    /// Tracks at whole multiples of the fundamental, as (multiple, track).
    pub overtones: Vec<(u8, Track)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Howls {
    pub hop_s: f32,
    pub list: Vec<Howl>,
}

impl Howl {
    /// Stays the same for a howl as long as the analysis does, whatever the sensitivity. Used to switch single howls
    /// off.
    pub fn id(&self) -> u64 {
        self.fundamental.start as u64 * 2 + self.fundamental.ch as u64
    }
}

impl Track {
    pub fn len(&self) -> usize {
        self.freq.len()
    }
    pub fn end(&self) -> u32 {
        self.start + self.len() as u32
    }
    pub fn mean_freq(&self) -> f32 {
        self.freq.iter().sum::<f32>() / self.len() as f32
    }
    pub fn max_prom(&self) -> f32 {
        self.prom.iter().cloned().fold(f32::MIN, f32::max)
    }
    /// How much louder this channel is than the other at the tone, median over the frames where the tone stands
    /// out clearly.
    pub fn asymmetry(&self) -> f32 {
        let clear = self.prom.iter().any(|&p| p >= MIN_PROMINENCE);
        let mut d: Vec<f32> = (0..self.len())
            .filter(|&i| !clear || self.prom[i] >= MIN_PROMINENCE)
            .map(|i| self.level[i] - self.other[i])
            .collect();
        let mid = d.len() / 2;
        *d.select_nth_unstable_by(mid, |a, b| a.partial_cmp(b).unwrap()).1
    }
    /// The steepest rise in level over one second, in dB.
    pub fn rise(&self, frames_per_s: usize) -> f32 {
        let w = frames_per_s.max(1);
        if self.len() <= w {
            return self.level.last().unwrap() - self.level[0];
        }
        (0..self.len() - w).map(|i| self.level[i + w] - self.level[i]).fold(f32::MIN, f32::max)
    }
}

/// Two tracks of the same tone joined: the span of both, and for each frame the values of the one where the tone
/// stands out more.
fn union(a: &Track, b: &Track) -> Track {
    let (start, end) = (a.start.min(b.start), a.end().max(b.end()));
    let mut out = Track { start, ch: a.ch, freq: Vec::new(), level: Vec::new(), prom: Vec::new(), other: Vec::new() };
    for f in start..end {
        let get = |t: &Track| (f >= t.start && f < t.end()).then(|| (f - t.start) as usize);
        let pick = match (get(a), get(b)) {
            (Some(i), Some(j)) => if a.prom[i] >= b.prom[j] { (a, i) } else { (b, j) },
            (Some(i), None) => (a, i),
            (None, Some(j)) => (b, j),
            // A gap between the two: repeat the last frame, with nothing standing out.
            (None, None) => {
                let k = out.len() - 1;
                let (fr, lv, ot) = (out.freq[k], out.level[k], out.other[k]);
                out.freq.push(fr);
                out.level.push(lv);
                out.prom.push(0.0);
                out.other.push(ot);
                continue;
            }
        };
        let (t, i) = pick;
        out.freq.push(t.freq[i]);
        out.level.push(t.level[i]);
        out.prom.push(t.prom[i]);
        out.other.push(t.other[i]);
    }
    out
}

fn median(v: &mut [f32]) -> f32 {
    let mid = v.len() / 2;
    *v.select_nth_unstable_by(mid, |a, b| a.partial_cmp(b).unwrap()).1
}

/// A narrow peak in one frame: fractional bin, level and prominence.
#[derive(Clone, Copy)]
struct Peak {
    bin: f32,
    level: f32,
    prom: f32,
}

/// Window length for a sample rate: about 0.34 s, as a power of two.
pub fn window(sr: u32) -> usize {
    ((0.34 * sr as f64) as usize).next_power_of_two()
}

/// Finds howls in interleaved stereo `samples`.
pub fn detect(samples: &[f32], sr: u32, progress: &(dyn Fn(f32) + Sync)) -> Howls {
    let frames = samples.len() / 2;
    let n = window(sr);
    let hop = n / 4;
    let bin_hz = sr as f32 / n as f32;
    let k_lo = ((F_MIN / bin_hz) as usize).max(OUTER + 1);
    let k_hi = ((F_TOP / bin_hz) as usize).min(n / 2 - OUTER - 1);
    let count = if frames > n { (frames - n) / hop + 1 } else { 0 };
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos()).collect();
    let done = std::sync::atomic::AtomicUsize::new(0);

    // Per frame: the spectrum in dB of both channels over the band, and the narrow peaks in each.
    type Frame = ([Vec<f32>; 2], [Vec<Peak>; 2]);
    let spectra: Vec<Frame> = (0..count)
        .into_par_iter()
        .map_init(
            || (fft.make_input_vec(), fft.make_output_vec(), fft.make_scratch_vec()),
            |(inp, out, scratch), f| {
                let start = f * hop;
                let mut db = [Vec::new(), Vec::new()];
                for ch in 0..2 {
                    for i in 0..n {
                        inp[i] = samples[(start + i) * 2 + ch] * win[i];
                    }
                    let _ = fft.process_with_scratch(inp, out, scratch);
                    db[ch] = (k_lo - OUTER..=k_hi + OUTER).map(|k| 10.0 * (out[k].norm_sqr() + 1e-20).log10()).collect();
                }
                let mut peaks = [Vec::new(), Vec::new()];
                let mut nb = Vec::with_capacity(2 * (OUTER - INNER));
                for ch in 0..2 {
                    let s = &db[ch];
                    for j in OUTER..s.len() - OUTER {
                        if s[j] < s[j - 1] || s[j] < s[j + 1] {
                            continue;
                        }
                        nb.clear();
                        nb.extend_from_slice(&s[j - OUTER..j - INNER]);
                        nb.extend_from_slice(&s[j + INNER + 1..=j + OUTER]);
                        let prom = s[j] - median(&mut nb);
                        if prom < MIN_PROMINENCE {
                            continue;
                        }
                        // Parabolic interpolation of the peak on the dB spectrum.
                        let (a, b, c) = (s[j - 1], s[j], s[j + 1]);
                        let d = 0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-6);
                        peaks[ch].push(Peak { bin: (k_lo - OUTER + j) as f32 + d, level: b, prom });
                    }
                }
                let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if d % 512 == 0 {
                    progress(0.8 * d as f32 / count.max(1) as f32);
                }
                (db, peaks)
            },
        )
        .collect();

    // Link peaks into tracks, per channel. A peak continues the track whose last bin is within 1.5 bins, and a
    // track survives one frame without a peak.
    let level_at = |f: usize, ch: usize, bin: f32| -> f32 {
        let j = (bin.round() as usize).saturating_sub(k_lo - OUTER);
        spectra[f].0[ch].get(j).copied().unwrap_or(-200.0)
    };
    let min_len = (MIN_DURATION_S * sr as f32 / hop as f32).ceil() as usize;
    let mut tracks: Vec<Track> = Vec::new();
    for ch in 0..2 {
        // (track, last frame seen, last bin)
        let mut open: Vec<(Track, usize, f32)> = Vec::new();
        for f in 0..count {
            let mut used = vec![false; spectra[f].1[ch].len()];
            for (t, last, bin) in open.iter_mut() {
                let best = spectra[f].1[ch]
                    .iter()
                    .enumerate()
                    .filter(|(i, p)| !used[*i] && (p.bin - *bin).abs() <= 1.5)
                    .max_by(|a, b| a.1.prom.partial_cmp(&b.1.prom).unwrap());
                if let Some((i, p)) = best {
                    used[i] = true;
                    // A missed frame is filled with the values on either side.
                    if *last + 2 == f {
                        let (pf, pl, pp, po) = (*t.freq.last().unwrap(), *t.level.last().unwrap(), *t.prom.last().unwrap(), *t.other.last().unwrap());
                        t.freq.push(pf);
                        t.level.push(pl);
                        t.prom.push(pp);
                        t.other.push(po);
                    }
                    t.freq.push(p.bin * bin_hz);
                    t.level.push(p.level);
                    t.prom.push(p.prom);
                    t.other.push(level_at(f, 1 - ch, p.bin));
                    *last = f;
                    *bin = p.bin;
                }
            }
            let (keep, ended): (Vec<_>, Vec<_>) = open.into_iter().partition(|(_, last, _)| *last + 1 >= f);
            open = keep;
            tracks.extend(ended.into_iter().map(|(t, _, _)| t).filter(|t| t.len() >= min_len));
            for (i, p) in spectra[f].1[ch].iter().enumerate() {
                if !used[i] {
                    let t = Track {
                        start: f as u32,
                        ch: ch as u8,
                        freq: vec![p.bin * bin_hz],
                        level: vec![p.level],
                        prom: vec![p.prom],
                        other: vec![level_at(f, 1 - ch, p.bin)],
                    };
                    open.push((t, f, p.bin));
                }
            }
        }
        tracks.extend(open.into_iter().map(|(t, _, _)| t).filter(|t| t.len() >= min_len));
    }
    progress(0.9);

    // The strongest narrow peak within 1.5 bins of `bin` in one frame, with its prominence.
    let peak_near = |frame: usize, ch: usize, bin: f32| -> Option<Peak> {
        let s = &spectra[frame].0[ch];
        let c = (bin.round() as usize).checked_sub(k_lo - OUTER)?;
        let mut nb = Vec::with_capacity(2 * (OUTER - INNER));
        (c.saturating_sub(1)..=c + 1)
            .filter(|&j| j > OUTER && j + OUTER + 1 < s.len() && s[j] >= s[j - 1] && s[j] >= s[j + 1])
            .map(|j| {
                nb.clear();
                nb.extend_from_slice(&s[j - OUTER..j - INNER]);
                nb.extend_from_slice(&s[j + INNER + 1..=j + OUTER]);
                let (a, b, cc) = (s[j - 1], s[j], s[j + 1]);
                let d = 0.5 * (a - cc) / (a - 2.0 * b + cc).min(-1e-6);
                Peak { bin: (k_lo - OUTER + j) as f32 + d, level: b, prom: b - median(&mut nb) }
            })
            .max_by(|a, b| a.prom.partial_cmp(&b.prom).unwrap())
    };
    // Follows a track backwards and forwards while the tone still stands out a little.
    let follow = |t: &Track| -> Track {
        let ch = t.ch as usize;
        let walk = |dir: i64| -> Vec<(f32, f32, f32, f32)> {
            let mut got = Vec::new();
            let (mut bin, mut miss) = (if dir < 0 { t.freq[0] } else { *t.freq.last().unwrap() } / bin_hz, 0);
            let mut f = if dir < 0 { t.start as i64 - 1 } else { t.end() as i64 };
            while f >= 0 && (f as usize) < count && miss <= FOLLOW_GAP {
                match peak_near(f as usize, ch, bin).filter(|p| p.prom >= FOLLOW_PROMINENCE) {
                    Some(p) => {
                        miss = 0;
                        bin = p.bin;
                        got.push((p.bin * bin_hz, p.level, p.prom, level_at(f as usize, 1 - ch, p.bin)));
                    }
                    None => {
                        miss += 1;
                        got.push((bin * bin_hz, -200.0, 0.0, -200.0));
                    }
                }
                f += dir;
            }
            while got.last().map_or(false, |g| g.2 == 0.0) {
                got.pop();
            }
            got
        };
        let (back, fwd) = (walk(-1), walk(1));
        let mut out = Track { start: t.start - back.len() as u32, ch: t.ch, freq: Vec::new(), level: Vec::new(), prom: Vec::new(), other: Vec::new() };
        for g in back.iter().rev().chain(t.freq.iter().zip(&t.level).zip(&t.prom).zip(&t.other).map(|(((a, b), c), d)| (*a, *b, *c, *d)).collect::<Vec<_>>().iter()).chain(fwd.iter()) {
            out.freq.push(g.0);
            out.level.push(g.1);
            out.prom.push(g.2);
            out.other.push(g.3);
        }
        out
    };

    // A tone k times the fundamental, measured frame by frame in the spectra: a saturated howl has overtones at
    // exact multiples, and measuring them there is more reliable than hoping they were tracked on their own.
    let overtone = |t: &Track, k: u8| -> Option<Track> {
        let mut out = Track { start: t.start, ch: t.ch, freq: Vec::new(), level: Vec::new(), prom: Vec::new(), other: Vec::new() };
        let mut nb = Vec::with_capacity(2 * (OUTER - INNER));
        for (i, &f0) in t.freq.iter().enumerate() {
            let f = f0 * k as f32;
            let frame = t.start as usize + i;
            let s = &spectra[frame].0[t.ch as usize];
            let j = ((f / bin_hz).round() as usize).checked_sub(k_lo - OUTER)?;
            if j < OUTER + 1 || j + OUTER + 1 >= s.len() {
                return None;
            }
            // The highest of the bin and its neighbours, since the overtone may fall between bins.
            let (jm, lvl) = (j - 1..=j + 1).map(|q| (q, s[q])).fold((j, f32::MIN), |a, b| if b.1 > a.1 { b } else { a });
            nb.clear();
            nb.extend_from_slice(&s[jm - OUTER..jm - INNER]);
            nb.extend_from_slice(&s[jm + INNER + 1..=jm + OUTER]);
            out.freq.push(f);
            out.level.push(lvl);
            out.prom.push(lvl - median(&mut nb));
            out.other.push(spectra[frame].0[1 - t.ch as usize][jm]);
        }
        (out.max_prom() >= MIN_PROMINENCE).then_some(out)
    };

    // Group overtones: a track in the same channel, overlapping in time, at 2–4 times a lower track's frequency.
    tracks.sort_by(|a, b| a.mean_freq().partial_cmp(&b.mean_freq()).unwrap());
    let mut taken = vec![false; tracks.len()];
    let mut list: Vec<Track> = Vec::new();
    for i in 0..tracks.len() {
        if taken[i] {
            continue;
        }
        let f0 = tracks[i].mean_freq();
        if !(F_MIN..=F_MAX).contains(&f0) {
            continue;
        }
        let mut overtones = Vec::new();
        for j in i + 1..tracks.len() {
            if taken[j] || tracks[j].ch != tracks[i].ch {
                continue;
            }
            let (a, b) = (&tracks[i], &tracks[j]);
            let overlap = a.end().min(b.end()) as i64 - a.start.max(b.start) as i64;
            if overlap < (b.len() as i64) / 2 {
                continue;
            }
            let ratio = b.mean_freq() / f0;
            let k = ratio.round();
            if (2.0..=4.0).contains(&k) && (ratio - k).abs() < 0.01 * k {
                overtones.push((k as u8, tracks[j].clone()));
                taken[j] = true;
            }
        }
        taken[i] = true;
        // Tracked overtones only mark their tracks as used. The cut follows overtones measured at exact multiples.
        let _ = overtones;
        list.push(follow(&tracks[i]));
    }
    // Pieces of one howl that were found apart grow into each other when followed. Merge those in the same channel
    // that overlap in time and pitch, keeping the clearer value for each frame.
    list.sort_by_key(|t: &Track| (t.ch, t.start));
    let mut merged: Vec<Track> = Vec::new();
    for t in list {
        if let Some(m) = merged.last_mut() {
            if m.ch == t.ch && t.start <= m.end() && (t.mean_freq() / m.mean_freq() - 1.0).abs() < 0.02 {
                *m = union(m, &t);
                continue;
            }
        }
        merged.push(t);
    }
    let mut list: Vec<Howl> = merged
        .into_iter()
        .map(|fundamental| {
            let overtones = (2..=4u8).filter_map(|k| overtone(&fundamental, k).map(|o| (k, o))).collect();
            Howl { fundamental, overtones }
        })
        .collect();
    list.sort_by_key(|h| (h.fundamental.start, h.fundamental.ch));
    progress(1.0);
    Howls { hop_s: hop as f32 / sr as f32, list }
}

/// Width of each notch, in Hz, for the fundamental. Overtones get k times this, since their wander is k times
/// larger. A measured howl wandered ±0.7 Hz while it lasted, which a series of notches this wide still follows.
pub const NOTCH_HZ: f32 = 6.0;
/// A strong howl moves in pitch and level quickly and spreads a few hertz wide, so the cut widens with its depth:
/// from NOTCH_HZ at WIDEN_FROM dB up to twice that at WIDEN_TO dB. A howl that strong masks the music right next to
/// it anyway.
const WIDEN_FROM: f32 = 28.0;
const WIDEN_TO: f32 = 45.0;
/// How far above the analysed height the cut may go.
const CAP_MARGIN_DB: f32 = 6.0;
/// Notches in series per cut. More of them make the bottom of the cut wider and flatter, so a howl that moves a
/// little in pitch stays inside it.
const STAGES: usize = 4;
/// How far below the music next to it a howl is taken, within the limit the analysis set. A steady tone at the level
/// of the music around it is still heard as a tone. Chosen by ear on a real recording, where the music right next
/// to the howl lost 1–2 dB while it lasted.
const BELOW_MUSIC_DB: f64 = 30.0;
/// Time constant for measuring the level at the howl and next to it, in seconds.
const PROBE_S: f64 = 0.02;
/// Time constant for changes in the depth of the cut, in seconds.
const DEPTH_S: f64 = 0.01;
/// Frames of fade added before and after each howl, so the cut comes and goes smoothly.
const FADE_FRAMES: usize = 3;

/// A cut that follows one tone of one howl in one channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Notch {
    pub ch: u8,
    /// Time of the first value in seconds, and the step between values.
    pub t0: f64,
    pub dt: f64,
    pub freq: Vec<f32>,
    /// The deepest the cut may go, in dB.
    pub depth: Vec<f32>,
    /// Width of each notch, in Hz.
    pub width: f32,
    /// Share of the measured excess that is cut away.
    pub amount: f32,
}

impl Notch {
    pub fn t1(&self) -> f64 {
        self.t0 + self.dt * (self.freq.len() - 1) as f64
    }
    /// Frequency and depth at time `t`. No cut outside the notch.
    fn at(&self, t: f64) -> (f32, f32) {
        let x = (t - self.t0) / self.dt;
        let last = self.freq.len() - 1;
        if x <= 0.0 || x >= last as f64 {
            return (self.freq[if x <= 0.0 { 0 } else { last }], 0.0);
        }
        let i = x as usize;
        let f = (x - i as f64) as f32;
        (self.freq[i] * (1.0 - f) + self.freq[i + 1] * f, self.depth[i] * (1.0 - f) + self.depth[i + 1] * f)
    }
}

/// Turns the chosen howls into cuts: one per tone. The analysis decides when and where a cut may happen and how deep
/// it may go at most. How deep it actually goes is measured while playing (see `Bank`). At `amount` 1 each cut takes
/// the tone down to the level of the music next to it; lower amounts leave that share of the excess, in dB.
pub fn notches<'a>(h: &'a Howls, sr: u32, chosen: impl Iterator<Item = &'a Howl>, amount: f32) -> Vec<Notch> {
    let half = window(sr) as f64 / 2.0 / sr as f64;
    let dt = h.hop_s as f64;
    let mut out = Vec::new();
    for x in chosen {
        for (k, t) in std::iter::once((1u8, &x.fundamental)).chain(x.overtones.iter().map(|(k, t)| (*k, t))) {
            let n = t.len();
            // Only where the tone stands out: elsewhere a cut would leave a hole in the music. The limit is a little
            // above the measured height, since a 0.34 s frame averages away the peaks.
            let raw: Vec<f32> = t.prom.iter().map(|&p| if p >= FOLLOW_PROMINENCE { p + CAP_MARGIN_DB } else { 0.0 }).collect();
            // The deepest of this frame, the one before and the two after: the cut is ready before a howl jumps,
            // and lets go soon after it falls.
            let held: Vec<f32> = (0..n).map(|i| raw[i.saturating_sub(1)..(i + 3).min(n)].iter().cloned().fold(0.0, f32::max)).collect();
            let mut freq = vec![t.freq[0]; FADE_FRAMES];
            freq.extend_from_slice(&t.freq);
            freq.extend(std::iter::repeat(t.freq[n - 1]).take(FADE_FRAMES));
            let mut depth = vec![0.0; FADE_FRAMES];
            depth.extend(held);
            depth.extend(std::iter::repeat(0.0).take(FADE_FRAMES));
            let (t0, width) = ((t.start as f64 - FADE_FRAMES as f64) * dt + half, NOTCH_HZ * k as f32);
            // Both channels get the cut. A howl is mostly in one, but what is left in the other would otherwise be
            // heard off to that side. Each cut measures its own channel, so the quieter side is cut only as far as
            // the howl stands out there.
            for ch in [t.ch, 1 - t.ch] {
                let (freq, depth) = (freq.clone(), depth.clone());
                out.push(Notch { ch, t0, dt, freq, depth, width, amount: amount.clamp(0.0, 1.0) });
            }
        }
    }
    out.sort_by(|a, b| a.t0.partial_cmp(&b.t0).unwrap());
    out
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    /// A cut of `depth` dB at `f` Hz: the signal minus a share of a band-pass `NOTCH_HZ` wide. At full depth this
    /// is a true notch, whose skirts are far narrower than a peaking EQ of the same depth: about −0.26 dB at two
    /// widths from the centre.
    fn set(&mut self, f: f32, depth: f32, width: f32, sr: f32) {
        let d = 1.0 - 10f64.powf(-depth as f64 / 20.0);
        let w = 2.0 * std::f64::consts::PI * f as f64 / sr as f64;
        let q = (f / width).max(0.5) as f64;
        let alpha = w.sin() / (2.0 * q);
        let c = w.cos();
        let a0 = 1.0 + alpha;
        // Band-pass with 0 dB peak: (alpha, 0, -alpha) / (1 + alpha, -2c, 1 - alpha). Then 1 - d * band-pass.
        let (b0, b2) = (alpha / a0, -alpha / a0);
        let (a1, a2) = (-2.0 * c / a0, (1.0 - alpha) / a0);
        self.b = [1.0 - d * b0, a1, a2 - d * b2];
        self.a = [a1, a2];
    }
    /// A band-pass `width` Hz wide with 0 dB at `f`.
    fn set_band(&mut self, f: f32, width: f32, sr: f32) {
        let w = 2.0 * std::f64::consts::PI * f as f64 / sr as f64;
        let alpha = w.sin() / (2.0 * (f / width).max(0.5) as f64);
        let a0 = 1.0 + alpha;
        self.b = [alpha / a0, 0.0, -alpha / a0];
        self.a = [-2.0 * w.cos() / a0, (1.0 - alpha) / a0];
    }
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// One running cut: notches in series, and three band-passes that measure the level at the howl and in the
/// music on either side of it. Each band-pass is two in series, so a howl 40 dB above the music does not leak into
/// the side bands and hide its own height.
#[derive(Clone, Copy, Default)]
struct Slot {
    id: usize,
    cut: [Biquad; STAGES],
    probe: [[Biquad; 2]; 3],
    power: [f64; 3],
    depth: f64,
}

/// How far ahead the cuts measure, in seconds. The audio through the bank is delayed this much, so a cut is in place
/// when a howl jumps instead of a moment after. It covers the delay of the measuring band-passes.
pub const LOOKAHEAD_S: f64 = 0.08;

/// The running cuts during playback or export. Each cut measures how far the tone stands above the music next to it
/// and cuts that much, within the limit the analysis set. A gated cut like this follows a howl that jumps in level,
/// and leaves the music alone when the howl dips.
pub struct Bank {
    slots: Vec<Slot>,
    delay: Vec<f32>,
    at: usize,
    inp: Vec<f32>,
    out: Vec<f32>,
    dry: Vec<f32>,
}

impl Bank {
    pub fn new(sr: u32) -> Self {
        let d = (LOOKAHEAD_S * sr as f64).round() as usize;
        Self { slots: Vec::new(), delay: vec![0.0; d.max(1) * 2], at: 0, inp: Vec::new(), out: Vec::new(), dry: Vec::new() }
    }

    /// Frames of delay through the bank.
    pub fn latency(&self) -> usize {
        self.delay.len() / 2
    }

    pub fn reset(&mut self) {
        self.slots.clear();
        self.delay.iter_mut().for_each(|v| *v = 0.0);
        self.at = 0;
    }

    /// Takes one hop of interleaved stereo starting at frame `start` and returns, in place, the audio from `latency()`
    /// frames earlier with the howls cut. In listen mode it returns only what was cut away.
    pub fn process(&mut self, notches: &[Notch], sr: f32, start: i64, buf: &mut [f32], listen: bool) {
        let n = buf.len() / 2;
        let d = self.latency();
        // Delay the audio. `inp` is what comes in now and is measured; `out` is what goes out and is cut.
        self.inp.clear();
        self.inp.extend_from_slice(buf);
        self.out.clear();
        for j in 0..n {
            for ch in 0..2 {
                let k = self.at * 2 + ch;
                self.out.push(self.delay[k]);
                self.delay[k] = buf[j * 2 + ch];
            }
            self.at = (self.at + 1) % d;
        }
        if listen {
            self.dry.clear();
            self.dry.extend_from_slice(&self.out);
        }
        let sec = |frame: f64| frame / sr as f64;
        let (ta, tb) = (sec((start - d as i64) as f64), sec((start + n as i64) as f64));
        let end = notches.partition_point(|x| x.t0 <= tb);
        self.slots.retain(|s| s.id < end && notches[s.id].t1() >= ta);
        for (id, x) in notches[..end].iter().enumerate() {
            if x.t1() >= ta && !self.slots.iter().any(|s| s.id == id) {
                self.slots.push(Slot { id, ..Default::default() });
            }
        }
        let k_probe = 1.0 - (-1.0 / (PROBE_S * sr as f64)).exp();
        let k_depth = 1.0 - (-1.0 / (DEPTH_S * sr as f64)).exp();
        const SUB: usize = 64;
        for sl in self.slots.iter_mut() {
            let x = &notches[sl.id];
            let ch = x.ch as usize;
            for s0 in (0..n).step_by(SUB) {
                let s1 = (s0 + SUB).min(n);
                let mid = start as f64 + (s0 + s1) as f64 / 2.0;
                // The probes listen to the audio coming in; the cut works on the audio going out, `d` frames older.
                let (fp, _) = x.at(sec(mid));
                let (f, cap) = x.at(sec(mid - d as f64));
                // Far enough out that the howl's own skirt, about 48 dB down there, does not hide its height.
                let side = 8.0 * x.width;
                for (q, fc) in sl.probe.iter_mut().zip([fp, (fp - side).max(20.0), fp + side]) {
                    q[0].set_band(fc, x.width, sr);
                    q[1] = Biquad { z: q[1].z, ..q[0] };
                }
                // How far the tone stands above the music on either side.
                let excess = 10.0 * ((sl.power[0] + 1e-20) / (0.5 * (sl.power[1] + sl.power[2]) + 1e-20)).log10();
                // A steady tone at the same level as the music in its band is still heard as a tone, so the cut takes
                // it clearly below the music once it stands out at all.
                let below = if excess > 3.0 { BELOW_MUSIC_DB } else { 0.0 };
                let target = (excess + below).clamp(0.0, cap as f64) * x.amount as f64;
                let wide = 1.0 + ((sl.depth as f32 - WIDEN_FROM) / (WIDEN_TO - WIDEN_FROM)).clamp(0.0, 1.0);
                for j in s0..s1 {
                    let v = self.inp[j * 2 + ch] as f64;
                    for (p, q) in sl.power.iter_mut().zip(sl.probe.iter_mut()) {
                        let u = q[0].run(v);
                        let y = q[1].run(u);
                        *p += k_probe * (y * y - *p);
                    }
                    sl.depth += k_depth * (target - sl.depth);
                    if j % 16 == 0 {
                        // Notches in series, each with an equal share of the depth.
                        sl.cut[0].set(f, sl.depth as f32 / STAGES as f32, x.width * wide, sr);
                        for k in 1..STAGES {
                            sl.cut[k] = Biquad { z: sl.cut[k].z, ..sl.cut[0] };
                        }
                    }
                    let o = &mut self.out[j * 2 + ch];
                    let mut y = *o as f64;
                    for c in sl.cut.iter_mut() {
                        y = c.run(y);
                    }
                    *o = y as f32;
                }
            }
        }
        if listen {
            // What was cut away: the delayed audio before the cuts, minus after.
            for i in 0..buf.len() {
                buf[i] = self.dry[i] - self.out[i];
            }
        } else {
            buf.copy_from_slice(&self.out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48000;

    /// Twelve seconds of quiet noise and a chord in both channels. With `howl`, a tone at 261 Hz rises in the right
    /// channel from 4 s, holds from 6 s and stops at 10 s, with a weaker copy in the left channel.
    fn signal(howl: bool) -> Vec<f32> {
        let mut seed = 2463534242u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 - 0.5
        };
        let n = SR as usize * 12;
        let mut out = Vec::with_capacity(n * 2);
        let tau = 2.0 * std::f32::consts::PI;
        for i in 0..n {
            let t = i as f32 / SR as f32;
            let music = 0.1 * (tau * 110.0 * t).sin() + 0.06 * (tau * 440.0 * t).sin() + 0.05 * (tau * 659.3 * t).sin();
            let env = if (4.0..10.0).contains(&t) { ((t - 4.0) / 2.0).min(1.0) } else { 0.0 };
            let h = if howl { 0.2 * env * (tau * 261.0 * t).sin() } else { 0.0 };
            out.push(music + 0.01 * noise() + 0.12 * h);
            out.push(music + 0.01 * noise() + h);
        }
        out
    }

    fn level_at(x: &[f32], ch: usize, f: f32, from_s: f32, to_s: f32) -> f32 {
        let (a, b) = ((from_s * SR as f32) as usize, (to_s * SR as f32) as usize);
        let (mut re, mut im) = (0f64, 0f64);
        for i in a..b {
            let w = 2.0 * std::f64::consts::PI * f as f64 * i as f64 / SR as f64;
            re += x[i * 2 + ch] as f64 * w.cos();
            im += x[i * 2 + ch] as f64 * w.sin();
        }
        (10.0 * ((re * re + im * im) / ((b - a) as f64).powi(2)).log10()) as f32
    }

    #[test]
    fn finds_a_one_sided_howl_and_leaves_music_alone() {
        let found = detect(&signal(true), SR, &|_| {});
        let howls: Vec<&Howl> = found.list.iter().filter(|h| h.fundamental.asymmetry() >= 11.0 && h.fundamental.max_prom() >= 35.0).collect();
        assert_eq!(howls.len(), 1, "{:?}", found.list.iter().map(|h| (h.fundamental.mean_freq(), h.fundamental.ch)).collect::<Vec<_>>());
        let t = &howls[0].fundamental;
        assert_eq!(t.ch, 1);
        assert!((t.mean_freq() - 261.0).abs() < 1.0, "{}", t.mean_freq());
        let quiet = detect(&signal(false), SR, &|_| {});
        assert!(quiet.list.iter().all(|h| h.fundamental.asymmetry() < 11.0), "the chord is in both channels");
    }

    #[test]
    fn the_bank_only_delays_audio_without_howls() {
        let x = signal(false);
        let mut bank = Bank::new(SR);
        let d = bank.latency();
        let mut out = Vec::new();
        for (k, hop) in x.chunks(2048).enumerate() {
            let mut buf = hop.to_vec();
            bank.process(&[], SR as f32, (k * 1024) as i64, &mut buf, false);
            out.extend(buf);
        }
        assert_eq!(&out[d * 2..], &x[..x.len() - d * 2]);
    }

    #[test]
    fn cuts_the_howl_in_both_channels() {
        let x = signal(true);
        let found = detect(&x, SR, &|_| {});
        let chosen = found.list.iter().filter(|h| h.fundamental.asymmetry() >= 11.0 && h.fundamental.max_prom() >= 35.0);
        let notches = notches(&found, SR, chosen, 1.0);
        let mut bank = Bank::new(SR);
        let d = bank.latency();
        let mut out = Vec::new();
        for (k, hop) in x.chunks(2048).enumerate() {
            let mut buf = hop.to_vec();
            bank.process(&notches, SR as f32, (k * 1024) as i64, &mut buf, false);
            out.extend(buf);
        }
        let y = &out[d * 2..];
        for ch in 0..2 {
            let before = level_at(&x, ch, 261.0, 6.5, 9.5);
            let after = level_at(y, ch, 261.0, 6.5, 9.5);
            assert!(before - after > 20.0, "channel {ch}: {before:.1} dB before, {after:.1} dB after");
        }
        // The chord is untouched.
        let (b, a) = (level_at(&x, 1, 440.0, 6.5, 9.5), level_at(y, 1, 440.0, 6.5, 9.5));
        assert!((b - a).abs() < 0.5, "440 Hz: {b:.1} dB before, {a:.1} dB after");
    }
}
