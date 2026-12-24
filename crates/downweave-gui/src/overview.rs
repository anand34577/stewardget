//! Overview page: what is happening now, what finished lately, and what the
//! history says about the user's downloading habits.

use downweave_core::util::{format_bytes, format_duration, format_relative, format_speed, now_unix};
use downweave_core::{DownloadView, Status};
use egui::{Align, Layout, Margin, Sense, Ui, vec2};

use crate::app::{DownweaveApp, ListFilter, Page};
use crate::icons::Icon;
use crate::lang::{RichText, Say, Tip};
use crate::widgets::{self, ButtonKind, part};

impl DownweaveApp {
    pub fn overview_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        self.history.refresh(&self.engine);
        let now = now_unix();
        let snap = self.snap.clone();

        let active: Vec<DownloadView> = snap.downloads.iter().filter(|d| d.status.is_active()).cloned().collect();
        let waiting = self.tally.count(|s| matches!(s, Status::Queued | Status::Paused));
        let queued = self.tally.count(|s| s == Status::Queued);
        let left: u64 = snap
            .downloads
            .iter()
            .filter(|d| d.status.is_active() || d.status == Status::Queued)
            .filter_map(|d| d.total.map(|t| t.saturating_sub(d.downloaded)))
            .sum();
        let eta = (snap.speed > 1.0 && left > 0 && !self.connection_lost()).then(|| (left as f64 / snap.speed) as u64);
        let week: u64 = snap.stats.recent_days(7, now).iter().map(|d| d.bytes).sum();

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin { left: 20, right: 20, top: 12, bottom: 20 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(12.0, 6.0);
                widgets::page_title(ui, "Overview", &p);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(
                        RichText::new(greeting(active.len(), queued, waiting - queued))
                            .size(crate::theme::size::SM)
                            .color(p.text_dim),
                    );
                    let failed = self.tally.count(|s| s == Status::Failed);
                    if failed > 0 {
                        // The problem is a link to the list that explains it.
                        ui.label(RichText::new("\u{00b7}").size(crate::theme::size::SM).color(p.text_dim));
                        let link = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(format!("{failed} failed, review"))
                                        .size(crate::theme::size::SM)
                                        .color(p.red),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .tip("Show the downloads that failed");
                        if link.clicked() {
                            self.page = Page::Downloads;
                            self.filter = ListFilter::Failed;
                        }
                    }
                });
                ui.add_space(12.0);
                self.checklist_card(ui);
                // The live speed, with the last minute beside it (or below when narrow).
                let live = snap.speed > 1.0;
                let beside = ui.available_width() > 720.0;
                let reading = |ui: &mut Ui| {
                    let (value, color) =
                        if live { (format_speed(snap.speed), p.text) } else { ("Idle".to_owned(), p.text_dim) };
                    ui.label(
                        RichText::new(value)
                            .size(crate::theme::size::DISPLAY)
                            .family(crate::theme::semi())
                            .color(color),
                    );
                    let lines = match (active.len(), eta) {
                        (0, _) if waiting > 0 => [standing(queued, waiting - queued), String::new()],
                        (0, _) => ["Nothing is downloading.".to_owned(), "Paste a link to begin.".to_owned()],
                        (_, Some(eta)) => {
                            [format!("{} left", format_bytes(left)), format!("about {} to go", format_duration(eta))]
                        }
                        (n, None) => [format!("{n} downloading"), String::new()],
                    };
                    for line in lines.iter().filter(|l| !l.is_empty()) {
                        ui.label(RichText::new(line).color(p.text_dim));
                    }
                    ui.add_space(8.0);
                    widgets::button(ui, ButtonKind::Ghost, Some(Icon::Paste), "Paste links", true, &p).clicked()
                };
                let mut paste = false;
                if beside {
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(vec2(210.0, 128.0), Layout::top_down(Align::Min), |ui| {
                            ui.set_min_width(210.0);
                            paste = reading(ui);
                        });
                        widgets::area_chart(ui, &snap.history, vec2(ui.available_width(), 128.0), p.accent, &p);
                    });
                } else {
                    paste = reading(ui);
                    ui.add_space(12.0);
                    widgets::area_chart(ui, &snap.history, vec2(ui.available_width(), 110.0), p.accent, &p);
                }
                if paste {
                    self.paste_links();
                }
                ui.add_space(16.0);

                let stats = [
                    widgets::Stat {
                        label: "Today",
                        value: format_bytes(snap.stats.today(now)),
                        sub: "since midnight".to_owned(),
                        alert: false,
                        tip: "Open the statistics",
                    },
                    widgets::Stat {
                        label: "Last 7 days",
                        value: format_bytes(week),
                        sub: format!("{} this month", format_bytes(snap.stats.month_total(now))),
                        alert: false,
                        tip: "Open the statistics",
                    },
                    widgets::Stat {
                        label: "Not running",
                        value: waiting.to_string(),
                        sub: standing(queued, waiting - queued),
                        alert: false,
                        tip: "Show what is paused or waits for its turn",
                    },
                    widgets::Stat {
                        label: "Finished",
                        value: snap.stats.completed.to_string(),
                        sub: snap
                            .stats
                            .success_rate()
                            .map_or("all time".to_owned(), |r| format!("{:.0}% succeeded, all time", r * 100.0)),
                        alert: false,
                        tip: "Open the history",
                    },
                ];
                match widgets::stat_strip(ui, &stats, &p) {
                    Some(0 | 1) => self.page = Page::Stats,
                    Some(2) => (self.page, self.filter) = (Page::Downloads, ListFilter::Waiting),
                    Some(_) => self.page = Page::History,
                    None => {}
                }
                ui.add_space(16.0);

                self.data_cap_card(ui);
                self.links_card(ui);
                let wide = ui.available_width() > 880.0;
                let now_block = |this: &mut Self, ui: &mut Ui| this.overview_active(ui, &active);
                let recent_block = |this: &mut Self, ui: &mut Ui| this.overview_recent(ui, now);
                if wide {
                    ui.spacing_mut().item_spacing.x = 32.0;
                    ui.columns_const(|[a, b]: &mut [Ui; 2]| {
                        now_block(self, a);
                        recent_block(self, b);
                    });
                } else {
                    now_block(self, ui);
                    recent_block(self, ui);
                }
                self.overview_habits(ui);
            });
        });
    }

    /// Opens the add window with the links on the clipboard.
    pub(crate) fn paste_links(&mut self) {
        let text = arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok());
        self.open_add(text.filter(|t| crate::dialogs::has_links(t)));
    }

    fn overview_active(&mut self, ui: &mut Ui, active: &[DownloadView]) {
        let p = self.palette;
        part(ui, &p, |ui| {
            if widgets::card_header(ui, "Downloading", Some("See all"), &p) {
                self.page = Page::Downloads;
                self.filter = ListFilter::Active;
            }
            if active.is_empty() {
                empty_line(ui, &p, Icon::Download, "Nothing is downloading right now.");
            }
            for d in active.iter().take(6) {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
                let painter = ui.painter();
                if response.hovered() {
                    painter.rect_filled(
                        rect.expand2(vec2(6.0, 0.0)),
                        egui::CornerRadius::same(crate::theme::radius::MD),
                        p.card_hover,
                    );
                }
                crate::icons::paint(
                    painter,
                    egui::Rect::from_min_size(rect.left_top() + vec2(0.0, 11.0), vec2(20.0, 20.0)),
                    Icon::for_category(d.category),
                    p.text_dim,
                );
                let text_x = 32.0;
                let name_w = rect.width() - 170.0;
                let name = widgets::fit_name(
                    painter,
                    &widgets::display_name(&d.file_name, &d.url),
                    &egui::FontId::proportional(13.0),
                    name_w - text_x,
                );
                painter.say(
                    rect.left_top() + vec2(text_x, 14.0),
                    egui::Align2::LEFT_CENTER,
                    name,
                    egui::FontId::proportional(13.0),
                    p.text,
                );
                let right =
                    format!("{}  \u{00b7}  {}", format_speed(d.speed), d.eta.map_or("—".into(), format_duration));
                painter.say(
                    rect.right_top() + vec2(0.0, 14.0),
                    egui::Align2::RIGHT_CENTER,
                    right,
                    egui::FontId::proportional(12.0),
                    p.text_dim,
                );
                widgets::paint_progress(
                    ui,
                    egui::Rect::from_min_size(rect.left_top() + vec2(text_x, 29.0), vec2(rect.width() - text_x, 6.0)),
                    d,
                    false,
                    &p,
                );
                if let Some(insight) = self.insight_for(d) {
                    let c = match insight.tone {
                        downweave_core::InsightTone::Good => p.green,
                        downweave_core::InsightTone::Info => p.text_dim,
                        downweave_core::InsightTone::Warn => p.yellow,
                    };
                    ui.painter().say(
                        rect.left_top() + vec2(text_x, 47.0),
                        egui::Align2::LEFT_CENTER,
                        insight.headline,
                        egui::FontId::proportional(12.0),
                        c,
                    );
                }
                if response.has_focus() {
                    widgets::focus_ring(ui, rect, crate::theme::radius::MD, &p);
                }
                response.widget_info(|| crate::lang::labeled(egui::Role::Button, true, &d.file_name));
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    // The Downloading list always shows it, whatever list was open last.
                    self.page = Page::Downloads;
                    self.filter = ListFilter::Active;
                    self.search.clear();
                    self.selection.clear();
                    self.selection.insert(d.id);
                    self.cursor = Some(d.id);
                    self.anchor = Some(d.id);
                    self.scroll_to = Some(d.id);
                }
            }
        });
    }

    fn overview_recent(&mut self, ui: &mut Ui, now: u64) {
        let p = self.palette;
        part(ui, &p, |ui| {
            if widgets::card_header(ui, "Recently finished", Some("History"), &p) {
                self.page = Page::History;
            }
            // Failures live in the Failed list; this card is the good news.
            let recent: Vec<_> =
                self.history.entries().iter().filter(|e| e.status == Status::Completed).take(6).cloned().collect();
            if recent.is_empty() {
                empty_line(ui, &p, Icon::CheckCircle, "Finished downloads will show up here.");
            }
            for e in recent {
                let ok = e.status == Status::Completed;
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                let painter = ui.painter();
                if response.hovered() {
                    painter.rect_filled(
                        rect.expand2(vec2(6.0, 0.0)),
                        egui::CornerRadius::same(crate::theme::radius::MD),
                        p.card_hover,
                    );
                }
                crate::icons::paint(
                    painter,
                    egui::Rect::from_min_size(rect.left_center() - vec2(0.0, 9.0), vec2(18.0, 18.0)),
                    Icon::for_category(e.category),
                    p.text_dim,
                );
                painter.say(
                    rect.left_center() + vec2(32.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    widgets::fit_name(painter, &e.file_name, &egui::FontId::proportional(13.0), rect.width() - 190.0),
                    egui::FontId::proportional(13.0),
                    p.text,
                );
                let meta = format!(
                    "{}  \u{00b7}  {}",
                    e.size.map_or("—".into(), format_bytes),
                    format_relative(e.finished_at, now)
                );
                painter.say(
                    rect.right_center(),
                    egui::Align2::RIGHT_CENTER,
                    meta,
                    egui::FontId::proportional(12.0),
                    p.text_dim,
                );
                let exists = crate::table::file_exists(&e.path);
                if response.has_focus() {
                    widgets::focus_ring(ui, rect, crate::theme::radius::MD, &p);
                }
                response.widget_info(|| crate::lang::labeled(egui::Role::Button, exists, &e.file_name));
                let tip = if exists { "Open" } else { "The file was moved or deleted" };
                let response = response.tip(tip);
                let response = if exists { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response };
                if response.clicked() && ok && exists {
                    self.open_path(&e.path);
                }
            }
        });
    }

    /// Patterns in the history: busiest time of day, fastest and slowest sources.
    fn overview_habits(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let hours = self.history.hours();
        let hosts = self.history.fastest_hosts(4);
        // A pattern needs a few weeks of use; before that it is chance.
        if hours.iter().sum::<u32>() < 20 {
            return;
        }
        part(ui, &p, |ui| {
            widgets::caption(ui, "When you download", &p);
            ui.add_space(4.0);
            widgets::hour_bars(ui, &hours, &p, 72.0);
            let busiest = hours.iter().enumerate().max_by_key(|(_, n)| **n).map_or(0, |(h, _)| h);
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Most downloads finish around {busiest:02}:00. Schedule big ones for the quiet hours with a queue."
                ))
                .size(12.0)
                .color(p.text_dim),
            );
            self.overnight_suggestion(ui, &hours);
            if !hosts.is_empty() {
                ui.add_space(4.0);
                widgets::caption(ui, "Fastest sources", &p);
                let max = hosts.iter().map(|h| h.average_speed()).fold(1.0, f64::max);
                for h in &hosts {
                    widgets::split_row(
                        ui,
                        |ui| {
                            ui.add(egui::Label::new(RichText::new(&h.host).color(p.text)).truncate());
                        },
                        |ui| {
                            ui.label(RichText::new(format_speed(h.average_speed())).size(12.0).color(p.text_dim));
                        },
                    );
                    widgets::share_bar(ui, (h.average_speed() / max) as f32, p.accent, &p);
                    ui.add_space(2.0);
                }
            }
        });
    }
}

