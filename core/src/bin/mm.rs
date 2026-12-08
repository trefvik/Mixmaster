//! Command line for trying the core without the app.
//!   mm analyse <audio file>
//!   mm clicks <audio file> [events.json]
//!   mm repairtest <audio file>
//!   mm howls <audio file>
//!   mm render <audio file> <out.wav|aiff|flac|mp3|m4a> ['{"normalize_on":true}'] [16|24|192|256|320]
//!   (the settings may hold "parts": [...], as saved in a night)
//!   mm view <audio file> <out.json>   (the data the UI receives when the file and its saved night are opened)
//!   mm sets <night .mixmaster.json> [<out folder> <wav|aiff|flac|mp3|m4a> [16|24|192|256|320]]
//!   (without an out folder it only prints what each set would come out at)
//! The format follows the file extension. The last argument is bit depth for WAV, AIFF and FLAC, and kbps for MP3 and AAC.

use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, Result};
use mixmaster_core::{analysis, clicks, export, howl, night, params, pcm};

fn pct(v: &[f32], q: f32) -> f32 {
    let mut s: Vec<f32> = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[((s.len() - 1) as f32 * q).round() as usize]
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        return Err(anyhow!("usage: mm analyse <file> | mm render <file> <out.wav|aiff|flac|mp3|m4a> [json] [16|24|192|256|320]"));
    }
    // The cache is several gigabytes. It is deleted even when the run ends with an error.
    let cache = std::env::temp_dir().join(format!("mixmaster-cli-{}.f32", std::process::id()));
    let result = run(&args, &cache);
    let _ = std::fs::remove_file(&cache);
    result
}

fn run(args: &[String], cache: &Path) -> Result<()> {
    if args[1] == "sets" {
        return sets(args, cache);
    }
    if args[1] == "view" {
        return view(args, cache);
    }
    let t = Instant::now();
    let (sr, _) = pcm::decode_to_cache(Path::new(&args[2]), cache, &|_| {})?;
    let pcm = pcm::Pcm::open(cache, sr)?;
    let t_dec = t.elapsed().as_secs_f32();
    if args[1] == "howls" {
        return howl_list(&pcm, t_dec);
    }
    if args[1] == "repairtest" {
        return repair_test(&pcm);
    }
    if args[1] == "clicks" {
        return click_stats(&pcm, t_dec, args.get(3).map(Path::new));
    }
    let t = Instant::now();
    let a = analysis::analyse(&pcm, &|_| {})?;
    let t_an = t.elapsed().as_secs_f32();
    let (p, parts): (params::Params, Vec<params::Part>) = match args.get(4) {
        Some(j) => {
            let mut v: serde_json::Value = serde_json::from_str(j)?;
            let parts = v.as_object_mut().and_then(|o| o.remove("parts")).map(serde_json::from_value).transpose()?.unwrap_or_default();
            (serde_json::from_value(v)?, parts)
        }
        None => (params::Params::default(), Vec::new()),
    };
    let d = params::derive(&a, &p, &parts, false);
    println!(
        "duration {:.1} s, {} Hz, decoding {:.1} s, analysis {:.1} s",
        pcm.seconds(), sr, t_dec, t_an
    );
    println!("integrated {:.2} LUFS, LRA {:.1}, peak {:.2} dBFS", a.integrated, a.lra, 20.0 * a.peak.log10());
    let v = &d.view;
    println!(
        "bass L-R before: p5 {:.2} median {:.2} p95 {:.2} | after: p5 {:.2} p95 {:.2}",
        pct(&v.bass_before, 0.05), pct(&v.bass_before, 0.5), pct(&v.bass_before, 0.95),
        pct(&v.bass_after, 0.05), pct(&v.bass_after, 0.95)
    );
    println!(
        "expected: gain {:.2} dB, loudness {:.2} LUFS, normalizing {:.1} to {:.1} dB, parts {:.1} to {:.1} dB",
        v.static_gain_db, v.predicted_lufs,
        v.normalize_gain.iter().cloned().fold(f32::INFINITY, f32::min),
        v.normalize_gain.iter().cloned().fold(f32::NEG_INFINITY, f32::max),
        v.parts_gain.iter().cloned().fold(f32::INFINITY, f32::min),
        v.parts_gain.iter().cloned().fold(f32::NEG_INFINITY, f32::max)
    );
    if args[1] == "render" {
        let out = args.get(3).ok_or_else(|| anyhow!("missing output file"))?;
        let mut output = export::Output::from_path(Path::new(out))?;
        if let Some(q) = args.get(5) {
            let q: u32 = q.parse().map_err(|_| anyhow!("quality must be a number"))?;
            if q <= 32 { output.bits = q as u16 } else { output.kbps = q }
        }
        let r = export::render(&pcm, &a, &p, &parts, Path::new(out), &output, &|_| {})?;
        println!("{}", serde_json::to_string(&r)?);
    }
    Ok(())
}

