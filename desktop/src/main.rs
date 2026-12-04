//! CPX Call for Windows: the same room as the browser, in its own window, plus
//! what a browser can't do: shortcuts that work while a game has the focus.
//!
//! The window loads the site (https://cpx-call.fly.dev, or `CPX_URL` while
//! developing), so the app never needs an update for web changes. The page
//! tells the app which push-to-talk key and mute/deafen shortcuts to watch
//! (`set_ptt_key`, `set_shortcuts`); a low-level keyboard hook *observes* them without consuming them
//! (the game still gets them) and forwards them to the page. Nothing else is
//! read: every other key is ignored right in the hook. The page also draws the
//! window's title bar in the app's colors (`titlebar`), and the app updates
//! itself when a new version is released (`update`). An optional overlay
//! over the game shows who is talking (`overlay`). Like Discord, it lives
//! next to the clock (`tray`: closing the window hides it), can open with
//! Windows (`autostart`), shows Windows notifications for the page (`notify`)
//! and runs only once (opening it again brings the window back).

// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod keys;
mod links;
mod native_share;
mod notify;
mod overlay;
// Native screen sharing capture + GPU encoder (some Stats/h264 items are only
// used by examples/captura.rs).
#[allow(dead_code)]
mod share;
mod titlebar;
mod tray;
mod update;

use tauri::{Manager, Url};

/// The page asks the app to watch this key (a `KeyboardEvent.code`, e.g.
/// "KeyV"); an empty code stops watching (push-to-talk off or out of voice).
#[tauri::command]
fn set_ptt_key(code: String) {
    keys::set_ptt_key(&code);
}

/// The app's version, so the page offers only what this app can do (an app
/// without this command is older than 0.6.0).
#[tauri::command]
fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The mute and deafen shortcuts chosen in the voice settings, like
/// "Ctrl+Shift+KeyM"; an empty string turns that one off.
#[tauri::command]
fn set_shortcuts(mute: String, deafen: String) {
    keys::set_shortcuts(&mute, &deafen);
}

/// The soundpad's shortcuts, one per sound in the page's order ("" = none);
/// the app then calls `cpxDesktop.playSound(n)` with a game in front.
#[tauri::command]
fn set_sound_shortcuts(shortcuts: Vec<String>) {
    keys::set_sound_shortcuts(&shortcuts);
}

fn main() {
    // First, so a second launch only brings the open window to the front.
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show(app)
        }))
        .plugin(tauri_plugin_notification::init());
    // Updates only for builds that carry the updater's public key (releases).
    if let Some(key) = update::public_key() {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().pubkey(key).build());
    }
    builder
        .manage(update::Pending::default())
        .manage(native_share::NativeShare::default())
        .invoke_handler(tauri::generate_handler![
            set_ptt_key,
            set_shortcuts,
            app_version,
            set_sound_shortcuts,
            overlay::overlay_update,
            tray::set_close_to_tray,
            autostart::autostart_status,
            autostart::set_autostart,
            notify::notify,
            titlebar::window_control,
            links::open_url,
            update::update_status,
            update::install_update,
            native_share::native_share_available,
            native_share::native_share_list_sources,
            native_share::native_share_start,
            native_share::native_share_stop,
            native_share::native_share_update_quality,
            native_share::native_share_set_audio_muted,
            native_share::native_share_add_viewer,
            native_share::native_share_remove_viewer,
            native_share::native_share_answer,
            native_share::native_share_candidate
        ])
        .on_window_event(tray::on_window_event)
        .setup(|app| {
            let window = app
                .get_webview_window("main")
                .expect("the main window is declared in tauri.conf.json");
            // Development: CPX_URL=http://localhost:3000 points the app at a local server.
            if let Some(url) = std::env::var("CPX_URL")
                .ok()
                .and_then(|u| Url::parse(&u).ok())
            {
                window.navigate(url)?;
            }
            if update::public_key().is_some() {
                tauri::async_runtime::spawn(update::check(app.handle().clone(), window.clone()));
            }
            tray::start(app.handle())?;
            // The window starts hidden (tauri.conf.json): shown now, unless
            // Windows opened the app at login, when it waits next to the clock.
            if !std::env::args().any(|arg| arg == autostart::HIDDEN_FLAG) {
                window.show()?;
            }
            keys::start(window);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running CPX Call");
}
