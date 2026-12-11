//! Carry's Linux app (docs/bridge.md): a tray icon, and a window with the web UI that is created
//! when opened and destroyed when closed (no hidden WebView in memory). The window's one command,
//! `carry(method, args)`, goes to carryd over its Unix socket; the app answers `pickFolder`,
//! `openUrl`, `installUpdate` and `requestAccess` itself.
//!
//! `--window` (Steam's Game Mode, docs/options.md §10): no tray, the window full screen, and the
//! app quits when it closes (carryd keeps syncing).

mod bridge;

use bridge::Bridge;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

/// Quit was chosen: the window's end is the app's end, not a return to the tray.
static QUITTING: AtomicBool = AtomicBool::new(false);
/// Started with `--window`: Game Mode, where there is no tray.
static WINDOW_MODE: AtomicBool = AtomicBool::new(false);

/// Back to the tray with the memory of a fresh start. WebKit keeps its network process and the
/// app keeps its heap after the window is gone (about 240 MB more than a fresh tray app), so
/// the app starts itself again in place (same process, `--tray`). Nothing is lost: everything
/// lives in carryd.
fn back_to_tray() {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--tray").collect();
    args.push("--tray".into());
    let e = std::process::Command::new(exe).args(args).exec();
    // only returns when it failed: then the app simply stays as it is
    eprintln!("carry: can't restart lighter: {e}");
}

fn io_error(message: &str) -> Value {
    json!({ "code": "io", "message": message })
}

/// Opens the window, or brings the existing one forward.
fn show_window(app: &AppHandle) {
    let app2 = app.clone();
    // windows are made on the main thread (GTK)
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = app2.get_webview_window("main") {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            return;
        }
        let full = WINDOW_MODE.load(Ordering::SeqCst);
        if let Err(e) =
            WebviewWindowBuilder::new(&app2, "main", WebviewUrl::App("index.html".into()))
                .title("Carry")
                .inner_size(480.0, 780.0)
                .min_inner_size(360.0, 520.0)
                .fullscreen(full)
                .build()
        {
            eprintln!("carry: can't open the window: {e}");
        }
    });
}

fn open_url(app: &AppHandle, url: &str) -> Result<Value, Value> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(io_error("Carry only opens web pages."));
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map(|_| json!({}))
        .map_err(|_| io_error("Can't open the browser."))
}

fn dispatch(app: &AppHandle, method: &str, args: Value) -> Result<Value, Value> {
    match method {
        "pickFolder" => {
            let folder = app
                .dialog()
                .file()
                .set_title("Pick a folder")
                .blocking_pick_folder()
                .and_then(|p| p.into_path().ok())
                .map(|p| p.to_string_lossy().into_owned());
            Ok(json!({ "folder": folder }))
        }
        "openUrl" | "installUpdate" => open_url(app, args["url"].as_str().unwrap_or("")),
        "requestAccess" => Ok(json!({})),
        _ => app.state::<Arc<Bridge>>().call(method, args),
    }
}

/// The window's one command (web/src/lib/native.ts).
#[tauri::command]
async fn carry(app: AppHandle, method: String, args: Option<Value>) -> Result<Value, Value> {
    let args = args.unwrap_or_else(|| json!({}));
    // carryd's calls can take minutes (a sign-in, a run): off the async workers
    tauri::async_runtime::spawn_blocking(move || dispatch(&app, &method, args))
        .await
        .map_err(|_| io_error("Something went wrong."))?
}

fn main() {
    let tray_only = std::env::args().any(|a| a == "--tray");
    let window_mode = std::env::args().any(|a| a == "--window");
    WINDOW_MODE.store(window_mode, Ordering::SeqCst);
    let mut builder = tauri::Builder::default();
    if !window_mode {
        // first: a second launch only opens the window of the running one. Not in Game Mode:
        // Steam follows the process it started, which must be the one showing the window
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app)
        }));
    }
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![carry])
        .on_window_event(|window, event| {
            if let WindowEvent::Destroyed = event
                && window.label() == "main"
                && WINDOW_MODE.load(Ordering::SeqCst)
            {
                QUITTING.store(true, Ordering::SeqCst);
                window.app_handle().exit(0);
                return;
            }
            if let WindowEvent::Destroyed = event
                && window.label() == "main"
                && !QUITTING.load(Ordering::SeqCst)
                && std::env::var_os("CARRY_KEEP_PROCESS").is_none()
            {
                back_to_tray();
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let bridge = Arc::new(Bridge::new(handle.clone()));
            app.manage(bridge.clone());
            // connect now: starts carryd if needed, and hears `open` while no window is there
            std::thread::spawn(move || {
                let _ = bridge.ensure();
            });

            if window_mode {
                show_window(&handle);
                return Ok(());
            }
            let open = MenuItem::with_id(app, "open", "Open Carry", true, None::<&str>)?;
            let sync = MenuItem::with_id(app, "sync", "Sync now", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &sync, &quit])?;
            let mut tray = TrayIconBuilder::with_id("carry")
                .tooltip("Carry")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_window(app),
                    "sync" => {
                        let app = app.clone();
                        std::thread::spawn(move || {
                            let _ = app.state::<Arc<Bridge>>().call("syncNow", json!({}));
                        });
                    }
                    "quit" => {
                        QUITTING.store(true, Ordering::SeqCst);
                        app.exit(0)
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
                        show_window(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            if !tray_only {
                show_window(&handle);
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Carry couldn't start");

    app.run(|_app, event| {
        // closing the window destroys it (then back_to_tray); the app stays in the tray until
        // Quit (which has a code)
        if let RunEvent::ExitRequested {
            code: None, api, ..
        } = event
            && !WINDOW_MODE.load(Ordering::SeqCst)
        {
            api.prevent_exit();
        }
    });
}