/// What the click detector finds, for tuning it on a real recording.
fn click_stats(pcm: &pcm::Pcm, t_dec: f32, dump: Option<&Path>) -> Result<()> {
    let t = Instant::now();
    let c = clicks::detect(pcm.samples(), pcm.sr, &|_| {});
    if let Some(path) = dump {
        // [seconds, length ms, score, channel, other channel's score, correlation, before, after] per event.
        let rows: Vec<[f32; 8]> = c
            .iter()
            .map(|k| [k.frame as f32 / pcm.sr as f32, k.len as f32 / pcm.sr as f32 * 1000.0, k.score, k.ch as f32, k.other, k.corr, k.before, k.after])
            .collect();
        std::fs::write(path, serde_json::to_string(&rows)?)?;
    }
    let minutes = pcm.seconds() / 60.0;
    println!("duration {:.1} min, decoding {:.1} s, detection {:.1} s", minutes, t_dec, t.elapsed().as_secs_f32());
    println!("{} events above score {}, {:.0} per minute", c.len(), clicks::MIN_SCORE, c.len() as f64 / minutes);
    let sr = pcm.sr as f32;
    let one = |k: &clicks::Click| k.other < clicks::MIN_SCORE * 0.5;
    let kind = |k: &clicks::Click| if one(k) { 0 } else if k.corr > 0.5 { 1 } else if k.corr < -0.5 { 3 } else { 2 };
    println!("score   events  per min   one ch  in phase   mixed  antiphase  median ms  p95 ms");
    for th in [8.0f32, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0, 128.0] {
        let sel: Vec<&clicks::Click> = c.iter().filter(|k| k.score >= th).collect();
        if sel.is_empty() {
            continue;
        }
        let mut n = [0usize; 4];
        sel.iter().for_each(|k| n[kind(k)] += 1);
        let p = |i: usize| 100.0 * n[i] as f64 / sel.len() as f64;
        let lens: Vec<f32> = sel.iter().map(|k| k.len as f32 / sr * 1000.0).collect();
        println!(
            "{:>5}  {:>7}  {:>7.1}  {:>6.0}%  {:>7.0}%  {:>5.0}%  {:>8.0}%  {:>9.3}  {:>6.3}",
            th, sel.len(), sel.len() as f64 / minutes, p(0), p(1), p(2), p(3), pct(&lens, 0.5), pct(&lens, 0.95)
        );
    }
    // Repeats once per revolution give a peak in the intervals between strong one-channel clicks.
    for (name, th, want) in [("one channel", 16.0f32, 0usize), ("in phase", 24.0, 1), ("mixed", 16.0, 2), ("antiphase", 16.0, 3)] {
        let strong: Vec<&clicks::Click> = c.iter().filter(|k| k.score >= th && kind(k) == want).collect();
        let bin = 0.005f64;
        let mut hist = vec![0u32; (3.0 / bin) as usize];
        for ch in 0..2u8 {
            let v: Vec<f64> = strong.iter().filter(|k| k.ch == ch).map(|k| k.frame as f64 / pcm.sr as f64).collect();
            for i in 0..v.len() {
                for j in i + 1..v.len() {
                    let d = v[j] - v[i];
                    if d >= 3.0 {
                        break;
                    }
                    if d >= 0.5 {
                        hist[(d / bin) as usize] += 1;
                    }
                }
            }
        }
        let mean = hist[(0.5 / bin) as usize..].iter().map(|&v| v as f64).sum::<f64>() / (2.5 / bin);
        let mut top: Vec<(usize, u32)> = hist.iter().cloned().enumerate().filter(|&(i, _)| i as f64 * bin >= 0.5).collect();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        let list: Vec<String> = top.iter().take(8).map(|&(i, n)| format!("{:.3} s ({}x mean)", i as f64 * bin, (n as f64 / mean.max(1e-9) * 10.0).round() / 10.0)).collect();
        println!("intervals, {} score {}+ ({} clicks): {}", name, th, strong.len(), list.join(", "));
    }
    Ok(())
}

