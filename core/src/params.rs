//! The settings the user adjusts, and what the audio chain needs derived from them.
//! The derivation only reads the analysis, never the audio, so it can run every time a knob moves.

use serde::{Deserialize, Serialize};

use crate::analysis::{Analysis, BLOCK_S};
use crate::clicks::{self, Click};
use crate::howl::{self, Notch};
use crate::curves::{self, CurveParams};
use crate::loudness;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Params {
    pub balance_on: bool,
    /// 0–1: how much of the measured channel difference is corrected.
    pub balance_amount: f32,
    pub phase_on: bool,
    pub smooth_s: f32,
    pub max_db: f32,
    pub rumble_on: bool,
    pub rumble_hz: f32,
    pub click_on: bool,
    /// 0–1: how sure the detector must be, by the strength of each click relative to the audio around it.
    /// 0 takes only the plainest clicks, 1 takes everything the analysis kept.
    pub click_amount: f32,
    /// Wider events are left alone. Repair of wide gaps is rough, and wide events are more often music.
    pub click_max_ms: f32,
    /// Play only what the click repair takes away.
    pub click_listen: bool,
    pub howl_on: bool,
    /// 0–1: how much of each howl's height above the music is cut away. At 1 it is cut down to the music.
    pub howl_amount: f32,
    /// 0–1: how sure the detector must be. Higher takes tones that stand out less and are less one-sided.
    pub howl_sensitivity: f32,
    /// Play only what the howl cuts take away.
    pub howl_listen: bool,
    /// Howls the user has switched off, by `Howl::id`.
    pub howl_off: Vec<u64>,
    pub level_on: bool,
    /// 0–1: how much of the difference between tracks is evened out.
    pub level_amount: f32,
    pub level_window_s: f32,
    pub level_max_db: f32,
    pub loud_on: bool,
    pub target_lufs: f32,
    pub ceiling_db: f32,
    /// Play the original as loud as the processed signal when comparing A/B.
    pub match_ab: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            balance_on: true,
            balance_amount: 1.0,
            phase_on: true,
            smooth_s: 45.0,
            max_db: 15.0,
            rumble_on: true,
            rumble_hz: 20.0,
            click_on: true,
            click_amount: 0.5,
            click_max_ms: 1.0,
            click_listen: false,
            howl_on: true,
            howl_amount: 1.0,
            howl_sensitivity: 0.5,
            howl_listen: false,
            howl_off: Vec::new(),
            level_on: false,
            level_amount: 0.5,
            level_window_s: 40.0,
            level_max_db: 6.0,
            loud_on: true,
            target_lufs: -14.0,
            ceiling_db: -1.0,
            match_ab: true,
        }
    }
}

/// What the audio chain uses. The tables are already scaled by amount.
pub struct Derived {
    pub blocks: usize,
    pub bands: usize,
    /// Level correction in dB, [block][band][channel]. Empty when balance is off.
    pub g: Vec<f32>,
    /// Phase correction in radians, same shape. Empty when phase is off.
    pub ph: Vec<f32>,
    /// 0 means off.
    pub rumble_hz: f32,
    /// The clicks to repair, sorted by frame. Empty when the module is off.
    pub clicks: Vec<Click>,
    /// Feed the chain with what the repair removes instead of the repaired audio.
    pub click_listen: bool,
    /// Cuts that follow each chosen feedback howl. Empty when the module is off.
    pub notches: Vec<Notch>,
    pub howl_listen: bool,
    /// Level evening plus static gain, in dB per 100 ms.
    pub gain_db: Vec<f32>,
    pub limiter_on: bool,
    pub ceiling: f32,
    /// Fade in and out at the edges of a set. None for the whole recording.
    pub fade: Option<Fade>,
    pub view: View,
}

/// A part of the recording measured and faded on its own: one set of a night. In frames and seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
    pub fade_in_s: f32,
    pub fade_out_s: f32,
}

/// Fades at the edges of a set, in frames. Applied where the gain is, so playback and export fade alike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    pub start: i64,
    pub end: i64,
    pub fade_in: i64,
    pub fade_out: i64,
}

