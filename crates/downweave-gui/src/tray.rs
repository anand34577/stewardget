//! The notification-area (tray) icon on Windows and the menu-bar icon on
//! macOS: shows the speed, brings the window back, and pauses, resumes or
//! quits without opening it. Linux has none (it would need GTK).

use crate::app::AfterAll;

/// What the user picked from the tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Never produced where there is no tray.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub enum TrayAction {
    Show,
    Add,
    PauseAll,
    /// Pause for this many minutes.
    PauseFor(u64),
    ResumeAll,
    Quit,
    /// A speed limit in bytes per second; 0 for none.
    Limit(u64),
    After(AfterAll),
    OpenFolder,
}

/// The limits offered in the tray menu.
#[cfg(any(windows, target_os = "macos"))]
const LIMITS: [(u64, &str); 6] = [
    (0, "No limit"),
    (512 << 10, "512 KB/s"),
    (1 << 20, "1 MB/s"),
    (2 << 20, "2 MB/s"),
    (5 << 20, "5 MB/s"),
    (10 << 20, "10 MB/s"),
];

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    use std::sync::mpsc::{Receiver, channel};

    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use super::{AfterAll, LIMITS, TrayAction};
    use crate::lang::own;

    enum Raw {
        Icon(TrayIconEvent),
        Menu(MenuEvent),
    }

    pub struct Tray {
        icon: TrayIcon,
        events: Receiver<Raw>,
        items: Vec<(MenuItem, TrayAction)>,
        checks: Vec<(CheckMenuItem, TrayAction)>,
        /// The limit and "when done" the check marks show.
        synced: Option<(u64, AfterAll)>,
        tooltip: String,
    }

    impl Tray {
        pub fn new(ctx: &egui::Context, rgba: Vec<u8>, size: u32) -> Option<Self> {
            let mut items = vec![
                (MenuItem::new(own("Show Downweave"), true, None), TrayAction::Show),
                (MenuItem::new(own("Add download…"), true, None), TrayAction::Add),
                (MenuItem::new(own("Resume all"), true, None), TrayAction::ResumeAll),
                (MenuItem::new(own("Pause all"), true, None), TrayAction::PauseAll),
                (MenuItem::new(own("Open download folder"), true, None), TrayAction::OpenFolder),
                (MenuItem::new(own("Quit Downweave"), true, None), TrayAction::Quit),
            ];
            let menu = Menu::new();
            let (limits, after) = (Submenu::new(own("Speed limit"), true), Submenu::new(own("When all finish"), true));
            let mut checks = Vec::new();
            for (limit, label) in LIMITS {
                let item = CheckMenuItem::new(own(label), true, limit == 0, None);
                limits.append(&item).ok()?;
                checks.push((item, TrayAction::Limit(limit)));
            }
            for action in AfterAll::ALL {
                let item = CheckMenuItem::new(own(action.label()), true, action == AfterAll::Nothing, None);
                after.append(&item).ok()?;
                checks.push((item, TrayAction::After(action)));
            }
            let pauses = Submenu::new(own("Pause for a while"), true);
            let mut timed = Vec::new();
            for (minutes, label) in crate::assist::PAUSES {
                let item = MenuItem::new(own(label), true, None);
                pauses.append(&item).ok()?;
                timed.push((item, TrayAction::PauseFor(minutes)));
            }
            for (i, (item, _)) in items.iter().enumerate() {
                if matches!(i, 2 | 4 | 5) {
                    menu.append(&PredefinedMenuItem::separator()).ok()?;
                }
                if i == 4 {
                    menu.append(&pauses).ok()?;
                    menu.append(&limits).ok()?;
                    menu.append(&after).ok()?;
                }
                menu.append(item).ok()?;
            }
            items.extend(timed);
            let icon = TrayIconBuilder::new()
                .with_icon(Icon::from_rgba(rgba, size, size).ok()?)
                .with_tooltip("Downweave")
                .with_menu(Box::new(menu))
                // Windows convention: left click opens the window, right click the menu.
                .with_menu_on_left_click(cfg!(target_os = "macos"))
                .build()
                .ok()?;
            // Events arrive on the UI thread's message loop; wake egui so they
            // are handled even while the window is minimised.
            let (tx, events) = channel();
            {
                let (tx, ctx) = (tx.clone(), ctx.clone());
                TrayIconEvent::set_event_handler(Some(move |e| {
                    let _ = tx.send(Raw::Icon(e));
                    ctx.request_repaint();
                }));
            }
            {
                let ctx = ctx.clone();
                MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e| {
                    let _ = tx.send(Raw::Menu(e));
                    ctx.request_repaint();
                })));
            }
            Some(Self { icon, events, items, checks, synced: None, tooltip: String::new() })
        }

        pub fn poll(&self) -> Vec<TrayAction> {
            self.events
                .try_iter()
                .filter_map(|raw| match raw {
                    Raw::Icon(TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    })
                    | Raw::Icon(TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }) => {
                        (!cfg!(target_os = "macos")).then_some(TrayAction::Show)
                    }
                    Raw::Icon(_) => None,
                    Raw::Menu(e) => {
                        let plain = self.items.iter().find(|(item, _)| item.id() == e.id()).map(|(_, a)| *a);
                        plain.or_else(|| self.checks.iter().find(|(item, _)| item.id() == e.id()).map(|(_, a)| *a))
                    }
                })
                .collect()
        }

        /// Puts the check marks where the settings are. A click flips a mark by
        /// itself, so they are set again after each one.
        pub fn sync(&mut self, limit: u64, after: AfterAll, clicked: bool) {
            if self.synced == Some((limit, after)) && !clicked {
                return;
            }
            self.synced = Some((limit, after));
            for (item, action) in &self.checks {
                item.set_checked(*action == TrayAction::Limit(limit) || *action == TrayAction::After(after));
            }
        }

        pub fn set_tooltip(&mut self, text: String) {
            if text != self.tooltip {
                let _ = self.icon.set_tooltip(Some(&text));
                self.tooltip = text;
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use super::TrayAction;

    pub struct Tray;

    impl Tray {
        pub fn new(_ctx: &egui::Context, _rgba: Vec<u8>, _size: u32) -> Option<Self> {
            None
        }

        pub fn poll(&self) -> Vec<TrayAction> {
            Vec::new()
        }

        pub fn sync(&mut self, _limit: u64, _after: super::AfterAll, _clicked: bool) {}

        pub fn set_tooltip(&mut self, _text: String) {}
    }
}

pub use imp::Tray;