/// Cuts gaps into clean parts of the recording, repairs them, and compares with the original samples.
/// Reports the median signal-to-error ratio inside the gap, for the old fixed order and the current rule.
fn repair_test(pcm: &pcm::Pcm) -> Result<()> {
    let s = pcm.samples();
    let sr = pcm.sr as f64;
    let events = clicks::detect(s, pcm.sr, &|_| {});
    let guard = (0.02 * sr) as u64;
    let clean = |f: u64| {
        let i = events.partition_point(|c| c.frame + guard < f);
        events.get(i).map_or(true, |c| c.frame > f + guard)
    };
    let mut seed = 0x9e3779b9u64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let margin = 8192u64;
    let mut spots = Vec::new();
    while spots.len() < 400 {
        let f = margin + rnd() % (pcm.frames as u64 - 2 * margin);
        let ch = (rnd() % 2) as usize;
        let win: f32 = (0..256).map(|i| s[(f as usize + i) * 2 + ch].abs()).sum::<f32>() / 256.0;
        if clean(f) && win > 0.01 {
            spots.push((f as usize, ch));
        }
    }
    println!("gap ms  samples  order 32: median dB  p10 dB | rule: order  median dB  p10 dB  µs per repair");
    for ms in [0.1f64, 0.25, 0.5, 1.0, 2.0, 4.0] {
        let m = ((ms / 1000.0 * sr).round() as usize).max(1);
        let mut res = [Vec::new(), Vec::new()];
        let mut micros = 0f64;
        for &(f, ch) in &spots {
            let w = 8192;
            let x: Vec<f32> = (f - w..f + m + w).map(|i| s[i * 2 + ch]).collect();
            let orig = &x[w..w + m];
            let sig: f64 = orig.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().max(1e-20);
            for (k, order) in [clicks::ORDER, clicks::repair_order(m)].into_iter().enumerate() {
                let mut y = x.clone();
                for v in &mut y[w..w + m] {
                    *v = 0.0;
                }
                let t = Instant::now();
                clicks::repair_with_order(&mut y, (w, w + m), order);
                if k == 1 {
                    micros += t.elapsed().as_secs_f64() * 1e6;
                }
                let err: f64 = (0..m).map(|i| (y[w + i] as f64 - orig[i] as f64).powi(2)).sum::<f64>().max(1e-20);
                res[k].push((10.0 * (sig / err).log10()) as f32);
            }
        }
        println!(
            "{:>6}  {:>7}  {:>18.1}  {:>6.1} | {:>11}  {:>9.1}  {:>6.1}  {:>13.0}",
            ms, m, pct(&res[0], 0.5), pct(&res[0], 0.1), clicks::repair_order(m), pct(&res[1], 0.5), pct(&res[1], 0.1),
            micros / spots.len() as f64
        );
    }
    Ok(())
}

