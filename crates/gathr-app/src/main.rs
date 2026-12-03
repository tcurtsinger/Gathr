//! Gathr's window (0012): it shows the web UI and holds no state but, in memory, for each chat that
//! needs the person, whether it was told, whether a pause holds it, and what waited on the person in
//! it at its last read (0058). Installed, it finds the service on the data folder or starts
//! `gathrd` beside it, and signs in through a one-time link (0004).
//! Closing it hides it to the tray (the menu bar on macOS); Quit there stops the service and the
//! window. Opening Gathr again shows the same window: one per data folder.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod follow;
mod notify;
mod update;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use gathr::data::{DataDir, ServiceInfo};
use gathr::{http, launch, platform};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::NewWindowResponse;
use tauri::{
    AppHandle, Context, Manager, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent, Wry,
};

fn main() {
    let opened = Instant::now();
    let context = tauri::generate_context!();
    // `gathr dev --window`: the UI's dev server, which adds the token itself. Closing it quits.
    // Its `--data` is the dev service's folder, which keeps the webview's data as a test folder's does.
    if let Some(ui) = arg("--ui") {
        let title = arg("--title").unwrap_or_else(|| "Gathr".into());
        return dev(context, parse(&ui), title, arg("--data").map(PathBuf::from));
    }
    // `GATHR_DATA` for a Mac app bundle on a test folder: a bundle can't pass arguments, only its
    // `LSEnvironment`, and macOS ignores `HOME` there. Debug builds only, so a stray variable
    // never points the person's installed Gathr at another folder.
    let test_data = cfg!(debug_assertions).then(|| std::env::var_os("GATHR_DATA"));
    let data = arg("--data")
        .map(PathBuf::from)
        .or_else(|| test_data.flatten().map(PathBuf::from));
    let data = DataDir::new(data.unwrap_or_else(platform::default_data_dir));
    installed(context, data, opened);
}

fn dev(context: Context<Wry>, url: tauri::Url, title: String, data: Option<PathBuf>) {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            window(app.handle(), url, &title, data.as_deref())?.show()?;
            Ok(())
        })
        .run(context)
        .unwrap_or_else(|e| exit(&format!("Start failed: {e}")));
}

/// The data folder, and the service on it once reached: Quit stops that one.
struct Service {
    data: DataDir,
    info: Mutex<Option<ServiceInfo>>,
    /// Showing "Start failed": the window tries again by itself until it reaches one.
    failed: AtomicBool,
}

fn installed(mut context: Context<Wry>, data: DataDir, opened: Instant) {
    // Made now, so the first launch keys the folder as every later one does. A folder that can't
    // be made fails in `connect`, with the reason shown.
    let _ = std::fs::create_dir_all(data.path());
    let key = launch::folder_key(data.path(), &platform::default_data_dir());
    if let Some(key) = &key {
        context.config_mut().identifier.push_str(key);
    }
    let test_folder = key.map(|_| data.path().to_path_buf());
    let app = tauri::Builder::default()
        // A second launch on this folder hands over to this one and exits before its own setup runs.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            reopen(app, "second launch", None)
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(Service {
            data,
            info: Mutex::new(None),
            failed: AtomicBool::new(false),
        })
        .manage(update::Updates::default())
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let shown = window.hide();
                let attrs = serde_json::json!({});
                report(
                    window.app_handle(),
                    "gathr.ui.window.hide",
                    Instant::now(),
                    &attrs,
                    shown.err().map(|e| e.to_string()),
                );
            }
        })
        .setup(move |app| {
            let (url, started) = connect(app.handle());
            let window = window(app.handle(), url, "Gathr", test_folder.as_deref())?;
            tray(app.handle())?;
            // Started at login (`gathr::platform::login`), or after an update made while hidden:
            // in the tray, its window ready to show. After an update, as it was before.
            let restarted = update::restarted(app.state::<Service>().data.path());
            let at_login = std::env::args().any(|a| a == "--hidden");
            let hidden = restarted.unwrap_or(at_login);
            if !hidden {
                window.show()?;
            }
            if let Some(started) = started {
                let attrs = serde_json::json!({ "started_service": started, "hidden": hidden });
                report(app.handle(), "gathr.ui.window.open", opened, &attrs, None);
            }
            update::run(app.handle());
            follow::run(app.handle());
            notify::run(app.handle(), restarted.is_some());
            Ok(())
        })
        .build(context)
        .unwrap_or_else(|e| exit(&format!("Start failed: {e}")));
    app.run(|app, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => reopen(app, "dock", None),
        // Quit in the tray, Cmd+Q, or the system ending the session: the service goes too, gently.
        // Not for an update: only the window restarts.
        RunEvent::Exit => {
            let updates = app.try_state::<update::Updates>();
            if updates.is_some_and(|u| u.installing.load(Ordering::SeqCst)) {
                return;
            }
            app.state::<Service>().failed.store(false, Ordering::SeqCst);
            if let Some(info) = app.state::<Service>().info.lock().unwrap().take() {
                let _ = http::call(info.port, &info.token, "POST", "/api/shutdown");
            }
        }
        _ => {}
    });
}

