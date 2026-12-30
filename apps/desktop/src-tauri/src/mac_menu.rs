//! macOS's menu bar (SDB-823): Tauri's own, but for Quit. Tauri's ends the app at once
//! (`terminate:`), so ⌘Q would lose an open transaction without a question; this one asks what the
//! main window's close button asks (`ask_to_quit`).
//!
//! It asks here, not by closing the window: that close would come later, and two ⌘Q in a row (or
//! one held down) would both be sent before the first was known. The second would then end the app
//! as a second press of the close button does with a page that does not answer (SDB-830).
//!
//! The Dock's Quit and the system turning off still end the app at once: attending to them needs
//! an `applicationShouldTerminate:` of our own, which Tauri does not offer and is `unsafe` to add.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind};
use tauri::{AppHandle, Manager, Runtime};

use crate::app_lifecycle::{CloseDecision, QuitPhase};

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

pub fn on_event(app: &AppHandle, event: &MenuEvent) {
    if event.id() != QUIT || waits_for_the_page(app.state::<crate::AppState>().quit.phase()) {
        return;
    }
    // Without its window there is nobody to ask, and nothing is held back.
    let decision = match app.get_webview_window(crate::windows::MAIN) {
        Some(_) => crate::ask_to_quit(app),
        None => CloseDecision::Close,
    };
    match decision {
        CloseDecision::Close => app.exit(0),
        CloseDecision::Stay | CloseDecision::AskTheUi => {}
    }
}

/// Whether the page was asked and has not said that it heard: another ⌘Q changes nothing. A page
/// that never answers is ended with the close button, pressed twice, or with the Dock's Quit.
fn waits_for_the_page(phase: QuitPhase) -> bool {
    match phase {
        QuitPhase::Sent => true,
        QuitPhase::Idle | QuitPhase::Asking | QuitPhase::Quitting | QuitPhase::Installing => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_lifecycle::Quit;

    /// What `on_event` does with the phase, `None` when it does nothing.
    fn press(quit: &Quit) -> Option<CloseDecision> {
        (!waits_for_the_page(quit.phase())).then(|| quit.close_requested(false))
    }

    #[test]
    fn a_second_press_never_quits_while_the_page_has_not_answered() {
        let quit = Quit::default();
        assert_eq!(press(&quit), Some(CloseDecision::AskTheUi));
        for _ in 0..3 {
            assert_eq!(press(&quit), None);
            assert_eq!(quit.phase(), QuitPhase::Sent);
        }
        // The page heard and asks: another press tells it so again, as the close button does.
        quit.asking();
        assert_eq!(press(&quit), Some(CloseDecision::AskTheUi));
        // The person went back: the next one asks again.
        quit.asking();
        quit.cancelled();
        assert_eq!(press(&quit), Some(CloseDecision::AskTheUi));
        // The close button still ends an app whose page never answers.
        assert_eq!(quit.close_requested(false), CloseDecision::Close);
    }
}
