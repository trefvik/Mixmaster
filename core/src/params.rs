//! The settings the user adjusts, and what the audio chain needs derived from them.
//! The derivation only reads the analysis, never the audio, so it can run every time a knob moves.

use serde::{Deserialize, Serialize};

use crate::analysis::{Analysis, BLOCK_S};

/// Spacing of the loudness curves in the view, in seconds.
pub const LOUD_S: f64 = 1.0;
/// Window of each point on those curves, in 100 ms values: EBU short-term, 3 s.
const LOUD_WIN: usize = 30;
use crate::clicks::{self, Click};
use crate::curves::{self, CurveParams};
use crate::eq::{self, Band, Envelope, Stage};
use crate::howl::{self, Notch};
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
    pub eq_on: bool,
    /// 0–1.5: how much of the EQ's gains is used. Cuts move in from the edge of the spectrum below 1.
    pub eq_amount: f32,
    pub eq: Vec<Band>,
    /// The night's parts are played. The parts themselves belong to the night, not to the settings.
    pub parts_on: bool,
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
    #[serde(alias = "level_on")]
    pub normalize_on: bool,
    /// 0–1: how much of the difference between tracks is evened out.
    #[serde(alias = "level_amount")]
    pub normalize_amount: f32,
    #[serde(alias = "level_window_s")]
    pub normalize_window_s: f32,
    #[serde(alias = "level_max_db")]
    pub normalize_max_db: f32,
    pub loud_on: bool,
    pub target_lufs: f32,
    pub ceiling_db: f32,
    /// Play the original as loud as the processed signal when comparing A/B.
    pub match_ab: bool,
}

impl Params {
    /// What a recording opened for the first time starts with: every module off, so the user turns on what they
    /// want and hears what each one does. The modules show which of them have something to suggest.
    pub fn fresh() -> Self {
        Self {
            balance_on: false,
            eq_on: false,
            parts_on: false,
            click_on: false,
            howl_on: false,
            normalize_on: false,
            loud_on: false,
            ..Self::default()
        }
    }
}

impl Default for Params {
    fn default() -> Self {
        Self {
            balance_on: true,
            balance_amount: 1.0,
            phase_on: true,
            smooth_s: 45.0,
            max_db: 15.0,
            eq_on: true,
            eq_amount: 1.0,
            eq: vec![Band::low_cut(20.0, 24)],
            parts_on: true,
            click_on: true,
            click_amount: 0.5,
            click_max_ms: 1.0,
            click_listen: false,
            howl_on: true,
            howl_amount: 1.0,
            howl_sensitivity: 0.5,
            howl_listen: false,
            howl_off: Vec::new(),
            normalize_on: false,
            normalize_amount: 0.5,
            normalize_window_s: 40.0,
            normalize_max_db: 6.0,
            loud_on: true,
            target_lufs: -14.0,
            ceiling_db: -1.0,
            match_ab: true,
        }
    }
}

/// A stretch of the recording with its own gain and EQ, which fade in over `rise` seconds from `start` and out
/// over `fall` seconds to `end`. Parts may overlap; where they do, both apply.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Part {
    pub id: u64,
    pub start: f64,
    pub end: f64,
    pub rise: f64,
    pub fall: f64,
    pub db: f32,
    pub eq: Vec<Band>,
}

impl Default for Part {
    fn default() -> Self {
        Part { id: 0, start: 0.0, end: 0.0, rise: 10.0, fall: 10.0, db: 0.0, eq: Vec::new() }
    }
}

impl Part {
    /// The ramps in frames, kept inside the part and from crossing each other.
    pub fn envelope(&self, sr: f64) -> Envelope {
        let (start, end) = (self.start.max(0.0), self.end.max(self.start.max(0.0)));
        let len = end - start;
        let (mut rise, mut fall) = (self.rise.max(0.0), self.fall.max(0.0));
        if rise + fall > len && rise + fall > 0.0 {
            let k = len / (rise + fall);
            rise *= k;
            fall *= k;
        }
        let f = |t: f64| (t * sr).round() as i64;
        Envelope { start: f(start), rise: f(start + rise), fall: f(end - fall), end: f(end) }
    }

