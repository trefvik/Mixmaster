//! A night: one recording, often split over several files, divided into sets, one per DJ.
//! The night has settings, and each set either follows them or has its own. Each set is measured, faded and
//! exported on its own, and named from the night's details and the set's artist.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::analysis::{Analysis, BLOCK_S};
use crate::eq::Band;
use crate::params::{derive_span, Derived, Params, Part, Span, View, LOUD_S};

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Meta {
    /// YYYY-MM-DD, the date of the event.
    pub date: String,
    pub promoter: String,
    pub location: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Set {
    pub id: u64,
    /// Start and end in seconds from the start of the night.
    pub start: f64,
    pub end: f64,
    pub artist: String,
    pub fade_in: f32,
    pub fade_out: f32,
    /// Own settings. None follows the night.
    pub params: Option<Params>,
}

impl Default for Set {
    fn default() -> Self {
        Set { id: 0, start: 0.0, end: 0.0, artist: String::new(), fade_in: 2.0, fade_out: 2.0, params: None }
    }
}

/// What is saved next to the first file.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Night {
    /// File names in playing order. They sit in the same folder as the first.
    pub files: Vec<String>,
    pub params: Params,
    pub meta: Meta,
    pub sets: Vec<Set>,
    /// Stretches with their own gain and EQ. They belong to the recording, whichever set plays them.
    pub parts: Vec<Part>,
}

/// Settings saved before the EQ had a rumble filter instead. It becomes the EQ's low cut, which is the same
/// filter: 24 dB per octave at the same frequency.
fn migrate(p: &mut serde_json::Value) {
    let Some(o) = p.as_object_mut() else { return };
    if o.contains_key("eq") || !(o.contains_key("rumble_on") || o.contains_key("rumble_hz")) {
        return;
    }
    let on = o.get("rumble_on").and_then(|v| v.as_bool()).unwrap_or(true);
    let hz = o.get("rumble_hz").and_then(|v| v.as_f64()).unwrap_or(20.0) as f32;
    let band = Band { on, ..Band::low_cut(hz, 24) };
    o.insert("eq".into(), serde_json::to_value(vec![band]).unwrap_or_default());
}

impl Night {
    /// Reads a saved night. Versions before sets saved only the settings, and those become a night without sets.
    pub fn from_json(text: &str) -> Option<Night> {
        let mut v: serde_json::Value = serde_json::from_str(text).ok()?;
        let o = v.as_object_mut()?;
        if o.contains_key("params") || o.contains_key("sets") || o.contains_key("files") {
            if let Some(p) = o.get_mut("params") {
                migrate(p);
            }
            if let Some(sets) = o.get_mut("sets").and_then(|s| s.as_array_mut()) {
                for s in sets {
                    if let Some(p) = s.get_mut("params") {
                        migrate(p);
                    }
                }
            }
            serde_json::from_value(v).ok()
        } else {
            migrate(&mut v);
            Some(Night { params: serde_json::from_value(v).ok()?, ..Night::default() })
        }
    }

    /// The settings a set is played and exported with. Listening and A/B matching are how you listen, not how
    /// the set is processed, so they always come from the night.
    pub fn effective(&self, set: &Set) -> Params {
        let mut p = set.params.clone().unwrap_or_else(|| self.params.clone());
        p.click_listen = self.params.click_listen;
        p.howl_listen = self.params.howl_listen;
        p.match_ab = self.params.match_ab;
        p
    }

    pub fn span(set: &Set, sr: u32) -> Span {
        Span {
            start: (set.start.max(0.0) * sr as f64).round() as u64,
            end: (set.end.max(0.0) * sr as f64).round() as u64,
            fade_in_s: set.fade_in,
            fade_out_s: set.fade_out,
        }
    }
}

/// One part of the night with the settings it plays with. The whole night has id 0.
pub struct Seg {
    pub id: u64,
    pub start: u64,
    pub end: u64,
    pub d: Arc<Derived>,
}

/// What the chain plays at each position. The selected set comes first, then the sets in order of time, then the
/// whole night. Where sets overlap, the first in that order is heard.
pub struct Plan {
    pub segs: Vec<Seg>,
}

impl Plan {
    pub fn seg_at(&self, frame: u64) -> &Seg {
        self.segs.iter().find(|s| frame >= s.start && frame < s.end).unwrap_or_else(|| self.segs.last().unwrap())
    }

