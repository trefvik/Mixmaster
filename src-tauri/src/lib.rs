//! Tauri-skallet: kommandoene grensesnittet kaller, og økten som holder fil, analyse og lydmotor.

pub mod engine;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use mixmaster_core::analysis::{self, Analysis};
use mixmaster_core::params::{derive, Params, View};
use mixmaster_core::pcm::{self, Pcm};
use mixmaster_core::export;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

struct Session {
    path: PathBuf,
    pcm: Arc<Pcm>,
    analysis: Arc<Analysis>,
    params: Params,
    listen_b: bool,
    engine: engine::Engine,
}

#[derive(Default)]
struct AppState {
    session: Arc<Mutex<Option<Session>>>,
    busy: Arc<Mutex<bool>>,
}

#[derive(Serialize, Clone)]
struct Progress {
    stage: &'static str,
    frac: f32,
}

#[derive(Serialize, Clone)]
struct Ready {
    path: String,
    name: String,
    seconds: f64,
    sr: u32,
    integrated: f64,
    lra: f64,
    peak_db: f32,
    params: Params,
    view: View,
    restored: bool,
}

#[derive(Serialize)]
struct Status {
    open: bool,
    pos_s: f64,
    playing: bool,
    peak_l: f32,
    peak_r: f32,
    limiter_db: f32,
    error: Option<String>,
}

fn sidecar(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".mixmaster.json");
    PathBuf::from(s)
}

fn apply(s: &Session) -> View {
    let b = derive(&s.analysis, &s.params, false);
    let view = b.view.clone();
    let active = if s.listen_b { b } else { derive(&s.analysis, &s.params, true) };
    s.engine.shared.derived.store(Arc::new(active));
    view
}