/// The service, found or started, kept for Quit, and a one-time link into it (and whether this
/// started it); or a page saying why it couldn't be reached.
fn connect(app: &AppHandle) -> (tauri::Url, Option<bool>) {
    let service = app.state::<Service>();
    let reached = launch::beside_me("gathrd")
        .and_then(|gathrd| launch::find_or_start(&service.data, &gathrd))
        .and_then(|found| Ok((launch::one_time_link(&found.info)?, found)));
    match reached {
        Ok((url, found)) => {
            *service.info.lock().unwrap() = Some(found.info);
            (parse(&url), Some(found.started))
        }
        Err(why) => {
            service.failed.store(true, Ordering::SeqCst);
            (failed_page(&why), None)
        }
    }
}

/// Shows the hidden window. The service may have stopped meanwhile: then it's found or started
/// again, as a fresh launch would, and the window loads it. With a chat, the page opens it.
fn reopen(app: &AppHandle, via: &'static str, chat: Option<String>) {
    let app = app.clone();
    // Off the event loop: starting the service can take a while.
    std::thread::spawn(move || {
        let opened = Instant::now();
        let Some(window) = app.get_webview_window("main") else {
            return;
        };
        let mut started = Some(false);
        if !still_running(&app) {
            let url;
            (url, started) = connect(&app);
            if let Err(e) = frame(&window, &url).and_then(|()| window.navigate(url)) {
                report(
                    &app,
                    "gathr.ui.window.reopen",
                    opened,
                    &serde_json::json!({}),
                    Some(e.to_string()),
                );
            }
        }
        let shown = window
            .unminimize()
            .and_then(|()| window.show())
            .and_then(|()| window.set_focus())
            .and_then(|()| match &chat {
                Some(chat) => window.eval(format!("window.gathrOpenChat?.({chat:?})")),
                None => Ok(()),
            });
        let attrs = serde_json::json!({ "via": via, "started_service": started });
        report(
            &app,
            "gathr.ui.window.reopen",
            opened,
            &attrs,
            shown.err().map(|e| e.to_string()),
        );
    });
}

/// Whether the service the window shows still answers on its folder.
fn still_running(app: &AppHandle) -> bool {
    let service = app.state::<Service>();
    let Some(known) = service.info.lock().unwrap().clone() else {
        return false;
    };
    ServiceInfo::read(&service.data).is_ok_and(|now| now.pid == known.pid)
        && http::call(known.port, &known.token, "GET", "/health").is_ok_and(|r| r.status == 200)
}

/// A window on a test folder, or a dev window, keeps its webview's data apart from the installed
/// Gathr's: on Windows in `<data>/webview`, so deleting the folder leaves nothing behind; on the Mac
/// (14 and later) in a WebKit store of the folder's own, outside it, as WKWebView takes no folder.
fn window(
    app: &AppHandle,
    url: tauri::Url,
    title: &str,
    test_folder: Option<&Path>,
) -> tauri::Result<WebviewWindow> {
    let page = url.clone();
    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title(title)
        .inner_size(1440.0, 900.0)
        .min_inner_size(960.0, 600.0)
        // The caller shows it once built: a close while WebView2 was still being set up skipped the
        // close handler and quit Gathr.
        .visible(false)
        // A file dropped on the chat reaches the page: on Windows, Tauri's own handler takes the drop.
        .disable_drag_drop_handler()
        // The right-click menu's Paste reads the clipboard: without this, WebView2 refuses the read.
        .enable_clipboard_access()
        // With no handler, the webview drops a link's new window: nothing opens.
        .on_new_window(|url, _| {
            open_in_browser(&url);
            NewWindowResponse::Deny
        });
    if let Some(data) = test_folder {
        builder = builder
            .data_directory(data.join("webview"))
            .data_store_identifier(launch::webview_store(data));
    }
    // No system title bar: the page's top line moves the window and, on Windows, holds its three buttons (0070).
    // Windows keeps the system's border, shadow and resizing edges; the Mac keeps its own three buttons.
    #[cfg(windows)]
    {
        builder = builder.decorations(false).shadow(true);
    }
    #[cfg(target_os = "macos")]
    {
        builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
    }
    let window = builder.build()?;
    frame(&window, &page)?;
    Ok(window)
}