    pub fn at(&self, frame: u64) -> &Arc<Derived> {
        &self.seg_at(frame).d
    }
}

/// Numbers for one set, or for the whole night (id 0), for the UI.
#[derive(Clone, Serialize, Default)]
pub struct SegView {
    pub id: u64,
    pub static_gain_db: f32,
    pub predicted_lufs: f32,
    pub original_lufs: f32,
    pub click_count: usize,
    pub howl_count: usize,
    /// What the click and howl modules would take in this part, also while they are off.
    pub found_clicks: usize,
    pub found_howls: usize,
}

#[derive(Clone, Serialize, Default)]
pub struct NightView {
    /// The whole night, each part as the set heard there processes it.
    pub view: View,
    pub segs: Vec<SegView>,
}

/// Keeps what was derived for each set, so moving a knob on one set does not derive all the others again.
#[derive(Default)]
pub struct Deriver {
    cache: HashMap<(u64, bool), (Params, Option<Span>, Arc<Derived>)>,
    /// The parts the cache was derived with. Changing them derives everything again.
    parts: Vec<Part>,
}

impl Deriver {
    /// The plan for the night, processed (B) or original (A). Sets whose settings changed are derived in parallel.
    pub fn plan(&mut self, a: &Analysis, night: &Night, selected: Option<u64>, bypass: bool) -> Plan {
        if self.parts != night.parts {
            self.cache.clear();
            self.parts = night.parts.clone();
        }
        let mut order: Vec<&Set> = night.sets.iter().filter(|s| s.end > s.start).collect();
        order.sort_by(|x, y| {
            let sx = Some(x.id) == selected;
            let sy = Some(y.id) == selected;
            sy.cmp(&sx).then(x.start.partial_cmp(&y.start).unwrap_or(Ordering::Equal))
        });
        let mut jobs: Vec<(u64, Params, Option<Span>)> =
            order.iter().map(|s| (s.id, night.effective(s), Some(Night::span(s, a.sr)))).collect();
        jobs.push((0, night.params.clone(), None));
        let fresh: Vec<(u64, Arc<Derived>)> = jobs
            .par_iter()
            .filter(|(id, p, span)| !matches!(self.cache.get(&(*id, bypass)), Some((cp, cs, _)) if cp == p && cs == span))
            .map(|(id, p, span)| (*id, Arc::new(derive_span(a, p, &night.parts, bypass, span.as_ref()))))
            .collect();
        for (id, d) in fresh {
            let (_, p, span) = jobs.iter().find(|j| j.0 == id).unwrap();
            self.cache.insert((id, bypass), (p.clone(), *span, d));
        }
        let live: Vec<u64> = jobs.iter().map(|j| j.0).collect();
        self.cache.retain(|k, _| live.contains(&k.0));
        let segs = jobs
            .iter()
            .map(|(id, _, span)| Seg {
                id: *id,
                start: span.map_or(0, |s| s.start),
                end: span.map_or(u64::MAX, |s| s.end),
                d: self.cache[&(*id, bypass)].2.clone(),
            })
            .collect();
        Plan { segs }
    }
}

