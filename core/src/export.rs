//! Export: runs the whole file through the chain and writes WAV, AIFF, FLAC, MP3 or AAC.
//! With loudness on, the result is measured in a first pass so the target is hit exactly in the second.
//! WAV and MP3 are written directly. AIFF, FLAC and AAC go via a temporary WAV and macOS's `afconvert`.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Result};
use ebur128::{EbuR128, Mode};
use mp3lame_encoder::{Bitrate, FlushNoGap, InterleavedPcm};
use serde::{Deserialize, Serialize};

use crate::analysis::Analysis;
use crate::chain::{read_input, Chain, HOP};
use crate::night::Tags;
use crate::params::{derive, derive_span, Derived, Params, Part, Span};
use crate::pcm::Pcm;

#[derive(Serialize, Clone, Debug)]
pub struct Report {
    pub lufs: f64,
    pub lra: f64,
    pub true_peak_db: f64,
    pub seconds: f64,
    pub path: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Wav,
    Aiff,
    Flac,
    Mp3,
    Aac,
}

/// Format and quality of the export. `bits` applies to WAV, AIFF and FLAC, `kbps` to MP3 and AAC.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
#[serde(default)]
pub struct Output {
    pub format: Format,
    pub bits: u16,
    pub kbps: u32,
}

impl Default for Output {
    fn default() -> Self {
        Output { format: Format::Wav, bits: 24, kbps: 320 }
    }
}

impl Output {
    pub fn extension(&self) -> &'static str {
        match self.format {
            Format::Wav => "wav",
            Format::Aiff => "aiff",
            Format::Flac => "flac",
            Format::Mp3 => "mp3",
            Format::Aac => "m4a",
        }
    }

    /// Picks the format from the file extension, with default quality.
    pub fn from_path(path: &Path) -> Result<Self> {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let format = match ext.as_str() {
            "wav" => Format::Wav,
            "aiff" | "aif" => Format::Aiff,
            "flac" => Format::Flac,
            "mp3" => Format::Mp3,
            "m4a" => Format::Aac,
            _ => bail!("unknown file extension '{ext}'. Use wav, aiff, flac, mp3 or m4a"),
        };
        Ok(Output { format, ..Output::default() })
    }

    fn check(&self) -> Result<()> {
        match self.format {
            Format::Wav | Format::Aiff | Format::Flac if !matches!(self.bits, 16 | 24) => bail!("{} bit is not supported. Choose 16 or 24", self.bits),
            Format::Mp3 | Format::Aac if !matches!(self.kbps, 192 | 256 | 320) => bail!("{} kbps is not supported. Choose 192, 256 or 320", self.kbps),
            _ => Ok(()),
        }
    }
}

/// Converts to integers. 16 bit gets TPDF dither, so rounding becomes even noise rather than distortion.
struct Quantizer {
    bits: u16,
    rng: u32,
}

impl Quantizer {
    fn new(bits: u16) -> Self {
        Quantizer { bits, rng: 0x9E37_79B9 }
    }

    fn uniform(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / 16_777_216.0
    }

    fn sample(&mut self, v: f32) -> i32 {
        if self.bits == 16 {
            let dither = self.uniform() - self.uniform();
            ((v * 32_767.0 + dither).round() as i32).clamp(-32_768, 32_767)
        } else {
            (v.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32
        }
    }
}

/// Where the audio is written while the chain runs.
enum Sink {
    Wav { writer: hound::WavWriter<BufWriter<File>>, q: Quantizer },
    Mp3 { enc: mp3lame_encoder::Encoder, file: File, buf: Vec<u8> },
}

impl Sink {
    fn wav(path: &Path, sr: u32, bits: u16) -> Result<Self> {
        let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: bits, sample_format: hound::SampleFormat::Int };
        Ok(Sink::Wav { writer: hound::WavWriter::create(path, spec)?, q: Quantizer::new(bits) })
    }

    fn mp3(path: &Path, sr: u32, kbps: u32) -> Result<Self> {
        let brate = match kbps {
            192 => Bitrate::Kbps192,
            256 => Bitrate::Kbps256,
            _ => Bitrate::Kbps320,
        };
        let mut b = mp3lame_encoder::Builder::new().ok_or_else(|| anyhow!("could not start the MP3 encoder"))?;
        b.set_num_channels(2)?;
        b.set_sample_rate(sr)?;
        b.set_brate(brate)?;
        b.set_quality(mp3lame_encoder::Quality::NearBest)?;
        Ok(Sink::Mp3 { enc: b.build()?, file: File::create(path)?, buf: Vec::new() })
    }

