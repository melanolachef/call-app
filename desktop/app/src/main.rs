//! Standalone 100% native Rust CPX Call client (Slint UI, cpx-core, cpx-rtc,
//! cpx-voice, OpenH264). Zero WebView2, zero JavaScript — runs natively on
//! Linux (Pop!_OS / Ubuntu) and Windows.
//!
//! Point at a local server during development with `CPX_URL=http://localhost:3001`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod camera;
mod capture;
mod clipboard;
mod desktop_shell;
mod engine;
mod hotkeys;
mod media;
mod notify;
mod overlay;
mod soundpad;
mod video;
#[cfg(target_os = "linux")]
mod wayland_portal;
#[cfg(windows)]
#[path = "../../src/share/mod.rs"]
#[allow(dead_code, unused_imports)]
mod win_gpu_share;

use cpx_core::{default_config_path, generate_room_id, normalize_friend_code, AppConfig};
use slint::{Color, ComponentHandle, SharedString};

use crate::engine::{start_engine, AppCommand, SettingsUpdate};

slint::include_modules!();

/// Parses `#RRGGBB` into a Slint `Color` plus high-contrast text color matching `static/theme.js`.
fn parse_accent(hex: &str) -> (Color, Color) {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        ) {
            let lin = |c: u8| {
                let x = f64::from(c) / 255.0;
                if x <= 0.03928 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            };
            let lum = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
            let on = if 1.05 / (lum + 0.05) >= 3.0 {
                Color::from_rgb_u8(255, 255, 255)
            } else {
                Color::from_rgb_u8(11, 12, 16)
            };
            return (Color::from_rgb_u8(r, g, b), on);
        }
    }
    (
        Color::from_rgb_u8(10, 132, 255),
        Color::from_rgb_u8(255, 255, 255),
    )
}

fn apply_appearance_to_ui(ui: &MainWindow, theme: &str, accent: &str) {
    let theme_clean = match theme {
        "grafite" | "meia-noite" => theme,
        _ => "escuro",
    };
    let (acc, on_acc) = parse_accent(accent);
    ui.set_theme_name(SharedString::from(theme_clean));
    ui.set_accent_hex(SharedString::from(accent));
    ui.set_accent_color(acc);
    ui.set_on_accent_color(on_acc);
}

fn install_panic_log_hook() {
    let log_path = default_config_path().with_file_name("crash.log");
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let _ = std::fs::write(&log_path, format!("panic on thread '{name}': {info}\n"));
        default_hook(info);
    }));
}

