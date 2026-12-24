//! Settings page with a tabbed layout.

use downweave_core::util::{format_bytes, format_duration};
use downweave_core::{Accent, ApiState, Category, CloseAction, Config, ExistingFile, Theme};
use egui::{Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::app::DownweaveApp;
use crate::icons::{self, Icon};
use crate::lang::{Hint, RichText, Say, Tip};
use crate::theme::{self, CONTROL_H, Palette};
use crate::widgets::{self, ButtonKind, toggle};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    General,
    Notifications,
    Appearance,
    Connection,
    Network,
    Scheduler,
    Folders,
    Browser,
    Integrations,
    Privacy,
    About,
}

impl Tab {
    pub(crate) const ALL: [(Tab, Icon, &'static str); 11] = [
        (Tab::General, Icon::Gear, "General"),
        (Tab::Notifications, Icon::Inbox, "Notifications"),
        (Tab::Appearance, Icon::Palette, "Appearance"),
        (Tab::Connection, Icon::Gauge, "Downloads"),
        (Tab::Network, Icon::Network, "Network"),
        (Tab::Scheduler, Icon::Queue, "Queues & schedule"),
        (Tab::Folders, Icon::Layers, "Categories"),
        (Tab::Browser, Icon::Globe, "Browser"),
        (Tab::Integrations, Icon::Link, "Video & AI"),
        (Tab::Privacy, Icon::Lock, "Privacy & data"),
        (Tab::About, Icon::Info, "About"),
    ];
}

/// Browsers the extension setup has steps for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Browser {
    Chrome,
    Edge,
    Brave,
    Opera,
    Vivaldi,
    Firefox,
}

impl Browser {
    const ALL: [(Browser, &'static str); 6] = [
        (Browser::Chrome, "Chrome"),
        (Browser::Edge, "Edge"),
        (Browser::Brave, "Brave"),
        (Browser::Opera, "Opera"),
        (Browser::Vivaldi, "Vivaldi"),
        (Browser::Firefox, "Firefox"),
    ];

    /// The browser's extensions page.
    fn page(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome://extensions",
            Browser::Edge => "edge://extensions",
            Browser::Brave => "brave://extensions",
            Browser::Opera => "opera://extensions",
            Browser::Vivaldi => "vivaldi://extensions",
            Browser::Firefox => "about:debugging#/runtime/this-firefox",
        }
    }

    fn developer_mode(self) -> &'static str {
        match self {
            Browser::Edge => "Turn on Developer mode in the left pane (on a narrow window, open the menu first).",
            _ => "Turn on Developer mode in the top-right corner.",
        }
    }
}

const RELEASES: &str = "https://github.com/anand34577/downweave/releases/latest";

impl DownweaveApp {
    pub fn settings_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let mut draft = self.settings_draft.take().unwrap_or_else(|| self.engine.config());
        let saved = self.engine.config();
        let original = self.settings_base.get_or_insert_with(|| saved.clone()).clone();
        let dirty = draft != saved;

