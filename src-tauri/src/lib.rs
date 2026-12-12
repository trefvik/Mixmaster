//! The Tauri shell: the commands the UI calls, and the session holding file, analysis and audio engine.

mod edit;
pub mod engine;
mod update;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use mixmaster_core::analysis::{self, Analysis};
use mixmaster_core::export;
use mixmaster_core::loudness;
use mixmaster_core::night::{self, Deriver, Night, NightView};
use mixmaster_core::params::Params;
use mixmaster_core::pcm::{self, Pcm};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

struct Session {
    /// The files of the night in playing order. The night is saved next to the first.
    files: Vec<PathBuf>,
    /// Frames in each file.
    parts: Vec<usize>,
    pcm: Arc<Pcm>,
    analysis: Arc<Analysis>,
    night: Night,
    /// The set being edited. None edits the night.
    selected: Option<u64>,
    listen_b: bool,
    deriver: Deriver,
    engine: engine::Engine,
}

#[derive(Default)]
struct AppState {
    session: Arc<Mutex<Option<Session>>>,
    busy: Arc<Mutex<bool>>,
    exporting: Arc<AtomicBool>,
    opened: Mutex<Opened>,
    /// The session kept by an update, until the files are opened again.
    resume: Mutex<Option<Resume>>,
    /// How the page was looking at the session when an update asked. None until it answers.
    view: Mutex<Option<serde_json::Value>>,
    /// Set when an update restarts the app, so the decoded audio is not deleted on the way out.
    keep_cache: AtomicBool,
}

/// What an update keeps of the open session, so the app opens it again where it was after the restart. The decoded
/// audio and the analysis are used again if the files and the code that made them are the same.
#[derive(Serialize, Deserialize)]
struct Resume {
    files: Vec<PathBuf>,
    /// Size and modification time of each file.
    stamps: Vec<(u64, u128)>,
    /// The core's fingerprint, `mixmaster_core::BUILD`, of the build that decoded and analysed.
    core: String,
    sr: u32,
    /// Frames in each file.
    parts: Vec<usize>,
    /// The page's own state: playhead, zoom, selection and A/B. Only the page reads it.
    view: Option<serde_json::Value>,
}

#[derive(Serialize, Clone)]
struct Resumed {
    version: String,
    view: Option<serde_json::Value>,
}

const RESUME: &str = "resume.json";
const ANALYSIS: &str = "analysis.json";
const PCM: &str = "pcm.f32";

fn stamps(files: &[PathBuf]) -> Vec<(u64, u128)> {
    files
        .iter()
        .map(|p| {
            let m = std::fs::metadata(p).ok();
            let t = m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            (m.map_or(0, |m| m.len()), t.map_or(0, |t| t.as_nanos()))
        })
        .collect()
}

/// Called by an update once it is installed, right before the restart. Asks the page how it is looking at the
/// session, then saves that with the analysis and keeps the decoded audio. False if no file is open.
fn keep_session(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    if state.session.lock().unwrap().is_none() {
        return false;
    }
    *state.view.lock().unwrap() = None;
    let _ = app.emit("keep", ());
    let until = Instant::now() + Duration::from_secs(1);
    while state.view.lock().unwrap().is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let Ok(dir) = app.path().app_cache_dir() else { return false };
    let g = state.session.lock().unwrap();
    let Some(s) = g.as_ref() else { return false };
    let r = Resume {
        files: s.files.clone(),
        stamps: stamps(&s.files),
        core: mixmaster_core::BUILD.into(),
        sr: s.pcm.sr,
        parts: s.parts.clone(),
        view: state.view.lock().unwrap().take(),
    };
    let saved = serde_json::to_vec(&*s.analysis)
        .ok()
        .and_then(|a| std::fs::write(dir.join(ANALYSIS), a).ok())
        .and_then(|_| serde_json::to_vec(&r).ok())
        .and_then(|t| std::fs::write(dir.join(RESUME), t).ok())
        .is_some();
    if saved {
        state.keep_cache.store(true, Ordering::Relaxed);
    }
    saved
}

/// The page's answer to "keep": how it is looking at the session.
#[tauri::command]
fn keep_view(state: State<'_, AppState>, view: serde_json::Value) {
    *state.view.lock().unwrap() = Some(view);
}

