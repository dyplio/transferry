//! The macOS menu bar. Windows and Linux keep their windows without one and handle the same shortcuts in the page.

use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind, PredefinedMenuItem};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::settings;

const SETTINGS: &str = "settings";
const NEW_TAB: &str = "new-tab";
const CLOSE_TAB: &str = "close-tab";
const CLOSE_WINDOW: &str = "close-window";

/// The default macOS menu, with "Settings…" (⌘,) in the app menu, where Mac users look for it, and tabs in
/// the File menu. ⌘W closes a tab as in Safari and Finder, so closing the window moves to ⇧⌘W.
pub fn app_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let mut submenus = menu.items()?.into_iter();
    if let Some(MenuItemKind::Submenu(app_menu)) = submenus.next() {
        // After "About Transferry" and its separator.
        app_menu.insert_items(
            &[
                &MenuItem::with_id(app, SETTINGS, "Settings…", true, Some("CmdOrCtrl+,"))?,
                &PredefinedMenuItem::separator(app)?,
            ],
            2,
        )?;
    }
    if let Some(MenuItemKind::Submenu(file)) = submenus.next() {
        for item in file.items()? {
            file.remove(&item)?;
        }
        file.append_items(&[
            &MenuItem::with_id(app, NEW_TAB, "New Tab", true, Some("CmdOrCtrl+T"))?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, CLOSE_TAB, "Close Tab", true, Some("CmdOrCtrl+W"))?,
            &MenuItem::with_id(app, CLOSE_WINDOW, "Close Window", true, Some("CmdOrCtrl+Shift+W"))?,
        ])?;
    }
    Ok(menu)
}

/// Tab commands go to the main window as a `menu` event. In any other window, such as the settings,
/// "Close Tab" closes the window, as it would in Safari.
pub fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    let focused = app
        .webview_windows()
        .into_values()
        .find(|window| window.is_focused().unwrap_or(false));
    let in_main = focused.as_ref().is_some_and(|window| window.label() == "main");
    match event.id().as_ref() {
        SETTINGS => {
            let _ = settings::open_settings_window(app);
        }
        NEW_TAB => {
            let _ = app.emit_to("main", "menu", NEW_TAB);
        }
        CLOSE_TAB if in_main => {
            let _ = app.emit_to("main", "menu", CLOSE_TAB);
        }
        CLOSE_TAB | CLOSE_WINDOW => {
            if let Some(window) = focused {
                let _ = window.close();
            }
        }
        _ => {}
    }
}