/// Puts the night's view together from what each part plays with.
pub fn stitch(a: &Analysis, plan: &Plan) -> NightView {
    let sr = a.sr as f64;
    let night = &plan.segs.last().unwrap().d.view;
    let mut v = night.clone();
    let blk = BLOCK_S * sr;
    for t in 0..a.blocks {
        let w = &plan.seg_at(((t as f64 + 0.5) * blk) as u64).d.view;
        let copy = |dst: &mut Vec<f32>, src: &Vec<f32>| {
            if let (Some(d), Some(s)) = (dst.get_mut(t), src.get(t)) {
                *d = *s;
            }
        };
        copy(&mut v.normalize_gain, &w.normalize_gain);
        copy(&mut v.parts_gain, &w.parts_gain);
        copy(&mut v.bass_before, &w.bass_before);
        copy(&mut v.bass_after, &w.bass_after);
        copy(&mut v.mid_before, &w.mid_before);
        copy(&mut v.mid_after, &w.mid_after);
        if let (Some(d), Some(s)) = (v.clicks.get_mut(t), w.clicks.get(t)) {
            *d = *s;
        }
    }
    for (k, d) in v.loud_after.iter_mut().enumerate() {
        let w = &plan.seg_at(((k as f64 + 0.5) * LOUD_S * sr) as u64).d.view;
        if let Some(s) = w.loud_after.get(k) {
            *d = *s;
        }
    }
    // Clicks and howls are taken from the part heard where they happen.
    let mut times = Vec::new();
    let mut chans = Vec::new();
    let mut howls = Vec::new();
    let mut segs = Vec::new();
    for (k, s) in plan.segs.iter().enumerate() {
        let sv = &s.d.view;
        let mut sv_out = SegView {
            id: s.id,
            static_gain_db: sv.static_gain_db,
            predicted_lufs: sv.predicted_lufs,
            original_lufs: sv.original_lufs,
            ..Default::default()
        };
        for (i, &t) in sv.click_times.iter().enumerate() {
            let f = (t as f64 * sr) as u64;
            if f >= s.start && f < s.end {
                sv_out.click_count += 1;
            }
            if std::ptr::eq(plan.seg_at(f), &plan.segs[k]) {
                times.push(t);
                chans.push(sv.click_ch[i]);
            }
        }
        for h in &sv.howls {
            let f = (h.start as f64 * sr) as u64;
            if f >= s.start && f < s.end && !h.off {
                sv_out.howl_count += 1;
            }
            if std::ptr::eq(plan.seg_at(f), &plan.segs[k]) {
                howls.push(h.clone());
            }
        }
        for &t in &sv.found_click_times {
            let f = (t as f64 * sr) as u64;
            if f >= s.start && f < s.end {
                sv_out.found_clicks += 1;
            }
            if std::ptr::eq(plan.seg_at(f), &plan.segs[k]) {
                v.found_clicks += 1;
            }
        }
        for &t in &sv.found_howl_starts {
            let f = (t as f64 * sr) as u64;
            if f >= s.start && f < s.end {
                sv_out.found_howls += 1;
            }
            if std::ptr::eq(plan.seg_at(f), &plan.segs[k]) {
                v.found_howls += 1;
            }
        }
        segs.push(sv_out);
    }
    let mut idx: Vec<usize> = (0..times.len()).collect();
    idx.sort_by(|&i, &j| times[i].partial_cmp(&times[j]).unwrap_or(Ordering::Equal));
    v.click_times = idx.iter().map(|&i| times[i]).collect();
    v.click_ch = idx.iter().map(|&i| chans[i]).collect();
    v.click_count = v.click_times.len();
    howls.sort_by(|x, y| x.start.partial_cmp(&y.start).unwrap_or(Ordering::Equal));
    v.howls = howls;
    NightView { view: v, segs }
}

/// Text written into the exported file's tags.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Tags {
    pub artist: Option<String>,
    pub title: String,
    pub album: Option<String>,
    pub date: Option<String>,
}

fn nonempty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Tags for the set with 1-based number `n`: "Artist @ Promoter, Location" as title, and
/// "Promoter, Location, date" as album.
pub fn tags(meta: &Meta, set: &Set, n: usize) -> Tags {
    let artist = nonempty(&set.artist);
    let who = artist.clone().unwrap_or_else(|| format!("Set {n}"));
    let venue: Vec<String> = [&meta.promoter, &meta.location].iter().filter_map(|s| nonempty(s)).collect();
    let title = if venue.is_empty() { who } else { format!("{who} @ {}", venue.join(", ")) };
    let date = nonempty(&meta.date);
    let album: Vec<String> = venue.iter().cloned().chain(date.clone()).collect();
    Tags { artist, title, album: (!album.is_empty()).then(|| album.join(", ")), date }
}

/// File name without extension: "2026-11-28 Artist @ Promoter, Location". Characters macOS or other systems do
/// not allow in a name are replaced.
pub fn file_stem(meta: &Meta, set: &Set, n: usize) -> String {
    let t = tags(meta, set, n);
    let name = match &t.date {
        Some(d) => format!("{d} {}", t.title),
        None => t.title,
    };
    let clean: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '-' } else { c })
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim().to_string();
    if clean.is_empty() { format!("Set {n}") } else { clean }
}

