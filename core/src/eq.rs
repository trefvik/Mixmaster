//! The equaliser: bands with the shapes of analog filters, and the digital filters that play them.
//!
//! Each band is defined by its analog prototype, which is also what the UI draws. The digital filters match it:
//! poles by impulse invariance, and zeros chosen so the magnitude equals the analog one at DC, at Nyquist and at
//! the band's own frequency (M. Vicanek, "Matched Second Order Digital Filters", 2016). Unlike the usual bilinear
//! designs, this keeps bells and shelves near the top of the spectrum the shape they should be, rather than
//! squeezed towards Nyquist. The filters run in the time domain with minimum phase, so nothing rings before a
//! transient and nothing is delayed.
//!
//! Parts of the recording fade their bands in and out. A band at strength `e` has its gain scaled by `e`, and a
//! cut slides in from the edge of the spectrum, so a part's EQ arrives as smoothly as its gain.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Bell,
    LowShelf,
    HighShelf,
    LowCut,
    HighCut,
}

impl Shape {
    pub fn is_cut(self) -> bool {
        matches!(self, Shape::LowCut | Shape::HighCut)
    }
}

/// One band. `db` is unused by cuts, and `slope` (dB per octave, 6 to 48) only by cuts.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Band {
    pub shape: Shape,
    pub hz: f32,
    pub db: f32,
    pub q: f32,
    pub slope: u8,
    pub on: bool,
}

impl Default for Band {
    fn default() -> Self {
        Band { shape: Shape::Bell, hz: 1000.0, db: 0.0, q: 1.0, slope: 24, on: true }
    }
}

/// Cuts slide in from here at strength 0.
const LOW_EDGE: f64 = 10.0;
const HIGH_EDGE: f64 = 30000.0;

impl Band {
    pub fn low_cut(hz: f32, slope: u8) -> Band {
        Band { shape: Shape::LowCut, hz, db: 0.0, q: 0.71, slope, on: true }
    }

    /// The band at strength `e`, 0 to about 1.5: gain scaled by `e`, cuts moved in from the edge of the spectrum.
    /// A cut does not go past its own frequency.
    pub fn scaled(&self, e: f32) -> Band {
        let mut b = self.clone();
        let e = e.max(0.0) as f64;
        match self.shape {
            Shape::LowCut => b.hz = (LOW_EDGE.ln() + e.min(1.0) * ((self.hz as f64).max(LOW_EDGE).ln() - LOW_EDGE.ln())).exp() as f32,
            Shape::HighCut => {
                b.hz = (HIGH_EDGE.ln() + e.min(1.0) * ((self.hz as f64).min(HIGH_EDGE).ln() - HIGH_EDGE.ln())).exp() as f32
            }
            _ => b.db = (self.db as f64 * e) as f32,
        }
        b
    }

    /// Does the band change anything?
    pub fn active(&self) -> bool {
        self.on && self.hz > 0.0 && (self.shape.is_cut() || self.db.abs() > 1e-4)
    }

    fn slope_order(&self) -> usize {
        (self.slope.clamp(6, 48) as usize / 6).max(1)
    }

