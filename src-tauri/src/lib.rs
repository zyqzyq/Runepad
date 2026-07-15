mod commands;
mod menu;
mod utils;

use commands::dir_ops::read_dir;
use commands::elevated_ops::{
    elevated_request_from_args, get_elevated_launch, initialize_elevated_mode,
    launch_elevated_editor, ElevatedModeState,
};
use commands::file_ops::{get_file_metadata, read_file, write_file};
use commands::menu_ops::set_app_menu_locale;
use commands::session_ops::{
    clear_session, flush_session_cache, load_session, load_session_preview, save_session,
    SessionCache,
};
use commands::system_ops::{get_launch_files, launch_files_from_args, OPEN_FILES_EVENT};
use commands::watch_ops::{sync_watched_dirs, unwatch_dir, WatchState};
use commands::window_ops::{
    finish_window_close, restore_main_window_before_show, reveal_main_window, WINDOW_CLOSING_EVENT,
};
use menu::{
    MENU_APP_ACTION_EVENT, MENU_APP_SETTINGS, MENU_EDIT_ACTION_EVENT, MENU_EDIT_FIND,
    MENU_EDIT_REPLACE, MENU_FILE_ACTION_EVENT, MENU_FILE_CLOSE, MENU_FILE_CLOSE_FOLDER,
    MENU_FILE_NEW, MENU_FILE_OPEN, MENU_FILE_OPEN_FOLDER, MENU_FILE_RECENT, MENU_FILE_SAVE,
};
use std::ffi::OsString;
use tauri::{Emitter, Manager, WindowEvent};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let elevated_request = elevated_request_from_args();
    let is_elevated = elevated_request.is_some();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(ElevatedModeState::default())
        .manage(WatchState::default())
        .manage(SessionCache::default());
    let builder = if is_elevated {
        builder
    } else {
        builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let files = launch_files_from_args(
                args.into_iter().map(OsString::from),
                Some(std::path::Path::new(&cwd)),
            );
            if files.is_empty() {
                return;
            }

            if let Some(window) = app.get_webview_window("main") {
                reveal_main_window(&window);
            }
            let _ = app.emit(OPEN_FILES_EVENT, files);
        }))
    };
    let setup_request = elevated_request.clone();
    builder
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                if let Some(request_path) = setup_request.as_deref() {
                    initialize_elevated_mode(app.handle(), request_path)
                        .map_err(std::io::Error::other)?;
                    let _ = window.set_title("Runepad (Administrator)");
                } else {
                    restore_main_window_before_show(app.handle(), &window);
                }
                reveal_main_window(&window);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.emit(WINDOW_CLOSING_EVENT, ());
            }
        })
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            if matches!(
                id,
                MENU_FILE_NEW
                    | MENU_FILE_OPEN
                    | MENU_FILE_RECENT
                    | MENU_FILE_OPEN_FOLDER
                    | MENU_FILE_CLOSE_FOLDER
                    | MENU_FILE_SAVE
                    | MENU_FILE_CLOSE
            ) {
                let _ = app.emit(MENU_FILE_ACTION_EVENT, id);
            } else if matches!(id, MENU_EDIT_FIND | MENU_EDIT_REPLACE) {
                let _ = app.emit(MENU_EDIT_ACTION_EVENT, id);
            } else if id == MENU_APP_SETTINGS {
                let _ = app.emit(MENU_APP_ACTION_EVENT, id);
            }
        })
        .invoke_handler(tauri::generate_handler![
            read_file,
            get_file_metadata,
            write_file,
            get_elevated_launch,
            launch_elevated_editor,
            read_dir,
            get_launch_files,
            save_session,
            load_session,
            load_session_preview,
            clear_session,
            sync_watched_dirs,
            unwatch_dir,
            finish_window_close,
            set_app_menu_locale
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(move |app_handle, event| {
            if !is_elevated && matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                if let Some(cache) = app_handle.try_state::<SessionCache>() {
                    let _ = flush_session_cache(app_handle, &cache);
                }
            }
        });
}