/// Reads what an update kept, and removes it, so it is only used for the first start after the update.
fn load_resume(dir: &Path) -> Option<Resume> {
    let t = std::fs::read(dir.join(RESUME)).ok();
    let _ = std::fs::remove_file(dir.join(RESUME));
    t.and_then(|t| serde_json::from_slice(&t).ok())
}

/// The decoded audio and analysis an update kept, if they are still right for `files`.
fn kept(dir: &Path, r: &Resume, files: &[PathBuf]) -> Option<(Arc<Pcm>, Analysis)> {
    let frames: usize = r.parts.iter().sum();
    let fits = r.files == files
        && r.stamps == stamps(files)
        && r.core == mixmaster_core::BUILD
        && std::fs::metadata(dir.join(PCM)).ok()?.len() == frames as u64 * 8;
    if !fits {
        return None;
    }
    let an: Analysis = serde_json::from_slice(&std::fs::read(dir.join(ANALYSIS)).ok()?).ok()?;
    let pcm = Pcm::open(&dir.join(PCM), r.sr).ok()?;
    (an.sr == r.sr && an.frames == pcm.frames).then(|| (Arc::new(pcm), an))
}

/// Files Finder asks the app to open. They can arrive before the page is listening, so they wait here until it asks.
#[derive(Default)]
struct Opened {
    ready: bool,
    paths: Vec<String>,
}

/// True while an export is being written. An update must not restart the app in the middle of one.
fn exporting(app: &AppHandle) -> bool {
    app.state::<AppState>().exporting.load(Ordering::Relaxed)
}

#[derive(Serialize, Clone)]
struct Progress {
    stage: String,
    frac: f32,
}

