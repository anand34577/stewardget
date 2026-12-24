//! The menu bar (File, Tasks, Tools, Help) and the keyboard shortcuts sheet.

use downweave_core::Status;
use egui::Ui;

use crate::app::{AfterAll, DownweaveApp, Page, menu_item};
use crate::dialogs::{ASK_W, dialog, footer, scroll_body};
use crate::icons::Icon;
use crate::lang::RichText;
use crate::widgets::{self, ButtonKind};

/// Shortcut, what it does.
const SHORTCUTS: [(&str, &str); 18] = [
    ("Ctrl+K", "Find any page, setting or download"),
    ("Ctrl+N", "Add downloads"),
    ("Ctrl+V", "Add the link on the clipboard"),
    ("Ctrl+O", "Import links from a file"),
    ("Ctrl+F", "Search the list"),
    ("Ctrl+A", "Select every download in view"),
    ("↑ ↓ · Page Up/Down", "Move through the list"),
    ("Home · End", "First or last download"),
    ("Shift+↑ ↓ · Shift+click", "Select a range"),
    ("Ctrl+click", "Add to or remove from the selection"),
    ("Space", "Pause or resume the selection"),
    ("Enter · double-click", "Open a finished file, or the progress window"),
    ("F2 · Alt+Enter", "Properties"),
    ("Delete", "Remove from the list"),
    ("Shift+Delete", "Remove and delete the files"),
    ("Ctrl+,", "Settings"),
    ("F1", "This list"),
    ("Ctrl+Q", "Quit Downweave"),
];

impl DownweaveApp {
    /// The menu titles. Returns where the last one ends, as the menu bar
    /// itself takes the whole row.
    pub fn menu_bar(&mut self, ui: &mut Ui) -> f32 {
        egui::MenuBar::new()
            .ui(ui, |ui| {
                ui.menu_button(crate::lang::own("File"), |ui| self.file_menu(ui));
                ui.menu_button(crate::lang::own("Tasks"), |ui| self.tasks_menu(ui));
                ui.menu_button(crate::lang::own("Tools"), |ui| self.tools_menu(ui));
                ui.menu_button(crate::lang::own("Help"), |ui| self.help_menu(ui)).response.rect.right()
            })
            .inner
    }

    /// The same menus folded into one, for narrow windows.
    pub fn menu_bar_compact(&mut self, ui: &mut Ui) -> f32 {
        egui::MenuBar::new()
            .ui(ui, |ui| {
                ui.menu_button(crate::lang::own("Menu"), |ui| {
                    ui.menu_button(crate::lang::own("File"), |ui| self.file_menu(ui));
                    ui.menu_button(crate::lang::own("Tasks"), |ui| self.tasks_menu(ui));
                    ui.menu_button(crate::lang::own("Tools"), |ui| self.tools_menu(ui));
                    ui.menu_button(crate::lang::own("Help"), |ui| self.help_menu(ui));
                })
                .response
                .rect
                .right()
            })
            .inner
    }

    fn file_menu(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if menu_item(ui, &p, Icon::Plus, "Add downloads…  Ctrl+N", true) {
            self.open_add(None);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Layers, "Numbered series of files…", true) {
            self.open_series();
            ui.close();
        }
        if menu_item(ui, &p, Icon::Globe, "Get all files from a web page…", true) {
            self.grab_dialog = Some(crate::grab::GrabDialog::new(None));
            ui.close();
        }
        if menu_item(ui, &p, Icon::Video, "Get video or audio from a page…", true) {
            let dir = self.engine.config().download_dir.display().to_string();
            self.media_dialog = Some(crate::media::MediaDialog::new(None, dir));
            ui.close();
        }
        if menu_item(ui, &p, Icon::Archive, "Look inside an online ZIP…", true) {
            self.open_zip(String::new(), Default::default());
            ui.close();
        }
        if menu_item(ui, &p, Icon::Drive, "Carry on a download from another computer…", true) {
            self.pick_carried();
            ui.close();
        }
        ui.separator();
        if menu_item(ui, &p, Icon::Import, "Import links…  Ctrl+O", true) {
            self.import_links();
            ui.close();
        }
        let n = if self.selection.is_empty() { self.visible_rows().len() } else { self.selection.len() };
        if menu_item(ui, &p, Icon::Export, &format!("Export {n} links…"), n > 0) {
            self.export_links();
            ui.close();
        }
        ui.separator();
        if menu_item(ui, &p, Icon::Power, "Quit Downweave  Ctrl+Q", true) {
            self.quit(ui.ctx());
            ui.close();
        }
    }