        egui::Frame::new().inner_margin(Margin::symmetric(20, 12)).show(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::page_title(ui, "Settings", &p);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let failed = self.settings_auto_error.is_some();
                    if failed {
                        if widgets::button(ui, ButtonKind::Primary, Some(Icon::Retry), "Try again", true, &p).clicked() {
                            self.settings_last_attempt = None;
                        }
                        if widgets::button(ui, ButtonKind::Ghost, None, "Undo my change", true, &p).clicked() {
                            draft = saved.clone();
                            self.settings_base = Some(saved.clone());
                            self.settings_auto_error = None;
                        }
                    }
                    let tab = self.settings_tab;
                    let name = Tab::ALL.iter().find(|(t, _, _)| *t == tab).map_or("", |(_, _, n)| *n);
                    let tip = format!(
                        "Put everything under \u{201c}{name}\u{201d} back to how it was after installing. Your categories, queues and download folder are kept."
                    );
                    if self.settings_search.trim().is_empty()
                        && tab != Tab::About
                        && widgets::button(ui, ButtonKind::Tool, None, "Reset this page", true, &p)
                            .tip(tip)
                            .clicked()
                    {
                        self.settings_undo = Some(draft.clone());
                        restore_section(&mut draft, tab);
                    }
                    if let Some(before) = self.settings_undo.clone() {
                        if before == draft {
                            self.settings_undo = None;
                        } else if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Refresh), "Undo", true, &p)
                            .tip("Bring back the settings from before")
                            .clicked()
                        {
                            draft = before;
                            self.settings_undo = None;
                        }
                    }
                    let (state, color) = if failed {
                        ("Not saved", p.red)
                    } else if dirty {
                        ("Saved when you leave the field", p.text_dim)
                    } else {
                        ("Changes are saved as you make them", p.text_dim)
                    };
                    ui.label(RichText::new(state).size(12.0).color(color));
                });
            });
            if let Some(error) = &self.settings_auto_error {
                ui.add(egui::Label::new(RichText::new(error).color(p.red)).wrap());
            }
            ui.add_space(4.0);
            let search = ui.add(
                widgets::input(&mut self.settings_search)
                    .hint("Search settings…")
                    .margin(Margin { left: 32, right: 10, top: 5, bottom: 5 })
                    .desired_width(280.0),
            );
            crate::icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(search.rect.left_center() + vec2(16.0, 0.0), vec2(14.0, 14.0)),
                Icon::Search,
                if search.has_focus() { p.accent } else { p.text_dim },
            );
            if search.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.settings_search.clear();
            }
            ui.add_space(4.0);
            let searching = !self.settings_search.trim().is_empty();

            let narrow = ui.available_width() < 760.0;
            if searching {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.settings_search_results(ui));
            } else if narrow {
                ui.horizontal_wrapped(|ui| {
                    for (tab, icon, label) in Tab::ALL {
                        if tab_button(ui, icon, label, self.settings_tab == tab, &p, false).clicked() {
                            self.settings_undo = None;
                            self.settings_tab = tab;
                        }
                    }
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.settings_tab_body(ui, &mut draft));
            } else {
                // Two fixed columns: tab list and a scrolling body.
                let full = ui.available_rect_before_wrap();
                let tabs = egui::Rect::from_min_size(full.min, vec2(180.0, full.height()));
                let body = egui::Rect::from_min_max(egui::pos2(full.min.x + 196.0, full.min.y), full.max);
                ui.scope_builder(egui::UiBuilder::new().max_rect(tabs), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (tab, icon, label) in Tab::ALL {
                        if tab_button(ui, icon, label, self.settings_tab == tab, &p, true).clicked() {
                            self.settings_undo = None;
                            self.settings_tab = tab;
                        }
                    }
                });
                ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        ui.set_max_width(820.0_f32.min(body.width()));
                        self.settings_tab_body(ui, &mut draft);
                    });
                });
                ui.allocate_rect(full, Sense::hover());
            }
        });
        // Focus on a button or slider must not prevent applying its change.
        let editing_text = ui
            .ctx()
            .memory(|memory| memory.focused())
            .is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
        // Commit completed edits. Text remains a draft while its input has focus.
        if draft != saved
            && !editing_text
            && !ui.input(|i| i.pointer.any_down())
            && self.settings_last_attempt.as_ref() != Some(&draft)
        {
            self.settings_last_attempt = Some(draft.clone());
            match self.engine.update_config_changes(&original, draft.clone()) {
                Ok(()) => {
                    draft = self.engine.config();
                    self.settings_base = Some(draft.clone());
                    self.settings_auto_error = None;
                    self.apply_appearance(ui.ctx());
                }
                Err(e) => {
                    self.settings_auto_error =
                        Some(format!("This change could not be saved. {}", crate::app::capitalize(&e.to_string())))
                }
            }
        }
        self.settings_draft = Some(draft);
    }

    /// Every setting there is, by running each page in a mode where [`row`] only
    /// notes what it is called.
    pub(crate) fn collect_settings(&mut self, ui: &mut Ui) -> Vec<Entry> {
        let mut draft = self.engine.config();
        let real_tab = self.settings_tab;
        let mut all = Vec::new();
        let mut hidden = ui.new_child(egui::UiBuilder::new().id_salt("settings-index").invisible());
        for (tab, _, _) in Tab::ALL {
            COLLECT.with_borrow_mut(|c| *c = Some(Collected { tab, fold: false, found: Vec::new() }));
            self.settings_tab = tab;
            self.settings_tab_body(&mut hidden, &mut draft);
            if let Some(c) = COLLECT.with_borrow_mut(Option::take) {
                all.extend(c.found);
            }
        }
        self.settings_tab = real_tab;
        all
    }

    /// Opens the page of a setting, scrolls to it and marks it for a moment.
    pub(crate) fn jump_to_setting(&mut self, entry: &Entry) {
        self.open_settings(entry.tab);
        JUMP.with_borrow_mut(|j| {
            *j = Some(Jump { label: entry.label.clone(), open_folds: entry.fold, since: None });
        });
    }

    /// Saves what is still a draft when the settings page is left.
    pub(crate) fn leave_settings(&mut self, ctx: &egui::Context) {
        let Some(draft) = self.settings_draft.take() else { return };
        let base = self.settings_base.take();
        self.settings_auto_error = None;
        self.settings_last_attempt = None;
        self.settings_undo = None;
        let saved = self.engine.config();
        if draft == saved {
            return;
        }
        if let Err(e) = self.engine.update_config_changes(&base.unwrap_or(saved), draft) {
            let red = self.palette.red;
            self.toast(format!("The last settings change was not saved: {e}"), red);
        }
        self.apply_appearance(ctx);
    }

    /// Lists the settings that match the search; clicking one goes to it.
    fn settings_search_results(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let needle = self.settings_search.trim().to_lowercase();
        let index = match self.settings_index.take() {
            Some((text, index)) if text == needle => index,
            _ => self.collect_settings(ui),
        };
        let mut open = None;
        let mut any = false;
        for e in find_settings(&index, &needle) {
            any = true;
            let page = Tab::ALL.iter().find(|(t, _, _)| *t == e.tab).map_or("", |(_, _, n)| *n);
            let r = ui
                .scope(|ui| {
                    ui.label(RichText::new(&e.label).color(p.text));
                    if !e.help.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&e.help).size(12.0).color(p.text_dim)).wrap());
                    }
                    ui.label(RichText::new(format!("in {page}")).size(12.0).color(p.accent));
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.has_focus() {
                widgets::focus_ring(ui, r.rect.expand(4.0), crate::theme::radius::SM, &p);
            }
            r.widget_info(|| crate::lang::labeled(egui::Role::Button, true, format!("{}, in {page}", e.label)));
            if r.clicked() {
                open = Some(e.clone());
            }
            ui.add_space(8.0);
        }
        if !any {
            ui.label(RichText::new("No setting matches that.").color(p.text_dim));
        }
        self.settings_index = Some((needle, index));
        if let Some(entry) = open {
            self.jump_to_setting(&entry);
        }
    }

    fn settings_tab_body(&mut self, ui: &mut Ui, draft: &mut Config) {
        let p = self.palette;
        match self.settings_tab {
            Tab::General => {
                section(ui, &p, "General", |ui| {
                    row(ui, &p, "Download folder", "Where new downloads are saved.", |ui| {
                        let mut dir = draft.download_dir.display().to_string();
                        // Wide enough for a typical path; the full path is in the tooltip.
                        ui.set_max_width(400.0);
                        let (field, browse) =
                            widgets::input_with_button(ui, &mut dir, "", Icon::FolderOpen, "Browse", &p);
                        field.tip(&dir);
                        if browse
                            && let Some(folder) =
                                rfd::FileDialog::new().set_directory(&draft.download_dir).pick_folder()
                        {
                            dir = folder.display().to_string();
                        }
                        draft.download_dir = dir.into();
                    });
                    row(
                        ui,
                        &p,
                        "Sort into category folders",
                        "Video, Music, Archives… each get their own sub-folder.",
                        |ui| {
                            toggle(ui, &mut draft.auto_categorize, &p);
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Start with your computer",
                        "Opens Downweave minimised when you sign in, so browser downloads always reach it. Applies right away.",
                        |ui| {
                            let mut on = self.autostart.unwrap_or(false);
                            if toggle(ui, &mut on, &p).clicked() {
                                if let Err(e) = crate::autostart::set(on) {
                                    let red = self.palette.red;
                                    self.toast(format!("Could not change the login item: {e}"), red);
                                }
                                self.autostart = Some(crate::autostart::is_enabled());
                            }
                        },
                    );
                    row(ui, &p, "Resume on start", "Continue unfinished downloads when Downweave opens.", |ui| {
                        toggle(ui, &mut draft.resume_on_start, &p);
                    });
                    row(ui, &p, "Watch clipboard", "Offer to download file links you copy anywhere.", |ui| {
                        toggle(ui, &mut draft.clipboard_monitor, &p);
                    });
                    row(
                        ui,
                        &p,
                        "Keep the computer awake",
                        "Your computer doesn't go to sleep while something is downloading. The screen can still switch off.",
                        |ui| {
                            toggle(ui, &mut draft.keep_awake, &p);
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Closing the window",
                        "Keep running minimises Downweave, so downloads continue and the browser can still hand it new ones.",
                        |ui| {
                            widgets::segmented(
                                ui,
                                &mut draft.close_action,
                                &[
                                    (CloseAction::Ask, "Ask"),
                                    (CloseAction::Background, "Keep running"),
                                    (CloseAction::Quit, "Quit"),
                                ],
                                &p,
                            );
                        },
                    );
                    if cfg!(any(windows, target_os = "macos")) {
                        row(
                            ui,
                            &p,
                            "Minimise to the tray",
                            "The minimise button and Keep running hide Downweave in the notification area instead of the taskbar. Click its icon to bring it back.",
                            |ui| {
                                toggle(ui, &mut draft.minimize_to_tray, &p);
                            },
                        );
                    }
                });
                section(ui, &p, "Windows that open by themselves", |ui| {
                    row(
                        ui,
                        &p,
                        "New-download window",
                        "For downloads from the browser, show name, size, folder and queue first, with Download now and Download later.",
                        |ui| {
                            toggle(ui, &mut draft.capture_dialog, &p);
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Progress window",
                        "A small window with speed, progress and Pause for each download you start on its own. It says \"Download complete\" at the end. Double-click a running download to open it any time.",
                        |ui| {
                            toggle(ui, &mut draft.progress_window, &p);
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Download complete window",
                        "When a file is done, a small window offers Open and Show in folder, also for files that had no progress window.",
                        |ui| {
                            toggle(ui, &mut draft.completion_dialog, &p);
                        },
                    );
                });
            }
            Tab::Notifications => {
                section(ui, &p, "On this computer", |ui| {
                    row(
                        ui,
                        &p,
                        "Completion sound",
                        "Play the system sound when a download finishes while Downweave is in the background.",
                        |ui| {
                            toggle(ui, &mut draft.completion_sound, &p);
                        },
                    );
                    row(
                        ui,
                        &p,
                        "System notifications",
                        "A message in the corner of the screen when a download finishes or fails while Downweave is in the background, with Open and Show in folder.",
                        |ui| {
                            toggle(ui, &mut draft.notifications, &p);
                        },
                    );
                });
                self.push_sections(ui, draft);
            }
            Tab::Appearance => {
                mention("Dark mode and light mode", "The theme: light, dark, black or the same as your system.");
                section(ui, &p, "Theme", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                        for theme in Theme::ALL {
                            if theme_card(ui, theme, draft.accent, draft.theme == theme, &p).clicked() {
                                draft.theme = theme;
                            }
                        }
                    });
                });
                mention("Colour", "The accent colour of buttons, bars and links.");
                section(ui, &p, "Accent colour", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                        for accent in Accent::ALL {
                            if accent_swatch(ui, accent, draft.accent == accent, &p).clicked() {
                                draft.accent = accent;
                            }
                        }
                    });
                });
                section(ui, &p, "Text and spacing", |ui| {
                    row(ui, &p, "Language", "The language of menus, buttons and messages. Applies right away.", |ui| {
                        let choices = downweave_core::Language::ALL.map(|l| (l, l.label()));
                        widgets::segmented(ui, &mut draft.language, &choices, &p);
                    });
                    row(
                        ui,
                        &p,
                        "Interface size",
                        "Scales everything, dialogs and small windows too. Ctrl + and Ctrl − also work.",
                        |ui| {
                            let mut pct = (draft.ui_scale * 100.0).round() as i32;
                            widgets::segmented(
                                ui,
                                &mut pct,
                                &[
                                    (70, "70%"),
                                    (80, "80%"),
                                    (90, "90%"),
                                    (100, "100%"),
                                    (110, "110%"),
                                    (125, "125%"),
                                    (150, "150%"),
                                ],
                                &p,
                            );
                            draft.ui_scale = pct as f32 / 100.0;
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Compact rows",
                        "One line per download. Off shows the kind of file and the site under each name. Right-click the list's header to pick columns.",
                        |ui| {
                            toggle(ui, &mut draft.compact_rows, &p);
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Card view",
                        "Show downloads as cards with a summary of speed, progress and disk space above them, instead of the list.",
                        |ui| {
                            toggle(ui, &mut draft.card_view, &p);
                        },
                    );
                    row(
                        ui,
                        &p,
                        "System title bar",
                        "Use the operating system's title bar and window buttons instead of Downweave's own header. Takes effect the next time Downweave starts.",
                        |ui| {
                            toggle(ui, &mut draft.system_title_bar, &p);
                        },
                    );
                });
            }
            Tab::Connection => {
                section(ui, &p, "Speed and data", |ui| {
                    row(ui, &p, "Simultaneous downloads", "How many files transfer at the same time.", |ui| {
                        widgets::slider(ui, &mut draft.max_concurrent, 1..=50, "", None, &p);
                    });
                    row(ui, &p, "Speed limit", "For all downloads together. Leave it empty for no limit.", |ui| {
                        widgets::speed_input(ui, "global", &mut draft.speed_limit, 170.0);
                    });
                    row(
                        ui,
                        &p,
                        "Monthly data limit",
                        "For a phone or metered connection: downloads wait once this much has arrived in the calendar month. Leave it empty for no limit.",
                        |ui| {
                            widgets::data_input(ui, "monthly-cap", &mut draft.monthly_cap, 170.0);
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Different limit during set hours",
                        "For example slower during work hours, so the connection stays usable. Overrides the limit above while it runs.",
                        |ui| {
                            toggle(ui, &mut draft.speed_schedule.enabled, &p);
                        },
                    );
                    if draft.speed_schedule.enabled || collecting() {
                        let s = &mut draft.speed_schedule;
                        row(ui, &p, "Limit during those hours", "Leave it empty for no limit.", |ui| {
                            widgets::speed_input(ui, "scheduled", &mut s.limit, 170.0);
                        });
                        row(ui, &p, "Hours", "From 22:00 to 6:00 runs through the night.", |ui| {
                            time_picker(ui, "speed-from", &mut s.start_minute);
                            ui.label(RichText::new("to").color(p.text_dim));
                            time_picker(ui, "speed-to", &mut s.end_minute);
                        });
                        row(ui, &p, "Days", "The days the limit starts on.", |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (i, day) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].iter().enumerate() {
                                if day_chip(ui, day, s.days[i], &p).clicked() {
                                    s.days[i] = !s.days[i];
                                }
                            }
                        });
                    }
                });
                section(ui, &p, "Connections", |ui| {
                    row(
                        ui,
                        &p,
                        "Connections per file",
                        "How many parts of a file are fetched at the same time. 8 to 16 suits most sites; Downweave uses fewer when a site asks for it.",
                        |ui| {
                            widgets::slider(ui, &mut draft.connections, 1..=32, "", None, &p);
                        },
                    );
                    fold(ui, &p, "More connection options", |ui| {
                        row(ui, &p, "Smallest part", "A file is never split into parts smaller than this.", |ui| {
                            widgets::dropdown(&p, "min-split")
                                .width(120.0)
                                .selected_text(format_bytes(draft.min_split_size))
                                .show_ui(ui, |ui| {
                                    for kib in [256u64, 512, 1024, 2048, 4096, 8192] {
                                        ui.selectable_value(
                                            &mut draft.min_split_size,
                                            kib * 1024,
                                            format_bytes(kib * 1024),
                                        );
                                    }
                                });
                        })
                    });
                });
                self.links_section(ui, draft);
                section(ui, &p, "When something goes wrong", |ui| {
                    row(
                        ui,
                        &p,
                        "Retry failed downloads",
                        "When the internet or the site has a problem, try again later by itself. 0 turns this off.",
                        |ui| {
                            widgets::slider(ui, &mut draft.auto_retry, 0..=20, " times", None, &p);
                        },
                    );
                    fold(ui, &p, "More retry options", |ui| {
                        row(ui, &p, "First retry after", "The pause doubles with every attempt.", |ui| {
                            widgets::slider(ui, &mut draft.auto_retry_delay_secs, 5..=600, " s", None, &p);
                        });
                        row(
                            ui,
                            &p,
                            "Quick retries",
                            "How often a broken connection is tried again at once, before the download counts as failed.",
                            |ui| {
                                widgets::slider(ui, &mut draft.max_retries, 0..=50, "", None, &p);
                            },
                        );
                    });
                });
                section(ui, &p, "When a download finishes", |ui| {
                    row(
                        ui,
                        &p,
                        "If the file already exists",
                        "Keep both gives the new file a number, like setup (1).exe.",
                        |ui| {
                            widgets::segmented(
                                ui,
                                &mut draft.existing_file,
                                &[(ExistingFile::Rename, "Keep both"), (ExistingFile::Overwrite, "Replace")],
                                &p,
                            );
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Delete to the Recycle Bin",
                        "Finished files you delete here can be restored. Off: they are gone for good. Unfinished data is always deleted right away.",
                        |ui| {
                            toggle(ui, &mut draft.use_recycle_bin, &p);
                        },
                    );
                    if cfg!(windows) {
                        row(
                            ui,
                            &p,
                            "Mark files as downloaded",
                            "As browsers do, so Windows can warn before an unknown program runs and Office opens documents in Protected View.",
                            |ui| {
                                toggle(ui, &mut draft.mark_from_internet, &p);
                            },
                        );
                    }
                });
                fold(ui, &p, "Automatic steps for finished files", |ui| {
                    row(
                        ui,
                        &p,
                        "Run a program",
                        "For example a virus scanner or an unpacker. {path}, {dir}, {name} and {url} are filled in; quote paths with spaces. No shell is used.",
                        |ui| {
                            let mut command = draft.on_complete_command.clone().unwrap_or_default();
                            ui.add(
                                widgets::input(&mut command)
                                    .hint("\"C:\\Program Files\\7-Zip\\7z.exe\" x {path} -o{dir}")
                                    .desired_width(ui.available_width().min(440.0)),
                            );
                            draft.on_complete_command = Some(command).filter(|c| !c.trim().is_empty());
                        },
                    );
                    command_helpers(ui, &p, &mut draft.on_complete_command);
                    if let Some(scanner) = defender_command() {
                        ui.horizontal(|ui| {
                            ui.add_space(4.0);
                            if widgets::button(
                                ui,
                                ButtonKind::Ghost,
                                Some(Icon::Lock),
                                "Scan with Microsoft Defender",
                                true,
                                &p,
                            )
                            .tip("Fills in the command above, so that every finished file is scanned")
                            .clicked()
                            {
                                draft.on_complete_command = Some(scanner);
                            }
                        });
                    }
                    ui.add_space(8.0);
                    self.actions_section(ui, draft);
                });
            }
            Tab::Network => {
                section(ui, &p, "Network", |ui| {
                    row(
                        ui,
                        &p,
                        "Proxy",
                        "Only if your office or provider told you to use one. Leave it empty otherwise. Starts with http://, https:// or socks5://.",
                        |ui| {
                            let mut proxy = draft.proxy.clone().unwrap_or_default();
                            ui.add(
                                widgets::input(&mut proxy)
                                    .hint("socks5://127.0.0.1:1080")
                                    .desired_width(ui.available_width().min(440.0)),
                            );
                            draft.proxy = Some(proxy).filter(|s| !s.trim().is_empty());
                        },
                    );
                    proxy_test(ui, &p, draft.proxy.as_deref());
                    fold(ui, &p, "More network options", |ui| {
                        row(
                            ui,
                            &p,
                            "Forwarding limit",
                            "How many times a link may send Downweave on to another address.",
                            |ui| {
                                widgets::slider(ui, &mut draft.max_redirects, 1..=50, "", None, &p);
                            },
                        );
                        row(
                            ui,
                            &p,
                            "Wait for an answer",
                            "How long to wait for a site to answer before trying again.",
                            |ui| {
                                widgets::slider(ui, &mut draft.connect_timeout_secs, 3..=120, " s", None, &p);
                            },
                        );
                        row(
                            ui,
                            &p,
                            "Reconnect after silence",
                            "When nothing arrives for this long, the connection is made again.",
                            |ui| {
                                widgets::slider(ui, &mut draft.read_timeout_secs, 5..=300, " s", None, &p);
                            },
                        );
                        row(
                            ui,
                            &p,
                            "Browser name (user agent)",
                            "What Downweave calls itself. Some sites only answer to a browser's name.",
                            |ui| {
                                ui.add(
                                    widgets::input(&mut draft.user_agent)
                                        .desired_width(ui.available_width().min(440.0)),
                                );
                            },
                        );
                        row(
                            ui,
                            &p,
                            "HTTP/1.1 only",
                            "Every part of a file gets a connection of its own, which is usually fastest. Switch it off if a site has trouble.",
                            |ui| {
                                toggle(ui, &mut draft.http1_only, &p);
                            },
                        );
                        row(
                            ui,
                            &p,
                            "Accept invalid certificates",
                            "Dangerous: anyone on the way could swap the file. Only for a server of your own that you trust.",
                            |ui| {
                                toggle(ui, &mut draft.insecure_tls, &p);
                                if draft.insecure_tls {
                                    widgets::status(ui, "insecure", p.red, &p);
                                }
                            },
                        );
                    });
                });
                section(ui, &p, "My other computers", |ui| self.peers_settings(ui, draft));
            }
            Tab::Scheduler => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Queues").size(13.0).family(theme::semi()).color(p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, ButtonKind::Primary, Some(Icon::Plus), "New queue", true, &p).clicked() {
                            self.open_queue_dialog(None);
                        }
                    });
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Each queue runs its downloads in order, with its own limit and schedule. Drag downloads onto a queue in the sidebar, or choose Queue in their menu.",
                        )
                        .size(12.0)
                        .color(p.text_dim),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                // Queues are saved as soon as they are edited, not with the Save button.
                for q in self.engine.config().queues {
                    let count = self.snap.downloads.iter().filter(|d| d.queue == q.id).count();
                    match crate::queues::queue_card(ui, &p, &q, count) {
                        crate::queues::QueueCardAction::Edit => self.open_queue_dialog(Some(q.id)),
                        crate::queues::QueueCardAction::Delete => self.delete_queue = Some(q.id),
                        crate::queues::QueueCardAction::None => {}
                    }
                }
                ui.add_space(4.0);
                section(ui, &p, "When all downloads finish", |ui| {
                    row(
                        ui,
                        &p,
                        "Then",
                        "For this time only. Before the computer sleeps or shuts down, Downweave counts down so that you can cancel.",
                        |ui| {
                            let options = crate::app::AfterAll::ALL.map(|a| (a, a.label()));
                            widgets::segmented(ui, &mut self.after_all, &options, &p);
                        },
                    );
                });
            }
            Tab::Folders => section(ui, &p, "Categories and folders", |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new("Downloads are sorted by file extension. Add your own categories, and choose where each kind of file goes: empty means the download folder (plus a sub-folder when “Sort into category folders” is on).").size(12.0).color(p.text_dim)).wrap());
                });
                ui.add_space(4.0);
                if widgets::button(ui, ButtonKind::Primary, Some(Icon::Plus), "New category", true, &p).clicked() {
                    self.category_dialog = Some(crate::categories::CategoryDialog::create());
                }
                ui.add_space(4.0);
                for c in draft.categories() {
                    let label = draft.category_label(c);
                    row_icon(ui, &p, Icon::for_category(c), p.text_dim, &label, |ui| {
                        let mut text = draft.category_dirs.get(&c).map(|d| d.display().to_string()).unwrap_or_default();
                        let (_, browse) =
                            widgets::input_with_button(ui, &mut text, "default", Icon::FolderOpen, "", &p);
                        if browse
                            && let Some(folder) =
                                rfd::FileDialog::new().set_directory(&draft.download_dir).pick_folder()
                        {
                            text = folder.display().to_string();
                        }
                        if text.trim().is_empty() {
                            draft.category_dirs.remove(&c);
                        } else {
                            // Trimmed on save; trimming here would eat the space typed in "My Videos".
                            draft.category_dirs.insert(c, text.into());
                        }
                    });
                    if let Category::Custom(id) = c {
                        let exts = draft
                            .custom_categories
                            .iter()
                            .find(|x| x.id == id)
                            .map(|x| x.extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(" "))
                            .unwrap_or_default();
                        widgets::split_row(
                            ui,
                            |ui| {
                                ui.add_space(36.0);
                                ui.add(egui::Label::new(RichText::new(exts).size(12.0).color(p.text_dim)).truncate());
                            },
                            |ui| {
                                if widgets::button(ui, ButtonKind::Tool, Some(Icon::Trash), "", true, &p)
                                    .tip("Delete this category. Its files stay where they are.")
                                    .clicked()
                                {
                                    // "Undo" beside the title brings it back.
                                    self.settings_undo = Some(draft.clone());
                                    draft.custom_categories.retain(|x| x.id != id);
                                    draft.category_dirs.remove(&c);
                                }
                                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Edit), "Edit", true, &p).clicked()
                                    && let Some(x) = draft.custom_categories.iter().find(|x| x.id == id)
                                {
                                    self.category_dialog = Some(crate::categories::CategoryDialog::edit(x));
                                }
                            },
                        );
                    }
                }
            }),
            Tab::Browser => {
                self.browser_status(ui);
                section(ui, &p, "Install the extension", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        widgets::segmented(ui, &mut self.setup_browser, &Browser::ALL, &p);
                    });
                    ui.add_space(4.0);
                    self.browser_steps(ui);
                });
                section(ui, &p, "Browser integration", |ui| {
                    row(
                        ui,
                        &p,
                        "Take over browser downloads",
                        "Downloads started in your browser go to Downweave. When Downweave isn't running, the browser keeps them.",
                        |ui| {
                            toggle(ui, &mut draft.api_enabled, &p);
                        },
                    );
                    fold(ui, &p, "More browser options", |ui| {
                        row(
                            ui,
                            &p,
                            "Port",
                            "Change it only if another program uses 7853. Set the same port in the extension's popup.",
                            |ui| {
                                ui.add(egui::DragValue::new(&mut draft.api_port).range(1024..=65535));
                            },
                        );
                        row(
                            ui,
                            &p,
                            "Access token",
                            "Optional. Without one, only the browser extension's requests (add a download, show Downweave) are accepted; the command line uses its own key. When set, the extension must use the same token.",
                            |ui| {
                                let mut token = draft.api_token.clone().unwrap_or_default();
                                ui.add(widgets::input(&mut token).password(true).desired_width(220.0));
                                if widgets::button(ui, ButtonKind::Ghost, None, "Generate", true, &p)
                                    .tip("Creates a token and copies it")
                                    .clicked()
                                {
                                    token = random_token();
                                    ui.ctx().copy_text(token.clone());
                                }
                                draft.api_token = Some(token).filter(|t| !t.trim().is_empty());
                            },
                        );
                    });
                });
                section(ui, &p, "Refreshing expired links", |ui| {
                    ui.add(egui::Label::new(RichText::new("When a link expires mid-download, choose Refresh link. Downweave opens the page, and the next time you click download there, it attaches the new link to your partial file and continues from where it stopped.").color(p.text)).wrap());
                });
            }
            Tab::Integrations => self.integrations_tab(ui, draft),
            Tab::About => self.about_tab(ui),
            Tab::Privacy => {
                section(ui, &p, "Privacy", |ui| {
                    ui.add(egui::Label::new(RichText::new("Downweave has no telemetry, analytics, crash reporting or ads. Besides the downloads you start, it only asks GitHub for the newest version number, which you can switch off below. Other computers can't reach it.").color(p.text)).wrap());
                });
                section(ui, &p, "Updates", |ui| self.updates_section(ui, &mut draft.notify_updates));
                section(ui, &p, "Your data", |ui| {
                    if let Some(dir) = self.engine.data_dir() {
                        row(
                            ui,
                            &p,
                            "Local data",
                            "Settings, download list and statistics, with automatic backups.",
                            |ui| {
                                if widgets::button(
                                    ui,
                                    ButtonKind::Ghost,
                                    Some(Icon::FolderOpen),
                                    "Open folder",
                                    true,
                                    &p,
                                )
                                .clicked()
                                {
                                    self.open_path(&dir);
                                }
                            },
                        );
                    }
                    row(ui, &p, "Export links", "Save the links of all downloads to a text file.", |ui| {
                        if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Export), "Export…", true, &p).clicked() {
                            self.selection.clear();
                            self.filter = crate::app::ListFilter::All;
                            self.export_links();
                        }
                    });
                    row(ui, &p, "Import links", "Add every link from a text file.", |ui| {
                        if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Import), "Import…", true, &p).clicked() {
                            self.import_links();
                        }
                    });
                    row(
                        ui,
                        &p,
                        "Back up settings",
                        "Save every setting, queue and category to a file, e.g. for another computer.",
                        |ui| {
                            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Export), "Back up…", true, &p)
                                .clicked()
                            {
                                self.export_settings();
                            }
                        },
                    );
                    row(
                        ui,
                        &p,
                        "Restore settings",
                        "Load settings from a backup. They apply right away; your downloads are kept.",
                        |ui| {
                            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Import), "Restore…", true, &p)
                                .clicked()
                                && let Some(restored) = self.import_settings(ui.ctx())
                            {
                                *draft = restored;
                            }
                        },
                    );
                });
                section(ui, &p, "Your downloads are safe", |ui| {
                    for line in [
                        "Progress is saved every 3 seconds next to each file (.vxpart / .vxmeta), so a crash or power cut loses at most a few seconds of work.",
                        "Partial data is never deleted silently. If the server's file changes, Downweave stops and asks: resume anyway, refresh the link, or start over.",
                        "Removing a download keeps its partial data unless you choose to delete it; adding the same link again continues it.",
                        "The download list is backed up automatically; a damaged list is set aside and restored from the backup.",
                    ] {
                        ui.horizontal_top(|ui| {
                            widgets::icon(ui, Icon::Check, 14.0, p.green);
                            ui.add(egui::Label::new(RichText::new(line).color(p.text)).wrap());
                        });
                    }
                });
            }
        }
    }
}

