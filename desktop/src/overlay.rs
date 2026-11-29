//! The overlay over the game (optional, like Discord's): who is in the voice,
//! the ones talking lit up. A second window, transparent, always on top, that
//! never takes the focus and lets every click through to the game. It shows
//! over games in a window or borderless window; exclusive fullscreen draws
//! over everything (Discord injects into the game for that; we don't).
//!
//! The room page sends small JSON messages (`overlay_update`): "show" (on or
//! off, and the corner), "people" and "speaking". The app hands them to the
//! overlay's page (`/overlay` on the same site) and keeps the last of each
//! kind, so a page that loads later gets them too.

use std::collections::HashMap;
use std::sync::Mutex;

use tauri::webview::PageLoadEvent;
use tauri::{
    AppHandle, LogicalSize, Manager, PhysicalPosition, Runtime, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

const LABEL: &str = "overlay";
const WIDTH: f64 = 260.0;
const HEIGHT: f64 = 420.0;
/// "mid", the joke mode: big faces right in the middle of the screen.
const MID_SIZE: f64 = 720.0;
const MARGIN: f64 = 16.0;
/// Bottom corners stay above the taskbar.
const BOTTOM_MARGIN: f64 = 64.0;
const MESSAGE_MAX: usize = 1_500_000; // up to 12 photos of 40 KB, with room to spare

/// The last message of each kind, for an overlay page that loads later.
static LAST: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Async on purpose: creating a window from a synchronous command deadlocks
/// on Windows (the webview never loads; seen while testing).
#[tauri::command]
pub async fn overlay_update<R: Runtime>(
    app: AppHandle<R>,
    message: serde_json::Value,
) -> Result<(), String> {
    let kind = message
        .get("kind")
        .and_then(|k| k.as_str())
        .filter(|k| matches!(*k, "show" | "people" | "speaking"))
        .ok_or("mensagem desconhecida")?
        .to_owned();
    let json = serde_json::to_string(&message).map_err(|e| e.to_string())?;
    if json.len() > MESSAGE_MAX {
        return Err("mensagem grande demais".to_owned());
    }
    if let Ok(mut last) = LAST.lock() {
        last.get_or_insert_with(HashMap::new)
            .insert(kind.clone(), json.clone());
    }
    if kind == "show" {
        let on = message.get("on").and_then(|v| v.as_bool()).unwrap_or(false);
        let corner = message
            .get("corner")
            .and_then(|v| v.as_str())
            .unwrap_or("tl");
        if on {
            let window = ensure_window(&app)?;
            place(&app, &window, corner);
            window.show().map_err(|e| e.to_string())?;
        } else if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.hide();
        }
    }
    if let Some(window) = app.get_webview_window(LABEL) {
        deliver(&window, &json);
    }
    Ok(())
}

/// Serialized JSON is a valid JavaScript literal: nothing can break out of it.
fn deliver<R: Runtime>(window: &WebviewWindow<R>, json: &str) {
    let _ = window.eval(format!(
        "window.cpxOverlay && window.cpxOverlay.update({json})"
    ));
}

fn ensure_window<R: Runtime>(app: &AppHandle<R>) -> Result<WebviewWindow<R>, String> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    // The same site as the main window (production, or CPX_URL while developing).
    let main = app
        .get_webview_window("main")
        .ok_or("janela principal sumiu")?;
    let mut url = main.url().map_err(|e| e.to_string())?;
    url.set_path("/overlay");
    url.set_query(None);
    url.set_fragment(None);
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(url));
    // Every webview of the app must share the main window's browser arguments
    // (tauri.conf.json), or WebView2 refuses to create it (0x8007139F).
    if let Some(args) = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .and_then(|w| w.additional_browser_args.clone())
    {
        builder = builder.additional_browser_args(&args);
    }
    let window = builder
        .title("CPX Call · overlay")
        .inner_size(WIDTH, HEIGHT)
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false) // the game keeps the focus
        .visible(false)
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished {
                if let Ok(last) = LAST.lock() {
                    // "show" first: it sets the corner the list aligns to.
                    for kind in ["show", "people", "speaking"] {
                        if let Some(json) = last.as_ref().and_then(|l| l.get(kind)) {
                            let _ = window.eval(format!(
                                "window.cpxOverlay && window.cpxOverlay.update({json})"
                            ));
                        }
                    }
                }
            }
        })
        .build()
        .map_err(|e| e.to_string())?;
    // Clicks go through to the game.
    window
        .set_ignore_cursor_events(true)
        .map_err(|e| e.to_string())?;
    Ok(window)
}

/// The overlay's size for a corner (logical pixels).
fn overlay_size(corner: &str) -> (f64, f64) {
    if corner == "mid" {
        (MID_SIZE, MID_SIZE)
    } else {
        (WIDTH, HEIGHT)
    }
}

/// Puts the overlay in a corner (or the middle) of the screen the main window is on.
fn place<R: Runtime>(app: &AppHandle<R>, window: &WebviewWindow<R>, corner: &str) {
    let (w, h) = overlay_size(corner);
    let _ = window.set_size(LogicalSize::new(w, h));
    let monitor = app
        .get_webview_window("main")
        .and_then(|main| main.current_monitor().ok().flatten())
        .or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else { return };
    let (origin, size, scale) = (monitor.position(), monitor.size(), monitor.scale_factor());
    let (x, y) = corner_position(
        corner,
        (origin.x as f64, origin.y as f64),
        (size.width as f64, size.height as f64),
        scale,
    );
    let _ = window.set_position(PhysicalPosition::new(x as i32, y as i32));
}

/// Top-left of the overlay for a corner ("tl", "tr", "bl", "br", or "mid"
/// for the middle), in physical pixels, for a monitor at `origin` of `size`
/// and `scale`.
fn corner_position(corner: &str, origin: (f64, f64), size: (f64, f64), scale: f64) -> (f64, f64) {
    if corner == "mid" {
        let half = MID_SIZE * scale / 2.0;
        return (
            origin.0 + size.0 / 2.0 - half,
            origin.1 + size.1 / 2.0 - half,
        );
    }
    let right = corner.ends_with('r');
    let bottom = corner.starts_with('b');
    let x = if right {
        origin.0 + size.0 - (WIDTH + MARGIN) * scale
    } else {
        origin.0 + MARGIN * scale
    };
    let y = if bottom {
        origin.1 + size.1 - (HEIGHT + BOTTOM_MARGIN) * scale
    } else {
        origin.1 + MARGIN * scale
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::corner_position;

    #[test]
    fn places_the_overlay_in_each_corner() {
        let screen = ((0.0, 0.0), (1920.0, 1080.0));
        assert_eq!(corner_position("tl", screen.0, screen.1, 1.0), (16.0, 16.0));
        assert_eq!(
            corner_position("tr", screen.0, screen.1, 1.0),
            (1644.0, 16.0)
        );
        assert_eq!(
            corner_position("bl", screen.0, screen.1, 1.0),
            (16.0, 596.0)
        );
        // The joke mode, right in the middle.
        assert_eq!(
            corner_position("mid", screen.0, screen.1, 1.0),
            (600.0, 180.0)
        );
        // A second monitor to the right, at 150%.
        assert_eq!(
            corner_position("tl", (1920.0, 0.0), (2560.0, 1440.0), 1.5),
            (1944.0, 24.0)
        );
    }
}
