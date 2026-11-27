//! Dekoder en lydfil til en hurtigbuffer på disk (f32, stereo, interleaved) og leser den via mmap.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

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

    /// Alle prøver, interleaved venstre/høyre.
    pub fn samples(&self) -> &[f32] {
        let bytes = &self.mmap[..self.frames * 8];
        // mmap er sidejustert, og filen er skrevet som f32 i maskinens byte-rekkefølge.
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

/// Dekoder `src` til `cache`. Mono dobles til stereo, flere kanaler enn to kuttes til de to første.
pub fn decode_to_cache(src: &Path, cache: &Path, progress: &dyn Fn(f32)) -> Result<(u32, usize)> {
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
        .ok_or_else(|| anyhow!("fant ikke noe lydspor i filen"))?;
    let track_id = track.id;
    let total = track.codec_params.n_frames.unwrap_or(0);
    let mut sr = track.codec_params.sample_rate.unwrap_or(0);
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;

    let mut out = BufWriter::with_capacity(1 << 20, File::create(cache)?);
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
    out.flush()?;
    if sr == 0 || frames == 0 {
        return Err(anyhow!("filen inneholder ingen lyd som kan leses"));
    }
    progress(1.0);
    Ok((sr, frames))
}