/// A titled group of related settings.
pub(crate) fn section(ui: &mut Ui, p: &Palette, title: &str, add: impl FnOnce(&mut Ui)) {
    if !matches!(title, "General" | "Privacy" | "Network" | "Downweave") {
        mention(title, "");
    }
    let top = ui.cursor().min;
    widgets::caption(ui, title, p);
    ui.add_space(4.0);
    ui.vertical(|ui| {
        ui.set_min_width(ui.available_width());
        add(ui);
    });
    mark_jump(ui, p, title, egui::Rect::from_min_size(top, vec2(ui.available_width(), 20.0)));
    ui.add_space(18.0);
}

fn tab_button(ui: &mut Ui, icon: Icon, label: &str, selected: bool, p: &Palette, full_width: bool) -> egui::Response {
    let font = FontId::new(13.0, if selected { theme::semi() } else { egui::FontFamily::Proportional });
    let galley = ui.painter().lay(label.to_owned(), font, p.text);
    let width = if full_width { ui.available_width() } else { galley.size().x + 46.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(crate::theme::radius::MD), p.selected_fill());
    } else if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(crate::theme::radius::MD), p.card_hover);
    }
    let color = if selected { p.accent } else { p.text_dim };
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(rect.left_center() + vec2(19.0, 0.0), vec2(16.0, 16.0)),
        icon,
        color,
    );
    let fg = if selected { p.text } else { p.text_dim };
    ui.painter().galley(rect.left_center() + vec2(36.0, -galley.size().y / 2.0), galley, fg);
    if response.has_focus() {
        widgets::focus_ring(ui, rect, crate::theme::radius::MD, p);
    }
    response.widget_info(|| crate::lang::selected(egui::Role::Tab, true, selected, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A setting as the search knows it.
#[derive(Clone)]
pub struct Entry {
    pub tab: Tab,
    pub label: String,
    pub help: String,
    /// It is under "More options".
    fold: bool,
}

impl Entry {
    /// How well `needle` (lower case) fits: 0 the start of the name, 1 the name,
    /// 2 name and help text together, none when a word is missing.
    fn rank(&self, needle: &str) -> Option<u8> {
        // The search knows both the English and the shown name.
        let shown = crate::lang::tr(&self.label);
        if shown != self.label {
            let (label, help) = (shown.to_lowercase(), crate::lang::tr(&self.help).to_lowercase());
            let every = |text: &str| needle.split_whitespace().all(|w| text.contains(w));
            if label.starts_with(needle) {
                return Some(0);
            } else if every(&label) {
                return Some(1);
            } else if every(&format!("{label} {help}")) {
                return Some(2);
            }
        }
        let label = self.label.to_lowercase();
        let all_in = |text: &str| needle.split_whitespace().all(|w| text.contains(w));
        if label.starts_with(needle) {
            Some(0)
        } else if all_in(&label) {
            Some(1)
        } else {
            all_in(&format!("{label} {}", self.help.to_lowercase())).then_some(2)
        }
    }
}

/// The settings that fit `needle` (lower case), the best first.
pub fn find_settings<'a>(entries: &'a [Entry], needle: &str) -> Vec<&'a Entry> {
    let mut found: Vec<_> = entries.iter().filter_map(|e| Some((e.rank(needle)?, e))).collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, e)| e).collect()
}

