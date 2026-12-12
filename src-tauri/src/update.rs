//! Updating from inside the app: "Check for Updates…" in the app menu.
//!
//! The update is fetched from the GitHub release named in `tauri.conf.json` and is only installed
//! if it is signed with the key that matches the public key there.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::menu::{Menu, MenuItem, MenuItemKind};
use tauri::{AppHandle, Emitter, Manager, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tauri_plugin_updater::UpdaterExt;

pub const MENU_ID: &str = "check-for-updates";

/// Set from the menu click until the check is over, and until the restart if an update is installed.
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

#[derive(Serialize, Clone)]
struct Notice {
    text: String,
    sticky: bool,
}

fn notice(app: &AppHandle, text: impl Into<String>, sticky: bool) {
    let _ = app.emit("notice", Notice { text: text.into(), sticky });
}

/// The default menu, with the update item right below "About Mixmaster".
pub fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let item = MenuItem::with_id(app, MENU_ID, "Check for Updates…", true, None::<&str>)?;
    if let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() {
        app_menu.insert(&item, 1)?;
    }
    Ok(menu)
}

/// Checks for a newer version. `ask` shows the question before installing.
pub fn check(app: AppHandle, ask: bool) {
    if crate::exporting(&app) {
        notice(&app, "Finish the export before updating", false);
        return;
    }
    if RUNNING.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = run(&app, ask) {
            eprintln!("mixmaster: update failed: {e}");
            notice(&app, format!("Could not update: {e}"), false);
        }
        RUNNING.store(false, Ordering::Relaxed);
    });
}

fn run(app: &AppHandle, ask: bool) -> Result<(), String> {
    let current = app.package_info().version.to_string();
    notice(app, "Checking for updates", true);
    let updater = app.updater().map_err(|e| e.to_string())?;
    let found = tauri::async_runtime::block_on(updater.check()).map_err(|e| e.to_string())?;
    let Some(update) = found else {
        eprintln!("mixmaster: {current} is the latest version");
        notice(app, format!("Mixmaster {current} is the latest version"), false);
        return Ok(());
    };
    eprintln!("mixmaster: update {} is available, running {current}", update.version);
    notice(app, format!("Mixmaster {} is available", update.version), false);

    if ask {
        let mut text = format!("You have {current}. Mixmaster restarts when the update is installed.");
        if let Some(notes) = update.body.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            text = format!("{notes}\n\n{text}");
        }
        let mut dialog = app
            .dialog()
            .message(text)
            .title(format!("Mixmaster {} is available", update.version))
            .buttons(MessageDialogButtons::OkCancelCustom("Install and Restart".into(), "Later".into()));
        if let Some(w) = app.get_webview_window("main") {
            dialog = dialog.parent(&w);
        }
        if !dialog.blocking_show() {
            return Ok(());
        }
    }
    // The export may have started while the question was open.
    if crate::exporting(app) {
        return Err("an export is running".into());
    }

    notice(app, "Updating 0%", true);
    let mut got = 0u64;
    let mut shown = 0u64;
    let a = app.clone();
    tauri::async_runtime::block_on(update.download_and_install(
        move |chunk, total| {
            got += chunk as u64;
            let pct = total.filter(|t| *t > 0).map_or(0, |t| (got * 100 / t).min(100));
            if pct != shown {
                shown = pct;
                notice(&a, format!("Updating {pct}%"), true);
            }
        },
        || {},
    ))
    .map_err(|e| e.to_string())?;
    eprintln!("mixmaster: update {} is installed, restarting", update.version);
    notice(app, "Restarting", true);
    if crate::keep_session(app) {
        eprintln!("mixmaster: the open session is kept for the restart");
    }
    app.restart()
}