    fn tasks_menu(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let sel = self.selected_views();
        let can_resume = sel.iter().any(|d| d.status.can_resume());
        let can_pause = sel.iter().any(|d| d.status.can_pause());
        let has_sel = !sel.is_empty();
        let single = self.single_selected();
        let can_refresh = single.as_ref().is_some_and(|d| d.status != Status::Completed);
        let can_watch = single.as_ref().is_some_and(|d| d.status != Status::Completed);
        if menu_item(ui, &p, Icon::Play, "Resume  Space", can_resume) {
            self.resume_selected();
            ui.close();
        }
        if menu_item(ui, &p, Icon::Pause, "Pause  Space", can_pause) {
            self.pause_selected();
            ui.close();
        }
        if menu_item(ui, &p, Icon::Retry, "Start over…", has_sel) {
            self.restart_selected();
            ui.close();
        }
        if menu_item(ui, &p, Icon::Link, "Refresh link…", can_refresh)
            && let Some(d) = &single
        {
            self.open_refresh(d);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Eye, "Progress window", can_watch)
            && let Some(d) = &single
        {
            self.open_progress(d.id);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Sliders, "Properties…  F2", single.is_some())
            && let Some(d) = &single
        {
            self.open_properties(d);
            ui.close();
        }
        ui.separator();
        if menu_item(ui, &p, Icon::Trash, "Remove from list  Del", has_sel) {
            self.remove_selected(false);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Trash, "Remove and delete files  Shift+Del", has_sel) {
            self.remove_selected(true);
            ui.close();
        }
        ui.separator();
        if menu_item(ui, &p, Icon::Play, "Start all", true) {
            self.engine.resume_all();
            ui.close();
        }
        if menu_item(ui, &p, Icon::Pause, "Pause all", true) {
            self.engine.pause_all();
            ui.close();
        }
        ui.menu_button(crate::lang::own("        Pause for a while"), |ui| {
            for (minutes, label) in crate::assist::PAUSES {
                if ui.button(crate::lang::own(label)).clicked() {
                    self.pause_for(minutes);
                    ui.close();
                }
            }
        });
        let failed = self.tally.count(|s| s == Status::Failed);
        if menu_item(ui, &p, Icon::Retry, &format!("Retry {failed} failed"), failed > 0) {
            self.retry_failed();
            ui.close();
        }
        let done = self.tally.count(|s| s == Status::Completed);
        if menu_item(ui, &p, Icon::Checks, &format!("Clear {done} completed from the list"), done > 0) {
            self.clear_completed();
            ui.close();
        }
    }

    fn tools_menu(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if menu_item(ui, &p, Icon::Calendar, "Queues & schedule…", true) {
            self.open_settings(crate::settings::Tab::Scheduler);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Queue, "New queue…", true) {
            self.open_queue_dialog(None);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Sliders, "Clean up, check links, back up…", true) {
            self.page = Page::Tools;
            ui.close();
        }
        if menu_item(ui, &p, Icon::Checks, "Check and repair a file…", true) {
            self.open_repair(None);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Export, "Send files to a phone…", true) {
            self.pick_for_phone();
            ui.close();
        }
        if menu_item(ui, &p, Icon::Monitor, "Work with my other computers…", true) {
            self.open_settings(crate::settings::Tab::Network);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Chart, "Statistics", true) {
            self.page = Page::Stats;
            ui.close();
        }
        if menu_item(ui, &p, Icon::Globe, "Connect browser…", true) {
            self.open_settings(crate::settings::Tab::Browser);
            ui.close();
        }
        ui.separator();
        ui.menu_button(crate::lang::own("        When all downloads finish"), |ui| {
            for action in AfterAll::ALL {
                if ui.selectable_label(self.after_all == action, crate::lang::own(action.label())).clicked() {
                    self.after_all = action;
                    ui.close();
                }
            }
        });
        ui.separator();
        if menu_item(ui, &p, Icon::Gear, "Settings  Ctrl+,", true) {
            self.open_settings(crate::settings::Tab::General);
            ui.close();
        }
    }

    fn help_menu(&mut self, ui: &mut Ui) {
        let p = self.palette;
        for (i, (title, _)) in crate::help::PAGES.iter().enumerate() {
            if menu_item(ui, &p, Icon::Info, title, true) {
                self.help_open = Some(i);
                ui.close();
            }
        }
        ui.separator();
        if menu_item(ui, &p, Icon::Checks, "Setup guide…", true) {
            self.welcome = Some(crate::dialogs::Welcome::again(&self.engine.config()));
            ui.close();
        }
        if menu_item(ui, &p, Icon::Checks, "Setup checklist", true) {
            self.checklist_open = true;
            self.page = Page::Overview;
            ui.close();
        }
        if menu_item(ui, &p, Icon::Inbox, "Recent messages", true) {
            self.messages_open = true;
            ui.close();
        }
        if menu_item(ui, &p, Icon::Keyboard, "Keyboard shortcuts  F1", true) {
            self.shortcuts_open = true;
            ui.close();
        }
        if menu_item(ui, &p, Icon::FolderOpen, "Open data folder", self.engine.data_dir().is_some())
            && let Some(dir) = self.engine.data_dir()
        {
            self.open_path(&dir);
            ui.close();
        }
        if menu_item(ui, &p, Icon::External, "Downweave on GitHub", true) {
            let _ = downweave_core::util::open_url(env!("CARGO_PKG_REPOSITORY"));
            ui.close();
        }
        ui.separator();
        if menu_item(ui, &p, Icon::Info, "About Downweave", true) {
            self.open_settings(crate::settings::Tab::About);
            ui.close();
        }
    }

    pub fn shortcuts_dialog(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            return;
        }
        let p = self.palette;
        let mut close = false;
        let (id, name) = ("downweave-shortcuts", "Keyboard shortcuts");
        let m = dialog(ctx, &p, id, ASK_W, Icon::Keyboard, name, |ui| {
            // Scrolls when the window is short, so Close stays reachable.
            scroll_body(ui, |ui| {
                egui::Grid::new("shortcut-grid").num_columns(2).min_row_height(0.0).spacing([24.0, 6.0]).show(
                    ui,
                    |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.spacing_mut().interact_size.y = 0.0;
                        for (keys, what) in SHORTCUTS {
                            ui.label(RichText::new(keys).family(crate::theme::semi()).color(p.text));
                            ui.label(RichText::new(what).color(p.text_dim));
                            ui.end_row();
                        }
                    },
                );
            });
            footer(ui, |ui| {
                if widgets::button(ui, ButtonKind::Primary, None, "Close", true, &p).clicked() {
                    close = true;
                }
            });
        });
        if close || m.should_close() {
            self.shortcuts_open = false;
        }
    }
}
