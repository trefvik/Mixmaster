//! Decodes an audio file to a cache on disk (f32, stereo, interleaved) and reads it via mmap.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use memmap2::Mmap;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymErr;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub struct Pcm {
    pub sr: u32,
    pub frames: usize,
    mmap: Mmap,
}

impl Pcm {
    pub fn open(cache: &Path, sr: u32) -> Result<Self> {
        let f = File::open(cache)?;
        let mmap = unsafe { Mmap::map(&f)? };
        let frames = mmap.len() / 8;
        Ok(Self { sr, frames, mmap })
    }

    /// All samples, interleaved left/right.
    pub fn samples(&self) -> &[f32] {
        let bytes = &self.mmap[..self.frames * 8];
        // mmap is page-aligned, and the file is written as f32 in native byte order.
        unsafe { std::slice::from_raw_parts(bytes.as_ptr() as *const f32, self.frames * 2) }
    }

    pub fn slice(&self, start: usize, n: usize) -> &[f32] {
        let s = self.samples();
        let a = (start * 2).min(s.len());
        let b = ((start + n) * 2).min(s.len());
        &s[a..b]
    }

    pub fn seconds(&self) -> f64 {
        self.frames as f64 / self.sr as f64
    }
}

/// Decodes `src` into `cache`. Mono is doubled to stereo, more than two channels are cut to the first two.
pub fn decode_to_cache(src: &Path, cache: &Path, progress: &dyn Fn(f32)) -> Result<(u32, usize)> {
    let (sr, parts) = decode_many(&[src.to_path_buf()], cache, progress)?;
    Ok((sr, parts.iter().sum()))
}

/// Decodes several files one after the other into one `cache`, with no gap between them. Recorders split a long
/// recording into files of a few gigabytes, and this joins them again. All files must have the same sample rate.
/// Returns the sample rate and the length in frames of each file.
pub fn decode_many(srcs: &[PathBuf], cache: &Path, progress: &dyn Fn(f32)) -> Result<(u32, Vec<usize>)> {
    if srcs.is_empty() {
        return Err(anyhow!("no files to read"));
    }
    // Progress is shared out by file size, which follows the length closely enough for one format.
    let sizes: Vec<f64> = srcs.iter().map(|p| std::fs::metadata(p).map(|m| m.len() as f64).unwrap_or(1.0).max(1.0)).collect();
    let total: f64 = sizes.iter().sum();
    let mut out = BufWriter::with_capacity(1 << 20, File::create(cache)?);
    let mut sr = 0u32;
    let mut parts = Vec::with_capacity(srcs.len());
    let mut done = 0f64;
    for (i, src) in srcs.iter().enumerate() {
        let (base, w) = (done / total, sizes[i] / total);
        let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (r, n) = decode_into(src, &mut out, &|f| progress((base + f as f64 * w) as f32)).map_err(|e| {
            if srcs.len() > 1 {
                anyhow!("{name}: {e}")
            } else {
                e
            }
        })?;
        if sr != 0 && r != sr {
            return Err(anyhow!("{name} is {r} Hz while the files before it are {sr} Hz. Only files with the same sample rate can be joined"));
        }
        sr = r;
        parts.push(n);
        done += sizes[i];
    }
    out.flush()?;
    progress(1.0);
    Ok((sr, parts))
}

fn decode_into(src: &Path, out: &mut impl Write, progress: &dyn Fn(f32)) -> Result<(u32, usize)> {
    let file = File::open(src)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = src.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let fmt_opts = FormatOptions { enable_gapless: true, ..Default::default() };
    let probed = symphonia::default::get_probe().format(&hint, mss, &fmt_opts, &MetadataOptions::default())?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("no audio track found in the file"))?;
    let track_id = track.id;
    let total = track.codec_params.n_frames.unwrap_or(0);
    let mut sr = track.codec_params.sample_rate.unwrap_or(0);
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;

    let mut frames = 0usize;
    let mut sbuf: Option<SampleBuffer<f32>> = None;
    let mut tmp: Vec<f32> = Vec::new();
    let mut packets = 0u32;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymErr::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymErr::ResetRequired) => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymErr::DecodeError(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        let spec = *decoded.spec();
        sr = spec.rate;
        let ch = spec.channels.count();
        let need = decoded.capacity() * ch;
        if sbuf.as_ref().map(|b| b.capacity() < need).unwrap_or(true) {
            sbuf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        }
        let sb = sbuf.as_mut().unwrap();
        sb.copy_interleaved_ref(decoded);
        let s = sb.samples();
        let n = s.len() / ch;
        tmp.clear();
        tmp.reserve(n * 2);
        for i in 0..n {
            let l = s[i * ch];
            let r = if ch > 1 { s[i * ch + 1] } else { l };
            tmp.push(l);
            tmp.push(r);
        }
        let bytes = unsafe { std::slice::from_raw_parts(tmp.as_ptr() as *const u8, tmp.len() * 4) };
        out.write_all(bytes)?;
        frames += n;
        packets += 1;
        if packets % 256 == 0 && total > 0 {
            progress((frames as f32 / total as f32).min(1.0));
        }
    }
    if sr == 0 || frames == 0 {
        return Err(anyhow!("the file contains no readable audio"));
    }
    progress(1.0);
    Ok((sr, frames))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(path: &Path, sr: u32, frames: std::ops::Range<i32>) {
        let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in frames {
            w.write_sample((i % 30_000) as i16).unwrap();
            w.write_sample(-((i % 30_000) as i16)).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn split_files_join_without_a_gap() {
        let dir = std::env::temp_dir().join(format!("mixmaster-test-join-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let parts = [dir.join("a_1.wav"), dir.join("a_2.wav"), dir.join("a_3.wav")];
        wav(&parts[0], 48_000, 0..70_001);
        wav(&parts[1], 48_000, 70_001..150_000);
        wav(&parts[2], 48_000, 150_000..150_777);
        let cache = dir.join("pcm.f32");
        let (sr, lens) = decode_many(&parts, &cache, &|_| {}).unwrap();
        assert_eq!((sr, lens), (48_000, vec![70_001, 79_999, 777]));
        let pcm = Pcm::open(&cache, sr).unwrap();
        assert_eq!(pcm.frames, 150_777);
        let s = pcm.samples();
        for i in [0usize, 70_000, 70_001, 70_002, 149_999, 150_000, 150_776] {
            assert_eq!((s[i * 2] * 32_768.0).round() as i32, (i % 30_000) as i32, "frame {i}");
        }
        wav(&parts[2], 44_100, 0..1000);
        let e = decode_many(&parts, &cache, &|_| {}).unwrap_err().to_string();
        assert!(e.contains("44100 Hz"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
