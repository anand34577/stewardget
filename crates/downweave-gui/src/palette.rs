//! The command palette (Ctrl+K): one box to reach any page, setting, action or download.

use downweave_core::DownloadId;
use egui::{Key, vec2};

use crate::app::{AfterAll, DownweaveApp, ListFilter, Page};
use crate::dialogs::modal;
use crate::icons::Icon;
use crate::lang::{Hint, RichText, Say};
use crate::settings::Tab;

#[derive(Default)]
pub struct Palette {
    query: String,
    cursor: usize,
    focus: bool,
    /// Every setting: its page, name and help text.
    settings: Vec<crate::settings::Entry>,
}

#[derive(Clone)]
enum Command {
    Page(Page),
    Settings(Tab),
    AddUrl,
    Import,
    PauseAll,
    ResumeAll,
    ClearCompleted,
    Shortcuts,
    RetryFailed,
    NewQueue,
    Grab,
    Media,
    Series,
    Zip,
    CarryIn,
    Repair,
    Phone,
    Limit,
    PauseFor(u64),
    OpenFolder,
    Messages,
    Guide,
    After(AfterAll),
    Quit,
    Setting(crate::settings::Entry),
    Filter(ListFilter),
    Download(DownloadId),
}

impl DownweaveApp {
    pub fn open_palette(&mut self) {
        self.palette_box = Some(Palette { focus: true, ..Palette::default() });
    }

    fn palette_commands(&self, query: &str, settings: &[crate::settings::Entry]) -> Vec<(Icon, String, Command)> {
        let mut all: Vec<(Icon, String, Command)> = vec![
            (Icon::Plus, "Add downloads…".into(), Command::AddUrl),
            (Icon::FolderOpen, "Import links from a file…".into(), Command::Import),
            (Icon::Play, "Start all downloads".into(), Command::ResumeAll),
            (Icon::Pause, "Pause all downloads".into(), Command::PauseAll),
            (Icon::Checks, "Clear completed downloads".into(), Command::ClearCompleted),
            (Icon::Retry, "Retry failed downloads".into(), Command::RetryFailed),
            (Icon::Gauge, "Change the speed limit…".into(), Command::Limit),
            (Icon::Video, "Get video or audio from a page…".into(), Command::Media),
            (Icon::Globe, "Get all files from a web page…".into(), Command::Grab),
            (Icon::Layers, "Add a numbered series of files…".into(), Command::Series),
            (Icon::Archive, "Look inside an online ZIP…".into(), Command::Zip),
            (Icon::Drive, "Carry on a download from another computer…".into(), Command::CarryIn),
            (Icon::Checks, "Check and repair a file…".into(), Command::Repair),
            (Icon::Export, "Send files to a phone…".into(), Command::Phone),
            (Icon::Queue, "New queue…".into(), Command::NewQueue),
            (Icon::FolderOpen, "Open the download folder".into(), Command::OpenFolder),
            (Icon::Inbox, "Recent messages".into(), Command::Messages),
            (Icon::Info, "Help".into(), Command::Guide),
            (Icon::Keyboard, "Keyboard shortcuts".into(), Command::Shortcuts),
            (Icon::Inbox, "Show all downloads".into(), Command::Filter(ListFilter::All)),
            (Icon::Alert, "Show failed downloads".into(), Command::Filter(ListFilter::Failed)),
            (Icon::Download, "Show running downloads".into(), Command::Filter(ListFilter::Active)),
            (Icon::History, "Go to History".into(), Command::Page(Page::History)),
            (Icon::Gauge, "Go to Overview".into(), Command::Page(Page::Overview)),
            (Icon::Chart, "Go to Statistics".into(), Command::Page(Page::Stats)),
            (
                Icon::Sliders,
                "Go to Tools: duplicates, leftovers, check links, back up".into(),
                Command::Page(Page::Tools),
            ),
            (Icon::Power, "Quit Downweave".into(), Command::Quit),
        ];
        for (minutes, label) in crate::assist::PAUSES {
            all.push((Icon::Pause, format!("Pause everything for {label}"), Command::PauseFor(minutes)));
        }
        for action in AfterAll::ALL {
            let label = format!("When all downloads finish: {}", action.label().to_lowercase());
            all.push((Icon::Power, label, Command::After(action)));
        }
        for (tab, icon, name) in Tab::ALL {
            all.push((icon, format!("Settings › {name}"), Command::Settings(tab)));
        }
        let needle = query.trim().to_lowercase();
        let mut out: Vec<_> =
            all.into_iter().filter(|(_, l, _)| needle.is_empty() || crate::lang::finds(l, &needle)).collect();
        if !needle.is_empty() {
            for e in crate::settings::find_settings(settings, &needle).into_iter().take(8) {
                let page = Tab::ALL.iter().find(|(t, _, _)| *t == e.tab).map_or("", |(_, _, n)| *n);
                let label = format!("{} \u{2013} Settings \u{203a} {page}", e.label);
                out.push((Icon::Gear, label, Command::Setting(e.clone())));
            }
            let downloads = self
                .snap
                .downloads
                .iter()
                .filter(|d| d.file_name.to_lowercase().contains(&needle))
                .take(8)
                .map(|d| (Icon::Download, d.file_name.clone(), Command::Download(d.id)));
            out.extend(downloads);
        }
        out.truncate(if needle.is_empty() { 14 } else { 20 });
        out
    }

