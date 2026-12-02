//! Standalone 100% native Rust CPX Call client (Slint UI, cpx-core, cpx-rtc,
//! cpx-voice, OpenH264). Zero WebView2, zero JavaScript — runs natively on
//! Linux (Pop!_OS / Ubuntu) and Windows.
//!
//! Point at a local server during development with `CPX_URL=http://localhost:3001`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod engine;
mod video;

use std::cell::RefCell;
use std::rc::Rc;

use cpx_core::{
    default_config_path, generate_room_id, normalize_friend_code, AppConfig, SavedFriend,
};
use slint::{ComponentHandle, SharedString};

use crate::engine::{start_engine, AppCommand};

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    let config_path = default_config_path();
    let mut cfg = AppConfig::load(&config_path);
    if let Ok(url) = std::env::var("CPX_URL") {
        if !url.trim().is_empty() {
            cfg.server_url = url.trim().to_owned();
        }
    }
    if cfg.nick.trim().is_empty() {
        cfg.nick = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "Jogador".to_owned());
    }

    let ui = MainWindow::new()?;
    ui.set_nick(SharedString::from(&cfg.nick));
    ui.set_server_url(SharedString::from(&cfg.server_url));
    ui.set_friend_code(SharedString::from(cfg.friend_code_formatted()));
    ui.set_invisible(cfg.invisible);
    ui.set_noise_mode(SharedString::from(&cfg.voice.noise_suppression));
    ui.set_share_height(cfg.quality.height as i32);
    ui.set_share_fps(cfg.quality.fps as i32);

    let engine = start_engine(ui.as_weak(), cfg.clone());
    let shared_cfg = Rc::new(RefCell::new(cfg));

    // Create room
    {
        let eng = engine.clone();
        ui.on_create_room(move |name| {
            let id = generate_room_id(&name);
            eng.send(AppCommand::JoinRoom(id));
        });
    }

    // Join room
    {
        let eng = engine.clone();
        ui.on_join_room(move |input| {
            eng.send(AppCommand::JoinRoom(input.to_string()));
        });
    }

    // Leave room
    {
        let eng = engine.clone();
        ui.on_leave_room(move || eng.send(AppCommand::LeaveRoom));
    }

    // Chat
    {
        let eng = engine.clone();
        ui.on_send_chat(move |msg| eng.send(AppCommand::SendChat(msg.to_string())));
    }

    // Voice & share controls
    {
        let eng = engine.clone();
        ui.on_toggle_voice(move || eng.send(AppCommand::ToggleVoice));
    }
    {
        let eng = engine.clone();
        ui.on_toggle_mute(move || eng.send(AppCommand::ToggleMute));
    }
    {
        let eng = engine.clone();
        ui.on_toggle_deafen(move || eng.send(AppCommand::ToggleDeafen));
    }
    {
        let eng = engine.clone();
        ui.on_toggle_share(move || eng.send(AppCommand::ToggleShare));
    }
    {
        let eng = engine.clone();
        ui.on_watch_screen(move |peer_id| {
            if peer_id >= 0 {
                eng.send(AppCommand::WatchScreen(peer_id as u64));
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_stop_watching(move || eng.send(AppCommand::StopWatching));
    }
    {
        let eng = engine.clone();
        ui.on_wake_peer(move |peer_id| {
            if peer_id >= 0 {
                eng.send(AppCommand::WakePeer(peer_id as u64));
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_send_reaction(move |emoji| eng.send(AppCommand::SendReaction(emoji.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_refresh_lobby(move || eng.send(AppCommand::RefreshLobby));
    }

    // Add friend
    {
        let eng = engine.clone();
        let cfg_rc = shared_cfg.clone();
        let path = config_path.clone();
        let weak = ui.as_weak();
        ui.on_add_friend(move |code, label| {
            let Some(norm) = normalize_friend_code(&code) else {
                if let Some(w) = weak.upgrade() {
                    w.set_status_text(SharedString::from(
                        "Código de amigo inválido (use XXXX-XXXX).",
                    ));
                }
                return;
            };
            let mut c = cfg_rc.borrow_mut();
            c.friends.retain(|f| f.code != norm);
            c.friends.push(SavedFriend {
                code: norm,
                label: label.trim().to_owned(),
            });
            let _ = c.save(&path);
            eng.send(AppCommand::UpdateConfig(Box::new(c.clone())));
            if let Some(w) = weak.upgrade() {
                w.set_new_friend_code(SharedString::new());
                w.set_new_friend_label(SharedString::new());
                w.set_status_text(SharedString::from("Amigo salvo!"));
            }
        });
    }

    // Save settings
    {
        let eng = engine.clone();
        let cfg_rc = shared_cfg.clone();
        let path = config_path.clone();
        ui.on_save_settings(
            move |nick, server_url, invisible, noise_mode, height, fps| {
                let mut c = cfg_rc.borrow_mut();
                let clean_nick = nick.trim();
                if !clean_nick.is_empty() {
                    c.nick = clean_nick.to_owned();
                }
                let clean_url = server_url.trim();
                if !clean_url.is_empty() {
                    c.server_url = clean_url.to_owned();
                }
                c.invisible = invisible;
                c.voice.noise_suppression = noise_mode.to_string();
                c.quality.height = height.clamp(480, 1440) as u32;
                c.quality.fps = fps.clamp(15, 60) as u32;
                let _ = c.save(&path);
                eng.send(AppCommand::UpdateConfig(Box::new(c.clone())));
            },
        );
    }

    // Optional CLI auto-join: `cpx-app <room-id>`
    if let Some(room_arg) = std::env::args().nth(1) {
        engine.send(AppCommand::JoinRoom(room_arg));
    }

    let result = ui.run();
    engine.send(AppCommand::Shutdown);
    result
}