#[derive(Serialize, Clone)]
struct Ready {
    /// The first file. Exports are suggested next to it.
    path: String,
    name: String,
    /// File names, and where each starts in seconds.
    files: Vec<String>,
    starts: Vec<f64>,
    seconds: f64,
    sr: u32,
    integrated: f64,
    lra: f64,
    peak_db: f32,
    night: Night,
    nview: NightView,
    /// Loudness per 100 ms in half dB, for drawing the timeline close up.
    env: Vec<i16>,
    restored: bool,
    /// Set when an update restarted the app with this session open.
    resumed: Option<Resumed>,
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

fn apply(s: &mut Session) -> NightView {
    let b = s.deriver.plan(&s.analysis, &s.night, s.selected, false);
    let view = night::stitch(&s.analysis, &b);
    let active = if s.listen_b { b } else { s.deriver.plan(&s.analysis, &s.night, s.selected, true) };
    s.engine.shared.plan.store(Arc::new(active));
    view
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The files to open, in playing order. Opening only the first file of a saved night opens the whole night again.
fn night_files(paths: &[String]) -> (Vec<PathBuf>, Option<Night>) {
    let mut files: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    files.sort_by(|a, b| night::natural_cmp(&file_name(a), &file_name(b)));
    files.dedup();
    let saved = std::fs::read_to_string(sidecar(&files[0])).ok().and_then(|t| Night::from_json(&t));
    if let (1, Some(n)) = (files.len(), &saved) {
        let dir = files[0].parent().map(Path::to_path_buf).unwrap_or_default();
        let all: Vec<PathBuf> = n.files.iter().map(|f| dir.join(f)).collect();
        if all.len() > 1 && n.files[0] == file_name(&files[0]) && all.iter().all(|p| p.is_file()) {
            files = all;
        }
    }
    (files, saved)
}

#[tauri::command]
fn open_files(app: AppHandle, state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String> {
    if paths.is_empty() {
        return Err("no files to open".into());
    }
    {
        let mut busy = state.busy.lock().unwrap();
        if *busy {
            return Err("a file is already being opened".into());
        }
        *busy = true;
    }
    let session = state.session.clone();
    let busy = state.busy.clone();
    let resume = state.resume.lock().unwrap().take();
    std::thread::spawn(move || {
        let result = (|| -> Result<Ready, String> {
            // Drop the previous session first, so the cache can be overwritten.
            *session.lock().unwrap() = None;
            let (files, saved) = night_files(&paths);
            let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let resume = resume.filter(|r| r.files == files);
            let reused = resume.as_ref().and_then(|r| kept(&dir, r, &files));
            if resume.is_some() {
                let how = if reused.is_some() { "with the kept analysis" } else { "analysing again" };
                eprintln!("mixmaster: opening the session the update kept, {how}");
            }
            let _ = std::fs::remove_file(dir.join(ANALYSIS));
            let (sr, parts, pcm, an) = match reused {
                Some((pcm, an)) => (pcm.sr, resume.as_ref().unwrap().parts.clone(), pcm, an),
                None => {
                    let cache = dir.join(PCM);
                    let a1 = app.clone();
                    let (sr, parts) = pcm::decode_many(&files, &cache, &move |f| {
                        let _ = a1.emit("progress", Progress { stage: "Reading audio".into(), frac: f });
                    })
                    .map_err(|e| format!("Could not read the file: {e}"))?;
                    let pcm = Arc::new(Pcm::open(&cache, sr).map_err(|e| e.to_string())?);
                    let a2 = app.clone();
                    let an = analysis::analyse(&pcm, &move |f| {
                        let _ = a2.emit("progress", Progress { stage: "Analysing".into(), frac: f });
                    })
                    .map_err(|e| format!("The analysis failed: {e}"))?;
                    (sr, parts, pcm, an)
                }
            };
            let analysis = Arc::new(an);
            let names: Vec<String> = files.iter().map(|p| file_name(p)).collect();
            let restored = saved.is_some();
            let mut night = Night { files: names.clone(), params: Params::fresh(), ..Night::default() };
            if let Some(n) = saved {
                night.params = n.params;
                night.meta = n.meta;
                // Set and part times only mean something for the same files.
                if n.files == names {
                    night.sets = n.sets;
                    night.parts = n.parts;
                }
            }
            let mut deriver = Deriver::default();
            let plan = deriver.plan(&analysis, &night, None, false);
            let nview = night::stitch(&analysis, &plan);
            let engine = engine::Engine::start(pcm.clone(), analysis.centers.clone(), Arc::new(plan));
            let mut starts = Vec::with_capacity(parts.len());
            let mut at = 0usize;
            for n in &parts {
                starts.push(at as f64 / sr as f64);
                at += n;
            }
            let env = loudness::sum_power(&analysis.ms100)
                .iter()
                .map(|&p| ((-0.691 + 10.0 * p.max(1e-12).log10()) * 2.0).round().clamp(-240.0, 20.0) as i16)
                .collect();
            let ready = Ready {
                name: if names.len() > 1 { format!("{} +{}", names[0], names.len() - 1) } else { names[0].clone() },
                path: files[0].to_string_lossy().into_owned(),
                files: names,
                starts,
                seconds: pcm.seconds(),
                sr,
                integrated: analysis.integrated,
                lra: analysis.lra,
                peak_db: 20.0 * analysis.peak.max(1e-9).log10(),
                night: night.clone(),
                nview,
                env,
                restored,
                resumed: resume.map(|r| Resumed { version: app.package_info().version.to_string(), view: r.view }),
            };
            *session.lock().unwrap() =
                Some(Session { files, parts, pcm, analysis, night, selected: None, listen_b: true, deriver, engine });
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

/// The whole night from the UI: settings, details and sets, and which set is being edited.
#[tauri::command]
fn set_night(state: State<'_, AppState>, night: Night, selected: Option<u64>) -> Result<NightView, String> {
    let mut g = state.session.lock().unwrap();
    let s = g.as_mut().ok_or("no file is open")?;
    let files = std::mem::take(&mut s.night.files);
    s.night = Night { files, ..night };
    s.selected = selected;
    let view = apply(s);
    if let Ok(t) = serde_json::to_string_pretty(&s.night) {
        let _ = std::fs::write(sidecar(&s.files[0]), t);
    }
    Ok(view)
}

/// The mean spectrum from `start` to `end` seconds, in dB per 1/24-octave band from 20 Hz. For the EQ's display.
#[tauri::command]
fn spectrum(state: State<'_, AppState>, start: f64, end: f64) -> Result<Vec<f32>, String> {
    let g = state.session.lock().unwrap();
    let s = g.as_ref().ok_or("no file is open")?;
    Ok(s.analysis.spectrum(start, end))
}

#[tauri::command]
fn set_listen(state: State<'_, AppState>, processed: bool) -> Result<(), String> {
    let mut g = state.session.lock().unwrap();
    let s = g.as_mut().ok_or("no file is open")?;
    s.listen_b = processed;
    apply(s);
    Ok(())
}

#[tauri::command]
fn transport(state: State<'_, AppState>, play: bool) -> Result<(), String> {
    let g = state.session.lock().unwrap();
    let s = g.as_ref().ok_or("no file is open")?;
    if play && s.engine.shared.heard.load(Ordering::Relaxed) as usize >= s.pcm.frames.saturating_sub(1) {
        s.engine.shared.seek.store(0, Ordering::Release);
    }
    s.engine.shared.playing.store(play, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
fn seek(state: State<'_, AppState>, seconds: f64) -> Result<(), String> {
    let g = state.session.lock().unwrap();
    let s = g.as_ref().ok_or("no file is open")?;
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
            // The first status call after opening shows that the UI has received the analysis. Logged once per session.
            static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SEEN.swap(true, Ordering::Relaxed) {
                eprintln!("mixmaster: UI is ready, {:.0} s of audio", s.pcm.seconds());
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
    if update::running() {
        return Err("Mixmaster is being updated".into());
    }
    let (pcm, analysis, (params, parts)) = {
        let g = state.session.lock().unwrap();
        let s = g.as_ref().ok_or("no file is open")?;
        s.engine.shared.playing.store(false, Ordering::Relaxed);
        (s.pcm.clone(), s.analysis.clone(), (s.night.params.clone(), s.night.parts.clone()))
    };
    let exporting = state.exporting.clone();
    exporting.store(true, Ordering::Relaxed);
    std::thread::spawn(move || {
        let a = app.clone();
        let r = export::render(&pcm, &analysis, &params, &parts, Path::new(&path), &output, &move |f| {
            let _ = a.emit("progress", Progress { stage: "Exporting".into(), frac: f });
        });
        exporting.store(false, Ordering::Relaxed);
        match r {
            Ok(rep) => {
                let _ = app.emit("exported", rep);
            }
            Err(e) => {
                let _ = app.emit("failed", format!("The export failed: {e}"));
            }
        }
    });
    Ok(())
}

#[derive(Serialize)]
struct Planned {
    name: String,
    exists: bool,
}

fn set_paths(s: &Session, dir: &Path, output: &export::Output) -> Vec<PathBuf> {
    night::file_stems(&s.night).iter().map(|stem| dir.join(format!("{stem}.{}", output.extension()))).collect()
}

/// The files an export of all sets would write, and whether each is already there.
#[tauri::command]
fn export_plan(state: State<'_, AppState>, dir: String, output: export::Output) -> Result<Vec<Planned>, String> {
    let g = state.session.lock().unwrap();
    let s = g.as_ref().ok_or("no file is open")?;
    Ok(set_paths(s, Path::new(&dir), &output)
        .into_iter()
        .map(|p| Planned { name: file_name(&p), exists: p.exists() })
        .collect())
}

/// Exports each set to its own file in `dir`, one after the other.
#[tauri::command]
fn export_sets(app: AppHandle, state: State<'_, AppState>, dir: String, output: export::Output) -> Result<(), String> {
    if update::running() {
        return Err("Mixmaster is being updated".into());
    }
    let (pcm, analysis, jobs, parts) = {
        let g = state.session.lock().unwrap();
        let s = g.as_ref().ok_or("no file is open")?;
        if s.night.sets.is_empty() {
            return Err("there are no sets to export".into());
        }
        s.engine.shared.playing.store(false, Ordering::Relaxed);
        let jobs: Vec<_> = s
            .night
            .sets
            .iter()
            .zip(set_paths(s, Path::new(&dir), &output))
            .enumerate()
            .map(|(i, (set, path))| {
                (path, s.night.effective(set), Night::span(set, s.pcm.sr), night::tags(&s.night.meta, set, i + 1))
            })
            .collect();
        (s.pcm.clone(), s.analysis.clone(), jobs, s.night.parts.clone())
    };
    let exporting = state.exporting.clone();
    exporting.store(true, Ordering::Relaxed);
    std::thread::spawn(move || {
        let n = jobs.len();
        let mut reports = Vec::with_capacity(n);
        let mut failed = None;
        for (i, (path, params, span, tags)) in jobs.iter().enumerate() {
            let a = app.clone();
            let stage = format!("Exporting set {} of {n}", i + 1);
            let r = export::render_set(&pcm, &analysis, params, &parts, span, path, &output, tags, &move |f| {
                let _ = a.emit("progress", Progress { stage: stage.clone(), frac: f });
            });
            match r {
                Ok(rep) => reports.push(rep),
                Err(e) => {
                    failed = Some(format!("The export of {} failed: {e}", file_name(path)));
                    break;
                }
            }
        }
        exporting.store(false, Ordering::Relaxed);
        match failed {
            None => {
                let _ = app.emit("exported_sets", reports);
            }
            Some(e) => {
                let _ = app.emit("failed", e);
            }
        }
    });
    Ok(())
}

/// Files to open at start: from Finder (Open With, or dropped on the icon), MIXMASTER_OPEN or the command line.
/// After this, files from Finder go straight to the page as the "open" event.
#[tauri::command]
fn initial_files(state: State<AppState>) -> Vec<String> {
    let mut opened = state.opened.lock().unwrap();
    opened.ready = true;
    let paths = std::mem::take(&mut opened.paths);
    if !paths.is_empty() {
        return paths;
    }
    // The session an update restarted with.
    if let Some(r) = state.resume.lock().unwrap().as_ref() {
        return r.files.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    }
    std::env::var("MIXMASTER_OPEN")
        .ok()
        .or_else(|| std::env::args().nth(1))
        .filter(|p| Path::new(p).is_file())
        .into_iter()
        .collect()
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .menu(|app| {
            let menu = update::menu(app)?;
            edit::add(app, &menu)?;
            Ok(menu)
        })
        .on_menu_event(|app, event| {
            if event.id() == update::MENU_ID {
                update::check(app.clone(), true);
            } else {
                edit::clicked(app, event.id().as_ref());
            }
        })
        .setup(|_app| {
            if let Ok(dir) = _app.path().app_cache_dir() {
                *_app.state::<AppState>().resume.lock().unwrap() = load_resume(&dir);
            }
            // Development builds can run the whole update without the question, to test it unattended. With
            // MIXMASTER_OPEN as well, the file is opened first, to test that the update keeps the session.
            #[cfg(debug_assertions)]
            if std::env::var_os("MIXMASTER_UPDATE_NOW").is_some() {
                let app = _app.handle().clone();
                std::thread::spawn(move || {
                    if std::env::var_os("MIXMASTER_OPEN").is_some() {
                        while app.state::<AppState>().session.lock().unwrap().is_none() {
                            std::thread::sleep(Duration::from_millis(200));
                        }
                        std::thread::sleep(Duration::from_secs(3));
                    }
                    update::check(app, false);
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            spectrum,
            initial_files,
            open_files,
            keep_view,
            set_night,
            set_listen,
            transport,
            seek,
            status,
            export_file,
            export_plan,
            export_sets,
            edit::history
        ])
        .build(tauri::generate_context!())
        .expect("could not start Mixmaster")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &event {
                let paths: Vec<String> = urls
                    .iter()
                    .filter_map(|u| u.to_file_path().ok())
                    .filter(|p| p.is_file())
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                if !paths.is_empty() {
                    let state = app.state::<AppState>();
                    let mut opened = state.opened.lock().unwrap();
                    if opened.ready {
                        let _ = app.emit("open", paths);
                    } else {
                        opened.paths.extend(paths);
                    }
                }
            }
            // The cache is several gigabytes for a long mix. Clean it up when the app quits, unless an update
            // keeps it for the restart.
            if let tauri::RunEvent::Exit = event {
                let state = app.state::<AppState>();
                *state.session.lock().unwrap() = None;
                if !state.keep_cache.load(Ordering::Relaxed) {
                    if let Ok(dir) = app.path().app_cache_dir() {
                        for f in [PCM, ANALYSIS, RESUME] {
                            let _ = std::fs::remove_file(dir.join(f));
                        }
                    }
                }
            }
        });
}