impl DownweaveApp {
    /// This month's data against the limit, when there is one.
    fn data_cap_card(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let (used, cap, hit) = self.engine.month_usage();
        if cap == 0 {
            return;
        }
        let color = if hit {
            p.red
        } else if used * 10 >= cap * 8 {
            p.yellow
        } else {
            p.accent
        };
        part(ui, &p, |ui| {
            ui.horizontal(|ui| {
                widgets::caption(ui, "Data this month", &p);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if hit
                        && widgets::button(ui, ButtonKind::Tool, Some(Icon::Gear), "Change the limit", true, &p)
                            .clicked()
                    {
                        self.open_settings(crate::settings::Tab::Connection);
                    }
                    ui.label(RichText::new(format!("{} of {}", format_bytes(used), format_bytes(cap))).color(color));
                });
            });
            widgets::share_bar(ui, (used as f64 / cap as f64) as f32, color, &p);
            if hit {
                ui.label(
                    RichText::new("The monthly limit is used up, so downloads are paused. They continue next month, or when you raise the limit.")
                        .size(12.0)
                        .color(p.red),
                );
            }
        });
    }

    /// Offers a queue that runs in the hours the connection is least used.
    fn overnight_suggestion(&mut self, ui: &mut Ui, hours: &[u32; 24]) {
        let p = self.palette;
        let config = self.engine.config();
        if config.queues.iter().any(|q| q.schedule.enabled) {
            return;
        }
        let Some((start, _)) = downweave_core::quietest_in(hours, 5) else { return };
        let end = (start + 5) % 24;
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            widgets::icon(ui, Icon::Clock, 15.0, p.accent);
            ui.label(
                RichText::new(format!(
                    "Your quietest hours are {start:02}:00 to {end:02}:00. Put big downloads in a queue that runs then."
                ))
                .size(12.0)
                .color(p.text_dim),
            );
            if widgets::button(ui, ButtonKind::Tool, Some(Icon::Plus), "Create that queue", true, &p).clicked() {
                let mut next = config.clone();
                let id = next.queues.iter().map(|q| q.id).max().unwrap_or(0) + 1;
                next.queues.push(downweave_core::Queue {
                    id,
                    name: "Quiet hours".into(),
                    schedule: downweave_core::Schedule {
                        enabled: true,
                        start_minute: u16::from(start) * 60,
                        stop_minute: Some(u16::from(end) * 60),
                        days: [true; 7],
                    },
                    ..Default::default()
                });
                let green = p.green;
                match self.engine.update_config(next) {
                    Ok(()) => {
                        self.toast("Queue “Quiet hours” created. Add downloads to it from the Add window.", green)
                    }
                    Err(e) => {
                        let red = p.red;
                        self.toast(crate::table::plain_error(&e.to_string()), red);
                    }
                }
            }
        });
    }
}