#[tauri::command]
fn open_file(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<(), String> {
    {
        let mut busy = state.busy.lock().unwrap();
        if *busy {
            return Err("en fil åpnes allerede".into());
        }
        *busy = true;
    }
    let session = state.session.clone();
    let busy = state.busy.clone();
    std::thread::spawn(move || {
        let result = (|| -> Result<Ready, String> {
            // Slipp forrige økt først, så hurtigbufferen kan skrives over.
            *session.lock().unwrap() = None;
            let src = PathBuf::from(&path);
            let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let cache = dir.join("pcm.f32");
            let a1 = app.clone();
            let (sr, _) = pcm::decode_to_cache(&src, &cache, &move |f| {
                let _ = a1.emit("progress", Progress { stage: "Leser lyden", frac: f });
            })
            .map_err(|e| format!("Kunne ikke lese filen: {e}"))?;
            let pcm = Arc::new(Pcm::open(&cache, sr).map_err(|e| e.to_string())?);
            let a2 = app.clone();
            let an = analysis::analyse(&pcm, &move |f| {
                let _ = a2.emit("progress", Progress { stage: "Analyserer", frac: f });
            })
            .map_err(|e| format!("Analysen feilet: {e}"))?;
            let analysis = Arc::new(an);
            let (params, restored) = match std::fs::read_to_string(sidecar(&src)).ok().and_then(|t| serde_json::from_str(&t).ok()) {
                Some(p) => (p, true),
                None => (Params::default(), false),
            };
            let d = derive(&analysis, &params, false);
            let view = d.view.clone();
            let engine = engine::Engine::start(pcm.clone(), analysis.centers.clone(), Arc::new(d));
            let ready = Ready {
                name: src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                path: path.clone(),
                seconds: pcm.seconds(),
                sr,
                integrated: analysis.integrated,
                lra: analysis.lra,
                peak_db: 20.0 * analysis.peak.max(1e-9).log10(),
                params: params.clone(),
                view,
                restored,
            };
            *session.lock().unwrap() = Some(Session { path: src, pcm, analysis, params, listen_b: true, engine });
            Ok(ready)
        })();
        *busy.lock().unwrap() = false;
        match result {
            Ok(r) => {
                let _ = app.emit("ready", r);
            }
            Err(e) => {
                let _ = app.emit("failed", e);
            }
        }
    });
    Ok(())
}

#[tauri::command]
fn set_params(state: State<'_, AppState>, params: Params) -> Result<View, String> {
    let mut g = state.session.lock().unwrap();
    let s = g.as_mut().ok_or("ingen fil er åpen")?;
    s.params = params;
    let view = apply(s);
    if let Ok(t) = serde_json::to_string_pretty(&s.params) {
        let _ = std::fs::write(sidecar(&s.path), t);
    }
    Ok(view)
}

#[tauri::command]
fn set_listen(state: State<'_, AppState>, processed: bool) -> Result<(), String> {
    let mut g = state.session.lock().unwrap();
    let s = g.as_mut().ok_or("ingen fil er åpen")?;
    s.listen_b = processed;
    apply(s);
    Ok(())
}

#[tauri::command]
fn transport(state: State<'_, AppState>, play: bool) -> Result<(), String> {
    let g = state.session.lock().unwrap();
    let s = g.as_ref().ok_or("ingen fil er åpen")?;
    if play && s.engine.shared.heard.load(Ordering::Relaxed) as usize >= s.pcm.frames.saturating_sub(1) {
        s.engine.shared.seek.store(0, Ordering::Release);
    }
    s.engine.shared.playing.store(play, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
fn seek(state: State<'_, AppState>, seconds: f64) -> Result<(), String> {
    let g = state.session.lock().unwrap();
    let s = g.as_ref().ok_or("ingen fil er åpen")?;
    let frame = (seconds.max(0.0) * s.pcm.sr as f64) as i64;
    s.engine.shared.seek.store(frame.min(s.pcm.frames as i64), Ordering::Release);
    Ok(())
}

#[tauri::command]
fn status(state: State<'_, AppState>) -> Status {
    let g = state.session.lock().unwrap();
    match g.as_ref() {
        None => Status { open: false, pos_s: 0.0, playing: false, peak_l: 0.0, peak_r: 0.0, limiter_db: 0.0, error: None },
        Some(s) => {
            // Første statuskall etter åpning viser at grensesnittet har mottatt analysen. Logges én gang per økt.
            static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SEEN.swap(true, Ordering::Relaxed) {
                eprintln!("mixmaster: grensesnittet er klart, {:.0} s lyd", s.pcm.seconds());
            }
            let sh = &s.engine.shared;
            let playing = sh.playing.load(Ordering::Relaxed);
            let f = |a: &std::sync::atomic::AtomicU32| f32::from_bits(a.load(Ordering::Relaxed));
            Status {
                open: true,
                pos_s: sh.heard.load(Ordering::Relaxed) as f64 / s.pcm.sr as f64,
                playing,
                peak_l: if playing { f(&sh.peak_l) } else { 0.0 },
                peak_r: if playing { f(&sh.peak_r) } else { 0.0 },
                limiter_db: if playing { 20.0 * f(&sh.lim_gain).max(1e-6).log10() } else { 0.0 },
                error: sh.error.lock().unwrap().clone(),
            }
        }
    }
}

#[tauri::command]
fn export_file(app: AppHandle, state: State<'_, AppState>, path: String, output: export::Output) -> Result<(), String> {
    let (pcm, analysis, params) = {
        let g = state.session.lock().unwrap();
        let s = g.as_ref().ok_or("ingen fil er åpen")?;
        s.engine.shared.playing.store(false, Ordering::Relaxed);
        (s.pcm.clone(), s.analysis.clone(), s.params.clone())
    };
    std::thread::spawn(move || {
        let a = app.clone();
        let r = export::render(&pcm, &analysis, &params, Path::new(&path), &output, &move |f| {
            let _ = a.emit("progress", Progress { stage: "Eksporterer", frac: f });
        });
        match r {
            Ok(rep) => {
                let _ = app.emit("exported", rep);
            }
            Err(e) => {
                let _ = app.emit("failed", format!("Eksporten feilet: {e}"));
            }
        }
    });
    Ok(())
}

/// Fil gitt på kommandolinjen eller i MIXMASTER_OPEN, slik at appen kan åpnes rett på et opptak.
#[tauri::command]
fn initial_file() -> Option<String> {
    std::env::var("MIXMASTER_OPEN")
        .ok()
        .or_else(|| std::env::args().nth(1))
        .filter(|p| Path::new(p).is_file())
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![initial_file, open_file, set_params, set_listen, transport, seek, status, export_file])
        .build(tauri::generate_context!())
        .expect("kunne ikke starte Mixmaster")
        .run(|app, event| {
            // Hurtigbufferen er flere gigabyte for en lang miks. Rydd den når appen avsluttes.
            if let tauri::RunEvent::Exit = event {
                let state = app.state::<AppState>();
                *state.session.lock().unwrap() = None;
                if let Ok(dir) = app.path().app_cache_dir() {
                    let _ = std::fs::remove_file(dir.join("pcm.f32"));
                }
            }
        });
}