/// File names for all sets, in order, made unique with " (2)", " (3)" where two would be the same.
pub fn file_stems(night: &Night) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    night
        .sets
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let base = file_stem(&night.meta, s, i + 1);
            let k = seen.entry(base.to_lowercase()).or_insert(0);
            *k += 1;
            if *k == 1 { base } else { format!("{base} ({k})") }
        })
        .collect()
}

/// Orders file names the way a person would: "part2" before "part10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = x.peek().copied().filter(|c| c.is_ascii_digit()) {
                    na.push(c);
                    x.next();
                }
                let mut nb = String::new();
                while let Some(d) = y.peek().copied().filter(|c| c.is_ascii_digit()) {
                    nb.push(d);
                    y.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then(ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(id: u64, start: f64, end: f64, artist: &str) -> Set {
        Set { id, start, end, artist: artist.into(), ..Set::default() }
    }

    #[test]
    fn names_follow_date_first() {
        let meta = Meta { date: "2026-11-28".into(), promoter: "Promoter".into(), location: "Location".into() };
        let s = set(1, 0.0, 1.0, "Artist");
        assert_eq!(file_stem(&meta, &s, 1), "2026-11-28 Artist @ Promoter, Location");
        let t = tags(&meta, &s, 1);
        assert_eq!(t.title, "Artist @ Promoter, Location");
        assert_eq!(t.album.as_deref(), Some("Promoter, Location, 2026-11-28"));
        assert_eq!(t.artist.as_deref(), Some("Artist"));
        assert_eq!(t.date.as_deref(), Some("2026-11-28"));
    }

    #[test]
    fn names_leave_out_what_is_missing() {
        let meta = Meta { promoter: "Club".into(), ..Meta::default() };
        assert_eq!(file_stem(&meta, &set(1, 0.0, 1.0, ""), 3), "Set 3 @ Club");
        assert_eq!(file_stem(&Meta::default(), &set(1, 0.0, 1.0, " A/B: C "), 1), "A-B- C");
        assert_eq!(tags(&Meta::default(), &set(1, 0.0, 1.0, "X"), 1).album, None);
        let night = Night { sets: vec![set(1, 0.0, 1.0, "X"), set(2, 1.0, 2.0, "x"), set(3, 2.0, 3.0, "X")], ..Night::default() };
        assert_eq!(file_stems(&night), vec!["X", "x (2)", "X (3)"]);
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["rec_10.wav", "rec_2.wav", "REC_1.wav", "rec_02b.wav"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["REC_1.wav", "rec_2.wav", "rec_02b.wav", "rec_10.wav"]);
    }

    #[test]
    fn old_settings_become_a_night() {
        let n = Night::from_json(r#"{"level_on": true, "target_lufs": -12}"#).unwrap();
        assert!(n.params.normalize_on && n.sets.is_empty());
        assert_eq!(n.params.target_lufs, -12.0);
        let mut night = Night::default();
        night.sets.push(set(7, 1.0, 2.0, "A"));
        night.params.normalize_on = true;
        night.parts.push(Part { id: 1, start: 10.0, end: 70.0, db: 2.0, ..Part::default() });
        let back = Night::from_json(&serde_json::to_string(&night).unwrap()).unwrap();
        assert_eq!(back, night);
    }

    #[test]
    fn rumble_becomes_the_eq_low_cut() {
        use crate::eq::Shape;
        let n = Night::from_json(r#"{"params": {"rumble_on": true, "rumble_hz": 30}, "sets": [{"id": 1, "params": {"rumble_on": false}}]}"#).unwrap();
        assert_eq!(n.params.eq.len(), 1);
        let b = &n.params.eq[0];
        assert!(b.shape == Shape::LowCut && b.hz == 30.0 && b.slope == 24 && b.on);
        assert!(!n.sets[0].params.as_ref().unwrap().eq[0].on);
        // Saved with an EQ: kept as it is.
        let n = Night::from_json(r#"{"params": {"eq": [], "rumble_on": true}}"#).unwrap();
        assert!(n.params.eq.is_empty());
    }

    #[test]
    fn listening_follows_the_night() {
        let mut night = Night::default();
        let mut own = Params::default();
        own.target_lufs = -10.0;
        own.click_listen = true;
        night.params.howl_listen = true;
        let s = Set { params: Some(own), ..set(1, 0.0, 1.0, "") };
        let p = night.effective(&s);
        assert_eq!(p.target_lufs, -10.0);
        assert!(!p.click_listen && p.howl_listen);
    }
}
