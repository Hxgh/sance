#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core;
mod desktop;
mod kit {
    pub mod hotkey;
    pub mod lifecycle;
    pub mod macos;
    #[allow(dead_code)]
    pub mod shell;
    pub mod shortcuts;
    pub mod update;
    pub mod update_verify;
    pub mod updater;
    pub mod window;
    pub mod windows;
}
#[allow(dead_code)]
mod platform;

const SINGLE_INSTANCE_MAGIC: &str = "sance-desktop-focus";

fn instance_port_file() -> std::path::PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return std::path::PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("io.hxgh.sance")
            .join("instance.port");
    }
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return std::path::PathBuf::from(local)
            .join("io.hxgh.sance")
            .join("instance.port");
    }
    std::env::temp_dir().join("io.hxgh.sance.port")
}

fn main() {
    let port_file = instance_port_file();
    let Some(instance) = kit::lifecycle::SingleInstance::acquire(&port_file, SINGLE_INSTANCE_MAGIC)
    else {
        return;
    };

    let autostart_launch = std::env::args().any(|a| a == "--autostart");

    let app = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("sance-media", |ctx, req, responder| {
            if ctx.webview_label() != "main" {
                return responder.respond(
                    tauri::http::Response::builder()
                        .status(403)
                        .body(Vec::new())
                        .unwrap(),
                );
            }
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(desktop::media_request(&app, req))
            });
        })
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(move |app| {
            desktop::setup(app.handle(), Some(instance.clone()), autostart_launch)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            desktop::get_state,
            desktop::set_tray,
            desktop::set_auto_fallback,
            desktop::set_login,
            desktop::set_language,
            desktop::set_header,
            desktop::shortcut_recording,
            desktop::set_shortcut,
            desktop::restore_default_shortcut,
            desktop::reset_window,
            desktop::sync_snap_button,
            desktop::open_url,
            desktop::trigger_capture,
            desktop::pin_entry,
            desktop::copy_entry_image,
            desktop::save_entry_as,
            desktop::run_entry_ocr,
            desktop::translate_entry,
            desktop::set_translate_api_key,
            desktop::check_permissions,
            desktop::authorize_permission,
            desktop::request_screen_capture_permission,
            desktop::request_accessibility_permission,
            desktop::open_system_settings,
            desktop::relaunch_app,
            desktop::list_library,
            desktop::set_retention,
            desktop::set_retention_pools,
            desktop::set_recording_prefs,
            desktop::stop_recording,
            desktop::cancel_recording,
            desktop::open_library_dir,
            desktop::copy_entry_file,
            desktop::reveal_entry_file,
            desktop::convert_entry_to_gif,
            desktop::set_protected_entry,
            desktop::take_pending_detail,
            desktop::toggle_saved,
            desktop::delete_entry,
            desktop::clear_unpinned_unsaved,
            desktop::restore_all_interactive,
            desktop::set_control_snap,
            desktop::set_capture_frame_color,
            desktop::set_capture_prefs,
            desktop::reset_all_settings,
            desktop::set_translate_config,
            desktop::update_state,
            desktop::check_update,
            desktop::download_update,
            desktop::pause_update,
            desktop::cancel_update,
            desktop::install_update,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Sance desktop application");

    app.run(|app_handle, event| {
        desktop::handle_run_event(app_handle, &event);
    });
}
#[cfg(all(test, unix))]
#[test]
fn media_rejects_symlink() {
    use crate::core::{
        frame::new_entry_id,
        history::{RetentionPolicy, tests::sample},
        media,
        storage::LibraryDb,
    };
    let dir = std::env::temp_dir().join(new_entry_id());
    let db = LibraryDb::open(&dir, 1, &RetentionPolicy::default()).unwrap();
    let id = new_entry_id();
    db.insert_entry(&sample(&id, 1, 1), Some(b"original"), None)
        .unwrap();
    let root = db.root().unwrap();
    std::os::unix::fs::symlink(
        root.join(format!("originals/{id}.png")),
        root.join(format!("thumbs/{id}.png")),
    )
    .unwrap();
    let req = tauri::http::Request::builder()
        .uri(format!("sance-media://localhost/thumb-{id}.png"))
        .body(vec![])
        .unwrap();
    assert_eq!(
        media::handle(&req, |d, i, x| media::path(&db, d, i, x)).status(),
        404
    );
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