/// What the howl detector finds, strongest first.
fn howl_list(pcm: &pcm::Pcm, t_dec: f32) -> Result<()> {
    let t = Instant::now();
    let h = howl::detect(pcm.samples(), pcm.sr, &|_| {});
    println!("duration {:.1} min, decoding {:.1} s, detection {:.1} s, {} candidates", pcm.seconds() / 60.0, t_dec, t.elapsed().as_secs_f32(), h.list.len());
    let fps = (1.0 / h.hop_s).round() as usize;
    let mm = |f: u32| {
        let s = f as f32 * h.hop_s;
        format!("{}:{:04.1}", (s / 60.0) as u32, s % 60.0)
    };
    let min_asym: f32 = std::env::var("MIN_ASYM").ok().and_then(|v| v.parse().ok()).unwrap_or(f32::MIN);
    let mut v: Vec<&howl::Howl> = h.list.iter().filter(|x| x.fundamental.asymmetry() >= min_asym).collect();
    println!("{} with asymmetry of at least {} dB", v.len(), min_asym);
    v.sort_by(|a, b| a.fundamental.start.cmp(&b.fundamental.start));
    if let Some(path) = std::env::var_os("HOWL_JSON") {
        // [start s, end s, channel, Hz, max prominence, asymmetry, rise dB/s, overtones] per candidate.
        let rows: Vec<[f32; 8]> = h
            .list
            .iter()
            .map(|x| {
                let t = &x.fundamental;
                [t.start as f32 * h.hop_s, t.end() as f32 * h.hop_s, t.ch as f32, t.mean_freq(), t.max_prom(), t.asymmetry(), t.rise(fps), x.overtones.len() as f32]
            })
            .collect();
        std::fs::write(path, serde_json::to_string(&rows)?)?;
    }
    println!("  start      end      ch   Hz      s    max prom  asym dB  rise dB/s  overtones");
    for x in v.iter().take(80) {
        let t = &x.fundamental;
        let ov: Vec<String> = x.overtones.iter().map(|(k, o)| format!("{}x {:.0}dB", k, o.max_prom())).collect();
        println!(
            "  {:>8} {:>8}  {}  {:6.1}  {:5.1}  {:8.1}  {:7.1}  {:9.1}  {}",
            mm(t.start), mm(t.end()), if t.ch == 0 { "L" } else { "R" }, t.mean_freq(), t.len() as f32 * h.hop_s,
            t.max_prom(), t.asymmetry(), t.rise(fps), ov.join(" ")
        );
    }
    Ok(())
}

/// Exports every set of a saved night, as the app does, and prints what each came out at.
fn sets(args: &[String], cache: &Path) -> Result<()> {
    let doc = Path::new(&args[2]);
    let n = night::Night::from_json(&std::fs::read_to_string(doc)?).ok_or_else(|| anyhow!("not a Mixmaster night"))?;
    let dir = doc.parent().unwrap_or(Path::new("."));
    let files: Vec<std::path::PathBuf> = n.files.iter().map(|f| dir.join(f)).collect();
    let ext = args.get(4).map(String::as_str).unwrap_or("wav");
    let mut output = export::Output::from_path(Path::new(&format!("x.{ext}")))?;
    if let Some(q) = args.get(5) {
        let q: u32 = q.parse().map_err(|_| anyhow!("quality must be a number"))?;
        if q <= 32 { output.bits = q as u16 } else { output.kbps = q }
    }
    let t = Instant::now();
    let (sr, parts) = pcm::decode_many(&files, cache, &|_| {})?;
    let pcm = pcm::Pcm::open(cache, sr)?;
    println!("{} files, {:.1} min, decoding {:.1} s", parts.len(), pcm.seconds() / 60.0, t.elapsed().as_secs_f32());
    let t = Instant::now();
    let a = analysis::analyse(&pcm, &|_| {})?;
    println!("analysis {:.1} s", t.elapsed().as_secs_f32());
    let t = Instant::now();
    let mut deriver = night::Deriver::default();
    let plan = deriver.plan(&a, &n, None, false);
    let view = night::stitch(&a, &plan);
    println!("plan for {} sets {:.2} s", n.sets.len(), t.elapsed().as_secs_f32());
    // A change to the night's settings derives every set again, as moving a knob in the app does.
    let mut changed = n.clone();
    changed.params.target_lufs -= 0.5;
    let t = Instant::now();
    deriver.plan(&a, &changed, None, false);
    println!("again after a change to the night {:.2} s", t.elapsed().as_secs_f32());
    let Some(out_dir) = args.get(3).map(Path::new) else {
        for (s, v) in n.sets.iter().zip(&view.segs) {
            println!("{} {}: {:.2} → {:.2} LUFS, {} clicks, {} howls", s.id, s.artist, v.original_lufs, v.predicted_lufs, v.click_count, v.howl_count);
        }
        return Ok(());
    };
    std::fs::create_dir_all(out_dir)?;
    for (i, (s, stem)) in n.sets.iter().zip(night::file_stems(&n)).enumerate() {
        let out = out_dir.join(format!("{stem}.{}", output.extension()));
        let span = night::Night::span(s, sr);
        let sv = view.segs.iter().find(|v| v.id == s.id);
        let r = export::render_set(&pcm, &a, &n.effective(s), &n.parts, &span, &out, &output, &night::tags(&n.meta, s, i + 1), &|_| {})?;
        println!(
            "{}: expected {:.2} LUFS, got {:.2} LUFS, peak {:.2} dBTP, {} clicks, {:.1} s",
            out.display(), sv.map_or(f32::NAN, |v| v.predicted_lufs), r.lufs, r.true_peak_db, sv.map_or(0, |v| v.click_count), r.seconds
        );
    }
    Ok(())
}

