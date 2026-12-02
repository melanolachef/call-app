//! The icon next to the clock, like Discord's: closing the window hides the
//! app there (the call goes on), a click on the icon brings it back, and
//! "Sair" in its menu really quits. Closing hides only while the page says so
//! (Configurações › App para Windows, on by default); a page that never loads
//! keeps the default, and the menu always has "Sair".

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime, Window, WindowEvent};

static CLOSE_TO_TRAY: AtomicBool = AtomicBool::new(true);

pub fn start<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Abrir o CPX Call", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Sair", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("CPX Call")
        .menu(&menu)
        .show_menu_on_left_click(false) // left click opens the window, right click the menu
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            "quit" => {
                app.state::<crate::native_share::NativeShare>().stop();
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Brings the window back (from the tray, minimized or behind other windows).
pub fn show<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Closing the window (its X or the page's title bar) hides it instead, and
/// tells the page, which explains it the first time.
pub fn on_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        if CLOSE_TO_TRAY.load(SeqCst) {
            api.prevent_close();
            let _ = window.hide();
            if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                let _ = webview.eval("window.cpxDesktop && window.cpxDesktop.hiddenToTray && window.cpxDesktop.hiddenToTray()");
            }
        }
    }
}

/// The page's setting: whether closing the window hides it next to the clock.
#[tauri::command]
pub fn set_close_to_tray(on: bool) {
    CLOSE_TO_TRAY.store(on, SeqCst);
}
