//! Downweave desktop app.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assist;
mod automation;
mod autostart;
mod capture;
mod categories;
mod checklist;
mod details;
mod dialogs;
mod extras;
mod frame;
mod grab;
mod help;
mod history;
mod icons;
mod insight;
mod lanes;
mod lang;
mod media;
mod menubar;
mod notify;
mod overview;
mod palette;
mod progress;
mod push;
mod queues;
mod settings;
mod stats;
mod table;
mod theme;
mod together;
mod toolbox;
mod tray;
mod updates;
mod widgets;
mod window_state;

use std::time::Duration;

use downweave_core::remote::{self, RemoteError};
use downweave_core::{Capture, Engine, EngineOptions, Error};

/// What the command line asked for.
#[derive(Debug, Default)]
pub struct Launch {
    /// `downweave-gui <URL>...` queues the URLs (handy for "Open with" and scripts).
    pub urls: Vec<String>,
    /// `--background`: start minimised (used by "Start with your computer").
    pub background: bool,
    /// `--setup-extension`: open the browser-extension setup (used by the installer).
    pub setup_extension: bool,
    /// `--quit`: ask a running Downweave to quit and wait for it (used by the installer).
    pub quit: bool,
}

impl Launch {
    fn from_args() -> Self {
        Self::parse(std::env::args().skip(1))
    }

    fn parse(args: impl Iterator<Item = String>) -> Self {
        let mut launch = Launch::default();
        for arg in args {
            match arg.as_str() {
                // The browser extension starts the app with a `downweave:` address.
                // Any web page could open one too, so what follows is never used.
                a if a.get(..10).is_some_and(|s| s.eq_ignore_ascii_case("downweave:")) => launch.background = true,
                "--background" | "--minimized" => launch.background = true,
                "--setup-extension" => launch.setup_extension = true,
                "--quit" => launch.quit = true,
                a if a.contains("://") => launch.urls.push(a.to_owned()),
                _ => {}
            }
        }
        launch
    }
}

fn main() -> eframe::Result {
    let launch = Launch::from_args();
    if launch.quit {
        let config = match EngineOptions::try_peek_config(&EngineOptions::default_data_dir()) {
            Ok(config) => config.unwrap_or_default(),
            Err(error) => {
                error_box(&error.to_string());
                return Ok(());
            }
        };
        // Nothing to report: the installer carries on either way.
        let _ = remote::quit(&config, Duration::from_secs(15));
        return Ok(());
    }
    let runtime =
        tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("downweave-engine").build().map_err(
            |e| {
                error_box(&format!(
                    "Downweave could not start its background workers ({e}). Close other applications and try again."
                ));
                eframe::Error::AppCreation(Box::new(e))
            },
        )?;
    let engine = {
        let _guard = runtime.enter();
        match Engine::start(EngineOptions::persistent()) {
            Ok(engine) => engine,
            Err(Error::Locked(_)) => {
                hand_over(&launch);
                std::process::exit(0);
            }
            Err(e) => {
                error_box(&format!("Downweave could not start:\n\n{e}"));
                std::process::exit(1);
            }
        }
    };

    // A login start must never flash a window: create it hidden when the tray
    // is there to bring it back (`App::park` shows it minimised when it isn't).
    let start_hidden = launch.background && cfg!(any(windows, target_os = "macos")) && engine.config().minimize_to_tray;
    let mut viewport = egui::ViewportBuilder::default()
        .with_visible(!start_hidden)
        .with_title("Downweave")
        .with_app_id("dev.downweave.Downweave")
        // Room for the list with the inspector beside it; shrunk to fit small screens at start-up.
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([680.0, 460.0])
        .with_icon(app_icon());
    if !engine.config().system_title_bar {
        // Downweave's header is the title bar: it holds the menus, search and
        // window buttons. macOS keeps its own traffic lights over the sidebar.
        viewport = if cfg!(target_os = "macos") {
            viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false)
        } else {
            viewport.with_decorations(false)
        };
    }
    // Window size and position are remembered next to the other data.
    let persistence_path = engine.data_dir().map(|d| d.join("window.ron"));
    if let Some(path) = &persistence_path {
        window_state::repair(path);
    }
    let options = eframe::NativeOptions { persistence_path, viewport, ..Default::default() };
    eframe::run_native(
        "Downweave",
        options,
        Box::new(|cc| Ok(Box::new(app::DownweaveApp::new(cc, runtime, engine, launch)))),
    )
}

/// Downweave is already running: pass the URLs on and bring its window forward,
/// instead of failing with "already in use".
fn hand_over(launch: &Launch) {
    let config = match EngineOptions::try_peek_config(&EngineOptions::default_data_dir()) {
        Ok(config) => config.unwrap_or_default(),
        Err(error) => {
            error_box(&error.to_string());
            return;
        }
    };
    #[cfg(windows)]
    // SAFETY: plain Win32 call without pointers. Lets the running instance take
    // the foreground, which Windows otherwise reserves for the process the user
    // just started (this one).
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
            windows_sys::Win32::UI::WindowsAndMessaging::ASFW_ANY,
        );
    }
    // The other instance may still be starting up (double-click, login item).
    let mut attempt = 0;
    let shown = loop {
        let result = if launch.urls.is_empty() {
            Ok(())
        } else {
            let captures: Vec<Capture> =
                launch.urls.iter().map(|url| Capture { url: url.clone(), ..Default::default() }).collect();
            remote::add(&config, &captures).map(drop)
        };
        let result = result.and_then(|()| if launch.background { Ok(true) } else { remote::show(&config) });
        match result {
            Err(RemoteError::NotRunning(_)) if attempt < 10 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(300));
            }
            other => break other,
        }
    };
    match shown {
        Ok(false) if launch.urls.is_empty() => error_box(
            "Downweave is already running in a terminal (the `downweave` dashboard).\n\nQuit it there (press q) to open the desktop app.",
        ),
        Err(RemoteError::Disabled) => error_box(
            "Downweave is already running.\n\nIts window could not be brought forward because browser integration is turned off. Look for Downweave in the taskbar.",
        ),
        Err(e) => error_box(&format!(
            "Downweave is already running, but it did not answer ({e}).\n\nIf you can't find its window, end \"downweave-gui\" in your system's task manager and start Downweave again."
        )),
        Ok(_) => {}
    }
}

fn error_box(text: &str) {
    rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Downweave").set_description(text).show();
}

/// The app icon, 128×128 RGBA (rendered by `tools/gen_icons.py`).
pub const ICON_RGBA: &[u8] = include_bytes!("../assets/icon-128.rgba");

fn app_icon() -> egui::IconData {
    egui::IconData { rgba: ICON_RGBA.to_vec(), width: 128, height: 128 }
}

#[cfg(test)]
mod tests {
    use super::Launch;

    #[test]
    fn a_downweave_address_only_starts_the_app() {
        let parse = |args: &[&str]| Launch::parse(args.iter().map(|a| (*a).to_owned()));
        for address in ["downweave:start", "Downweave://https://evil.example/x.exe", "downweave:--quit"] {
            let l = parse(&[address]);
            assert!(l.background && l.urls.is_empty() && !l.quit && !l.setup_extension, "{address}");
        }
        assert_eq!(parse(&["https://example.org/a.zip"]).urls.len(), 1);
    }
}