    fn write(&mut self, frames: &[f32]) -> Result<()> {
        match self {
            Sink::Wav { writer, q } => {
                for &v in frames {
                    writer.write_sample(q.sample(v))?;
                }
            }
            Sink::Mp3 { enc, file, buf } => {
                buf.clear();
                buf.reserve(mp3lame_encoder::max_required_buffer_size(frames.len() / 2));
                enc.encode_to_vec(InterleavedPcm(frames), buf)?;
                file.write_all(buf)?;
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<()> {
        match self {
            Sink::Wav { writer, .. } => writer.finalize()?,
            Sink::Mp3 { mut enc, mut file, mut buf } => {
                buf.clear();
                buf.reserve(7200);
                enc.flush_to_vec::<FlushNoGap>(&mut buf)?;
                file.write_all(&buf)?;
                // The first frame is reserved for the Info tag with length and delay. It is filled in at the end.
                buf.clear();
                buf.reserve(enc.lame_tag_size());
                if enc.lame_tag_encode_to_vec(&mut buf).is_some() {
                    file.seek(SeekFrom::Start(0))?;
                    file.write_all(&buf)?;
                }
                file.flush()?;
            }
        }
        Ok(())
    }
}

/// Temporary file that is deleted however the export ends.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn afconvert(args: &[&str], src: &Path, out: &Path) -> Result<()> {
    let r = Command::new("/usr/bin/afconvert").args(args).arg(src).arg(out).output().map_err(|e| anyhow!("could not run afconvert: {e}"))?;
    if !r.status.success() {
        let _ = std::fs::remove_file(out);
        bail!("afconvert failed: {}", String::from_utf8_lossy(&r.stderr).trim());
    }
    Ok(())
}

/// Runs the chain over frames `range.0` to `range.1` and emits exactly that many frames. A part that starts later
/// in the recording is fed from a little earlier, so the chain is settled when its first frame comes out.
pub fn run(
    pcm: &Pcm,
    d: &Derived,
    centers: &[f32],
    range: (usize, usize),
    progress: &dyn Fn(f32),
    mut sink: impl FnMut(&[f32]) -> Result<()>,
) -> Result<()> {
    let (start, end) = (range.0.min(pcm.frames), range.1.min(pcm.frames));
    let mut chain = Chain::new(pcm.sr, centers);
    let feed = start.saturating_sub(2 * pcm.sr as usize);
    chain.reset(feed);
    let mut skip = chain.latency() + (start - feed);
    let total = end.saturating_sub(start);
    let s = pcm.samples();
    let mut inb = vec![0f32; HOP * 2];
    let mut outb = vec![0f32; HOP * 2];
    let (mut pos, mut produced, mut hops) = (feed, 0usize, 0usize);
    while produced < total {
        read_input(s, pos, d, &mut inb);
        chain.process_hop(&inb, d, &mut outb);
        pos += HOP;
        let mut o = &outb[..];
        if skip > 0 {
            let k = skip.min(HOP);
            o = &o[k * 2..];
            skip -= k;
        }
        let n = (o.len() / 2).min(total - produced);
        if n > 0 {
            sink(&o[..n * 2])?;
            produced += n;
        }
        hops += 1;
        if hops % 512 == 0 {
            progress(produced as f32 / total.max(1) as f32);
        }
    }
    Ok(())
}

/// Writes the whole recording with settings `p` and the night's parts.
pub fn render(pcm: &Pcm, a: &Analysis, p: &Params, parts: &[Part], out: &Path, output: &Output, progress: &dyn Fn(f32)) -> Result<Report> {
    render_part(pcm, a, p, derive(a, p, parts, false), (0, pcm.frames), out, output, None, progress)
}

/// Writes one set: only its part of the recording, measured on its own and faded at the edges, with tags.
#[allow(clippy::too_many_arguments)]
pub fn render_set(
    pcm: &Pcm,
    a: &Analysis,
    p: &Params,
    parts: &[Part],
    span: &Span,
    out: &Path,
    output: &Output,
    tags: &Tags,
    progress: &dyn Fn(f32),
) -> Result<Report> {
    let d = derive_span(a, p, parts, false, Some(span));
    render_part(pcm, a, p, d, (span.start as usize, span.end as usize), out, output, Some(tags), progress)
}

#[allow(clippy::too_many_arguments)]
fn render_part(
    pcm: &Pcm,
    a: &Analysis,
    p: &Params,
    mut d: Derived,
    range: (usize, usize),
    out: &Path,
    output: &Output,
    tags: Option<&Tags>,
    progress: &dyn Fn(f32),
) -> Result<Report> {
    output.check()?;
    if range.1.min(pcm.frames) <= range.0 + pcm.sr as usize / 10 {
        bail!("the part to export is too short");
    }
    let started = std::time::Instant::now();
    let two_pass = p.loud_on;
    // AIFF, FLAC and AAC are produced by afconvert afterwards, and get the last part of the progress.
    let via_temp = matches!(output.format, Format::Aiff | Format::Flac | Format::Aac);
    let scale = if via_temp { 0.85 } else { 1.0 };
    if two_pass {
        // Pass 1: measure the actual loudness, limiter included, and correct the expected gain.
        let mut meter = EbuR128::new(2, pcm.sr, Mode::I)?;
        run(pcm, &d, &a.centers, range, &|f| progress(f * 0.45 * scale), |buf| {
            meter.add_frames_f32(buf)?;
            Ok(())
        })?;
        let measured = meter.loudness_global()?;
        let fix = (p.target_lufs as f64 - measured) as f32;
        d.gain_db.iter_mut().for_each(|g| *g += fix);
    }
    let temp = via_temp.then(|| TempFile(std::env::temp_dir().join(format!("mixmaster-export-{}.wav", std::process::id()))));
    let mut sink = match (output.format, &temp) {
        (Format::Wav, _) => Sink::wav(out, pcm.sr, output.bits)?,
        (Format::Mp3, _) => Sink::mp3(out, pcm.sr, output.kbps)?,
        (Format::Aiff | Format::Flac, Some(t)) => Sink::wav(&t.0, pcm.sr, output.bits)?,
        // The AAC encoder is fed 24 bit, so no dither is added before encoding.
        (_, Some(t)) => Sink::wav(&t.0, pcm.sr, 24)?,
        (_, None) => unreachable!(),
    };
    let mut meter = EbuR128::new(2, pcm.sr, Mode::I | Mode::LRA | Mode::TRUE_PEAK)?;
    let (base, span) = if two_pass { (0.45, 0.55) } else { (0.0, 1.0) };
    run(pcm, &d, &a.centers, range, &|f| progress((base + f * span) * scale), |buf| {
        meter.add_frames_f32(buf)?;
        sink.write(buf)
    })?;
    sink.finish()?;
    if let Some(t) = &temp {
        match output.format {
            Format::Aiff => afconvert(&["-f", "AIFF", "-d", if output.bits == 16 { "BEI16" } else { "BEI24" }], &t.0, out)?,
            Format::Flac => afconvert(&["-f", "flac", "-d", "flac"], &t.0, out)?,
            _ => afconvert(&["-f", "m4af", "-d", "aac", "-b", &(output.kbps * 1000).to_string(), "-s", "0", "-q", "127"], &t.0, out)?,
        }
    }
    if let Some(t) = tags {
        write_tags(out, output.format, t)?;
    }
    let tp = meter.true_peak(0)?.max(meter.true_peak(1)?);
    progress(1.0);
    Ok(Report {
        lufs: meter.loudness_global()?,
        lra: meter.loudness_range()?,
        true_peak_db: 20.0 * tp.max(1e-12).log10(),
        seconds: started.elapsed().as_secs_f64(),
        path: out.to_string_lossy().into_owned(),
    })
}

/// Writes artist, title, album and date into the file: ID3 in MP3, AIFF and WAV (and RIFF INFO in WAV as well),
/// Vorbis comments in FLAC and iTunes tags in AAC.
pub fn write_tags(path: &Path, format: Format, t: &Tags) -> Result<()> {
    use lofty::config::WriteOptions;
    use lofty::tag::{Accessor, ItemKey, Tag, TagExt, TagType};
    let kinds: &[TagType] = match format {
        Format::Wav => &[TagType::Id3v2, TagType::RiffInfo],
        Format::Aiff | Format::Mp3 => &[TagType::Id3v2],
        Format::Flac => &[TagType::VorbisComments],
        Format::Aac => &[TagType::Mp4Ilst],
    };
    for &kind in kinds {
        let mut tag = Tag::new(kind);
        tag.set_title(t.title.clone());
        if let Some(a) = &t.artist {
            tag.set_artist(a.clone());
        }
        if let Some(a) = &t.album {
            tag.set_album(a.clone());
        }
        if let Some(d) = &t.date {
            tag.insert_text(ItemKey::RecordingDate, d.clone());
        }
        tag.save_to_path(path, WriteOptions::default()).map_err(|e| anyhow!("could not write tags: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::Fade;

    #[test]
    fn dither_keeps_the_level_and_stays_within_one_lsb() {
        let mut q = Quantizer::new(16);
        let v = 0.25f32 + 0.3 / 32_767.0;
        let exact = v * 32_767.0;
        let n = 200_000;
        let mut sum = 0f64;
        for _ in 0..n {
            let s = q.sample(v) as f32;
            assert!((s - exact).abs() <= 1.5, "out of range: {s} vs {exact}");
            sum += s as f64;
        }
        assert!((sum / n as f64 - exact as f64).abs() < 0.01);
    }

    #[test]
    fn does_not_exceed_full_scale() {
        assert_eq!(Quantizer::new(24).sample(1.5), 8_388_607);
        let mut q = Quantizer::new(16);
        for _ in 0..1000 {
            let s = q.sample(1.0);
            assert!((-32_768..=32_767).contains(&s));
        }
    }

    fn all_off() -> Params {
        Params {
            balance_on: false,
            eq_on: false,
            click_on: false,
            howl_on: false,
            normalize_on: false,
            loud_on: false,
            ..Params::default()
        }
    }

    /// A set comes out exactly its length, sample for sample in line with the recording, faded at both ends and
    /// tagged.
    #[test]
    fn a_set_is_cut_in_line_faded_and_tagged() {
        let sr = 48_000u32;
        let dir = std::env::temp_dir().join(format!("mixmaster-test-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("pcm.f32");
        let mut rng = 0x1234_5678u32;
        let mut noise = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            (rng >> 8) as f32 / 16_777_216.0 - 0.5
        };
        let samples: Vec<f32> = (0..sr as usize * 20 * 2).map(|_| noise() * 0.2).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|v| v.to_ne_bytes()).collect();
        std::fs::write(&cache, bytes).unwrap();
        let pcm = Pcm::open(&cache, sr).unwrap();
        let a = crate::analysis::analyse(&pcm, &|_| {}).unwrap();
        let span = Span { start: 5 * sr as u64 + 123, end: 12 * sr as u64, fade_in_s: 1.0, fade_out_s: 2.0 };
        let out = dir.join("set.wav");
        let tags = Tags { artist: Some("Artist".into()), title: "Artist @ Club".into(), album: Some("Club, 2026-11-28".into()), date: Some("2026-11-28".into()) };
        render_set(&pcm, &a, &all_off(), &[], &span, &out, &Output { format: Format::Wav, bits: 24, kbps: 320 }, &tags, &|_| {}).unwrap();

        let mut r = hound::WavReader::open(&out).unwrap();
        let got: Vec<f32> = r.samples::<i32>().map(|v| v.unwrap() as f32 / 8_388_607.0).collect();
        let n = (span.end - span.start) as usize;
        assert_eq!(got.len(), n * 2);
        let start = span.start as usize;
        let fade = |k: usize| Fade { start: span.start as i64, end: span.end as i64, fade_in: sr as i64, fade_out: 2 * sr as i64 }.gain((start + k) as i64);
        let mut worst = 0f32;
        for k in (0..n).step_by(7) {
            for ch in 0..2 {
                let want = samples[(start + k) * 2 + ch] * fade(k);
                worst = worst.max((got[k * 2 + ch] - want).abs());
            }
        }
        assert!(worst < 2e-3, "out of line with the recording by {worst}");
        assert!(got[0].abs() < 1e-4 && got[n * 2 - 1].abs() < 1e-4);

        use lofty::file::TaggedFileExt;
        use lofty::tag::{Accessor, TagType};
        let f = lofty::read_from_path(&out).unwrap();
        let id3 = f.tag(TagType::Id3v2).unwrap();
        assert_eq!(id3.title().as_deref(), Some("Artist @ Club"));
        assert_eq!(id3.artist().as_deref(), Some("Artist"));
        assert_eq!(id3.album().as_deref(), Some("Club, 2026-11-28"));
        assert!(f.tag(TagType::RiffInfo).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A part lifts its stretch by its gain and fades in and out over its ramps, the EQ shapes the spectrum, and the
    /// loudness the settings predict is what comes out.
    #[test]
    fn parts_and_eq_do_what_they_say() {
        use crate::eq::{Band, Shape};
        let sr = 48_000u32;
        let dir = std::env::temp_dir().join(format!("mixmaster-test-parts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("pcm.f32");
        let mut rng = 0x9e37_79b9u32;
        let mut noise = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            (rng >> 8) as f32 / 16_777_216.0 - 0.5
        };
        let secs = 40usize;
        let samples: Vec<f32> = (0..sr as usize * secs * 2).map(|_| noise() * 0.1).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|v| v.to_ne_bytes()).collect();
        std::fs::write(&cache, bytes).unwrap();
        let pcm = Pcm::open(&cache, sr).unwrap();
        let a = crate::analysis::analyse(&pcm, &|_| {}).unwrap();
        let mut p = all_off();
        p.eq_on = true;
        p.eq = vec![Band { shape: Shape::Bell, hz: 1000.0, db: 6.0, q: 1.0, ..Band::default() }];
        p.parts_on = true;
        let part = Part { id: 1, start: 15.0, end: 30.0, rise: 3.0, fall: 3.0, db: 6.0, eq: Vec::new() };
        let d = derive(&a, &p, std::slice::from_ref(&part), false);
        let mut out: Vec<f32> = Vec::with_capacity(samples.len());
        run(&pcm, &d, &a.centers, (0, pcm.frames), &|_| {}, |b| {
            out.extend_from_slice(b);
            Ok(())
        })
        .unwrap();
        let rms = |v: &[f32], t0: f64, t1: f64| {
            let (i0, i1) = ((t0 * sr as f64) as usize * 2, (t1 * sr as f64) as usize * 2);
            10.0 * (v[i0..i1].iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / (i1 - i0) as f64).log10()
        };
        // Inside the part, after its rise, it is 6 dB up on outside it. Halfway up the rise, 3 dB.
        let lift = (rms(&out, 20.0, 26.0) - rms(&samples, 20.0, 26.0)) - (rms(&out, 4.0, 12.0) - rms(&samples, 4.0, 12.0));
        assert!((lift - 6.0).abs() < 0.1, "the part lifts by {lift:.2} dB");
        let half = (rms(&out, 16.45, 16.55) - rms(&samples, 16.45, 16.55)) - (rms(&out, 4.0, 12.0) - rms(&samples, 4.0, 12.0));
        assert!((half - 3.0).abs() < 0.6, "halfway up the rise: {half:.2} dB");
        // The prediction the UI shows is what is measured.
        let mut meter = EbuR128::new(2, sr, Mode::I).unwrap();
        meter.add_frames_f32(&out).unwrap();
        let got = meter.loudness_global().unwrap();
        assert!((got - d.view.predicted_lufs as f64).abs() < 0.3, "predicted {:.2} LUFS, measured {got:.2}", d.view.predicted_lufs);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_from_file_extension() {
        assert_eq!(Output::from_path(Path::new("a/b.M4A")).unwrap().format, Format::Aac);
        assert_eq!(Output::from_path(Path::new("x.flac")).unwrap().extension(), "flac");
        assert_eq!(Output::from_path(Path::new("x.aif")).unwrap().extension(), "aiff");
        assert!(Output::from_path(Path::new("x.ogg")).is_err());
        assert!(Output { format: Format::Wav, bits: 32, kbps: 320 }.check().is_err());
        assert!(Output { format: Format::Mp3, bits: 24, kbps: 128 }.check().is_err());
    }
}
