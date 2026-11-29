//! Real-time playback. One thread owns the audio device and runs the chain hop by hop into a ring buffer
//! that the audio callback drains. Settings are swapped atomically, so the knobs work while audio plays.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use arc_swap::ArcSwap;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use mixmaster_core::chain::{read_input, Chain, HOP};
use mixmaster_core::night::Plan;
use mixmaster_core::pcm::Pcm;

const RING_FRAMES: usize = 6144;

pub struct Shared {
    pub playing: AtomicBool,
    pub seek: AtomicI64,
    /// Roughly the frame being heard right now.
    pub heard: AtomicU64,
    /// What to play with at each position: the sets and the night.
    pub plan: ArcSwap<Plan>,
    pub peak_l: AtomicU32,
    pub peak_r: AtomicU32,
    pub lim_gain: AtomicU32,
    pub error: std::sync::Mutex<Option<String>>,
    stop: AtomicBool,
    flush: AtomicBool,
}

pub struct Engine {
    pub shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(pcm: Arc<Pcm>, centers: Vec<f32>, plan: Arc<Plan>) -> Self {
        let shared = Arc::new(Shared {
            playing: AtomicBool::new(false),
            seek: AtomicI64::new(-1),
            heard: AtomicU64::new(0),
            plan: ArcSwap::new(plan),
            peak_l: AtomicU32::new(0),
            peak_r: AtomicU32::new(0),
            lim_gain: AtomicU32::new(1f32.to_bits()),
            error: std::sync::Mutex::new(None),
            stop: AtomicBool::new(false),
            flush: AtomicBool::new(false),
        });
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("mixmaster-audio".into())
            .spawn(move || {
                if let Err(e) = run(pcm, centers, s.clone()) {
                    *s.error.lock().unwrap() = Some(e);
                }
            })
            .ok();
        Self { shared, thread }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn pick_config(device: &cpal::Device, sr: u32) -> Result<cpal::StreamConfig, String> {
    let default = device.default_output_config().map_err(|e| format!("no audio format found: {e}"))?;
    if let Ok(configs) = device.supported_output_configs() {
        let mut best: Option<cpal::SupportedStreamConfig> = None;
        for c in configs {
            if c.sample_format() != cpal::SampleFormat::F32 || c.channels() < 2 {
                continue;
            }
            if c.min_sample_rate().0 <= sr && sr <= c.max_sample_rate().0 {
                let cand = c.with_sample_rate(cpal::SampleRate(sr));
                if best.as_ref().map(|b| cand.channels() < b.channels()).unwrap_or(true) {
                    best = Some(cand);
                }
            }
        }
        if let Some(b) = best {
            return Ok(b.config());
        }
    }
    if default.sample_format() != cpal::SampleFormat::F32 {
        return Err("the audio device uses a format Mixmaster does not support yet".into());
    }
    Ok(default.config())
}

fn run(pcm: Arc<Pcm>, centers: Vec<f32>, shared: Arc<Shared>) -> Result<(), String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("no audio device found")?;
    let config = pick_config(&device, pcm.sr)?;
    let dev_sr = config.sample_rate.0;
    let dev_ch = config.channels as usize;
    let (mut prod, mut cons) = rtrb::RingBuffer::<f32>::new(RING_FRAMES * 2);

    let cb_shared = shared.clone();
    let stream = device
        .build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                if cb_shared.flush.swap(false, Ordering::AcqRel) {
                    while cons.pop().is_ok() {}
                }
                let playing = cb_shared.playing.load(Ordering::Relaxed);
                for frame in data.chunks_mut(dev_ch) {
                    let (l, r) = if playing && cons.slots() >= 2 {
                        (cons.pop().unwrap_or(0.0), cons.pop().unwrap_or(0.0))
                    } else {
                        (0.0, 0.0)
                    };
                    for (i, s) in frame.iter_mut().enumerate() {
                        *s = match i {
                            0 => l,
                            1 => r,
                            _ => 0.0,
                        };
                    }
                }
            },
            |e| eprintln!("audio error: {e}"),
            None,
        )
        .map_err(|e| format!("could not open the audio device: {e}"))?;
    stream.play().map_err(|e| format!("could not start audio: {e}"))?;

    let mut chain = Chain::new(pcm.sr, &centers);
    let latency = chain.latency();
    let mut pos = 0usize;
    chain.reset(0);
    let ratio = pcm.sr as f64 / dev_sr as f64; // input frames per output frame
    let mut frac = 0f64;
    let mut prev = [0f32; 2];
    let mut inb = vec![0f32; HOP * 2];
    let mut outb = vec![0f32; HOP * 2];
    let need = ((HOP as f64 / ratio).ceil() as usize + 4) * 2;
    let samples = pcm.samples();

    while !shared.stop.load(Ordering::Relaxed) {
        let seek = shared.seek.swap(-1, Ordering::AcqRel);
        if seek >= 0 {
            // Start a little early, so the chain is warm when the requested position is heard.
            pos = ((seek as usize).min(pcm.frames) / HOP) * HOP;
            pos = pos.saturating_sub(latency / HOP * HOP);
            chain.reset(pos);
            frac = 0.0;
            prev = [0.0; 2];
            shared.flush.store(true, Ordering::Release);
            shared.heard.store(seek as u64, Ordering::Relaxed);
            // Wait until the callback has drained the ring, otherwise old and new audio get mixed.
            let mut waited = 0;
            while shared.flush.load(Ordering::Acquire) && waited < 50 {
                std::thread::sleep(Duration::from_millis(2));
                waited += 1;
            }
        }
        if !shared.playing.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(8));
            continue;
        }
        if prod.slots() < need {
            std::thread::sleep(Duration::from_millis(3));
            continue;
        }
        if pos >= pcm.frames + latency {
            shared.playing.store(false, Ordering::Relaxed);
            continue;
        }
        // Chosen by the position coming out of the chain, so a set's fade-out is heard to its end.
        let plan = shared.plan.load();
        let d = plan.at(pos.saturating_sub(latency) as u64);
        read_input(samples, pos, d, &mut inb);
        chain.process_hop(&inb, d, &mut outb);
        pos += HOP;

        if (ratio - 1.0).abs() < 1e-9 {
            for &v in outb.iter() {
                let _ = prod.push(v);
            }
        } else {
            // Simple linear resampling when the device cannot run at the file's rate. Playback only.
            let mut i = 0usize;
            loop {
                let x = frac + i as f64 * ratio;
                let k = x.floor() as usize;
                if k >= HOP {
                    frac = x - HOP as f64;
                    break;
                }
                let f = (x - k as f64) as f32;
                for ch in 0..2 {
                    let a = if k == 0 { prev[ch] } else { outb[(k - 1) * 2 + ch] };
                    let b = outb[k * 2 + ch];
                    let _ = prod.push(a + (b - a) * f);
                }
                i += 1;
            }
            prev = [outb[(HOP - 1) * 2], outb[(HOP - 1) * 2 + 1]];
        }

        let queued = (RING_FRAMES * 2 - prod.slots()) / 2;
        let behind = latency + (queued as f64 * ratio) as usize;
        shared.heard.store(pos.saturating_sub(behind).min(pcm.frames) as u64, Ordering::Relaxed);
        shared.peak_l.store(chain.peak[0].to_bits(), Ordering::Relaxed);
        shared.peak_r.store(chain.peak[1].to_bits(), Ordering::Relaxed);
        shared.lim_gain.store(chain.limiter_gain.to_bits(), Ordering::Relaxed);
    }
    drop(stream);
    Ok(())
}