struct Collected {
    tab: Tab,
    fold: bool,
    found: Vec<Entry>,
}

/// A setting to scroll to and mark.
struct Jump {
    label: String,
    open_folds: bool,
    since: Option<f64>,
}

thread_local! {
    /// While set, [`row`] only records itself instead of drawing: how the
    /// settings search learns what exists without a second list to maintain.
    static COLLECT: std::cell::RefCell<Option<Collected>> = const { std::cell::RefCell::new(None) };
    static JUMP: std::cell::RefCell<Option<Jump>> = const { std::cell::RefCell::new(None) };
}

/// Notes a setting for the search. Returns whether it is being collected.
fn mention(label: &str, help: &str) -> bool {
    COLLECT.with_borrow_mut(|c| {
        if let Some(c) = c {
            c.found.push(Entry { tab: c.tab, label: label.to_owned(), help: help.to_owned(), fold: c.fold });
        }
        c.is_some()
    })
}

/// Whether the settings are only being listed: rows that depend on another
/// setting are then shown as well.
fn collecting() -> bool {
    COLLECT.with_borrow(Option::is_some)
}

/// Settings few people need, folded away under `label`.
fn fold(ui: &mut Ui, p: &Palette, label: &str, add: impl FnOnce(&mut Ui)) {
    if collecting() {
        let set = |on| COLLECT.with_borrow_mut(|c| c.iter_mut().for_each(|c| c.fold = on));
        set(true);
        add(ui);
        set(false);
        return;
    }
    let id = egui::Id::unique(("settings-fold", label));
    let mut open = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    if JUMP.with_borrow(|j| j.as_ref().is_some_and(|j| j.open_folds)) {
        open = true;
    }
    ui.add_space(4.0);
    if widgets::disclosure(ui, label, open, p).clicked() {
        open = !open;
    }
    ui.data_mut(|d| d.insert_temp(id, open));
    if open {
        ui.vertical(add);
    }
}

