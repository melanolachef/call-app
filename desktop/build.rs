fn main() {
    // Declares the app's own commands so capabilities/remote.json can allow
    // exactly them (and nothing else) for the remote page.
    let manifest = tauri_build::AppManifest::new().commands(&[
        "set_ptt_key",
        "set_shortcuts",
        "app_version",
        "set_sound_shortcuts",
        "overlay_update",
        "set_close_to_tray",
        "autostart_status",
        "set_autostart",
        "notify",
        "window_control",
        "open_url",
        "update_status",
        "install_update",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("failed to run tauri-build");
}