    /// The analog prototype as second-order sections in s normalised to the band's frequency, each as
    /// (numerator, denominator) with coefficients for s², s and 1. First-order sections have 0 for s².
    fn prototype(&self) -> Vec<([f64; 3], [f64; 3])> {
        let q = (self.q as f64).clamp(0.05, 40.0);
        let a = 10f64.powf(self.db as f64 / 40.0);
        let sa = a.sqrt();
        match self.shape {
            Shape::Bell => vec![([1.0, a / q, 1.0], [1.0, 1.0 / (a * q), 1.0])],
            Shape::LowShelf => vec![([a, a * sa / q, a * a], [a, sa / q, 1.0])],
            Shape::HighShelf => vec![([a * a, a * sa / q, a], [1.0, sa / q, a])],
            Shape::LowCut | Shape::HighCut => {
                let n = self.slope_order();
                let high_pass = self.shape == Shape::LowCut;
                let mut out = Vec::new();
                // Butterworth: pairs of poles with these Qs, and one real pole when the order is odd.
                for k in 0..n / 2 {
                    let qk = 1.0 / (2.0 * ((2 * k + 1) as f64 * std::f64::consts::PI / (2 * n) as f64).sin());
                    let num = if high_pass { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
                    out.push((num, [1.0, 1.0 / qk, 1.0]));
                }
                if n % 2 == 1 {
                    let num = if high_pass { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
                    out.push((num, [0.0, 1.0, 1.0]));
                }
                out
            }
        }
    }

    /// The analog response in dB at `f` Hz. This is the curve the UI draws.
    pub fn db_at(&self, f: f64) -> f64 {
        if !self.on {
            return 0.0;
        }
        let w = f / self.hz as f64;
        self.prototype().iter().map(|(n, d)| 10.0 * (mag2(n, w) / mag2(d, w)).max(1e-30).log10()).sum()
    }

    /// The digital filters for sample rate `sr`.
    pub fn sections(&self, sr: f64) -> Vec<Biquad> {
        // Above 0.49 of the sample rate a band would sit on Nyquist. It is held just below.
        let f0 = (self.hz as f64).clamp(1.0, 0.49 * sr);
        let w0 = 2.0 * std::f64::consts::PI * f0 / sr;
        let nyq = sr / 2.0 / f0;
        self.prototype().iter().map(|(n, d)| matched(n, d, w0, nyq)).collect()
    }
}

/// |H(jw)|² of one section with coefficients for s², s and 1.
fn mag2(c: &[f64; 3], w: f64) -> f64 {
    let re = c[2] - c[0] * w * w;
    let im = c[1] * w;
    re * re + im * im
}

/// The total response of a list of bands in dB at `f` Hz.
pub fn db_at(bands: &[Band], f: f64) -> f64 {
    bands.iter().map(|b| b.db_at(f)).sum()
}

/// A second-order section, a0 = 1. Run as transposed direct form II in double precision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Biquad {
    pub b: [f64; 3],
    pub a: [f64; 2],
}

impl Biquad {
    pub const IDENTITY: Biquad = Biquad { b: [1.0, 0.0, 0.0], a: [0.0, 0.0] };