    /// 0 to 1 at `t` seconds.
    pub fn at(&self, t: f64, sr: f64) -> f32 {
        self.envelope(sr).at((t * sr).round() as i64)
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
    /// The EQ of the settings and of the parts, as the chain plays it. Empty when there is nothing to do.
    pub eq: Vec<Stage>,
    /// The clicks to repair, sorted by frame. Empty when the module is off.
    pub clicks: Vec<Click>,
    /// Feed the chain with what the repair removes instead of the repaired audio.
    pub click_listen: bool,
    /// Cuts that follow each chosen feedback howl. Empty when the module is off.
    pub notches: Vec<Notch>,
    pub howl_listen: bool,
    /// Normalising, parts and static gain, in dB per 100 ms.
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
    /// Short-term loudness (3 s window) every LOUD_S seconds, so the curves hold their shape when zoomed in.
    pub loud_before: Vec<f32>,
    pub loud_after: Vec<f32>,
    /// Per 5 s block.
    pub normalize_gain: Vec<f32>,
    /// What the parts add, in dB per 5 s block.
    pub parts_gain: Vec<f32>,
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
    /// When the clicks and howls the modules would take at their settings happen, also while the modules are off.
    #[serde(skip)]
    pub found_click_times: Vec<f32>,
    #[serde(skip)]
    pub found_howl_starts: Vec<f32>,
    /// How many there are of them in the whole night, each counted with the settings heard where it happens.
    pub found_clicks: usize,
    pub found_howls: usize,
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

/// The EQ's mean power gain over each third-octave band, for predicting loudness.
fn band_power(bands: &[Band], centers: &[f32]) -> Vec<f64> {
    centers
        .iter()
        .map(|&fc| {
            let k = 9;
            (0..k)
                .map(|i| {
                    let f = fc as f64 * 2f64.powf((i as f64 / (k - 1) as f64 - 0.5) / 3.0);
                    10f64.powf(eq::db_at(bands, f) / 10.0)
                })
                .sum::<f64>()
                / k as f64
        })
        .collect()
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

pub fn derive(a: &Analysis, p: &Params, parts: &[Part], bypass: bool) -> Derived {
    derive_span(a, p, parts, bypass, None)
}

/// As `derive`, with loudness measured and evened out only within `span`, and fades at its edges. The tables still
/// cover the whole recording, so the chain reads them by the same position.
pub fn derive_span(a: &Analysis, p: &Params, parts: &[Part], bypass: bool, span: Option<&Span>) -> Derived {
    let (blocks, bands) = (a.blocks, a.bands());
    let cp = CurveParams { smooth_s: p.smooth_s, max_db: p.max_db, ..Default::default() };
    let c = curves::compute(a, &cp);
    let amount = if p.balance_on { p.balance_amount.clamp(0.0, 1.0) } else { 0.0 };
    let sr = a.sr as f64;
    // The EQ at its amount, and the parts that do something.
    let eq_bands: Vec<Band> = if p.eq_on { p.eq.iter().filter(|b| b.on).map(|b| b.scaled(p.eq_amount)).collect() } else { Vec::new() };
    let parts: Vec<&Part> = if p.parts_on {
        parts.iter().filter(|x| x.end > x.start && (x.db.abs() > 1e-4 || x.eq.iter().any(|b| b.active()))).collect()
    } else {
        Vec::new()
    };
    // What the click and howl modules would take at their settings, also while they are off. A module that is off
    // with something to take shows that it has a suggestion.
    let th = click_threshold(p.click_amount);
    let max_len = (p.click_max_ms.max(0.0) / 1000.0 * a.sr as f32).round() as u16;
    let click_found: Vec<Click> = a.clicks.iter().filter(|c| c.strength() >= th && c.len <= max_len.max(1)).copied().collect();
    let (min_prom, min_asym) = howl_thresholds(p.howl_sensitivity);
    let howl_found: Vec<&howl::Howl> =
        a.howls.list.iter().filter(|h| h.fundamental.max_prom() >= min_prom && h.fundamental.asymmetry() >= min_asym).collect();
    let found_click_times: Vec<f32> = click_found.iter().map(|c| (c.frame as f64 / sr) as f32).collect();
    let found_howl_starts: Vec<f32> = howl_found
        .iter()
        .filter(|h| !p.howl_off.contains(&h.id()))
        .map(|h| h.fundamental.start as f32 * a.howls.hop_s)
        .collect();
    let click_list: Vec<Click> = if p.click_on { click_found } else { Vec::new() };
    let chosen: Vec<&howl::Howl> = if p.howl_on { howl_found } else { Vec::new() };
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

    // Expected change in K-weighted power per block after balance and EQ, and then from the parts' EQ, which
    // comes after normalising: normalising must not undo what a part is there to do.
    let kw: Vec<f64> = a.centers.iter().map(|&f| loudness::k_power(f as f64, sr)).collect();
    let ep = band_power(&eq_bands, &a.centers);
    let part_eq: Vec<Vec<f64>> =
        parts.iter().map(|x| a.centers.iter().map(|&f| eq::db_at(&x.eq, f as f64)).collect()).collect();
    let (delta, part_delta): (Vec<f64>, Vec<f64>) = (0..blocks)
        .map(|t| {
            let tc = (t as f64 + 0.5) * BLOCK_S;
            let es: Vec<f32> = parts.iter().map(|x| x.at(tc, sr)).collect();
            let (mut num, mut den, mut with_parts) = (0f64, 0f64, 0f64);
            for b in 0..bands {
                let pdb: f64 = es.iter().zip(&part_eq).map(|(e, d)| *e as f64 * d[b]).sum();
                for ch in 0..2 {
                    let pw = a.pw_at(t, b, ch) as f64 * kw[b];
                    let gdb = c.g[(t * bands + b) * 2 + ch] as f64 * amount as f64;
                    let v = pw * 10f64.powf(gdb / 10.0) * ep[b];
                    den += pw;
                    num += v;
                    with_parts += v * 10f64.powf(pdb / 10.0);
                }
            }
            if den > 0.0 && num > 0.0 { (num / den, with_parts / num) } else { (1.0, 1.0) }
        })
        .unzip();

    let per_block = (BLOCK_S * 10.0) as usize; // 100 ms values per block
    let n = a.ms100.len();
    let before: Vec<f64> = loudness::sum_power(&a.ms100);
    let block_factor = |v: &[f64], i: usize| -> f64 {
        let x = (i as f64 + 0.5) / per_block as f64 - 0.5;
        let x = x.clamp(0.0, (blocks - 1) as f64);
        let t0 = (x.floor() as usize).min(blocks.saturating_sub(2));
        let t1 = (t0 + 1).min(blocks - 1);
        let f = x - t0 as f64;
        v[t0] * (1.0 - f) + v[t1] * f
    };
    let after_bal: Vec<f64> = (0..n).map(|i| before[i] * block_factor(&delta, i)).collect();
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

    // Normalising: slow loudness against integrated loudness, clamped and scaled by amount.
    let mut lev = vec![0f32; n];
    if p.normalize_on && p.normalize_amount > 0.0 && n > 0 {
        let w = ((p.normalize_window_s.clamp(5.0, 300.0) * 10.0) as usize).max(10);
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
                        .clamp(-p.normalize_max_db as f64, p.normalize_max_db as f64)
                }
            })
            .collect();
        let smooth = sliding_mean(&raw, 30);
        for i in 0..n {
            lev[i] = (smooth[i] * p.normalize_amount.clamp(0.0, 1.0) as f64) as f32;
        }
    }
    // The parts' gain per 100 ms, after normalising.
    let mut pg = vec![0f32; n];
    for x in &parts {
        let env = x.envelope(sr);
        let (k0, k1) = (((env.start as f64 / sr) * 10.0).floor().max(0.0) as usize, (((env.end as f64 / sr) * 10.0).ceil() as usize + 1).min(n));
        for (i, v) in pg.iter_mut().enumerate().take(k1).skip(k0) {
            *v += x.db * env.at((((i as f64) + 0.5) / 10.0 * sr) as i64);
        }
    }
    let after_lev: Vec<f64> = (0..n)
        .map(|i| after_bal[i] * 10f64.powf((lev[i] + pg[i]) as f64 / 10.0) * block_factor(&part_delta, i))
        .collect();
    let i_lev = loudness::integrated(&after_lev[i0..i1]);
    let static_gain = if p.loud_on { p.target_lufs as f64 - i_lev } else { 0.0 };
    let predicted = i_lev + static_gain;