fn main() -> Result<(), slint::PlatformError> {
    install_panic_log_hook();
    let cli_deep_link = desktop_shell::extract_cli_deep_link();
    let Some(_single_instance) =
        desktop_shell::SingleInstanceGuard::acquire_or_forward(cli_deep_link.as_deref())
    else {
        return Ok(());
    };
    desktop_shell::register_deep_link_protocol();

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
    ui.set_nick_initial(SharedString::from(
        cfg.nick
            .chars()
            .next()
            .unwrap_or('J')
            .to_uppercase()
            .to_string(),
    ));
    ui.set_server_url(SharedString::from(&cfg.server_url));
    ui.set_friend_code(SharedString::from(cfg.friend_code_formatted()));
    ui.set_invisible(cfg.invisible);
    ui.set_noise_mode(SharedString::from(&cfg.voice.noise_suppression));
    ui.set_master_volume_pct((cfg.voice.volume * 100.0).round().clamp(20.0, 200.0) as i32);
    ui.set_share_height(cfg.quality.height as i32);
    ui.set_share_fps(cfg.quality.fps as i32);
    ui.set_share_audio(cfg.quality.share_audio);
    ui.set_ptt_enabled(cfg.voice.ptt);
    ui.set_ptt_key(SharedString::from(&cfg.voice.ptt_key));
    ui.set_mute_shortcut(SharedString::from(&cfg.voice.mute_shortcut));
    ui.set_deafen_shortcut(SharedString::from(&cfg.voice.deafen_shortcut));
    ui.set_selected_input_device(SharedString::from(&cfg.voice.input_device));
    ui.set_selected_output_device(SharedString::from(&cfg.voice.output_device));
    ui.set_autostart_enabled(cfg.autostart);
    ui.set_minimize_to_tray(cfg.minimize_to_tray);
    ui.set_notifications_enabled(cfg.notifications_enabled);
    ui.set_overlay_enabled(cfg.overlay_enabled);
    ui.set_overlay_corner(SharedString::from(
        overlay::OverlayCorner::parse(&cfg.overlay_corner).as_str(),
    ));
    apply_appearance_to_ui(&ui, &cfg.theme, &cfg.accent);

    let engine = start_engine(ui.as_weak(), cfg);

    // Create / join / leave room
    {
        let eng = engine.clone();
        ui.on_create_room(move |name| {
            let id = generate_room_id(&name);
            eng.send(AppCommand::JoinRoom(id));
        });
    }
    {
        let eng = engine.clone();
        ui.on_join_room(move |input| {
            eng.send(AppCommand::JoinRoom(input.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_leave_room(move || eng.send(AppCommand::LeaveRoom));
    }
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
        ui.on_toggle_camera(move || eng.send(AppCommand::ToggleCamera));
    }
    {
        let eng = engine.clone();
        ui.on_open_share_picker(move || eng.send(AppCommand::OpenSharePicker));
    }
    {
        let eng = engine.clone();
        ui.on_start_share_source(move |source_id, share_audio, height, fps| {
            eng.send(AppCommand::StartShareSource {
                source_id: source_id.to_string(),
                share_audio,
                height: height.clamp(480, 1440) as u32,
                fps: fps.clamp(15, 60) as u32,
            });
        });
    }
    {
        let eng = engine.clone();
        ui.on_stop_share(move || eng.send(AppCommand::StopShare));
    }
    {
        let eng = engine.clone();
        ui.on_toggle_share_audio_mute(move || eng.send(AppCommand::ToggleShareAudioMute));
    }
    {
        let eng = engine.clone();
        ui.on_change_share_quality(move |h, fps| {
            eng.send(AppCommand::ChangeShareQuality {
                height: h.clamp(480, 1440) as u32,
                fps: fps.clamp(15, 60) as u32,
            });
        });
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
        ui.on_adjust_peer_volume(move |peer_id, delta| {
            if peer_id >= 0 {
                eng.send(AppCommand::AdjustPeerVolume {
                    peer_id: peer_id as u64,
                    delta_pct: delta,
                });
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_toggle_room_lock(move || eng.send(AppCommand::ToggleRoomLock));
    }
    {
        let eng = engine.clone();
        ui.on_kick_peer(move |peer_id| {
            if peer_id >= 0 {
                eng.send(AppCommand::KickPeer(peer_id as u64));
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_submit_report_email(move |peer_id, reason, note| {
            if peer_id >= 0 {
                eng.send(AppCommand::SubmitReportEmail {
                    peer_id: peer_id as u64,
                    reason: reason.to_string(),
                    note: note.to_string(),
                });
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_copy_report_text(move |peer_id, reason, note| {
            if peer_id >= 0 {
                eng.send(AppCommand::CopyReportText {
                    peer_id: peer_id as u64,
                    reason: reason.to_string(),
                    note: note.to_string(),
                });
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_send_reaction(move |emoji| eng.send(AppCommand::SendReaction(emoji.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_play_soundpad(move |id| eng.send(AppCommand::PlaySoundpad(id.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_stop_soundpad(move || eng.send(AppCommand::StopSoundpad));
    }
    {
        let eng = engine.clone();
        ui.on_add_custom_sound(move || eng.send(AppCommand::AddCustomSound));
    }
    {
        let eng = engine.clone();
        ui.on_delete_custom_sound(move |id| {
            eng.send(AppCommand::DeleteCustomSound(id.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_set_screen_volume(move |pct| eng.send(AppCommand::SetScreenVolume(pct)));
    }
    {
        let weak = ui.as_weak();
        ui.on_set_fullscreen(move |fs| {
            if let Some(w) = weak.upgrade() {
                w.window().set_fullscreen(fs);
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_toggle_invisible(move || eng.send(AppCommand::ToggleInvisible));
    }
    {
        let eng = engine.clone();
        ui.on_send_group_gif(move |url| eng.send(AppCommand::SendGroupGif(url.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_paste_group_image(move || eng.send(AppCommand::PasteGroupImage));
    }
    {
        let eng = engine.clone();
        ui.on_upload_group_image_file(move || eng.send(AppCommand::UploadGroupImageFile));
    }
    {
        let eng = engine.clone();
        ui.on_search_gifs(move |q| eng.send(AppCommand::SearchGifs(q.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_copy_text(move |text, label| {
            eng.send(AppCommand::CopyText {
                text: text.to_string(),
                label: label.to_string(),
            });
        });
    }
    {
        let eng = engine.clone();
        ui.on_open_url(move |url| {
            let u = url.to_string();
            if let Err(err) = auth::open_in_browser(&u) {
                eng.send(AppCommand::CopyText {
                    text: u,
                    label: format!("Não deu para abrir o navegador ({err}); link copiado!"),
                });
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_refresh_lobby(move || eng.send(AppCommand::RefreshLobby));
    }
    {
        let eng = engine.clone();
        ui.on_search_changed(move |q| eng.send(AppCommand::SearchChanged(q.to_string())));
    }

    // Google account + account friends + DMs
    {
        let eng = engine.clone();
        ui.on_start_google_login(move || eng.send(AppCommand::StartGoogleLogin));
    }
    {
        let eng = engine.clone();
        ui.on_apply_session_token(move |tok| {
            eng.send(AppCommand::ApplySessionToken(tok.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_save_account_username(move |u| {
            eng.send(AppCommand::SaveAccountUsername(u.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_sign_out_account(move || eng.send(AppCommand::SignOutAccount));
    }
    {
        let eng = engine.clone();
        ui.on_request_account_friend(move |u| {
            eng.send(AppCommand::RequestAccountFriend(u.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_accept_account_friend(move |id| {
            if id > 0 {
                eng.send(AppCommand::AcceptAccountFriend(i64::from(id)));
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_remove_account_friend(move |id| {
            if id > 0 {
                eng.send(AppCommand::RemoveAccountFriend(i64::from(id)));
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_open_dm(move |id| {
            if id > 0 {
                eng.send(AppCommand::OpenDm(i64::from(id)));
            }
        });
    }
    {
        let eng = engine.clone();
        ui.on_close_dm(move || eng.send(AppCommand::CloseDm));
    }
    {
        let eng = engine.clone();
        ui.on_send_dm(move |text| eng.send(AppCommand::SendDm(text.to_string())));
    }

    // Groups navigation & actions
    {
        let eng = engine.clone();
        ui.on_select_home(move || eng.send(AppCommand::SelectHome));
    }
    {
        let eng = engine.clone();
        ui.on_select_group(move |id| eng.send(AppCommand::SelectGroup(i64::from(id))));
    }
    {
        let eng = engine.clone();
        ui.on_select_group_channel(move |id| {
            eng.send(AppCommand::SelectGroupChannel(i64::from(id)));
        });
    }
    {
        let eng = engine.clone();
        ui.on_send_group_chat(move |text| eng.send(AppCommand::SendGroupChat(text.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_create_group(move |name| eng.send(AppCommand::CreateGroup(name.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_join_invite(move |raw| eng.send(AppCommand::JoinInvite(raw.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_add_group_channel(move |name| {
            eng.send(AppCommand::AddGroupChannel(name.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_add_group_room(move |name| eng.send(AppCommand::AddGroupRoom(name.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_rename_group(move |name| eng.send(AppCommand::RenameGroup(name.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_pick_group_icon(move || eng.send(AppCommand::PickGroupIcon));
    }
    {
        let eng = engine.clone();
        ui.on_clear_group_icon(move || eng.send(AppCommand::ClearGroupIcon));
    }
    {
        let eng = engine.clone();
        ui.on_reinvite_group(move || eng.send(AppCommand::ReinviteGroup));
    }
    {
        let eng = engine.clone();
        ui.on_leave_group(move || eng.send(AppCommand::LeaveGroup));
    }
    {
        let eng = engine.clone();
        ui.on_delete_group(move || eng.send(AppCommand::DeleteGroup));
    }
    {
        let eng = engine.clone();
        ui.on_remove_group_channel(move |id| {
            eng.send(AppCommand::RemoveGroupChannel(i64::from(id)));
        });
    }
    {
        let eng = engine.clone();
        ui.on_remove_group_room(move |id| {
            eng.send(AppCommand::RemoveGroupRoom(id.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_kick_group_member(move |id| {
            eng.send(AppCommand::KickGroupMember(i64::from(id)));
        });
    }
    {
        let eng = engine.clone();
        ui.on_pick_profile_photo(move || eng.send(AppCommand::PickProfilePhoto));
    }
    {
        let eng = engine.clone();
        ui.on_clear_profile_photo(move || eng.send(AppCommand::ClearProfilePhoto));
    }
    {
        let eng = engine.clone();
        ui.on_set_banner_color(move |hex| eng.send(AppCommand::SetBannerColor(hex.to_string())));
    }

    // Live appearance preview & persist
    {
        let eng = engine.clone();
        let weak = ui.as_weak();
        ui.on_set_appearance(move |theme, accent| {
            let t = theme.to_string();
            let a = accent.to_string();
            if let Some(w) = weak.upgrade() {
                apply_appearance_to_ui(&w, &t, &a);
            }
            eng.send(AppCommand::SetAppearance {
                theme: t,
                accent: a,
            });
        });
    }

    // Add friend by XXXX-XXXX code
    {
        let eng = engine.clone();
        let weak = ui.as_weak();
        ui.on_add_friend(move |code, label| {
            let Some(norm) = normalize_friend_code(&code) else {
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text(SharedString::from(
                        "Código de amigo inválido (use XXXX-XXXX).",
                    ));
                }
                return;
            };
            eng.send(AppCommand::AddFriend {
                code: norm,
                label: label.trim().to_owned(),
            });
            if let Some(w) = weak.upgrade() {
                w.set_new_friend_code(SharedString::new());
                w.set_new_friend_label(SharedString::new());
            }
        });
    }

    // Save settings
    {
        let eng = engine.clone();
        ui.on_save_settings(
            move |nick,
                  server_url,
                  invisible,
                  noise_mode,
                  master_volume_pct,
                  height,
                  fps,
                  share_audio,
                  ptt_enabled,
                  ptt_key,
                  mute_shortcut,
                  deafen_shortcut| {
                eng.send(AppCommand::SaveSettings(Box::new(SettingsUpdate {
                    nick: nick.to_string(),
                    server_url: server_url.to_string(),
                    invisible,
                    noise_mode: noise_mode.to_string(),
                    master_volume_pct,
                    height: height.clamp(480, 1440) as u32,
                    fps: fps.clamp(15, 60) as u32,
                    share_audio,
                    ptt_enabled,
                    ptt_key: ptt_key.to_string(),
                    mute_shortcut: mute_shortcut.to_string(),
                    deafen_shortcut: deafen_shortcut.to_string(),
                })));
            },
        );
    }

    // Audio device selection
    {
        let eng = engine.clone();
        ui.on_refresh_audio_devices(move || {
            eng.send(AppCommand::RefreshAudioDevices);
        });
    }
    {
        let eng = engine.clone();
        ui.on_select_input_device(move |id| {
            eng.send(AppCommand::SelectInputDevice(id.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_select_output_device(move |id| {
            eng.send(AppCommand::SelectOutputDevice(id.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_set_autostart(move |on| eng.send(AppCommand::SetAutostart(on)));
    }
    {
        let eng = engine.clone();
        ui.on_set_minimize_to_tray(move |on| eng.send(AppCommand::SetMinimizeToTray(on)));
    }
    {
        let eng = engine.clone();
        ui.on_set_notifications_enabled(move |on| {
            eng.send(AppCommand::SetNotificationsEnabled(on));
        });
    }
    {
        let eng = engine.clone();
        ui.on_set_overlay_enabled(move |on| eng.send(AppCommand::SetOverlayEnabled(on)));
    }
    {
        let eng = engine.clone();
        ui.on_set_overlay_corner(move |c| eng.send(AppCommand::SetOverlayCorner(c.to_string())));
    }
    {
        let eng = engine.clone();
        ui.on_begin_hotkey_capture(move |target| {
            eng.send(AppCommand::BeginHotkeyCapture(target.to_string()));
        });
    }
    {
        let eng = engine.clone();
        ui.on_cancel_hotkey_capture(move || eng.send(AppCommand::CancelHotkeyCapture));
    }
    {
        let eng = engine.clone();
        ui.on_reset_default_shortcuts(move || eng.send(AppCommand::ResetDefaultShortcuts));
    }

    // System tray & secondary-instance deep-link handoff (Windows)
    let tray = {
        let eng = engine.clone();
        let weak = ui.as_weak();
        desktop_shell::TrayService::start(move |ev| match ev {
            desktop_shell::TrayEvent::ShowWindow => {
                let ui_c = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ui_c.upgrade() {
                        w.window().set_minimized(false);
                        let _ = w.show();
                    }
                });
            }
            desktop_shell::TrayEvent::ToggleMute => eng.send(AppCommand::ToggleMute),
            desktop_shell::TrayEvent::LeaveRoom => eng.send(AppCommand::LeaveRoom),
            desktop_shell::TrayEvent::OpenDeepLink(target) => {
                let ui_c = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ui_c.upgrade() {
                        w.window().set_minimized(false);
                        let _ = w.show();
                    }
                });
                eng.send(AppCommand::JoinInvite(target));
            }
            desktop_shell::TrayEvent::Quit => {
                eng.send(AppCommand::Shutdown);
                let _ = slint::quit_event_loop();
            }
        })
    };
    tray.set_tooltip("CPX Call");

    // On Windows, closing the window keeps the app running in the system tray
    // when `minimize_to_tray` is enabled (matching the Tauri Windows app).
    #[cfg(windows)]
    {
        let weak = ui.as_weak();
        ui.window().on_close_requested(move || {
            if let Some(w) = weak.upgrade() {
                if w.get_minimize_to_tray() {
                    let _ = w.hide();
                    if w.get_in_room() && w.get_notifications_enabled() {
                        notify::send_notification(
                            "CPX Call",
                            "O app continua na bandeja do sistema enquanto você está em call.",
                        );
                    }
                    return slint::CloseRequestResponse::KeepWindowShown;
                }
            }
            slint::CloseRequestResponse::HideWindow
        });
    }

    // Optional CLI deep link (`cpxcall://...`) or direct room ID (`cpx-app <room-id>`)
    let start_hidden = desktop_shell::launched_hidden() && cli_deep_link.is_none();
    if let Some(target) = cli_deep_link {
        engine.send(AppCommand::JoinInvite(target));
    } else if let Some(room_arg) = std::env::args()
        .skip(1)
        .find(|arg| arg != desktop_shell::HIDDEN_FLAG && !arg.starts_with('-'))
    {
        engine.send(AppCommand::JoinRoom(room_arg));
    }

    #[cfg(windows)]
    {
        if !start_hidden {
            ui.show()?;
            desktop_shell::apply_dark_titlebar();
            slint::Timer::single_shot(std::time::Duration::from_millis(120), || {
                desktop_shell::apply_dark_titlebar();
            });
        }
    }
    #[cfg(not(windows))]
    {
        let _ = start_hidden;
        ui.show()?;
    }

    let result = ui.run();
    engine.send(AppCommand::Shutdown);
    result
}