/// One line under the page title saying how things stand.
fn greeting(active: usize, queued: usize, paused: usize) -> String {
    let mut parts = Vec::new();
    match active {
        0 => parts.push("Nothing is downloading".to_owned()),
        1 => parts.push("1 download in progress".to_owned()),
        n => parts.push(format!("{n} downloads in progress")),
    }
    if queued + paused > 0 {
        parts.push(standing(queued, paused));
    }
    parts.join(" \u{00b7} ")
}

/// "2 waiting for their turn, 1 paused": a paused download waits for nothing.
fn standing(queued: usize, paused: usize) -> String {
    let queued = match queued {
        0 => None,
        1 => Some("1 waiting for its turn".to_owned()),
        n => Some(format!("{n} waiting for their turn")),
    };
    let paused = (paused > 0).then(|| format!("{paused} paused"));
    let parts: Vec<String> = queued.into_iter().chain(paused).collect();
    if parts.is_empty() { "none".to_owned() } else { parts.join(" \u{00b7} ") }
}

/// A quiet placeholder line inside a card with nothing to list.
fn empty_line(ui: &mut Ui, p: &crate::theme::Palette, icon: Icon, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        widgets::icon(ui, icon, 18.0, p.text_dim);
        ui.label(RichText::new(text).color(p.text_dim));
    });
    ui.add_space(4.0);
}