/// Scrolls to and tints the setting the search was asked for.
fn mark_jump(ui: &Ui, p: &Palette, label: &str, rect: egui::Rect) {
    JUMP.with_borrow_mut(|jump| {
        let Some(j) = jump else { return };
        if j.label != label {
            return;
        }
        let now = ui.input(|i| i.time);
        if j.since.is_none() {
            ui.scroll_to_rect(rect, Some(Align::Center));
        }
        let age = now - *j.since.get_or_insert(now);
        if age > 2.5 {
            *jump = None;
            return;
        }
        let strength = (1.0 - age as f32 / 2.5) * 0.22;
        ui.painter().rect_filled(
            rect.expand2(vec2(6.0, 2.0)),
            CornerRadius::same(crate::theme::radius::SM),
            p.accent.gamma_multiply(strength),
        );
        ui.ctx().request_repaint();
    });
}

/// A setting: title and help on the left, the control on the right.
pub(crate) fn row(ui: &mut Ui, p: &Palette, label: &str, help: &str, add: impl FnOnce(&mut Ui)) {
    if mention(label, help) {
        return;
    }
    let width = ui.available_width();
    // Controls sit at the right edge of the group and keep their order: the
    // width they took last frame says how much room the label may keep.
    let key = egui::Id::unique(("settings-row-width", label));
    let known: Option<f32> = ui.data(|d| d.get_temp(key));
    let mut label_w = (width * 0.75).clamp(180.0, 640.0);
    if let Some(w) = known {
        label_w = label_w.min((width - w - 16.0).max(140.0));
    }
    // Dividers go between rows only, never after the last one in a group.
    if ui.min_rect().height() > 4.0 {
        divider(ui, p, width);
    }
    let line = ui.horizontal(|ui| {
        ui.set_max_width(width);
        // A label alone stands level with its control; with help text it starts at the top.
        let layout = if help.is_empty() { Layout::left_to_right(Align::Center) } else { Layout::top_down(Align::Min) };
        ui.allocate_ui_with_layout(vec2(label_w, CONTROL_H), layout, |ui| {
            ui.set_width(label_w);
            ui.label(RichText::new(label).color(p.text));
            if !help.is_empty() {
                ui.add(egui::Label::new(RichText::new(help).size(12.0).color(p.text_dim)).wrap());
            }
        });
        if let Some(w) = known {
            ui.add_space((ui.available_width() - w).max(0.0));
        }
        let used = ui.horizontal(|ui| widgets::named(label, || add(ui))).response.rect.width();
        if known.is_none_or(|w| (w - used).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(key, used));
            ui.ctx().request_repaint();
        }
    });
    mark_jump(ui, p, label, line.response.rect);
}