impl Fade {
    /// Gain at `frame`: an S-curve from 0 at the first frame of the set and down to 0 at the last. 1 outside the set,
    /// where another part of the night is playing.
    pub fn gain(&self, frame: i64) -> f32 {
        if frame < self.start || frame >= self.end {
            return 1.0;
        }
        let s = |x: f32| 0.5 - 0.5 * (std::f32::consts::PI * x.clamp(0.0, 1.0)).cos();
        let mut g = 1.0;
        if self.fade_in > 0 && frame - self.start < self.fade_in {
            g *= s((frame - self.start) as f32 / self.fade_in as f32);
        }
        if self.fade_out > 0 && self.end - 1 - frame < self.fade_out {
            g *= s((self.end - 1 - frame) as f32 / self.fade_out as f32);
        }
        g
    }
}

/// Numbers for the UI.
#[derive(Clone, Serialize, Default)]
pub struct View {
    pub static_gain_db: f32,
    pub predicted_lufs: f32,
    pub original_lufs: f32,
    /// Per 5 s block.
    pub loud_before: Vec<f32>,
    pub loud_after: Vec<f32>,
    pub level_gain: Vec<f32>,
    pub bass_before: Vec<f32>,
    pub bass_after: Vec<f32>,
    pub mid_before: Vec<f32>,
    pub mid_after: Vec<f32>,
    /// Repaired clicks per 5 s block, and in total.
    pub clicks: Vec<u32>,
    pub click_count: usize,
    /// When each repaired click happens, in seconds, and in which channel (0 left, 1 right). For the record
    /// display, which marks each click where the stylus was.
    pub click_times: Vec<f32>,
    pub click_ch: Vec<u8>,
    /// The howls found at the current sensitivity, also those switched off: start and end in seconds, channel and
    /// frequency.
    pub howls: Vec<HowlView>,
}

#[derive(Clone, Serialize, Default)]
pub struct HowlView {
    pub id: u64,
    pub start: f32,
    pub end: f32,
    pub ch: u8,
    pub hz: f32,
    pub off: bool,
}

/// The weakest howl taken at a given sensitivity: how far above the spectrum around it the tone must stand, and
/// how much louder it must be in one channel than in the other, both in dB.
pub fn howl_thresholds(sensitivity: f32) -> (f32, f32) {
    let s = sensitivity.clamp(0.0, 1.0);
    (45.0 - 20.0 * s, 16.0 - 10.0 * s)
}

fn lufs(p: f64) -> f32 {
    (-0.691 + 10.0 * p.max(1e-20).log10()) as f32
}

fn rumble_power(f: f32, hz: f32) -> f64 {
    if hz <= 0.0 {
        1.0
    } else {
        1.0 / (1.0 + (hz as f64 / f.max(1e-3) as f64).powi(8))
    }
}

/// Moving average over `w` values, centred, with a shorter window at the edges.
fn sliding_mean(v: &[f64], w: usize) -> Vec<f64> {
    let n = v.len();
    let mut pre = vec![0f64; n + 1];
    for i in 0..n {
        pre[i + 1] = pre[i] + v[i];
    }
    let half = w / 2;
    (0..n)
        .map(|i| {
            let a = i.saturating_sub(half);
            let b = (i + half + 1).min(n);
            (pre[b] - pre[a]) / (b - a) as f64
        })
        .collect()
}

/// The lowest detector score repaired at a given amount: 128 at 0, down to the analysis floor at 1.
pub fn click_threshold(amount: f32) -> f32 {
    128.0 * (clicks::MIN_SCORE / 128.0).powf(amount.clamp(0.0, 1.0))
}

pub fn derive(a: &Analysis, p: &Params, bypass: bool) -> Derived {
    derive_span(a, p, bypass, None)
}