/// The window's frame for the page it loads. "Start failed" is a file, which draws no top line and may
/// not call the window: it gets the system's title bar back, so the window can still be moved and closed.
fn frame(window: &WebviewWindow, page: &tauri::Url) -> tauri::Result<()> {
    let drawn = page.scheme() != "file";
    #[cfg(windows)]
    window.set_decorations(!drawn)?;
    #[cfg(target_os = "macos")]
    window.set_title_bar_style(match drawn {
        true => tauri::TitleBarStyle::Overlay,
        false => tauri::TitleBarStyle::Visible,
    })?;
    Ok(())
}

/// The tray icon (the menu bar on macOS). On Windows a click opens the window and the menu is on
/// the right button; on macOS a click opens the menu, as menu bar items do.
fn tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", "Pause all", true, None::<&str>)?;
    let resume = MenuItem::with_id(app, "resume", "Resume all", false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &pause, &resume, &quit])?;
    app.manage(PauseItems { pause, resume });
    show_paused(app);
    let mut builder = TrayIconBuilder::new()
        .tooltip("Gathr")
        .menu(&menu)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => reopen(app, "tray", None),
            "pause" => pause_all(app, true),
            "resume" => pause_all(app, false),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            // The pause may have changed elsewhere since: read before the menu opens.
            if matches!(event, TrayIconEvent::Enter { .. }) {
                show_paused(tray.app_handle());
            }
            let click = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            );
            if cfg!(windows) && click {
                reopen(tray.app_handle(), "tray", None);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// The tray's Pause all and Resume all, enabled by whether the whole app is paused.
struct PauseItems {
    pause: MenuItem<Wry>,
    resume: MenuItem<Wry>,
}

/// Pauses or resumes the whole app (0010): running turns finish, nothing new starts on its own.
fn pause_all(app: &AppHandle, pause: bool) {
    let app = app.clone();
    std::thread::spawn(move || {
        let since = Instant::now();
        let Some(info) = app.state::<Service>().info.lock().unwrap().clone() else {
            return;
        };
        let path = if pause {
            "/api/pauses"
        } else {
            "/api/pauses/resume"
        };
        let body = serde_json::json!({ "scope": "app" });
        let failed = match http::send(info.port, &info.token, "POST", path, &body) {
            Ok(r) if r.status == 200 => None,
            Ok(r) => Some(format!("{} {}", r.status, r.body)),
            Err(e) => Some(e.to_string()),
        };
        let attrs = serde_json::json!({ "pause": pause });
        report(&app, "gathr.ui.tray.pause", since, &attrs, failed);
        show_paused(&app);
    });
}

/// Enables Pause all or Resume all by the app's pause, as the service has it now.
fn show_paused(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let Some(info) = app.state::<Service>().info.lock().unwrap().clone() else {
            return;
        };
        let Ok(answer) = http::call(info.port, &info.token, "GET", "/api/pauses") else {
            return;
        };
        let paused = gathr::notice::app_paused(&answer.json());
        let items = app.state::<PauseItems>();
        let _ = items.pause.set_enabled(!paused);
        let _ = items.resume.set_enabled(paused);
    });
}

/// What the window did, recorded with the service's own events.
fn report(
    app: &AppHandle,
    name: &str,
    since: Instant,
    attrs: &serde_json::Value,
    error: Option<String>,
) {
    let Some(info) = app.state::<Service>().info.lock().unwrap().clone() else {
        return;
    };
    let body = serde_json::json!({
        "name": name,
        "duration_ms": since.elapsed().as_millis() as u64,
        "attrs": attrs,
        "error": error,
    });
    let _ = http::send(info.port, &info.token, "POST", "/api/ui/events", &body);
}

/// A page saying why the service couldn't be reached. Its crash log is in `gathr diag health`.
/// A file, since Tauri takes a `data:` address only with a feature that adds crates.
fn failed_page(why: &gathr::Error) -> tauri::Url {
    let text = format!("Start failed\n\n{why}\n\nMore: gathr diag health");
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>Gathr</title>\
         <body style='font:14px system-ui;margin:2em;white-space:pre-wrap'>{}</body>",
        text.replace('&', "&amp;").replace('<', "&lt;")
    );
    let file = std::env::temp_dir().join("gathr-start-failed.html");
    std::fs::write(&file, html)
        .unwrap_or_else(|e| exit(&format!("Start failed: {why} (and its page: {e})")));
    tauri::Url::from_file_path(&file).unwrap_or_else(|()| exit(&format!("Start failed: {why}")))
}

fn arg(name: &str) -> Option<String> {
    std::env::args().skip_while(|a| a != name).nth(1)
}

fn parse(url: &str) -> tauri::Url {
    url.parse()
        .unwrap_or_else(|e| exit(&format!("Start failed: {url} isn't an address ({e})")))
}

/// A link that opens a new window goes to the person's own browser; the window shows only Gathr.
fn open_in_browser(url: &tauri::Url) {
    let _ = platform::open_browser(url.as_str());
}

fn exit(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(2)
}
