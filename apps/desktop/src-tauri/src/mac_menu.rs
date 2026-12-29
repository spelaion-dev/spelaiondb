//! macOS's menu bar (SDB-823): Tauri's own, but for Quit. Tauri's ends the app at once
//! (`terminate:`), so ⌘Q would lose an open transaction without a question; this one asks the main
//! window to close, and what is asked then is the close button's (`on_close_requested`).
//!
//! The Dock's Quit and the system turning off still end the app at once: attending to them needs
//! an `applicationShouldTerminate:` of our own, which Tauri does not offer and is `unsafe` to add.

use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind};
use tauri::{AppHandle, Manager, Runtime};

const QUIT: &str = "spelaion-quit";

/// Tauri's default menu with our Quit in the place of its own, the last of the app's menu.
pub fn menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let menu = Menu::default(app)?;
    if let Some(MenuItemKind::Submenu(own)) = menu.items()?.first() {
        if let Some(last) = own.items()?.len().checked_sub(1) {
            own.remove_at(last)?;
        }
        let text = format!("Quit {}", app.package_info().name);
        own.append(&MenuItem::with_id(app, QUIT, text, true, Some("Cmd+Q"))?)?;
    }
    Ok(menu)
}

pub fn on_event<R: Runtime>(app: &AppHandle<R>, event: &MenuEvent) {
    if event.id() != QUIT {
        return;
    }
    // A window that cannot be asked holds nothing back.
    let asked = app
        .get_webview_window(crate::windows::MAIN)
        .is_some_and(|main| main.close().is_ok());
    if !asked {
        app.exit(0);
    }
}