    let short_term = |v: &[f64], gain_db: f64| -> Vec<f32> {
        let mut sum = vec![0f64; v.len() + 1];
        for (i, x) in v.iter().enumerate() {
            sum[i + 1] = sum[i] + x;
        }
        let per = (LOUD_S * 10.0) as usize;
        (0..n.div_ceil(per))
            .map(|k| {
                let c = k * per + per / 2;
                let (a, b) = (c.saturating_sub(LOUD_WIN / 2), (c + LOUD_WIN / 2).min(n));
                if b <= a { -70.0 } else { lufs((sum[b] - sum[a]) / (b - a) as f64) + gain_db as f32 }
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
        loud_before: short_term(&before, 0.0),
        loud_after: short_term(&after_lev, static_gain),
        normalize_gain: (0..blocks)
            .map(|t| {
                let s = &lev[(t * per_block).min(n)..((t + 1) * per_block).min(n)];
                if s.is_empty() { 0.0 } else { s.iter().sum::<f32>() / s.len() as f32 }
            })
            .collect(),
        parts_gain: (0..blocks)
            .map(|t| {
                let s = &pg[(t * per_block).min(n)..((t + 1) * per_block).min(n)];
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
        found_click_times,
        found_howl_starts,
        found_clicks: 0,
        found_howls: 0,
    };

    if bypass {
        // A: the original, optionally lifted to the same loudness as B and protected by the same limiter.
        let match_gain = if p.match_ab { (predicted - i_orig) as f32 } else { 0.0 };
        return Derived {
            blocks,
            bands,
            g: Vec::new(),
            ph: Vec::new(),
            eq: Vec::new(),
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
    let mut stages: Vec<Stage> = eq_bands.iter().filter(|b| b.active()).map(|b| Stage { band: b.clone(), env: None }).collect();
    for x in &parts {
        let env = x.envelope(sr);
        stages.extend(x.eq.iter().filter(|b| b.active()).map(|b| Stage { band: b.clone(), env: Some(env) }));
    }
    Derived {
        blocks,
        bands,
        g,
        ph,
        eq: stages,
        click_listen: p.click_listen && !click_list.is_empty(),
        clicks: click_list,
        howl_listen: p.howl_listen && !notches.is_empty(),
        notches,
        gain_db: lev.iter().zip(&pg).map(|(v, q)| v + q + static_gain as f32).collect(),
        limiter_on: p.loud_on,
        ceiling: 10f32.powf(p.ceiling_db / 20.0),
        fade,
        view,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcm::Pcm;

    /// The loudness curves have a point every second, follow a step in level within the short-term window, and the
    /// after curve carries a part's gain.
    #[test]
    fn loudness_curves_hold_their_shape_close_up() {
        let sr = 48_000u32;
        let dir = std::env::temp_dir().join(format!("mixmaster-test-curves-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("pcm.f32");
        let mut rng = 0x1234_5678u32;
        let mut noise = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            (rng >> 8) as f32 / 16_777_216.0 - 0.5
        };
        // 30 s of noise, 12 dB louder from 15 s.
        let frames = sr as usize * 30;
        let samples: Vec<f32> = (0..frames * 2).map(|i| noise() * if i / 2 < frames / 2 { 0.05 } else { 0.2 }).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|v| v.to_ne_bytes()).collect();
        std::fs::write(&cache, bytes).unwrap();
        let pcm = Pcm::open(&cache, sr).unwrap();
        let a = crate::analysis::analyse(&pcm, &|_| {}).unwrap();
        let p = Params { balance_on: false, eq_on: false, click_on: false, howl_on: false, normalize_on: false, loud_on: false, ..Params::default() };
        let part = Part { id: 1, start: 20.0, end: 30.0, rise: 0.0, fall: 0.0, db: 6.0, ..Part::default() };
        let v = derive(&a, &p, &[part], false).view;
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(v.loud_before.len(), 30);
        let (quiet, loud) = (v.loud_before[5], v.loud_before[10 + 15]);
        assert!((loud - quiet - 12.0).abs() < 0.5, "step {quiet} → {loud}");
        // Seconds away from the step, the curve has settled on either side; on it, it is between.
        assert!((v.loud_before[12] - quiet).abs() < 0.3 && (v.loud_before[17] - loud).abs() < 0.3);
        assert!(v.loud_before[15] > quiet + 3.0 && v.loud_before[15] < loud - 0.5);
        assert!((v.loud_after[25] - v.loud_before[25] - 6.0).abs() < 0.2);
        assert!((v.loud_after[10] - v.loud_before[10]).abs() < 0.05);
    }
}
