//! Røyktest av avspillingsmotoren mot den faktiske lydenheten: spiller noen sekunder og skriver ut posisjon og nivå.
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use mixmaster_core::{analysis, params, pcm};
use mixmaster_lib::engine::Engine;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cache = std::env::temp_dir().join("mixmaster-smoke.f32");
    let (sr, _) = pcm::decode_to_cache(Path::new(&args[1]), &cache, &|_| {}).unwrap();
    let pcm = Arc::new(pcm::Pcm::open(&cache, sr).unwrap());
    let a = analysis::analyse(&pcm, &|_| {}).unwrap();
    let p = params::Params::default();
    let engine = Engine::start(pcm.clone(), a.centers.clone(), Arc::new(params::derive(&a, &p, false)));
    let sh = engine.shared.clone();
    sh.seek.store(sr as i64 * 3185, Ordering::Release);
    sh.playing.store(true, Ordering::Relaxed);
    for i in 0..12 {
        std::thread::sleep(Duration::from_millis(250));
        if i == 6 {
            sh.derived.store(Arc::new(params::derive(&a, &p, true)));
            println!("-- bytter til A (original, lik lydstyrke)");
        }
        println!(
            "t={:.2}s pos={:.2}s toppV={:.3} toppH={:.3} limiter={:.2} dB feil={:?}",
            (i + 1) as f32 * 0.25,
            sh.heard.load(Ordering::Relaxed) as f64 / sr as f64,
            f32::from_bits(sh.peak_l.load(Ordering::Relaxed)),
            f32::from_bits(sh.peak_r.load(Ordering::Relaxed)),
            20.0 * f32::from_bits(sh.lim_gain.load(Ordering::Relaxed)).log10(),
            sh.error.lock().unwrap().clone()
        );
    }
    sh.playing.store(false, Ordering::Relaxed);
    drop(engine);
    let _ = std::fs::remove_file(cache);
}
