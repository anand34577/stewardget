//! Bottom details pane: file info, problem resolution, connection map, speed
//! graph and a hash tool.

use downweave_core::util::LockExt;
use std::sync::{Arc, Mutex};

use downweave_core::util::{format_bytes, format_duration, format_speed, format_timestamp};
use downweave_core::{DownloadView, HashAlgo, Status};
use egui::{Align, Layout, Ui, vec2};

use crate::app::DownweaveApp;
use crate::icons::Icon;
use crate::lang::{RichText, Tip};
use crate::table::{Problem, plain_error, problem_of};
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// A file hash computed on demand in the background.
pub struct HashJob {
    pub algo: HashAlgo,
    pub result: Arc<Mutex<Option<Result<String, String>>>>,
}

impl DownweaveApp {
    /// Several downloads selected: what they add up to, and what can be done with all of them.
    fn selection_pane(&mut self, ui: &mut Ui, sel: &[DownloadView], done: u64, total: u64) {
        let p = self.palette;
        ui.label(
            RichText::new(format!("{} downloads selected", sel.len()))
                .size(theme::size::LG)
                .family(theme::semi())
                .color(p.text),
        );
        let failed = sel.iter().filter(|d| d.status == Status::Failed).count();
        let finished = sel.iter().filter(|d| d.status == Status::Completed).count();
        let mut parts = vec![format!("{} of {} downloaded", format_bytes(done), format_bytes(total.max(done)))];
        if finished > 0 {
            parts.push(format!("{finished} finished"));
        }
        if failed > 0 {
            parts.push(format!("{failed} failed"));
        }
        ui.add(egui::Label::new(RichText::new(parts.join("  \u{00b7}  ")).color(p.text_dim)).wrap());
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if sel.iter().any(|d| d.status.can_resume())
                && widgets::button(ui, ButtonKind::Primary, Some(Icon::Play), "Resume", true, &p).clicked()
            {
                self.resume_selected();
            }
            if sel.iter().any(|d| d.status.can_pause())
                && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Pause), "Pause", true, &p).clicked()
            {
                self.pause_selected();
            }
            let queues = self.engine.config().queues;
            if finished < sel.len() && queues.len() > 1 {
                let r = widgets::button(ui, ButtonKind::Ghost, Some(Icon::Queue), "Move to queue", true, &p);
                egui::Popup::menu(&r).show(|ui| {
                    ui.set_min_width(180.0);
                    for q in &queues {
                        if ui.selectable_label(sel.iter().all(|d| d.queue == q.id), crate::lang::own(&q.name)).clicked()
                        {
                            let ids: Vec<_> = sel.iter().map(|d| d.id).collect();
                            let r = self.engine.set_queue(&ids, q.id);
                            self.report(r);
                            ui.close();
                        }
                    }
                });
            }
            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Copy), "Copy links", true, &p).clicked() {
                ui.ctx().copy_text(sel.iter().map(|d| d.url.as_str()).collect::<Vec<_>>().join("\n"));
            }
            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Trash), "Remove from list", true, &p).clicked() {
                self.remove_selected(false);
            }
        });
    }

    pub fn details_pane(&mut self, ui: &mut Ui) {
        let p = self.palette;
        // The full view: snapshots leave out the speed history of finished downloads.
        let Some(d) = self.single_selected().map(|d| self.engine.download(d.id).unwrap_or(d)) else {
            let sel: Vec<DownloadView> = self.selected_views().into_iter().cloned().collect();
            let total: u64 = sel.iter().filter_map(|d| d.total).sum();
            let done: u64 = sel.iter().map(|d| d.downloaded).sum();
            if !sel.is_empty() {
                self.selection_pane(ui, &sel, done, total);
            }
            return;
        };
        if ui.available_width() < 560.0 {
            self.inspector(ui, &d);
            return;
        }

        // Header line: icon, then the actions on the right, and the name, status
        // and details in the room that leaves (truncated, never under the buttons).
        let status = self.status_of(&d);
        // Kind, site and size; whatever is unknown is left out rather than shown empty.
        let mut parts = vec![self.cfg.category_label(d.category)];
        let host = crate::capture::host_of(&d.url);
        if !host.is_empty() {
            parts.push(host);
        }
        if let Some(total) = d.total {
            parts.push(format_bytes(total));
        }
        let sub = parts.join("  \u{00b7}  ");
        let shown_name = widgets::display_name(&d.file_name, &d.url);
        ui.horizontal(|ui| {
            widgets::icon(ui, Icon::for_category(d.category), 24.0, p.text_dim);
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if widgets::icon_button(ui, Icon::Close, "Close details", &p).clicked() {
                    self.show_details = false;
                }
                if widgets::icon_button(ui, Icon::Sliders, "Properties (F2)", &p).clicked() {
                    self.open_properties(&d);
                }
                if widgets::icon_button(ui, Icon::FolderOpen, "Show in folder", &p).clicked() {
                    self.reveal(&d.path);
                }
                ui.add_space(4.0);
                if d.status == Status::Completed
                    && crate::table::file_exists(&d.path)
                    && widgets::button(ui, ButtonKind::Primary, Some(Icon::External), "Open", true, &p).clicked()
                {
                    self.open_path(&d.path);
                }
                if d.status.can_pause()
                    && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Pause), "Pause", true, &p).clicked()
                {
                    self.pause_one(&d);
                }
                if d.status.can_resume() && problem_of(&d) != Some(Problem::Changed) {
                    let label = if d.status == Status::Failed { "Retry" } else { "Resume" };
                    let kind = if fix_first(&d) { ButtonKind::Ghost } else { ButtonKind::Primary };
                    if widgets::button(ui, kind, Some(Icon::Play), label, true, &p).clicked() {
                        let r = self.engine.resume(d.id);
                        self.report(r);
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new(&shown_name)
                                    .size(theme::size::LG + 1.0)
                                    .family(theme::semi())
                                    .color(p.text),
                            )
                            .truncate(),
                        )
                        .tip(&shown_name);
                        ui.horizontal(|ui| {
                            widgets::status(ui, &status.0, status.1, &p);
                            ui.add(
                                egui::Label::new(RichText::new(&sub).size(theme::size::SM).color(p.text_dim))
                                    .truncate(),
                            );
                        });
                    });
                });
            });
        });
        self.problem_bar(ui, &d);
        if d.status.is_active() {
            ui.add_space(4.0);
            self.insight_card(ui, &d);
            self.lanes_card(ui, &d);
        }
        ui.add_space(4.0);

        let wide = ui.available_width() > 760.0;
        // A finished download has no map, and no graph unless it ran in this session:
        // the information then takes the room instead of sharing it with empty columns.
        let has_map = d.status != Status::Completed;
        let has_speed = !(d.history.is_empty() && d.status == Status::Completed);
        if wide {
            let avail = ui.available_width();
            let height = ui.available_height();
            let info_w = match (has_map, has_speed) {
                (true, true) => avail * 0.38,
                (false, false) => avail,
                _ => avail * 0.55,
            };
            ui.horizontal_top(|ui| {
                let column = Layout::top_down(Align::Min);
                ui.allocate_ui_with_layout(vec2(info_w, height), column, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("info")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.info_grid(ui, &d));
                });
                if has_map {
                    ui.separator();
                    let w = if has_speed { avail * 0.34 } else { ui.available_width() };
                    ui.allocate_ui_with_layout(vec2(w, height), column, |ui| self.map_block(ui, &d, height, true));
                }
                if has_speed {
                    ui.separator();
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), height), column, |ui| {
                        self.speed_block(ui, &d, height, true)
                    });
                }
            });
        } else {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.map_block(ui, &d, 90.0, false);
                ui.add_space(4.0);
                self.info_grid(ui, &d);
                ui.add_space(4.0);
                self.speed_block(ui, &d, 120.0, false);
            });
        }
    }

    /// The details as a column beside the list: the file, how far it is with
    /// the live figures, its actions, then connections, speed and information.
    fn inspector(&mut self, ui: &mut Ui, d: &DownloadView) {
        let p = self.palette;
        egui::ScrollArea::vertical().id_salt("inspector").auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(ui.available_width() - 6.0);
            ui.horizontal(|ui| {
                widgets::caption(ui, "Details", &p);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::icon_button(ui, Icon::Close, "Close details", &p).clicked() {
                        self.show_details = false;
                    }
                    if widgets::icon_button(ui, Icon::Sliders, "Properties (F2)", &p).clicked() {
                        self.open_properties(d);
                    }
                });
            });
            ui.add_space(4.0);

            // The file.
            ui.horizontal_top(|ui| {
                let (tile, _) = ui.allocate_exact_size(vec2(48.0, 48.0), egui::Sense::hover());
                widgets::paint_file_tile(
                    ui.painter(),
                    tile,
                    Icon::for_category(d.category),
                    widgets::extension(&d.file_name),
                    &p,
                );
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.add(
                        egui::Label::new(
                            RichText::new(widgets::display_name(&d.file_name, &d.url))
                                .size(theme::size::LG)
                                .family(theme::semi())
                                .color(p.text),
                        )
                        .wrap(),
                    );
                    ui.horizontal(|ui| {
                        let (label, color) = self.status_of(d);
                        widgets::status(ui, &label, color, &p);
                        ui.add(
                            egui::Label::new(
                                RichText::new(crate::capture::host_of(&d.url)).size(theme::size::SM).color(p.text_dim),
                            )
                            .truncate(),
                        );
                    });
                });
            });
            ui.add_space(12.0);

            // How far it is: the figure, and under it the file as a ribbon of its pieces.
            let live = d.status == Status::Downloading;
            if d.status != Status::Completed {
                ui.horizontal(|ui| {
                    let pct = d.fraction().map_or("—".to_owned(), |f| format!("{:.1}%", (f * 1000.0).floor() / 10.0));
                    ui.label(RichText::new(pct).size(theme::size::DISPLAY - 4.0).family(theme::semi()).color(p.text));
                });
                let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), egui::Sense::hover());
                widgets::paint_progress(ui, bar, d, false, &p);
                ui.add_space(8.0);
            }
            let figures: [(&str, String); 3] = match d.status {
                Status::Completed => {
                    let secs = match d.finished_at {
                        Some(t) if d.active_secs == 0 => t.saturating_sub(d.added_at),
                        _ => d.active_secs,
                    }
                    .max(1);
                    [
                        ("Size", format_bytes(d.total.unwrap_or(d.downloaded))),
                        ("Took", format_duration(secs)),
                        ("Average", format_speed(d.downloaded as f64 / secs as f64)),
                    ]
                }
                _ => [
                    ("Speed", if live { format_speed(d.speed) } else { "—".to_owned() }),
                    ("Time left", d.eta.filter(|_| live).map_or("—".to_owned(), format_duration)),
                    (
                        "Left",
                        match d.total {
                            Some(t) => format_bytes(t.saturating_sub(d.downloaded)),
                            None => "—".to_owned(),
                        },
                    ),
                ],
            };
            ui.columns_const(|columns: &mut [Ui; 3]| {
                for (ui, (k, v)) in columns.iter_mut().zip(figures) {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(k).size(12.0).color(p.text_dim));
                    ui.add(egui::Label::new(RichText::new(v).family(theme::semi()).color(p.text)).truncate());
                }
            });
            ui.add_space(12.0);

            // Actions.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                if d.status == Status::Completed
                    && crate::table::file_exists(&d.path)
                    && widgets::button(ui, ButtonKind::Primary, Some(Icon::External), "Open file", true, &p).clicked()
                {
                    self.open_path(&d.path);
                }
                if d.status.can_resume() && problem_of(d) != Some(Problem::Changed) {
                    let label = if d.status == Status::Failed { "Retry" } else { "Resume" };
                    let kind = if fix_first(d) { ButtonKind::Ghost } else { ButtonKind::Primary };
                    if widgets::button(ui, kind, Some(Icon::Play), label, true, &p).clicked() {
                        let r = self.engine.resume(d.id);
                        self.report(r);
                    }
                }
                if d.status.can_pause()
                    && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Pause), "Pause", true, &p).clicked()
                {
                    self.pause_one(d);
                }
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Folder", true, &p).clicked() {
                    self.reveal(&d.path);
                }
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Copy), "Copy link", true, &p).clicked() {
                    ui.ctx().copy_text(d.url.clone());
                    let accent = p.accent;
                    self.toast("Link copied", accent);
                }
            });
            self.problem_bar(ui, d);
            if d.status.is_active() {
                ui.add_space(8.0);
                self.insight_card(ui, d);
                self.lanes_card(ui, d);
            }

            ui.add_space(16.0);
            self.map_block(ui, d, 84.0, false);
            ui.add_space(12.0);
            self.speed_block(ui, d, 120.0, false);
            ui.add_space(16.0);
            widgets::caption(ui, "Information", &p);
            ui.add_space(4.0);
            self.info_grid(ui, d);
            ui.add_space(12.0);
        });
    }

    /// Explains what went wrong and offers the right way forward; partial data
    /// is never thrown away without asking.
    fn problem_bar(&mut self, ui: &mut Ui, d: &DownloadView) {
        let p = self.palette;
        for notice in &d.notices {
            crate::dialogs::callout(ui, &p, p.yellow, Icon::Info, |ui| {
                crate::dialogs::note(ui, notice, p.text);
            });
        }
        let missing = d.status == Status::Completed && !crate::table::file_exists(&d.path);
        if missing {
            ui.horizontal_wrapped(|ui| {
                widgets::icon(ui, Icon::Warning, 14.0, p.yellow);
                ui.label(RichText::new("The file was moved or deleted.").size(12.0).color(p.yellow));
                if widgets::button(ui, ButtonKind::Tool, Some(Icon::Retry), "Download again", true, &p).clicked() {
                    let r = self.engine.restart(d.id);
                    self.report(r);
                }
            });
            return;
        }
        if d.awaiting_link {
            ui.label(
                RichText::new("Waiting for a fresh link: start this download again in your browser and Downweave continues it automatically.")
                    .size(12.0)
                    .color(p.yellow),
            );
            return;
        }
        if let Some(secs) = d.retry_in {
            let err = d.error.clone().unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                widgets::icon(ui, Icon::Timer, 14.0, p.yellow);
                ui.label(
                    RichText::new(format!(
                        "{}. Trying again by itself in {} (attempt {}).",
                        plain_error(&err),
                        format_duration(secs),
                        d.retries + 1
                    ))
                    .size(12.0)
                    .color(p.yellow),
                );
                if widgets::button(ui, ButtonKind::Tool, Some(Icon::Play), "Retry now", true, &p).clicked() {
                    let r = self.engine.pause(d.id).and_then(|()| self.engine.resume(d.id));
                    self.report(r);
                }
            });
            return;
        }
        if d.status == Status::Completed
            && let Some(error) = &d.error
        {
            crate::dialogs::callout(ui, &p, p.yellow, Icon::Warning, |ui| {
                ui.label(error);
            });
            if widgets::button(ui, ButtonKind::Tool, Some(Icon::Gear), "Action settings", true, &p).clicked() {
                self.open_settings(crate::settings::Tab::Connection);
            }
            return;
        }
        if d.status == Status::Queued {
            self.queued_reason(ui, d);
            return;
        }
        let Some(err) = d.error.clone().filter(|_| d.status == Status::Failed) else { return };
        let kind = problem_of(d).unwrap_or(Problem::Other);
        let hint = crate::table::problem_hint(kind, &err);
        ui.add_space(8.0);
        crate::dialogs::callout(ui, &p, p.red, Icon::Alert, |ui| {
            ui.add(
                egui::Label::new(RichText::new(plain_error(&err)).size(13.0).family(theme::semi()).color(p.red)).wrap(),
            );
            if !hint.is_empty() {
                ui.add(egui::Label::new(RichText::new(hint).size(12.0).color(p.text_dim)).wrap());
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if kind == Problem::Changed
                && widgets::button(ui, ButtonKind::Primary, Some(Icon::Play), "Resume anyway", true, &p).clicked()
            {
                let r = self.engine.resume_anyway(d.id);
                self.report(r);
            }
            if kind == Problem::Empty
                && widgets::button(ui, ButtonKind::Primary, Some(Icon::Check), "Save it anyway", true, &p).clicked()
            {
                let options = downweave_core::DownloadOptions { allow_empty: true, ..d.options.clone() };
                let r = self.engine.update_options(d.id, options).and_then(|()| self.engine.resume(d.id));
                self.report(r);
            }
            if matches!(
                kind,
                Problem::Expired
                    | Problem::WebPage
                    | Problem::NotFound
                    | Problem::Denied
                    | Problem::Changed
                    | Problem::SizeChanged
                    | Problem::NoResume
            ) && widgets::button(
                ui,
                if link_first(d) { ButtonKind::Primary } else { ButtonKind::Ghost },
                Some(Icon::Link),
                "Refresh link",
                true,
                &p,
            )
            .tip("Get a new link for this file; what is already downloaded is kept")
            .clicked()
            {
                self.open_refresh(d);
            }
            if matches!(kind, Problem::WebPage | Problem::Denied | Problem::NotFound)
                && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Globe), "Open in browser", true, &p).clicked()
            {
                let _ = downweave_core::util::open_url(d.options.referrer.as_deref().unwrap_or(&d.url));
            }
            if kind == Problem::BadLink
                && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Edit), "Correct the link", true, &p).clicked()
            {
                self.open_properties(d);
            }
            if matches!(kind, Problem::DiskFull | Problem::Folder)
                && widgets::button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Change folder", true, &p).clicked()
            {
                self.open_properties(d);
            }
            if matches!(kind, Problem::Changed | Problem::SizeChanged | Problem::NoResume | Problem::Checksum)
                && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Retry), "Start over", true, &p).clicked()
            {
                self.restart_selected();
            }
        });
        ui.collapsing(RichText::new("Technical details").size(12.0).color(p.text_dim), |ui| {
            ui.add(egui::Label::new(RichText::new(&err).size(12.0).color(p.text_dim)).wrap().selectable(true));
        });
    }

    /// Why a download in the queue isn't running yet, and what changes that.
    fn queued_reason(&mut self, ui: &mut Ui, d: &DownloadView) {
        let p = self.palette;
        let queue = self.cfg.queue(d.queue).clone();
        let running = self.snap.downloads.iter().filter(|x| x.status.is_active());
        let (all, here) = running.fold((0, 0), |(a, h), x| (a + 1, h + usize::from(x.queue == d.queue)));
        let (text, limit) = if self.cap_hit {
            ("The monthly data limit is used up. Downloads continue next month, or when you raise it.".to_owned(), true)
        } else if queue.max_concurrent > 0 && here >= queue.max_concurrent {
            (
                format!(
                    "Waiting for its turn: \u{201c}{}\u{201d} runs {} at a time.",
                    queue.name, queue.max_concurrent
                ),
                false,
            )
        } else if all >= self.cfg.max_concurrent {
            (format!("Waiting for its turn: {} downloads run at a time.", self.cfg.max_concurrent), true)
        } else {
            return;
        };
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            widgets::icon(ui, Icon::Clock, 14.0, p.text_dim);
            ui.label(RichText::new(text).size(12.0).color(p.text_dim));
            if widgets::button(ui, ButtonKind::Tool, None, "Change", true, &p).clicked() {
                if limit {
                    self.open_settings(crate::settings::Tab::Connection);
                } else {
                    self.open_queue_dialog(Some(d.queue));
                }
            }
        });
    }

    fn info_grid(&mut self, ui: &mut Ui, d: &DownloadView) {
        let p = self.palette;
        egui::Grid::new(("downweave-info", d.id)).num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let key = |ui: &mut Ui, k: &str| {
                ui.label(RichText::new(k).size(12.0).color(p.text_dim));
            };
            let value = |ui: &mut Ui, v: String| {
                ui.add(egui::Label::new(RichText::new(v).size(12.0).color(p.text)).truncate());
            };
            key(ui, "Size");
            value(
                ui,
                match d.total {
                    Some(t) if d.downloaded >= t => format_bytes(t),
                    Some(t) => format!("{} of {}", format_bytes(d.downloaded), format_bytes(t)),
                    None if d.downloaded == 0 => "Not known yet".into(),
                    None => format!("{} so far; the site doesn't say how large it is", format_bytes(d.downloaded)),
                },
            );
            ui.end_row();
            if d.status == Status::Downloading {
                key(ui, "Speed");
                value(ui, format!("{} · {} left", format_speed(d.speed), d.eta.map_or("—".into(), format_duration)));
                ui.end_row();
            }
            key(ui, "Saved to");
            widgets::path_label(ui, &d.path.display().to_string(), 12.5, p.text);
            ui.end_row();
            key(ui, "Queue");
            value(ui, self.engine.config().queue(d.queue).name.clone());
            ui.end_row();
            key(ui, "Link");
            ui.horizontal(|ui| {
                if widgets::icon_button(ui, Icon::Copy, "Copy link", &p).clicked() {
                    ui.ctx().copy_text(d.url.clone());
                }
                ui.add(egui::Label::new(RichText::new(&d.url).size(12.0).color(p.accent)).truncate());
            });
            ui.end_row();
            if let Some(r) = &d.options.referrer {
                key(ui, "Page");
                value(ui, r.clone());
                ui.end_row();
            }
            key(ui, "Resumable");
            value(ui, if d.resumable { "Yes".into() } else { "No, the site doesn't allow continuing".into() });
            ui.end_row();
            key(ui, "Added");
            value(ui, format_timestamp(d.added_at));
            ui.end_row();
            if let Some(t) = d.finished_at {
                key(ui, "Finished");
                // Time spent transferring, not time spent waiting in the queue.
                let secs = if d.active_secs > 0 { d.active_secs } else { t.saturating_sub(d.added_at) }.max(1);
                value(ui, format!("{} · avg {}", format_timestamp(t), format_speed(d.downloaded as f64 / secs as f64)));
                ui.end_row();
            }
            if let Some(c) = &d.options.checksum {
                key(ui, c.algo.name().to_uppercase().as_str());
                value(ui, if d.checksum_verified { "Verified".into() } else { "Will verify on completion".into() });
                ui.end_row();
            }
            if d.status == Status::Completed && crate::table::file_exists(&d.path) {
                key(ui, "Checksum");
                self.hash_row(ui, d);
                ui.end_row();
            }
            if d.status != Status::Completed {
                key(ui, "Speed limit");
                ui.horizontal(|ui| {
                    let mut limit = d.options.speed_limit;
                    widgets::speed_input(ui, &format!("details-{}", d.id), &mut limit, 170.0);
                    if limit != d.options.speed_limit {
                        let r = self.engine.set_download_speed_limit(d.id, limit);
                        self.report(r);
                    }
                });
                ui.end_row();
            }
        });
    }

    /// Computes MD5/SHA-1/SHA-256/SHA-512 of a finished file in the background.
    fn hash_row(&mut self, ui: &mut Ui, d: &DownloadView) {
        let p = self.palette;
        let job = self.hashes.get(&d.id).map(|j| (j.algo, j.result.lock_ok().clone()));
        ui.horizontal(|ui| match job {
            Some((_, None)) => {
                ui.add(egui::Spinner::new().size(13.0).color(p.accent));
                ui.label(RichText::new("Reading the file…").size(12.0).color(p.text_dim));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            }
            Some((algo, Some(Ok(hex)))) => {
                if widgets::icon_button(ui, Icon::Copy, "Copy checksum", &p).clicked() {
                    ui.ctx().copy_text(hex.clone());
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Compare with copied", true, &p)
                    .tip("Copy the checksum from the download page first, then click here")
                    .clicked()
                {
                    let copied = arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok()).unwrap_or_default();
                    if copied.split_whitespace().any(|w| w.eq_ignore_ascii_case(&hex)) {
                        self.toast("They match: the file is complete and unchanged", p.green);
                    } else {
                        self.toast(format!("The copied text is not this file's {}", algo.name().to_uppercase()), p.red);
                    }
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{}  {hex}", algo.name().to_uppercase()))
                            .size(12.0)
                            .monospace()
                            .color(p.text),
                    )
                    .truncate(),
                );
            }
            other => {
                if let Some((_, Some(Err(e)))) = other {
                    ui.label(RichText::new(e).size(12.0).color(p.red));
                }
                for algo in [HashAlgo::Sha256, HashAlgo::Sha1, HashAlgo::Md5, HashAlgo::Sha512] {
                    if widgets::button(ui, ButtonKind::Ghost, None, &algo.name().to_uppercase(), true, &p)
                        .tip("Work out this fingerprint of the file, to compare it with the one on the download page")
                        .clicked()
                    {
                        let slot = Arc::new(Mutex::new(None));
                        let (path, out) = (d.path.clone(), Arc::clone(&slot));
                        self.runtime.spawn_blocking(move || {
                            let r = downweave_core::hash_file(algo, &path).map_err(|e| e.to_string());
                            *out.lock_ok() = Some(r);
                        });
                        self.hashes.insert(d.id, HashJob { algo, result: slot });
                    }
                }
            }
        });
    }

    /// `fit`: use the space left in the pane (the wide layout, whose columns have a
    /// fixed height) instead of exactly `height` (the scrolling inspector).
    fn map_block(&mut self, ui: &mut Ui, d: &DownloadView, height: f32, fit: bool) {
        let p = self.palette;
        // A finished file's map is one solid block: it says nothing the status doesn't.
        // Nor is there anything to draw when a failed download has no data.
        if d.status == Status::Completed || (d.status == Status::Failed && d.downloaded == 0) {
            return;
        }
        widgets::caption(ui, "Connection map", &p);
        // Fit the space left in the pane; never make the pane grow.
        let room = if fit { ui.available_height().min(height) } else { height };
        let map_h = (room - 24.0).clamp(28.0, 220.0);
        widgets::connection_map(ui, d, &p, map_h);
        let text = match d.segments.len() {
            0 if d.resumable => String::new(),
            0 => "single connection".to_owned(),
            1 => "1 segment".to_owned(),
            n => format!("{n} segments"),
        };
        ui.horizontal(|ui| {
            if crate::progress::can_change_connections(d) {
                ui.label(RichText::new("Connections").size(12.0).color(p.text_dim));
                let mut n = crate::progress::shown_connections(d, self.cfg.connections);
                let hint = if d.status.is_active() {
                    "Changes take effect right away, without reconnecting or losing data"
                } else {
                    "Used the next time this download runs"
                };
                if widgets::stepper(ui, &mut n, 1..=32, hint, &p) {
                    let r = self.engine.set_connections(d.id, n);
                    self.report(r);
                }
                ui.add_space(4.0);
            }
            ui.label(RichText::new(text).size(12.0).color(p.text_dim));
        });
    }

    fn speed_block(&mut self, ui: &mut Ui, d: &DownloadView, height: f32, fit: bool) {
        let p = self.palette;
        // A finished download with no graph already shows Took and Average in the summary above.
        if d.history.is_empty() && d.status == Status::Completed {
            return;
        }
        ui.horizontal(|ui| {
            widgets::caption(ui, "Speed", &p);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Nothing sampled this session: no peak to show, rather than "peak 0 B/s".
                let peak = d.history.iter().copied().fold(0.0f32, f32::max);
                if peak > 0.0 {
                    ui.label(RichText::new(format!("peak {}", format_speed(peak as f64))).size(12.0).color(p.text_dim));
                }
            });
        });
        if d.history.is_empty() {
            // Nothing sampled in this session (e.g. finished before Downweave was restarted).
            let text = match (d.status, d.finished_at) {
                (Status::Completed, Some(t)) => {
                    // Time spent transferring; older records only know when they were added.
                    let secs = if d.active_secs > 0 { d.active_secs } else { t.saturating_sub(d.added_at) }.max(1);
                    format!(
                        "Finished in {} · average {}",
                        format_duration(secs),
                        format_speed(d.downloaded as f64 / secs as f64)
                    )
                }
                _ => "The speed graph appears while downloading.".to_owned(),
            };
            ui.add_space(4.0);
            ui.label(RichText::new(text).color(p.text_dim));
            return;
        }
        let room = if fit { ui.available_height().min(height) } else { height };
        let size = vec2(ui.available_width(), (room - 6.0).clamp(40.0, 220.0));
        widgets::area_chart(ui, &d.history, size, p.accent, &p);
    }
}

/// Failures a new link fixes: there, Refresh link is the main button and not Retry.
/// Another button than Retry is the likely fix.
fn fix_first(d: &DownloadView) -> bool {
    link_first(d) || problem_of(d) == Some(Problem::Empty)
}

fn link_first(d: &DownloadView) -> bool {
    matches!(problem_of(d), Some(Problem::Expired | Problem::WebPage | Problem::Denied | Problem::NotFound))
        && d.status == Status::Failed
}