/// A row with a coloured icon instead of help text.
fn row_icon(ui: &mut Ui, p: &Palette, icon: Icon, color: Color32, label: &str, add: impl FnOnce(&mut Ui)) {
    if mention(&format!("Folder for {label}"), "Where this kind of file is saved.") {
        return;
    }
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.set_max_width(width);
        widgets::icon(ui, icon, 16.0, color);
        let (rect, _) = ui.allocate_exact_size(vec2(110.0, CONTROL_H), Sense::hover());
        ui.painter().say(rect.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(13.0), p.text);
        add(ui);
    });
    ui.add_space(4.0);
}

fn divider(ui: &mut Ui, p: &Palette, width: f32) {
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::ZERO, p.border.gamma_multiply(0.6));
    ui.add_space(4.0);
}

/// A miniature preview of a theme.
fn theme_card(ui: &mut Ui, theme_choice: Theme, accent: Accent, selected: bool, p: &Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(138.0, 104.0), Sense::click());
    let preview = match theme_choice {
        Theme::System => None,
        t => Some(Palette::new(t, accent, true)),
    };
    let painter = ui.painter();
    // The preview fills the top of the card, so its top corners follow the card's.
    const RADIUS: u8 = crate::theme::radius::LG;
    painter.rect_filled(rect, CornerRadius::same(RADIUS), p.card);
    let shot = egui::Rect::from_min_size(rect.min, vec2(rect.width(), 72.0));
    let paint_shot = |painter: &egui::Painter, area: egui::Rect, q: &Palette| {
        painter.rect_filled(area, CornerRadius { nw: RADIUS, ne: RADIUS, sw: 0, se: 0 }, q.bg);
        let side = egui::Rect::from_min_size(area.min, vec2(30.0, area.height()));
        painter.rect_filled(side, CornerRadius { nw: RADIUS, ..CornerRadius::ZERO }, q.sidebar);
        for i in 0..3 {
            let y = area.top() + 12.0 + i as f32 * 14.0;
            let line = egui::Rect::from_min_size(egui::pos2(area.left() + 38.0, y), vec2(area.width() - 50.0, 7.0));
            painter.rect_filled(line, CornerRadius::same(3), q.card);
            let prog = egui::Rect::from_min_size(line.min, vec2(line.width() * (0.8 - i as f32 * 0.25), 7.0));
            painter.rect_filled(prog, CornerRadius::same(3), if i == 0 { q.accent } else { q.track });
        }
        painter.circle_filled(egui::pos2(side.center().x, area.top() + 12.0), 5.0, q.accent);
    };
    let clip = painter.with_clip_rect(shot);
    match preview {
        Some(q) => paint_shot(&clip, shot, &q),
        None => {
            // Half light, half dark.
            let light = Palette::new(Theme::Light, accent, false);
            let dark = Palette::new(Theme::Dark, accent, true);
            let left = egui::Rect::from_min_max(shot.min, egui::pos2(shot.center().x, shot.bottom()));
            paint_shot(&painter.with_clip_rect(left), shot, &light);
            let right = egui::Rect::from_min_max(egui::pos2(shot.center().x, shot.top()), shot.max);
            paint_shot(&painter.with_clip_rect(right), shot, &dark);
        }
    }
    let stroke = if selected {
        Stroke::new(2.0, p.accent)
    } else if response.hovered() {
        Stroke::new(1.0, p.text_dim)
    } else {
        Stroke::new(1.0, p.border)
    };
    painter.rect_stroke(rect, CornerRadius::same(RADIUS), stroke, StrokeKind::Inside);
    let label_y = shot.bottom() + 16.0;
    let font = FontId::new(13.0, if selected { theme::semi() } else { egui::FontFamily::Proportional });
    painter.say(egui::pos2(rect.left() + 12.0, label_y), Align2::LEFT_CENTER, theme_choice.label(), font, p.text);
    if selected {
        icons::paint(
            painter,
            egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, label_y), vec2(14.0, 14.0)),
            Icon::CheckCircle,
            p.accent,
        );
    }
    if response.has_focus() {
        widgets::focus_ring(ui, rect, RADIUS, p);
    }
    response.widget_info(|| crate::lang::selected(egui::Role::RadioButton, true, selected, theme_choice.label()));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn accent_swatch(ui: &mut Ui, accent: Accent, selected: bool, p: &Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(92.0, 36.0), Sense::click());
    let color = Palette::new(if p.dark { Theme::Dark } else { Theme::Light }, accent, p.dark).accent_fill;
    let painter = ui.painter();
    let bg = if selected { p.card_hover } else { p.card };
    let stroke = if selected { Stroke::new(2.0, color) } else { Stroke::new(1.0, p.border) };
    painter.rect(rect, CornerRadius::same(crate::theme::radius::MD), bg, stroke, StrokeKind::Inside);
    painter.circle_filled(rect.left_center() + vec2(18.0, 0.0), 8.0, color);
    painter.say(
        rect.left_center() + vec2(32.0, 0.0),
        Align2::LEFT_CENTER,
        accent.label(),
        FontId::proportional(12.0),
        p.text,
    );
    if response.has_focus() {
        widgets::focus_ring(ui, rect, crate::theme::radius::MD, p);
    }
    response.widget_info(|| crate::lang::selected(egui::Role::RadioButton, true, selected, accent.label()));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(crate) fn day_chip(ui: &mut Ui, label: &str, on: bool, p: &Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(44.0, CONTROL_H), Sense::click());
    let (fill, fg, stroke) = if on {
        (p.accent_fill, p.on_accent, Stroke::NONE)
    } else {
        (p.card, p.text_dim, Stroke::new(1.0, p.control_border))
    };
    ui.painter().rect(rect, CornerRadius::same(crate::theme::radius::MD), fill, stroke, StrokeKind::Inside);
    ui.painter().say(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(12.0), fg);
    if response.has_focus() {
        widgets::focus_ring(ui, rect, crate::theme::radius::MD, p);
    }
    response.widget_info(|| crate::lang::selected(egui::Role::Button, true, on, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Reads a time as people type it: "9", "9:30", "21.30", "9 pm". Minutes since midnight.
fn parse_time(text: &str) -> Option<u16> {
    let text = text.trim().to_lowercase();
    let (digits, half) = if let Some(t) = text.strip_suffix("pm") {
        (t, Some(12))
    } else if let Some(t) = text.strip_suffix("am") {
        (t, Some(0))
    } else {
        (text.as_str(), None)
    };
    let (h, m) = digits.trim().split_once([':', '.']).unwrap_or((digits.trim(), "0"));
    let (mut h, m) = (h.trim().parse::<u16>().ok()?, m.trim().parse::<u16>().ok()?);
    if let Some(half) = half {
        if !(1..=12).contains(&h) {
            return None;
        }
        h = h % 12 + half;
    }
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// A time of day, typed: 9, 9:30, 21:30 or 9 pm.
pub(crate) fn time_picker(ui: &mut Ui, id: &str, minute: &mut u16) {
    let id = egui::Id::unique(("downweave-time", id));
    let shown = format!("{:02}:{:02}", *minute / 60, *minute % 60);
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or(shown);
    let r = ui.add(widgets::input(&mut text).desired_width(64.0)).tip("For example 9, 9:30, 21:30 or 9 pm");
    if r.changed()
        && let Some(t) = parse_time(&text)
    {
        *minute = t;
    }
    if r.has_focus() {
        if parse_time(&text).is_none() {
            ui.label(RichText::new("?").color(ui.visuals().warn_fg_color)).tip("Type a time such as 21:30");
        }
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

/// The Microsoft Defender command-line scanner, as an "after each download"
/// command, when it is installed (Windows only).
fn defender_command() -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let program_files = std::env::var_os("ProgramFiles")?;
    let exe = std::path::Path::new(&program_files).join("Windows Defender").join("MpCmdRun.exe");
    exe.is_file().then(|| format!("\"{}\" -Scan -ScanType 3 -File {{path}}", exe.display()))
}

/// A random token from the OS clock and address-space entropy (no RNG crate needed).
/// What an MCP client that starts programs needs to launch `downweave mcp`.
fn mcp_client_json() -> String {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(if cfg!(windows) { "downweave.exe" } else { "downweave" })))
        .map_or("downweave".to_owned(), |p| p.display().to_string());
    serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": { "downweave": { "command": exe, "args": ["mcp"] } }
    }))
    .unwrap_or_default()
}

fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..4u8 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u8(i);
        h.write_u128(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0),
        );
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out[..40].to_owned()
}

impl DownweaveApp {
    /// MCP server for AI assistants, and a pointer to the command line.
    fn integrations_tab(&mut self, ui: &mut Ui, draft: &mut Config) {
        self.media_tools_section(ui, draft);
        let p = self.palette;
        if draft.mcp_enabled && draft.mcp_token.is_none() {
            draft.mcp_token = Some(random_token());
        }
        section(ui, &p, "AI assistants", |ui| {
            row(
                ui,
                &p,
                "Let an AI assistant manage downloads",
                "An assistant such as Claude can add, check, pause, resume and remove your downloads (over MCP, the Model Context Protocol). Off by default.",
                |ui| {
                    toggle(ui, &mut draft.mcp_enabled, &p);
                },
            );
            if draft.mcp_enabled || collecting() {
                let url = format!("http://127.0.0.1:{}/mcp", draft.api_port);
                row(ui, &p, "Address", "Only this computer can reach it.", |ui| {
                    ui.label(RichText::new(&url).monospace().color(p.text));
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Copy), "Copy", true, &p).clicked() {
                        ui.ctx().copy_text(url.clone());
                    }
                });
                row(
                    ui,
                    &p,
                    "Let assistants delete files",
                    "Off: an assistant can remove a download from the list but never delete its file.",
                    |ui| {
                        toggle(ui, &mut draft.mcp_allow_delete, &p);
                    },
                );
                let token = draft.mcp_token.clone().unwrap_or_default();
                row(ui, &p, "Token", "Clients send it as \u{201c}Authorization: Bearer\u{201d}.", |ui| {
                    let mut shown = token.clone();
                    ui.add(widgets::input(&mut shown).password(true).desired_width(120.0));
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Copy), "Copy", true, &p).clicked() {
                        ui.ctx().copy_text(token.clone());
                    }
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Refresh), "Renew", true, &p)
                        .tip("Create a new token; clients need the new one")
                        .clicked()
                    {
                        draft.mcp_token = Some(random_token());
                    }
                });
                row(
                    ui,
                    &p,
                    "Claude Desktop and others",
                    "For clients that start a program. Paste this into the client's MCP settings.",
                    |ui| {
                        if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Copy), "Copy settings", true, &p).clicked()
                        {
                            ui.ctx().copy_text(mcp_client_json());
                        }
                    },
                );
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new("The assistant can manage downloads inside Downweave only: new files go below your download folder, and it cannot change settings, run programs or read files.")
                            .size(12.0)
                            .color(p.text_dim),
                    )
                    .wrap(),
                );
            }
        });
        section(ui, &p, "Command line", |ui| {
            let text = "downweave list --json\ndownweave pause all  |  downweave resume 4\ndownweave limit 2M\ndownweave mcp --config   (settings for an MCP client)\ndownweave completions powershell";
            ui.label(RichText::new(text).monospace().size(12.0).color(p.text));
        });
    }

    /// Version, data locations and licence.
    fn about_tab(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let version = env!("CARGO_PKG_VERSION");
        let dir = self.engine.data_dir();
        section(ui, &p, "Downweave", |ui| {
            row(ui, &p, "Version", "", |ui| {
                ui.label(RichText::new(version).family(theme::semi()).color(p.text));
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Copy), "Copy details", true, &p).clicked() {
                    let details = format!(
                        "Downweave {version}\n{} {}\ndata: {}",
                        std::env::consts::OS,
                        std::env::consts::ARCH,
                        dir.as_ref().map_or("(memory)".to_owned(), |d| d.display().to_string())
                    );
                    ui.ctx().copy_text(details);
                }
            });
            row(ui, &p, "Browser extension", "", |ui| {
                let text = match &self.snap.extension {
                    Some(x) if x.version.is_empty() => x.browser.clone(),
                    Some(x) => format!("{} {}", x.browser, x.version),
                    None => "not connected".to_owned(),
                };
                ui.label(RichText::new(text).color(p.text));
            });
            if let Some(dir) = dir {
                row(ui, &p, "Data folder", &dir.display().to_string(), |ui| {
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Open", true, &p).clicked() {
                        self.open_path(&dir);
                    }
                });
            }
            row(ui, &p, "Licence", "Free software, no telemetry, no accounts.", |ui| {
                ui.label(RichText::new("MIT or Apache-2.0").color(p.text));
            });
        });
    }

    /// Whether the browser can reach Downweave, and what to do if not.
    fn browser_status(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let app_version = env!("CARGO_PKG_VERSION");
        let (color, headline, detail): (Color32, String, String) = match (&self.snap.api, &self.snap.extension) {
            (ApiState::Disabled, _) => (
                p.yellow,
                "Browser integration is off".into(),
                "Turn on \u{201c}Take over browser downloads\u{201d} below.".into(),
            ),
            (ApiState::Failed(e), _) => (
                p.red,
                "The browser can't reach Downweave".into(),
                format!(
                    "Downweave could not listen on {e}. Another program probably uses this port: choose a different port under More browser options below, and enter the same port in the extension's popup."
                ),
            ),
            (ApiState::Listening(_), Some(x)) if x.seen_secs < 150 => {
                let name = if x.browser == "Browser" { "your browser".to_owned() } else { x.browser.clone() };
                let detail = if x.version != app_version {
                    "The extension is older than the app. Restart the browser, or click reload on Downweave in its extensions page, to update it."
                } else {
                    "Downloads you start in the browser now go to Downweave. Right-click a link for \u{201c}Download with Downweave\u{201d}."
                };
                (p.green, format!("Connected to {name}"), detail.to_owned())
            }
            (ApiState::Listening(_), Some(x)) => (
                p.text_dim,
                format!("Last connected {} ago", format_duration(x.seen_secs)),
                "The browser is probably closed. The extension reconnects within a minute of opening it.".into(),
            ),
            (ApiState::Listening(_), None) => (
                p.yellow,
                "Waiting for the browser extension".into(),
                "Install it with the steps below. This turns green within a minute of the extension connecting.".into(),
            ),
        };
        section(ui, &p, "Connection", |ui| {
            ui.horizontal_top(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, color);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(headline).family(theme::semi()).color(p.text));
                    ui.add(egui::Label::new(RichText::new(detail).size(12.0).color(p.text_dim)).wrap());
                });
            });
        });
    }

    /// Numbered install steps for the chosen browser.
    fn browser_steps(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let browser = self.setup_browser;
        let folder = self.extension_dir.clone().map(|dir| match browser {
            Browser::Firefox => downweave_core::extension::firefox_folder(&dir),
            _ => dir,
        });
        let mut copied: Option<&'static str> = None;

        let folder_buttons = |ui: &mut Ui, copied: &mut Option<&'static str>| match &folder {
            Ok(dir) => {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(RichText::new(dir.display().to_string()).size(12.0).monospace().color(p.text_dim))
                        .wrap(),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Copy), "Copy folder path", true, &p).clicked()
                    {
                        ui.ctx().copy_text(dir.display().to_string());
                        *copied = Some("Folder path copied");
                    }
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Show folder", true, &p).clicked()
                    {
                        let _ = downweave_core::util::open_with_system(dir);
                    }
                });
            }
            Err(e) => {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("The extension folder could not be prepared: {e}")).color(p.red),
                    )
                    .wrap(),
                );
            }
        };
        let page_button = |ui: &mut Ui, copied: &mut Option<&'static str>| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(browser.page()).monospace().color(p.text_dim));
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Copy), "Copy address", true, &p)
                    .tip("Browsers don't let other apps open this page. Paste it into the address bar.")
                    .clicked()
                {
                    ui.ctx().copy_text(browser.page().to_owned());
                    *copied = Some("Address copied. Paste it into the browser's address bar.");
                }
            });
        };

        let mut n = 0;
        if browser == Browser::Firefox {
            step(
                ui,
                &p,
                &mut n,
                "Permanent install: open the Downweave release page and click downweave-firefox.xpi. Firefox asks whether to add Downweave; click Add.",
                |ui| {
                    ui.add_space(4.0);
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::External), "Open release page", true, &p)
                        .clicked()
                    {
                        let _ = downweave_core::util::open_url(RELEASES);
                    }
                },
            );
            step(
                ui,
                &p,
                &mut n,
                "No .xpi on the release page? Load it for this session instead. Open this page in Firefox:",
                |ui| page_button(ui, &mut copied),
            );
            step(
                ui,
                &p,
                &mut n,
                "Click \u{201c}Load Temporary Add-on\u{2026}\u{201d} and choose manifest.json in this folder. Firefox removes temporary add-ons when it closes.",
                |ui| folder_buttons(ui, &mut copied),
            );
            step(
                ui,
                &p,
                &mut n,
                "Open about:addons, choose Downweave, and on the Permissions tab allow access to all websites. The extension needs it to hand downloads over.",
                |_| {},
            );
        } else {
            step(ui, &p, &mut n, "Open the extensions page in the browser:", |ui| page_button(ui, &mut copied));
            step(ui, &p, &mut n, browser.developer_mode(), |_| {});
            step(ui, &p, &mut n, "Click \u{201c}Load unpacked\u{201d} and choose this folder:", |ui| {
                folder_buttons(ui, &mut copied)
            });
            step(
                ui,
                &p,
                &mut n,
                "Done. Pin Downweave to the toolbar if you like. The status above turns green once the extension connects.",
                |_| {},
            );
        }
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Keep this folder where it is: the browser loads the extension from it, and Downweave updates it when the app updates.",
                )
                .size(12.0)
                .color(p.text_dim),
            )
            .wrap(),
        );
        if let Some(text) = copied {
            let green = p.green;
            self.toast(text, green);
        }
    }
}

