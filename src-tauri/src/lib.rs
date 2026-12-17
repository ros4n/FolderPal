mod backup;
mod catalog;
mod commands;
mod contract;
mod db;
mod delivery;
mod engine;
mod error;
mod explorer;
#[cfg(test)]
mod integration;
mod models;
mod monitor;
mod pro;
mod quarantine;
mod report;
mod rules;
mod safety;
mod sessions;
mod state;
mod task;
mod tray;
#[cfg(windows)]
mod usn;
mod util;

use std::path::PathBuf;

use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use state::{AppState, Shared};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(explorer::Pending(std::sync::Mutex::new(explorer::parse(
            std::env::args().collect(),
        ))))
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if let Some(action) = explorer::parse(args) {
                *app.state::<explorer::Pending>().0.lock().unwrap() = Some(action);
                let _ = app.emit_to("main", "launch-action", ());
            }
            tray::show_main(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            let shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
            if let Err(error) = app
                .global_shortcut()
                .on_shortcut(shortcut, |app, _, event| {
                    if event.state() == ShortcutState::Released {
                        tray::show_main(app);
                        let _ = app.emit_to("main", "toggle-workspace", ());
                    }
                })
            {
                eprintln!("Could not register the workspace shortcut: {error}");
            }
            // FOLDERPAL_DATA_DIR relocates the database, e.g. for a portable install.
            let data_dir = match std::env::var_os("FOLDERPAL_DATA_DIR") {
                Some(dir) => PathBuf::from(dir),
                None => app.path().app_data_dir()?,
            };
            std::fs::create_dir_all(&data_dir)?;
            let conn = db::open(&data_dir.join("folderpal.db"))?;
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let state = AppState::new(conn, tx, data_dir.canonicalize()?)?;
            app.manage(state.clone());

            let handle = app.handle().clone();
            tray::build(&handle, &state)?;
            tauri::async_runtime::spawn(engine::run(handle.clone(), state.clone(), rx));
            state.rebuild_monitor();
            contract::scan_in_background(handle, state);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<Shared>();
                if state.config().settings.close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    state
                        .monitor
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .shutdown();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            catalog::search_files,
            catalog::cancel_task,
            quarantine::duplicates,
            quarantine::duplicate_batch,
            backup::backup,
            explorer::explorer_menu,
            explorer::open_file,
            explorer::take_launch_action,
            commands::rule_pack,
            commands::import_rules,
            commands::get_status,
            commands::add_folder,
            commands::update_folder,
            commands::remove_folder,
            commands::scan_folders,
            commands::list_rules,
            commands::save_rule,
            commands::delete_rule,
            commands::check_pattern,
            commands::list_violations,
            commands::dismiss_violation,
            commands::clear_resolved_violations,
            commands::list_sessions,
            commands::start_session,
            commands::stop_session,
            commands::delete_session,
            commands::session_stats,
            commands::session_events,
            commands::replay_events,
            commands::search_events,
            commands::export_session,
            commands::get_settings,
            commands::save_settings,
            commands::reveal_path,
            safety::rollback_preview,
            safety::rollback_apply,
            safety::plant_canary,
            delivery::delivery_plan,
            delivery::delivery_apply,
            delivery::delivery_undo,
            report::export_delivery_report,
            report::verify_delivery_report,
            pro::pro_status,
            pro::activate_pro,
            pro::buy_pro,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FolderPal");
}
