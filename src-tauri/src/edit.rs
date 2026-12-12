//! Undo and Redo in the Edit menu.
//!
//! The default items only undo typing in a text field. These ask the page instead, which keeps the history of
//! the night's settings, sets and parts, and says when there is something to undo or redo.

use tauri::menu::{Menu, MenuItem, MenuItemKind};
use tauri::{AppHandle, Emitter, Manager, State, Wry};

const UNDO: &str = "undo";
const REDO: &str = "redo";

pub struct Items {
    undo: MenuItem<Wry>,
    redo: MenuItem<Wry>,
}

/// Puts Undo and Redo first in the Edit menu, in place of the default ones. Both are off until the page has a
/// step to take.
pub fn add(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    let undo = MenuItem::with_id(app, UNDO, "Undo", false, Some("CmdOrCtrl+Z"))?;
    let redo = MenuItem::with_id(app, REDO, "Redo", false, Some("Shift+CmdOrCtrl+Z"))?;
    for item in menu.items()? {
        if let MenuItemKind::Submenu(sub) = item {
            if sub.text()? == "Edit" {
                // The default Edit menu starts with its own Undo and Redo.
                sub.remove_at(0)?;
                sub.remove_at(0)?;
                sub.insert(&undo, 0)?;
                sub.insert(&redo, 1)?;
            }
        }
    }
    app.manage(Items { undo, redo });
    Ok(())
}

/// Sends a click on Undo or Redo to the page.
pub fn clicked(app: &AppHandle, id: &str) {
    if id == UNDO || id == REDO {
        let _ = app.emit(id, ());
    }
}

/// The page says whether there is something to undo and to redo.
#[tauri::command]
pub fn history(items: State<Items>, undo: bool, redo: bool) {
    let _ = items.undo.set_enabled(undo);
    let _ = items.redo.set_enabled(redo);
}
