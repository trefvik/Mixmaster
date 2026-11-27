//! Command line for trying the core without the app.
//!   mm analyse <audio file>
//!   mm render <audio file> <out.wav|aiff|flac|mp3|m4a> ['{"level_on":true}'] [16|24|192|256|320]
//! The format follows the file extension. The last argument is bit depth for WAV, AIFF and FLAC, and kbps for MP3 and AAC.

use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, Result};
use mixmaster_core::{analysis, export, params, pcm};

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
    let t = Instant::now();
    let (sr, _) = pcm::decode_to_cache(Path::new(&args[2]), cache, &|_| {})?;
    let pcm = pcm::Pcm::open(cache, sr)?;
    let t_dec = t.elapsed().as_secs_f32();
    let t = Instant::now();
    let a = analysis::analyse(&pcm, &|_| {})?;
    let t_an = t.elapsed().as_secs_f32();
    let p: params::Params = match args.get(4) {
        Some(j) => serde_json::from_str(j)?,
        None => params::Params::default(),
    };
    let d = params::derive(&a, &p, false);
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
        "expected: gain {:.2} dB, loudness {:.2} LUFS, level evening {:.1} to {:.1} dB",
        v.static_gain_db, v.predicted_lufs,
        v.level_gain.iter().cloned().fold(f32::INFINITY, f32::min),
        v.level_gain.iter().cloned().fold(f32::NEG_INFINITY, f32::max)
    );
    if args[1] == "view" {
        // The same data the UI receives, for testing the UI without the app.
        let out = serde_json::json!({
            "path": args[2], "name": Path::new(&args[2]).file_name().map(|n| n.to_string_lossy().into_owned()),
            "seconds": pcm.seconds(), "sr": sr, "integrated": a.integrated, "lra": a.lra,
            "peak_db": 20.0 * a.peak.log10(), "params": p, "view": d.view, "restored": false
        });
        std::fs::write(args.get(3).ok_or_else(|| anyhow!("missing output file"))?, serde_json::to_string(&out)?)?;
    }
    if args[1] == "render" {
        let out = args.get(3).ok_or_else(|| anyhow!("missing output file"))?;
        let mut output = export::Output::from_path(Path::new(out))?;
        if let Some(q) = args.get(5) {
            let q: u32 = q.parse().map_err(|_| anyhow!("quality must be a number"))?;
            if q <= 32 { output.bits = q as u16 } else { output.kbps = q }
        }
        let r = export::render(&pcm, &a, &p, Path::new(out), &output, &|_| {})?;
        println!("{}", serde_json::to_string(&r)?);
    }
    Ok(())
}