/// One numbered instruction, with optional controls under it.
fn step(ui: &mut Ui, p: &Palette, n: &mut usize, text: &str, add: impl FnOnce(&mut Ui)) {
    *n += 1;
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 11.0, p.accent.gamma_multiply(if p.dark { 0.2 } else { 0.12 }));
        ui.painter().say(r.center(), Align2::CENTER_CENTER, n.to_string(), FontId::new(12.0, theme::semi()), p.accent);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
            add(ui);
        });
    });
    ui.add_space(4.0);
}

/// Reset only this section so restoring appearance cannot change network or history settings.
fn restore_section(draft: &mut Config, tab: Tab) {
    let defaults = Config::default();
    macro_rules! reset { ($($field:ident),+ $(,)?) => {{ $(draft.$field = defaults.$field;)+ }}; }
    match tab {
        Tab::General => reset!(
            auto_categorize,
            resume_on_start,
            clipboard_monitor,
            capture_dialog,
            progress_window,
            completion_dialog,
            close_action,
            keep_awake,
            minimize_to_tray
        ),
        Tab::Notifications => reset!(completion_sound, notifications),
        Tab::Appearance => reset!(theme, accent, language, ui_scale, compact_rows, card_view, system_title_bar),
        Tab::Connection => reset!(
            use_recycle_bin,
            mark_from_internet,
            max_concurrent,
            speed_limit,
            monthly_cap,
            speed_schedule,
            connections,
            min_split_size,
            max_retries,
            auto_retry,
            auto_retry_delay_secs,
            existing_file,
            on_complete_command
        ),
        Tab::Network => {
            reset!(
                connect_timeout_secs,
                read_timeout_secs,
                max_redirects,
                user_agent,
                proxy,
                http1_only,
                insecure_tls,
                peer_sharing
            )
        }
        Tab::Scheduler => {
            for queue in &mut draft.queues {
                queue.schedule = Default::default();
            }
        }
        Tab::Folders => reset!(category_dirs),
        Tab::Browser => reset!(api_enabled, api_port, api_token),
        Tab::Integrations => reset!(ytdlp_path, ffmpeg_path, mcp_enabled, mcp_allow_delete),
        Tab::Privacy => reset!(notify_updates),
        Tab::About => {}
    }
}

/// Buttons that fill in the "Run a program" box: pick the program, add what it needs.
fn command_helpers(ui: &mut Ui, p: &Palette, command: &mut Option<String>) {
    if collecting() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.add_space(4.0);
        if widgets::button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Choose program\u{2026}", true, p).clicked() {
            let mut dialog = rfd::FileDialog::new();
            if cfg!(windows) {
                dialog = dialog.add_filter("Programs", &["exe"]);
            }
            if let Some(path) = dialog.pick_file() {
                *command = Some(format!("\"{}\" \"{{path}}\"", path.display()));
            }
        }
        let ready = command.is_some();
        ui.label(RichText::new("Insert").size(12.0).color(p.text_dim));
        for (label, code) in
            [("File", "\"{path}\""), ("Folder", "\"{dir}\""), ("File name", "\"{name}\""), ("Link", "\"{url}\"")]
        {
            if widgets::button(ui, ButtonKind::Ghost, None, label, ready, p).clicked()
                && let Some(c) = command
            {
                *c = format!("{} {code}", c.trim_end());
            }
        }
    });
}

/// "Test" for the proxy, with the answer beside it.
fn proxy_test(ui: &mut Ui, p: &Palette, proxy: Option<&str>) {
    type Answer = std::sync::Arc<std::sync::Mutex<Option<Result<(), String>>>>;
    let Some(proxy) = proxy.filter(|_| !collecting()).map(|s| s.trim().to_owned()) else { return };
    let id = egui::Id::unique("downweave-proxy-test");
    // An answer belongs to the address it was asked for.
    let running: Option<(String, Answer)> =
        ui.data(|d| d.get_temp(id)).filter(|(asked, _): &(String, Answer)| *asked == proxy);
    ui.horizontal_wrapped(|ui| {
        ui.add_space(4.0);
        let answer = running.map(|(_, a)| a.lock().unwrap_or_else(|e| e.into_inner()).clone());
        let busy = matches!(answer, Some(None));
        if widgets::button(ui, ButtonKind::Ghost, None, "Test proxy", !busy, p).clicked() {
            let slot = Answer::default();
            ui.data_mut(|d| d.insert_temp(id, (proxy.clone(), slot.clone())));
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let result = downweave_core::util::check_proxy(&proxy);
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                ctx.request_repaint();
            });
        }
        let (text, color) = match answer {
            None => return,
            Some(None) => ("Testing\u{2026}".to_owned(), p.text_dim),
            Some(Some(Ok(()))) => ("The proxy answers".to_owned(), p.green),
            Some(Some(Err(why))) => (why, p.red),
        };
        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
    });
}

#[cfg(test)]
mod section_tests {
    use super::*;

    #[test]
    fn names_come_before_help_texts() {
        let entry =
            |label: &str, help: &str| Entry { tab: Tab::General, label: label.into(), help: help.into(), fold: false };
        let all = [entry("Mark files", "before a program runs"), entry("Run a program", ""), entry("Theme", "dark")];
        let names = |needle| find_settings(&all, needle).iter().map(|e| e.label.clone()).collect::<Vec<_>>();
        assert_eq!(names("run a program"), ["Run a program", "Mark files"]);
        assert_eq!(names("dark"), ["Theme"]);
        assert!(names("proxy").is_empty());
    }

    #[test]
    fn times_are_read_as_people_write_them() {
        for (text, minute) in
            [("9", 540), ("9:30", 570), ("21.30", 1290), ("9 pm", 1260), ("12am", 0), ("12 pm", 720), ("00:00", 0)]
        {
            assert_eq!(parse_time(text), Some(minute), "{text}");
        }
        for text in ["", "24", "9:60", "13 pm", "noon", "9:"] {
            assert_eq!(parse_time(text), None, "{text}");
        }
    }

    #[test]
    fn restoring_appearance_preserves_network_and_queues() {
        let mut cfg = Config { proxy: Some("http://localhost:8080".into()), connections: 17, ..Default::default() };
        let queues = cfg.queues.clone();
        restore_section(&mut cfg, Tab::Appearance);
        assert_eq!(cfg.proxy.as_deref(), Some("http://localhost:8080"));
        assert_eq!(cfg.connections, 17);
        assert_eq!(cfg.queues, queues);
    }
}
