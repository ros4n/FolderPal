use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::contract;
use crate::sessions;
use crate::state::{AppState, Shared};

fn session_label(state: &AppState) -> &'static str {
    if state.session().is_some() {
        "Stop session"
    } else {
        "Start session"
    }
}

pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Keeps the tray menu's session toggle in step with the actual session state.
pub fn refresh(state: &AppState) {
    if let Some(item) = state.tray_session_item.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = item.set_text(session_label(state));
    }
}

pub fn build(app: &AppHandle, state: &Shared) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Open FolderPal", true, None::<&str>)?;
    let session = MenuItem::with_id(app, "session", session_label(state), true, None::<&str>)?;
    let scan = MenuItem::with_id(app, "scan", "Scan folders now", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit FolderPal", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[&show, &session, &scan, &PredefinedMenuItem::separator(app)?, &quit],
    )?;
    *state.tray_session_item.lock().unwrap_or_else(|e| e.into_inner()) = Some(session);

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("FolderPal")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let state = app.state::<Shared>().inner().clone();
            match event.id.as_ref() {
                "show" => show_main(app),
                "session" => {
                    let result = if state.session().is_some() {
                        sessions::stop(app, &state)
                    } else {
                        sessions::start(app, &state, "", "Started from the tray").map(|_| ())
                    };
                    if let Err(err) = result {
                        eprintln!("tray session toggle failed: {err}");
                    }
                }
                "scan" => {
                    contract::scan_in_background(app.clone(), state);
                }
                "quit" => {
                    state.monitor.lock().unwrap_or_else(|e| e.into_inner()).shutdown();
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}