    /// |H(e^jw)|² at `w` radians per sample.
    pub fn mag2(&self, w: f64) -> f64 {
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b[0] + self.b[1] * c1 + self.b[2] * c2;
        let ni = -self.b[1] * s1 - self.b[2] * s2;
        let dr = 1.0 + self.a[0] * c1 + self.a[1] * c2;
        let di = -self.a[0] * s1 - self.a[1] * s2;
        (nr * nr + ni * ni) / (dr * dr + di * di)
    }
}

/// Matched design of one analog section (normalised to w0 radians per sample; `nyq` is Nyquist in units of the
/// band's frequency). A section that cuts is designed as the boost it undoes and turned upside down: its sharp
/// part is then in the poles, where impulse invariance places it exactly.
fn matched(n: &[f64; 3], d: &[f64; 3], w0: f64, nyq: f64) -> Biquad {
    let at = |c: &[f64; 3], w: f64| mag2(c, w);
    let cuts = n[1] < d[1] && n[0] != 0.0 && d[0] != 0.0 && n[2] != 0.0;
    if cuts {
        let up = matched(d, n, w0, nyq);
        let k = up.b[0];
        return Biquad { b: [1.0 / k, up.a[0] / k, up.a[1] / k], a: [up.b[1] / k, up.b[2] / k] };
    }
    let target = |w: f64| at(n, w) / at(d, w);
    if d[0] == 0.0 {
        // First order: d1 s + d0. Pole by impulse invariance, zero fitted to the magnitude.
        let a1 = -(-(d[2] / d[1]) * w0).exp();
        let aa = [(1.0 + a1).powi(2), (1.0 - a1).powi(2), 0.0];
        let bb = fit(&aa, &target, w0, true).unwrap_or([target(0.0) * aa[0], target(nyq) * aa[1], 0.0]);
        let (x, y) = (bb[0].max(0.0).sqrt(), bb[1].max(0.0).sqrt());
        let first = Biquad { b: [(x + y) / 2.0, (x - y) / 2.0, 0.0], a: [a1, 0.0] };
        // A second pole and zero to spare let the fit follow the curve closer to Nyquist.
        return match fit_both(&aa, &bb, &target, w0) {
            Some(better) if error(&better, &target, w0) < error(&first, &target, w0) => better,
            _ => first,
        };
    }
    // Poles: s² + (d1/d2) s + d0/d2, natural frequency wn (in units of w0) and damping zeta.
    let wn = (d[2] / d[0]).sqrt();
    let zeta = (d[1] / d[0]) / (2.0 * wn);
    let wp = wn * w0;
    let r = (-zeta * wp).exp();
    let a1 = if zeta <= 1.0 {
        -2.0 * r * (wp * (1.0 - zeta * zeta).sqrt()).cos()
    } else {
        -2.0 * r * (wp * (zeta * zeta - 1.0).sqrt()).cosh()
    };
    let a2 = (-2.0 * zeta * wp).exp();
    // |A|² and |B|² as A0 φ0 + A1 φ1 + A2 φ2, with φ1 = sin²(w/2), φ0 = 1 − φ1, φ2 = 4 φ0 φ1.
    let aa = [(1.0 + a1 + a2).powi(2), (1.0 - a1 + a2).powi(2), -4.0 * a2];
    let bb = fit(&aa, &target, w0, false).unwrap_or_else(|| three_points(&aa, &target, w0, nyq));
    let first = Biquad { b: factor(&bb), a: [a1, a2] };
    // Then poles and zeros together, starting from there. Kept only if it is a stable filter that matches better.
    match fit_both(&aa, &bb, &target, w0) {
        Some(better) if error(&better, &target, w0) < error(&first, &target, w0) => better,
        _ => first,
    }
}

/// b0, b1, b2 of the minimum-phase polynomial whose squared magnitude is B0 φ0 + B1 φ1 + B2 φ2.
fn factor(bb: &[f64; 3]) -> [f64; 3] {
    let (s0, s1) = (bb[0].max(0.0).sqrt(), bb[1].max(0.0).sqrt());
    let w = (s0 + s1) / 2.0;
    let c0 = (w + (w * w + bb[2]).max(0.0).sqrt()) / 2.0;
    let c2 = if c0 > 0.0 { -bb[2] / (4.0 * c0) } else { 0.0 };
    [c0, (s0 - s1) / 2.0, c2]
}

/// Points where the fit is judged: from about 15 Hz to 0.9 of Nyquist at 44.1 kHz, in units of radians per sample.
fn grid() -> impl Iterator<Item = f64> {
    let (lo, hi) = ((0.002f64).ln(), (0.9 * std::f64::consts::PI).ln());
    (0..=160).map(move |i| (lo + (hi - lo) * i as f64 / 160.0).exp())
}

/// The largest difference in dB from the target where the target is above −24 dB.
fn error(c: &Biquad, target: &dyn Fn(f64) -> f64, w0: f64) -> f64 {
    grid()
        .filter_map(|w| {
            let t = target(w / w0);
            (t > 0.004).then(|| (10.0 * (c.mag2(w) / t).log10()).abs())
        })
        .fold(0.0, f64::max)
}

/// Fits numerator and denominator together (Sanathanan–Koerner: linear least squares, reweighted by the last
/// denominator). The denominator's value at DC is held, which fixes the scale.
fn fit_both(aa0: &[f64; 3], bb0: &[f64; 3], target: &dyn Fn(f64) -> f64, w0: f64) -> Option<Biquad> {
    let pts: Vec<(f64, [f64; 3], f64)> = grid()
        .filter_map(|w| {
            let t = target(w / w0);
            let wt = if t < 0.06 { 0.01 } else { 1.0 };
            (t > 0.0).then(|| (t, phi(w), wt))
        })
        .collect();
    let mut aa = *aa0;
    let mut bb = *bb0;
    for _ in 0..4 {
        // Unknowns: B0 B1 B2 A1 A2. Residual (B·φ − t A·φ) / (t Â·φ), with A0 held.
        let mut m = vec![vec![0f64; 5]; 5];
        let mut v = vec![0f64; 5];
        for (t, p, wt) in &pts {
            let ah = aa[0] * p[0] + aa[1] * p[1] + aa[2] * p[2];
            if ah <= 0.0 {
                return None;
            }
            let s = 1.0 / (t * ah);
            let x = [p[0] * s, p[1] * s, p[2] * s, -t * p[1] * s, -t * p[2] * s];
            let y = t * aa[0] * p[0] * s;
            for r in 0..5 {
                v[r] += wt * x[r] * y;
                for c in 0..5 {
                    m[r][c] += wt * x[r] * x[c];
                }
            }
        }
        let sol = solve_n(m, v)?;
        bb = [sol[0], sol[1], sol[2]];
        aa = [aa[0], sol[3], sol[4]];
    }
    let real = |q: &[f64; 3]| {
        let (s0, s1) = (q[0].max(0.0).sqrt(), q[1].max(0.0).sqrt());
        let w = (s0 + s1) / 2.0;
        q[0] >= 0.0 && q[1] >= 0.0 && w * w + q[2] >= 0.0 && q.iter().all(|x| x.is_finite())
    };
    if !real(&aa) || !real(&bb) {
        return None;
    }
    let a = factor(&aa);
    let b = factor(&bb);
    if a[0] <= 0.0 {
        return None;
    }
    let c = Biquad { b: [b[0] / a[0], b[1] / a[0], b[2] / a[0]], a: [a[1] / a[0], a[2] / a[0]] };
    // Poles clearly inside the unit circle.
    (c.a[1].abs() < 0.999_999 && c.a[0].abs() < 1.0 + c.a[1]).then_some(c)
}

/// Gaussian elimination with partial pivoting.
fn solve_n(mut m: Vec<Vec<f64>>, mut v: Vec<f64>) -> Option<Vec<f64>> {
    let k = v.len();
    for c in 0..k {
        let p = (c..k).max_by(|&a, &b| m[a][c].abs().partial_cmp(&m[b][c].abs()).unwrap())?;
        if m[p][c].abs() < 1e-300 {
            return None;
        }
        m.swap(c, p);
        v.swap(c, p);
        for r in c + 1..k {
            let f = m[r][c] / m[c][c];
            for j in c..k {
                m[r][j] -= f * m[c][j];
            }
            v[r] -= f * v[c];
        }
    }
    let mut x = vec![0f64; k];
    for r in (0..k).rev() {
        let mut s = v[r];
        for j in r + 1..k {
            s -= m[r][j] * x[j];
        }
        x[r] = s / m[r][r];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

fn phi(w: f64) -> [f64; 3] {
    let s = (w / 2.0).sin().powi(2);
    [1.0 - s, s, 4.0 * (1.0 - s) * s]
}

/// The numerator that matches the magnitude exactly at DC, at Nyquist and at the band's frequency.
fn three_points(aa: &[f64; 3], target: &dyn Fn(f64) -> f64, w0: f64, nyq: f64) -> [f64; 3] {
    let den = |p: [f64; 3]| aa[0] * p[0] + aa[1] * p[1] + aa[2] * p[2];
    let b0 = target(0.0) * aa[0];
    let b1 = target(nyq) * aa[1];
    let wm = w0.min(0.9 * std::f64::consts::PI);
    let pm = phi(wm);
    [b0, b1, (target(wm / w0) * den(pm) - b0 * pm[0] - b1 * pm[1]) / pm[2]]
}

/// The numerator that best matches the magnitude in relative terms, from a fraction of the band's frequency up to
/// Nyquist, with the audible range weighted most. A few rounds of reweighting (Lawson) move it from least squares
/// towards the smallest largest error. None when the result could not be a real filter.
fn fit(aa: &[f64; 3], target: &dyn Fn(f64) -> f64, w0: f64, first_order: bool) -> Option<[f64; 3]> {
    let k = if first_order { 2 } else { 3 };
    let pts = 200;
    let (lo, hi) = ((0.002f64).ln(), (std::f64::consts::PI * 0.999).ln());
    let mut rows: Vec<([f64; 3], f64)> = Vec::with_capacity(pts + 1);
    for i in 0..=pts {
        let w = (lo + (hi - lo) * i as f64 / pts as f64).exp();
        let t = target(w / w0);
        let p = phi(w);
        let a = aa[0] * p[0] + aa[1] * p[1] + aa[2] * p[2];
        if t <= 0.0 || a <= 0.0 {
            continue;
        }
        // Deep in a cut a dB says nothing, and above 0.9 of Nyquist little is heard.
        let mut wt = if t < 0.06 { 0.01 } else { 1.0 };
        if w > 0.9 * std::f64::consts::PI {
            wt *= 0.1;
        }
        rows.push(([p[0] / (t * a), p[1] / (t * a), p[2] / (t * a)], wt));
    }
    let mut lw = vec![1f64; rows.len()];
    let mut best: Option<[f64; 3]> = None;
    for _ in 0..ROUNDS {
        let mut m = [[0f64; 3]; 3];
        let mut v = [0f64; 3];
        for ((x, wt), l) in rows.iter().zip(&lw) {
            let wt = wt * l;
            for r in 0..k {
                v[r] += wt * x[r];
                for c in 0..k {
                    m[r][c] += wt * x[r] * x[c];
                }
            }
        }
        let sol = solve(m, v, k)?;
        let out = if first_order { [sol[0], sol[1], 0.0] } else { sol };
        best = Some(out);
        // Lawson: weight each point by how far off it is, so the largest errors shrink.
        let errs: Vec<f64> = rows.iter().map(|(x, _)| (x[0] * out[0] + x[1] * out[1] + x[2] * out[2] - 1.0).abs()).collect();
        let total: f64 = errs.iter().zip(&lw).map(|(e, l)| e * l).sum();
        if total <= 0.0 {
            break;
        }
        // Only the points that count fully take part, or the top octave would pull the rest off.
        for ((l, e), (_, wt)) in lw.iter_mut().zip(&errs).zip(&rows) {
            if *wt >= 1.0 {
                *l *= e / total * rows.len() as f64 + 1e-3;
            }
        }
    }
    let out = best?;
    let (s0, s1) = (out[0].max(0.0).sqrt(), out[1].max(0.0).sqrt());
    let w = (s0 + s1) / 2.0;
    (out[0] >= -1e-12 && out[1] >= -1e-12 && w * w + out[2] >= -1e-12 && out.iter().all(|x| x.is_finite())).then_some(out)
}

const ROUNDS: usize = 1;

/// Gaussian elimination with partial pivoting on the first `k` rows and columns.
fn solve(mut m: [[f64; 3]; 3], mut v: [f64; 3], k: usize) -> Option<[f64; 3]> {
    for c in 0..k {
        let p = (c..k).max_by(|&a, &b| m[a][c].abs().partial_cmp(&m[b][c].abs()).unwrap())?;
        if m[p][c].abs() < 1e-300 {
            return None;
        }
        m.swap(c, p);
        v.swap(c, p);
        for r in c + 1..k {
            let f = m[r][c] / m[c][c];
            for j in c..k {
                m[r][j] -= f * m[c][j];
            }
            v[r] -= f * v[c];
        }
    }
    let mut x = [0f64; 3];
    for r in (0..k).rev() {
        let mut s = v[r];
        for j in r + 1..k {
            s -= m[r][j] * x[j];
        }
        x[r] = s / m[r][r];
    }
    Some(x)
}

/// When a part plays, in frames: up from 0 between `start` and `rise`, full until `fall`, down to 0 at `end`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Envelope {
    pub start: i64,
    pub rise: i64,
    pub fall: i64,
    pub end: i64,
}

impl Envelope {
    /// 0 to 1 at `frame`, with S-shaped ramps.
    pub fn at(&self, frame: i64) -> f32 {
        if frame <= self.start || frame >= self.end {
            return 0.0;
        }
        let s = |x: f64| (0.5 - 0.5 * (std::f64::consts::PI * x.clamp(0.0, 1.0)).cos()) as f32;
        let up = if self.rise > self.start { s((frame - self.start) as f64 / (self.rise - self.start) as f64) } else { 1.0 };
        let down = if self.end > self.fall { s((self.end - frame) as f64 / (self.end - self.fall) as f64) } else { 1.0 };
        up.min(down)
    }
}

/// A band as the chain plays it: always, or following a part's envelope.
#[derive(Clone, Debug, PartialEq)]
pub struct Stage {
    pub band: Band,
    pub env: Option<Envelope>,
}

/// Frames between filter designs while something moves. The coefficients slide from one design to the next
/// over these frames, so a ramp or a dragged node changes smoothly sample by sample.
const UPDATE: usize = 256;

/// Where a stage's parameters are heading and where they are now. Gain and frequency glide so a knob or a node
/// dragged while playing does not click.
struct Running {
    shape: Shape,
    order: usize,
    cur: Option<(f64, f64, f64)>,
    coefs: Vec<Biquad>,
    /// Filter memory per section and channel.
    z: Vec<[[f64; 2]; 2]>,
    live: bool,
}

/// Runs the stages over the audio, in place.
pub struct Runner {
    sr: f64,
    stages: Vec<Running>,
    /// Snap straight to the targets on the next block, after a seek.
    snap: bool,
}

impl Runner {
    pub fn new(sr: u32) -> Self {
        Runner { sr: sr as f64, stages: Vec::new(), snap: true }
    }

    pub fn reset(&mut self) {
        for s in &mut self.stages {
            s.z.iter_mut().for_each(|z| *z = [[0.0; 2]; 2]);
        }
        self.snap = true;
    }

    /// Processes `buf` (interleaved stereo), whose first frame is `frame` of the recording.
    pub fn process(&mut self, stages: &[Stage], frame: i64, buf: &mut [f32]) {
        let n = buf.len() / 2;
        self.match_stages(stages);
        if stages.is_empty() {
            return;
        }
        // About 30 ms to cover most of the way to a new setting.
        let glide = 1.0 - (-(UPDATE as f64) / (0.03 * self.sr)).exp();
        let mut j = 0;
        while j < n {
            let len = UPDATE.min(n - j);
            // The settings the block ends at.
            let at = frame + (j + len) as i64;
            for (st, run) in stages.iter().zip(self.stages.iter_mut()) {
                let e = st.env.map_or(1.0, |v| v.at(at));
                let b = if st.env.is_some() { st.band.scaled(e) } else { st.band.clone() };
                let live = b.active() && (st.env.is_none() || e > 0.0 || st.env.is_some_and(|v| v.at(frame + j as i64) > 0.0));
                if !live && !run.live {
                    continue;
                }
                // A band going quiet glides to 0 dB, or a cut to the edge of the spectrum, before it stops.
                let target = if live { b } else { st.band.scaled(0.0) };
                let tv = ((target.hz as f64).max(1.0).ln(), target.db as f64, (target.q as f64).max(0.05).ln());
                let fresh = run.cur.is_none() || self.snap || run.coefs.is_empty();
                // Ramps are followed as they are; only jumps (a knob, a node, a new set) glide.
                let cur = match run.cur {
                    Some(c) if !fresh && st.env.is_none() => (c.0 + (tv.0 - c.0) * glide, c.1 + (tv.1 - c.1) * glide, c.2 + (tv.2 - c.2) * glide),
                    _ => tv,
                };
                let moved = run.cur.map_or(true, |c| (c.0 - cur.0).abs() > 1e-7 || (c.1 - cur.1).abs() > 1e-6 || (c.2 - cur.2).abs() > 1e-7);
                run.cur = Some(cur);
                let mut next = None;
                if moved || run.coefs.is_empty() {
                    let mut g = target.clone();
                    g.hz = cur.0.exp() as f32;
                    g.db = cur.1 as f32;
                    g.q = cur.2.exp() as f32;
                    g.on = true;
                    let c = g.sections(self.sr);
                    if fresh || run.coefs.len() != c.len() {
                        run.coefs = c;
                        run.z = vec![[[0.0; 2]; 2]; run.coefs.len()];
                    } else {
                        next = Some(c);
                    }
                }
                // Off once it has arrived where it does nothing.
                let settled = (cur.0 - tv.0).abs() < 1e-3 && (cur.1 - tv.1).abs() < 1e-3;
                run.live = live || !settled;
                if !run.live && next.is_none() {
                    run.z.iter_mut().for_each(|z| *z = [[0.0; 2]; 2]);
                    continue;
                }
                for (i, z) in run.z.iter_mut().enumerate() {
                    let c0 = run.coefs[i];
                    let step = next.as_ref().map(|nx| {
                        let c1 = nx[i];
                        let k = 1.0 / len as f64;
                        ([(c1.b[0] - c0.b[0]) * k, (c1.b[1] - c0.b[1]) * k, (c1.b[2] - c0.b[2]) * k], [(c1.a[0] - c0.a[0]) * k, (c1.a[1] - c0.a[1]) * k])
                    });
                    for ch in 0..2 {
                        let (mut z1, mut z2) = (z[ch][0], z[ch][1]);
                        let mut c = c0;
                        for k in j..j + len {
                            if let Some((db, da)) = step {
                                c.b[0] += db[0];
                                c.b[1] += db[1];
                                c.b[2] += db[2];
                                c.a[0] += da[0];
                                c.a[1] += da[1];
                            }
                            let x = buf[k * 2 + ch] as f64;
                            let y = c.b[0] * x + z1;
                            z1 = c.b[1] * x - c.a[0] * y + z2;
                            z2 = c.b[2] * x - c.a[1] * y;
                            buf[k * 2 + ch] = y as f32;
                        }
                        // Denormals and silence: let the memory decay to exactly zero.
                        z[ch] = [if z1.abs() < 1e-25 { 0.0 } else { z1 }, if z2.abs() < 1e-25 { 0.0 } else { z2 }];
                    }
                }
                if let Some(nx) = next {
                    run.coefs = nx;
                }
            }
            j += len;
        }
        self.snap = false;
    }

    /// Keeps the memory of stages that are still the same kind of filter in the same place in the list.
    fn match_stages(&mut self, stages: &[Stage]) {
        let mut next: Vec<Running> = Vec::with_capacity(stages.len());
        let mut old: Vec<Option<Running>> = std::mem::take(&mut self.stages).into_iter().map(Some).collect();
        for (i, st) in stages.iter().enumerate() {
            let order = if st.band.shape.is_cut() { st.band.slope_order() } else { 0 };
            match old.get_mut(i).and_then(|o| o.take()) {
                Some(r) if r.shape == st.band.shape && r.order == order => next.push(r),
                _ => next.push(Running { shape: st.band.shape, order, cur: None, coefs: Vec::new(), z: Vec::new(), live: false }),
            }
        }
        self.stages = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digital_db(b: &Band, sr: f64, f: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI * f / sr;
        b.sections(sr).iter().map(|c| 10.0 * c.mag2(w).max(1e-30).log10()).sum()
    }

    /// Largest difference between the digital filter and its analog prototype from 20 Hz to `top`, where the
    /// analog response is above `floor` dB (deep in a cut, a fraction of a dB says nothing).
    fn worst_to(b: &Band, sr: f64, top: f64, floor: f64) -> f64 {
        let mut m = 0f64;
        for i in 0..=600 {
            let f = 20.0 * 1000f64.powf(i as f64 / 600.0);
            if f > top || f >= sr / 2.0 {
                break;
            }
            let a = b.db_at(f);
            if a < floor {
                continue;
            }
            m = m.max((digital_db(b, sr, f) - a).abs());
        }
        m
    }

    fn bell(hz: f32, db: f32, q: f32) -> Band {
        Band { shape: Shape::Bell, hz, db, q, ..Band::default() }
    }

    /// Below 10 kHz bells and shelves are within a tenth of a dB; up to 16 kHz within a quarter, where the top of
    /// the spectrum starts to bend towards Nyquist, which no filter of this order at this sample rate avoids.
    #[test]
    fn bells_and_shelves_follow_the_analog_curve() {
        for sr in [44100.0, 48000.0] {
            for hz in [30.0, 100.0, 1000.0, 3000.0, 5000.0, 8000.0, 12000.0, 15000.0, 18000.0] {
                for db in [-12.0, -3.0, 3.0, 12.0] {
                    let mut bands: Vec<Band> = [0.5, 1.0, 4.0].iter().map(|&q| bell(hz, db, q)).collect();
                    bands.push(Band { shape: Shape::LowShelf, hz, db, q: 0.71, ..Band::default() });
                    bands.push(Band { shape: Shape::HighShelf, hz, db, q: 0.71, ..Band::default() });
                    for b in &bands {
                        let (e10, e16) = (worst_to(b, sr, 10000.0, -200.0), worst_to(b, sr, 16000.0, -200.0));
                        assert!(e10 < 0.1 && e16 < 0.25, "{b:?} at {sr}: off by {e10:.3} dB to 10 kHz, {e16:.3} dB to 16 kHz");
                    }
                }
            }
        }
    }

    /// Cuts are judged where they are heard: in the pass band and the first 12 dB of the slope. A steep high cut
    /// near the top of the spectrum is the hardest case, at up to 0.15 dB below 10 kHz.
    #[test]
    fn cuts_follow_the_analog_curve() {
        for sr in [44100.0, 48000.0] {
            for slope in [6, 12, 18, 24, 36, 48] {
                for hz in [20.0, 40.0, 100.0, 300.0] {
                    let e = worst_to(&Band::low_cut(hz, slope), sr, 16000.0, -12.0);
                    assert!(e < 0.1, "low cut {hz} Hz {slope} dB/oct at {sr}: off by {e:.3} dB");
                }
                for hz in [2000.0, 8000.0, 15000.0, 18000.0] {
                    let b = Band { shape: Shape::HighCut, hz, slope, ..Band::default() };
                    let (e10, e16) = (worst_to(&b, sr, 10000.0, -12.0), worst_to(&b, sr, 16000.0, -12.0));
                    assert!(e10 < 0.15 && e16 < 0.25, "high cut {hz} Hz {slope} dB/oct at {sr}: off by {e10:.3} / {e16:.3} dB");
                }
            }
        }
    }

    #[test]
    fn filters_are_stable_and_minimum_phase() {
        let mut bands = vec![Band::low_cut(15.0, 48), Band { shape: Shape::HighCut, hz: 21000.0, slope: 48, ..Band::default() }];
        for hz in [20.0, 200.0, 2000.0, 20000.0] {
            for db in [-18.0, 18.0] {
                bands.push(bell(hz, db, 8.0));
                bands.push(Band { shape: Shape::LowShelf, hz, db, q: 0.71, ..Band::default() });
                bands.push(Band { shape: Shape::HighShelf, hz, db, q: 0.71, ..Band::default() });
            }
        }
        for b in &bands {
            for c in b.sections(44100.0) {
                // Poles inside the unit circle: |a2| < 1 and |a1| < 1 + a2.
                assert!(c.a[1].abs() < 1.0 && c.a[0].abs() < 1.0 + c.a[1] + 1e-12, "{b:?} unstable: {c:?}");
                // Zeros inside or on it: |b2| <= |b0|.
                assert!(c.b[2].abs() <= c.b[0].abs() + 1e-12, "{b:?} not minimum phase: {c:?}");
            }
        }
    }

    #[test]
    fn a_part_fades_its_bands_in() {
        let b = bell(1000.0, 6.0, 1.0);
        assert_eq!(b.scaled(0.5).db, 3.0);
        let cut = Band::low_cut(40.0, 24);
        assert!((cut.scaled(0.0).hz - 10.0).abs() < 1e-3);
        assert!((cut.scaled(1.0).hz - 40.0).abs() < 1e-3);
        let mid = cut.scaled(0.5).hz;
        assert!(mid > 19.0 && mid < 21.0, "{mid}");
        let env = Envelope { start: 100, rise: 200, fall: 300, end: 400 };
        assert_eq!(env.at(100), 0.0);
        assert_eq!(env.at(250), 1.0);
        assert!((env.at(150) - 0.5).abs() < 1e-6);
        assert_eq!(env.at(400), 0.0);
    }

    /// White noise through the runner comes out with the spectrum the analog curve says.
    #[test]
    fn runner_plays_the_curve() {
        use realfft::RealFftPlanner;
        let sr = 48000u32;
        let bands = vec![bell(300.0, -6.0, 1.0), Band { shape: Shape::HighShelf, hz: 12000.0, db: 4.0, q: 0.71, ..Band::default() }, Band::low_cut(30.0, 24)];
        let stages: Vec<Stage> = bands.iter().map(|b| Stage { band: b.clone(), env: None }).collect();
        let n = 1 << 15;
        let mut seed = 1u64;
        let mut noise = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f32 / (1u64 << 31) as f32) - 1.0
        };
        let frames = n * 64;
        let input: Vec<f32> = (0..frames * 2).map(|_| noise() * 0.1).collect();
        let mut out = input.clone();
        let mut r = Runner::new(sr);
        for (k, chunk) in out.chunks_mut(1024 * 2).enumerate() {
            r.process(&stages, (k * 1024) as i64, chunk);
        }
        let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n);
        let (mut pin, mut pout) = (vec![0f64; n / 2 + 1], vec![0f64; n / 2 + 1]);
        let win: Vec<f64> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()).collect();
        for seg in 1..63 {
            for (src, acc) in [(&input, &mut pin), (&out, &mut pout)] {
                let mut x: Vec<f64> = (0..n).map(|i| src[(seg * n + i) * 2] as f64 * win[i]).collect();
                let mut y = fft.make_output_vec();
                fft.process(&mut x, &mut y).unwrap();
                for (a, v) in acc.iter_mut().zip(&y) {
                    *a += v.norm_sqr();
                }
            }
        }
        // Compare in third-octave bands, where the noise has averaged out.
        for fc in [50.0, 100.0, 300.0, 1000.0, 5000.0, 12000.0, 18000.0] {
            let (lo, hi) = ((fc / 1.12 / sr as f64 * n as f64) as usize, (fc * 1.12 / sr as f64 * n as f64) as usize);
            let got = 10.0 * (pout[lo..hi].iter().sum::<f64>() / pin[lo..hi].iter().sum::<f64>()).log10();
            let want = (lo..hi).map(|k| 10f64.powf(db_at(&bands, k as f64 * sr as f64 / n as f64) / 10.0)).sum::<f64>() / (hi - lo) as f64;
            let want = 10.0 * want.log10();
            assert!((got - want).abs() < 0.2, "{fc} Hz: got {got:.2} dB, want {want:.2} dB");
        }
    }
}