/// The same data the UI receives when a file is opened, with its saved night, for testing the UI without the app.
fn view(args: &[String], cache: &Path) -> Result<()> {
    let first = Path::new(&args[2]);
    let mut doc = first.as_os_str().to_owned();
    doc.push(".mixmaster.json");
    let saved = std::fs::read_to_string(&doc).ok().and_then(|t| night::Night::from_json(&t));
    let dir = first.parent().unwrap_or(Path::new("."));
    // An unsaved recording starts as the app starts it, with every module off.
    let mut n = saved.unwrap_or_else(|| night::Night { params: params::Params::fresh(), ..Default::default() });
    if n.files.is_empty() {
        n.files = vec![first.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()];
    }
    let files: Vec<std::path::PathBuf> = n.files.iter().map(|f| dir.join(f)).collect();
    let (sr, parts) = pcm::decode_many(&files, cache, &|_| {})?;
    let pcm = pcm::Pcm::open(cache, sr)?;
    let a = analysis::analyse(&pcm, &|_| {})?;
    let plan = night::Deriver::default().plan(&a, &n, None, false);
    let nview = night::stitch(&a, &plan);
    let mut starts = Vec::new();
    let mut at = 0usize;
    for p in &parts {
        starts.push(at as f64 / sr as f64);
        at += p;
    }
    let env: Vec<i16> = mixmaster_core::loudness::sum_power(&a.ms100)
        .iter()
        .map(|&p| ((-0.691 + 10.0 * p.max(1e-12).log10()) * 2.0).round().clamp(-240.0, 20.0) as i16)
        .collect();
    let out = serde_json::json!({
        "path": args[2], "name": n.files[0], "files": n.files, "starts": starts,
        "seconds": pcm.seconds(), "sr": sr, "integrated": a.integrated, "lra": a.lra,
        "peak_db": 20.0 * a.peak.log10(), "night": n, "nview": nview, "env": env, "restored": true,
        // The EQ's spectrum for the night and for each part, as the app's spectrum command gives them.
        "spectra": std::iter::once((0.0, pcm.seconds())).chain(n.parts.iter().map(|x| (x.start, x.end)))
            .map(|(t0, t1)| serde_json::json!({"start": t0, "end": t1, "db": a.spectrum(t0, t1)})).collect::<Vec<_>>()
    });
    std::fs::write(args.get(3).ok_or_else(|| anyhow!("missing output file"))?, serde_json::to_string(&out)?)?;
    Ok(())
}