/// As `derive`, with loudness measured and evened out only within `span`, and fades at its edges. The tables still
/// cover the whole recording, so the chain reads them by the same position.
pub fn derive_span(a: &Analysis, p: &Params, bypass: bool, span: Option<&Span>) -> Derived {
    let (blocks, bands) = (a.blocks, a.bands());
    let cp = CurveParams { smooth_s: p.smooth_s, max_db: p.max_db, ..Default::default() };
    let c = curves::compute(a, &cp);
    let amount = if p.balance_on { p.balance_amount.clamp(0.0, 1.0) } else { 0.0 };
    let rumble_hz = if p.rumble_on { p.rumble_hz } else { 0.0 };
    let sr = a.sr as f64;
    let click_list: Vec<Click> = if p.click_on {
        let th = click_threshold(p.click_amount);
        let max_len = (p.click_max_ms.max(0.0) / 1000.0 * a.sr as f32).round() as u16;
        a.clicks.iter().filter(|c| c.strength() >= th && c.len <= max_len.max(1)).copied().collect()
    } else {
        Vec::new()
    };
    let (min_prom, min_asym) = howl_thresholds(p.howl_sensitivity);
    let chosen: Vec<&howl::Howl> = if p.howl_on {
        a.howls.list.iter().filter(|h| h.fundamental.max_prom() >= min_prom && h.fundamental.asymmetry() >= min_asym).collect()
    } else {
        Vec::new()
    };
    let notches = howl::notches(&a.howls, a.sr, chosen.iter().copied().filter(|h| !p.howl_off.contains(&h.id())), p.howl_amount);
    let howl_view: Vec<HowlView> = chosen
        .iter()
        .map(|h| {
            let t = &h.fundamental;
            HowlView {
                id: h.id(),
                start: t.start as f32 * a.howls.hop_s,
                end: t.end() as f32 * a.howls.hop_s,
                ch: t.ch,
                hz: t.mean_freq(),
                off: p.howl_off.contains(&h.id()),
            }
        })
        .collect();
    let mut click_blocks = vec![0u32; blocks];
    let blk = (BLOCK_S * sr) as u64;
    for c in &click_list {
        if let Some(v) = click_blocks.get_mut((c.frame / blk.max(1)) as usize) {
            *v += 1;
        }
    }

    // Expected change in K-weighted power per block after balance and rumble filter.
    let kw: Vec<f64> = a.centers.iter().map(|&f| loudness::k_power(f as f64, sr)).collect();
    let rp: Vec<f64> = a.centers.iter().map(|&f| rumble_power(f, rumble_hz)).collect();
    let delta: Vec<f64> = (0..blocks)
        .map(|t| {
            let (mut num, mut den) = (0f64, 0f64);
            for b in 0..bands {
                for ch in 0..2 {
                    let pw = a.pw_at(t, b, ch) as f64 * kw[b];
                    let gdb = c.g[(t * bands + b) * 2 + ch] as f64 * amount as f64;
                    den += pw;
                    num += pw * 10f64.powf(gdb / 10.0) * rp[b];
                }
            }
            if den > 0.0 { num / den } else { 1.0 }
        })
        .collect();

    let per_block = (BLOCK_S * 10.0) as usize; // 100 ms values per block
    let n = a.ms100.len();
    let before: Vec<f64> = loudness::sum_power(&a.ms100);
    let block_factor = |i: usize| -> f64 {
        let x = (i as f64 + 0.5) / per_block as f64 - 0.5;
        let x = x.clamp(0.0, (blocks - 1) as f64);
        let t0 = (x.floor() as usize).min(blocks.saturating_sub(2));
        let t1 = (t0 + 1).min(blocks - 1);
        let f = x - t0 as f64;
        delta[t0] * (1.0 - f) + delta[t1] * f
    };
    let after_bal: Vec<f64> = (0..n).map(|i| before[i] * block_factor(i)).collect();
    // The 100 ms values the loudness is measured over.
    let (i0, i1) = match span {
        Some(s) => {
            let per = sr / 10.0;
            let i0 = ((s.start as f64 / per).floor() as usize).min(n);
            let i1 = ((s.end as f64 / per).ceil() as usize).clamp(i0, n);
            (i0, i1)
        }
        None => (0, n),
    };
    let i_orig = loudness::integrated(&before[i0..i1]);
    let i_bal = loudness::integrated(&after_bal[i0..i1]);

    // Level evening: slow loudness against integrated loudness, clamped and scaled by amount.
    let mut lev = vec![0f32; n];
    if p.level_on && p.level_amount > 0.0 && n > 0 {
        let w = ((p.level_window_s.clamp(5.0, 300.0) * 10.0) as usize).max(10);
        let gate = 10f64.powf((i_bal + 0.691 - 20.0) / 10.0);
        let gated: Vec<f64> = after_bal.iter().map(|&v| if v > gate { v } else { 0.0 }).collect();
        let count: Vec<f64> = after_bal.iter().map(|&v| if v > gate { 1.0 } else { 0.0 }).collect();
        let (ms, mc) = (sliding_mean(&gated, w), sliding_mean(&count, w));
        let raw: Vec<f64> = (0..n)
            .map(|i| {
                if mc[i] < 0.05 {
                    0.0
                } else {
                    (i_bal - (-0.691 + 10.0 * (ms[i] / mc[i]).max(1e-20).log10()))
                        .clamp(-p.level_max_db as f64, p.level_max_db as f64)
                }
            })
            .collect();
        let smooth = sliding_mean(&raw, 30);
        for i in 0..n {
            lev[i] = (smooth[i] * p.level_amount.clamp(0.0, 1.0) as f64) as f32;
        }
    }
    let after_lev: Vec<f64> = (0..n).map(|i| after_bal[i] * 10f64.powf(lev[i] as f64 / 10.0)).collect();
    let i_lev = loudness::integrated(&after_lev[i0..i1]);
    let static_gain = if p.loud_on { p.target_lufs as f64 - i_lev } else { 0.0 };
    let predicted = i_lev + static_gain;

    let blockwise = |v: &[f64], gain_db: f64| -> Vec<f32> {
        (0..blocks)
            .map(|t| {
                let s = &v[(t * per_block).min(n)..((t + 1) * per_block).min(n)];
                if s.is_empty() { -70.0 } else { lufs(s.iter().sum::<f64>() / s.len() as f64) + gain_db as f32 }
            })
            .collect()
    };
    let fade = span.map(|s| Fade {
        start: s.start as i64,
        end: s.end as i64,
        fade_in: (s.fade_in_s.max(0.0) as f64 * sr) as i64,
        fade_out: (s.fade_out_s.max(0.0) as f64 * sr) as i64,
    });
    let bass_before = curves::band_mean(&c, &a.centers, 30.0, 125.0);
    let mid_before = curves::band_mean(&c, &a.centers, 200.0, 2000.0);
    let view = View {
        static_gain_db: static_gain as f32,
        predicted_lufs: predicted as f32,
        original_lufs: i_orig as f32,
        loud_before: blockwise(&before, 0.0),
        loud_after: blockwise(&after_lev, static_gain),
        level_gain: (0..blocks)
            .map(|t| {
                let s = &lev[(t * per_block).min(n)..((t + 1) * per_block).min(n)];
                if s.is_empty() { 0.0 } else { s.iter().sum::<f32>() / s.len() as f32 }
            })
            .collect(),
        bass_after: bass_before.iter().map(|v| v * (1.0 - amount)).collect(),
        mid_after: mid_before.iter().map(|v| v * (1.0 - amount)).collect(),
        bass_before,
        mid_before,
        click_count: click_list.len(),
        clicks: click_blocks,
        click_times: click_list.iter().map(|c| (c.frame as f64 / sr) as f32).collect(),
        click_ch: click_list.iter().map(|c| c.ch).collect(),
        howls: howl_view,
    };

    if bypass {
        // A: the original, optionally lifted to the same loudness as B and protected by the same limiter.
        let match_gain = if p.match_ab { (predicted - i_orig) as f32 } else { 0.0 };
        return Derived {
            blocks,
            bands,
            g: Vec::new(),
            ph: Vec::new(),
            rumble_hz: 0.0,
            clicks: Vec::new(),
            click_listen: false,
            notches: Vec::new(),
            howl_listen: false,
            gain_db: vec![match_gain; n.max(1)],
            limiter_on: p.match_ab && match_gain > 0.0,
            ceiling: 10f32.powf(p.ceiling_db / 20.0),
            fade,
            view,
        };
    }

    let g = if amount > 0.0 { c.g.iter().map(|v| v * amount).collect() } else { Vec::new() };
    let ph = if amount > 0.0 && p.phase_on { c.ph.iter().map(|v| v * amount).collect() } else { Vec::new() };
    Derived {
        blocks,
        bands,
        g,
        ph,
        rumble_hz,
        click_listen: p.click_listen && !click_list.is_empty(),
        clicks: click_list,
        howl_listen: p.howl_listen && !notches.is_empty(),
        notches,
        gain_db: lev.iter().map(|v| v + static_gain as f32).collect(),
        limiter_on: p.loud_on,
        ceiling: 10f32.powf(p.ceiling_db / 20.0),
        fade,
        view,
    }
}