    pub fn palette_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut pal) = self.palette_box.take() else { return };
        let p = self.palette;
        let mut run = None;
        let m = modal("downweave-palette", &p).show(ctx, |ui| {
            ui.set_width(crate::dialogs::fit_width(ctx, crate::dialogs::FORM_W));
            let edit = ui.add(
                crate::widgets::input(&mut pal.query)
                    .hint("Type a command, page, setting or download name…")
                    .desired_width(f32::INFINITY),
            );
            if pal.focus {
                edit.request_focus();
                pal.focus = false;
                pal.settings = self.collect_settings(ui);
            }
            if edit.changed() {
                pal.cursor = 0;
            }
            let items = self.palette_commands(&pal.query, &pal.settings);
            let last = items.len().saturating_sub(1);
            let moved = ui.input(|i| i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp));
            ui.input(|i| {
                if i.key_pressed(Key::ArrowDown) {
                    pal.cursor = (pal.cursor + 1).min(last);
                }
                if i.key_pressed(Key::ArrowUp) {
                    pal.cursor = pal.cursor.saturating_sub(1);
                }
            });
            if ui.input(|i| i.key_pressed(Key::Enter))
                && let Some((_, _, c)) = items.get(pal.cursor)
            {
                run = Some(c.clone());
            }
            ui.add_space(6.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            if items.is_empty() {
                ui.label(RichText::new("Nothing matches.").color(p.text_dim));
            }
            let max = (ui.ctx().content_rect().height() - 180.0).max(160.0);
            egui::ScrollArea::vertical().max_height(max).auto_shrink([false, true]).show(ui, |ui| {
                for (n, (icon, label, cmd)) in items.iter().enumerate() {
                    let selected = n == pal.cursor;
                    // The whole row is the target and the highlight, not just its text.
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), egui::Sense::click());
                    if selected || resp.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            egui::CornerRadius::same(crate::theme::radius::SM),
                            if selected { p.accent.gamma_multiply(0.18) } else { p.card_hover },
                        );
                    }
                    let icon_rect =
                        egui::Rect::from_center_size(rect.left_center() + vec2(16.0, 0.0), vec2(14.0, 14.0));
                    crate::icons::paint(ui.painter(), icon_rect, *icon, if selected { p.accent } else { p.text_dim });
                    ui.painter().say(
                        rect.left_center() + vec2(36.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::proportional(crate::theme::size::MD),
                        if selected { p.text } else { p.text_dim },
                    );
                    if selected && moved {
                        ui.scroll_to_rect(rect, None);
                    }
                    resp.widget_info(|| crate::lang::selected(egui::Role::Button, true, selected, label));
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        run = Some(cmd.clone());
                    }
                }
            });
        });
        if let Some(cmd) = run {
            self.run_command(cmd, ctx);
        } else if !m.should_close() {
            self.palette_box = Some(pal);
        }
    }

    fn run_command(&mut self, cmd: Command, ctx: &egui::Context) {
        let mut quit = false;
        match cmd {
            Command::Page(page) => self.page = page,
            Command::Settings(tab) => self.open_settings(tab),
            Command::AddUrl => self.open_add(None),
            Command::Import => self.import_links(),
            Command::PauseAll => self.engine.pause_all(),
            Command::PauseFor(minutes) => self.pause_for(minutes),
            Command::ResumeAll => self.engine.resume_all(),
            Command::ClearCompleted => self.clear_completed(),
            Command::Shortcuts => self.shortcuts_open = true,
            Command::RetryFailed => self.retry_failed(),
            Command::NewQueue => self.open_queue_dialog(None),
            Command::Grab => self.grab_dialog = Some(crate::grab::GrabDialog::new(None)),
            Command::Media => {
                let dir = self.cfg.download_dir.display().to_string();
                self.media_dialog = Some(crate::media::MediaDialog::new(None, dir));
            }
            Command::Series => self.open_series(),
            Command::Zip => self.open_zip(String::new(), Default::default()),
            Command::CarryIn => self.pick_carried(),
            Command::Repair => self.open_repair(None),
            Command::Phone => self.pick_for_phone(),
            Command::Limit => self.limit_dialog = Some(self.snap.speed_limit),
            Command::OpenFolder => {
                let dir = self.cfg.download_dir.clone();
                self.open_path(&dir);
            }
            Command::Messages => self.messages_open = true,
            Command::Guide => self.help_open = Some(0),
            Command::After(action) => self.after_all = action,
            Command::Quit => quit = true,
            Command::Setting(entry) => self.jump_to_setting(&entry),
            Command::Filter(f) => {
                self.page = Page::Downloads;
                self.filter = f;
            }
            Command::Download(id) => {
                self.page = Page::Downloads;
                self.filter = ListFilter::All;
                self.search.clear();
                self.selection.clear();
                self.selection.insert(id);
                self.cursor = Some(id);
                self.anchor = Some(id);
                self.scroll_to = Some(id);
            }
        }
        if quit {
            self.quit(ctx);
        }
    }

    /// Tries every failed download again.
    pub fn retry_failed(&mut self) {
        let ids: Vec<_> =
            self.snap.downloads.iter().filter(|d| d.status == downweave_core::Status::Failed).map(|d| d.id).collect();
        for id in ids {
            let r = self.engine.resume(id);
            self.report(r);
        }
    }
}
