//! The Tools page: find duplicate files, clear leftovers, check links before
//! downloading, back up settings and copy a diagnostics report.

use downweave_core::util::LockExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use downweave_core::util::format_bytes;
use downweave_core::{DupGroup, Leftover, LinkInfo, NewDownload};
use egui::{Margin, Ui};

use crate::app::DownweaveApp;
use crate::icons::Icon;
use crate::lang::{Hint, RichText};
use crate::widgets::{self, ButtonKind, part};

/// A background job's result, filled in when it ends.
type Slot<T> = Arc<Mutex<Option<T>>>;

/// A link and what the server said about it (`None` while waiting).
type Checked = (String, Option<Result<LinkInfo, String>>);

#[derive(Default)]
pub struct ToolsState {
    dup_job: Option<(Slot<Vec<DupGroup>>, Arc<AtomicBool>)>,
    dups: Option<Vec<DupGroup>>,
    min_mb: u32,
    left_job: Option<Slot<Vec<Leftover>>>,
    leftovers: Option<Vec<Leftover>>,
    links: String,
    checks: Option<Arc<Mutex<Vec<Checked>>>>,
    diagnostics: Option<String>,
    /// A destructive button waiting for its second click.
    confirm: Option<String>,
    message: Option<(String, bool)>,
}

impl ToolsState {
    fn say(&mut self, text: impl Into<String>, ok: bool) {
        self.message = Some((text.into(), ok));
    }
}

impl DownweaveApp {
    pub fn tools_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let mut t = std::mem::take(&mut self.tools);
        if t.min_mb == 0 {
            t.min_mb = 10;
        }
        // Collect finished jobs.
        if let Some((slot, _)) = &t.dup_job {
            let done = slot.lock_ok().take();
            if let Some(found) = done {
                t.dups = Some(found);
                t.dup_job = None;
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        if let Some(slot) = &t.left_job {
            let done = slot.lock_ok().take();
            if let Some(found) = done {
                t.leftovers = Some(found);
                t.left_job = None;
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        if t.checks.as_ref().is_some_and(|c| c.lock_ok().iter().any(|(_, r)| r.is_none())) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin { left: 20, right: 20, top: 12, bottom: 20 }).show(ui, |ui| {
                widgets::page_title(ui, "Tools", &p);
                ui.label(
                    RichText::new("Keep your downloads tidy, check links before downloading, and keep a backup.")
                        .size(crate::theme::size::SM)
                        .color(p.text_dim),
                );
                if let Some((text, ok)) = t.message.clone() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(text).color(if ok { p.green } else { p.red }));
                }
                ui.add_space(12.0);
                self.dup_card(ui, &mut t);
                self.leftover_card(ui, &mut t);
                self.link_check_card(ui, &mut t);
                self.backup_card(ui, &mut t);
            });
        });
        self.tools = t;
    }

    fn dup_card(&mut self, ui: &mut Ui, t: &mut ToolsState) {
        let p = self.palette;
        part(ui, &p, |ui| {
            widgets::caption(ui, "Duplicate files", &p);
            ui.label(
                RichText::new(
                    "Finds identical files in your download folders (compared by content, not by name) so you can free the space.",
                )
                .size(12.0)
                .color(p.text_dim),
            );
            ui.add_space(4.0);
            let running = t.dup_job.is_some();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Ignore files smaller than").size(12.0).color(p.text));
                ui.add_enabled(!running, egui::DragValue::new(&mut t.min_mb).range(0..=10_000).suffix(" MB"));
                if running {
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Close), "Stop", true, &p).clicked()
                        && let Some((_, cancel)) = &t.dup_job
                    {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    ui.spinner();
                    ui.label(RichText::new("Scanning…").color(p.text_dim));
                } else if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Search), "Scan download folders", true, &p)
                    .clicked()
                {
                    let (slot, cancel) = (Slot::default(), Arc::new(AtomicBool::new(false)));
                    let (dirs, min, out, flag) = (
                        self.engine.download_folders(),
                        u64::from(t.min_mb) << 20,
                        Arc::clone(&slot),
                        Arc::clone(&cancel),
                    );
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        *out.lock_ok() = Some(downweave_core::find_duplicates(&dirs, min, &flag));
                        ctx.request_repaint();
                    });
                    t.dup_job = Some((slot, cancel));
                    t.dups = None;
                }
            });
            let Some(groups) = t.dups.as_mut() else { return };
            ui.add_space(4.0);
            if groups.is_empty() {
                ui.label(RichText::new("No duplicates found.").color(p.green));
                return;
            }
            let wasted: u64 = groups.iter().map(DupGroup::wasted).sum();
            ui.label(
                RichText::new(format!(
                    "{} sets of identical files · {} could be freed",
                    groups.len(),
                    format_bytes(wasted)
                ))
                .family(crate::theme::semi())
                .color(p.text),
            );
            let mut delete: Option<PathBuf> = None;
            for g in groups.iter().take(50) {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("{} each", format_bytes(g.size))).size(12.0).color(p.text_dim));
                for f in &g.files {
                    widgets::file_row(ui, f, &p, |ui| {
                        let key = format!("dup:{}", f.display());
                        let armed = t.confirm.as_deref() == Some(key.as_str());
                        let sure = if self.cfg.use_recycle_bin { "Move to Recycle Bin?" } else { "Delete for good?" };
                        let (label, kind) =
                            if armed { (sure, ButtonKind::Danger) } else { ("Delete", ButtonKind::Tool) };
                        if widgets::button(ui, kind, Some(Icon::Trash), label, g.files.len() > 1, &p).clicked() {
                            if armed {
                                delete = Some(f.clone());
                            } else {
                                t.confirm = Some(key);
                            }
                        }
                        if widgets::icon_button(ui, Icon::FolderOpen, "Show in folder", &p).clicked() {
                            let _ = downweave_core::util::reveal_in_file_manager(f);
                        }
                    });
                }
            }
            if groups.len() > 50 {
                ui.label(RichText::new(format!("…and {} more sets", groups.len() - 50)).size(12.0).color(p.text_dim));
            }
            if let Some(path) = delete {
                t.confirm = None;
                match downweave_core::util::delete_file(&path, self.cfg.use_recycle_bin) {
                    Ok(restorable) => {
                        for g in groups.iter_mut() {
                            g.files.retain(|f| f != &path);
                        }
                        groups.retain(|g| g.files.len() > 1);
                        let how = if restorable { "Moved to the Recycle Bin" } else { "Deleted for good" };
                        t.message = Some((format!("{how}: {}", path.display()), true));
                    }
                    Err(e) => t.message = Some((format!("Could not delete: {e}"), false)),
                }
            }
        });
    }

    fn leftover_card(&mut self, ui: &mut Ui, t: &mut ToolsState) {
        let p = self.palette;
        part(ui, &p, |ui| {
            widgets::caption(ui, "Leftovers of unfinished downloads", &p);
            ui.label(
                RichText::new(
                    "Removing an unfinished download keeps its partial data in case you add it again. Partial files that no download in the list owns can be cleared here.",
                )
                .size(12.0)
                .color(p.text_dim),
            );
            ui.add_space(4.0);
            let running = t.left_job.is_some();
            ui.horizontal_wrapped(|ui| {
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Search), "Look for leftovers", !running, &p)
                    .clicked()
                {
                    let slot = Slot::default();
                    let (engine, out, ctx) = (self.engine.clone(), Arc::clone(&slot), ui.ctx().clone());
                    std::thread::spawn(move || {
                        *out.lock_ok() = Some(engine.leftovers());
                        ctx.request_repaint();
                    });
                    t.left_job = Some(slot);
                    t.leftovers = None;
                }
                if running {
                    ui.spinner();
                }
            });
            let Some(found) = t.leftovers.as_ref() else { return };
            if found.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new("Nothing left over.").color(p.green));
                return;
            }
            let total: u64 = found.iter().map(|l| l.size).sum();
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("{} files · {}", found.len(), format_bytes(total)))
                    .family(crate::theme::semi())
                    .color(p.text),
            );
            for l in found.iter().take(30) {
                widgets::file_row(ui, &l.path, &p, |ui| {
                    ui.label(RichText::new(format_bytes(l.size)).size(12.0).color(p.text_dim));
                });
            }
            if found.len() > 30 {
                ui.label(RichText::new(format!("\u{2026}and {} more", found.len() - 30)).size(12.0).color(p.text_dim));
            }
            let armed = t.confirm.as_deref() == Some("leftovers");
            let (label, kind) = if armed {
                ("Really delete them all?", ButtonKind::Danger)
            } else {
                ("Delete them all", ButtonKind::Tool)
            };
            if widgets::button(ui, kind, Some(Icon::Trash), label, true, &p).clicked() {
                if armed {
                    let paths: Vec<PathBuf> = found.iter().map(|l| l.path.clone()).collect();
                    let n = downweave_core::delete_leftovers(&paths);
                    t.confirm = None;
                    t.leftovers = Some(Vec::new());
                    t.message = Some((format!("Deleted {n} files, freeing {}", format_bytes(total)), true));
                } else {
                    t.confirm = Some("leftovers".into());
                }
            }
        });
    }

    fn link_check_card(&mut self, ui: &mut Ui, t: &mut ToolsState) {
        let p = self.palette;
        part(ui, &p, |ui| {
            widgets::caption(ui, "Check links", &p);
            ui.label(
                RichText::new("Paste links to see which still work, how big they are and whether they can be resumed, before downloading anything.")
                    .size(12.0)
                    .color(p.text_dim),
            );
            ui.add_space(4.0);
            ui.add(
                widgets::input_multiline(&mut t.links)
                    .hint("One link per line")
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(4.0);
            let links = downweave_core::util::split_links(&t.links)
                .into_iter()
                .filter(|l| l.starts_with("http://") || l.starts_with("https://") || l.starts_with("ftp://"))
                .collect::<Vec<_>>();
            let over = links.len().saturating_sub(200);
            let links = &links[..links.len() - over];
            ui.horizontal_wrapped(|ui| {
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::CheckCircle), "Check", !links.is_empty(), &p)
                    .clicked()
                {
                    let results = Arc::new(Mutex::new(links.iter().map(|l| (l.clone(), None)).collect::<Vec<_>>()));
                    let gate = Arc::new(tokio::sync::Semaphore::new(4));
                    for (i, link) in links.iter().cloned().enumerate() {
                        let (engine, results, gate, ctx) =
                            (self.engine.clone(), Arc::clone(&results), Arc::clone(&gate), ui.ctx().clone());
                        self.runtime.spawn(async move {
                            let _permit = gate.acquire().await;
                            let r = tokio::time::timeout(
                                std::time::Duration::from_secs(25),
                                engine.check_link(&link, &Default::default()),
                            )
                            .await
                            .map_err(|_| "No answer in time".to_owned())
                            .and_then(|r| r.map_err(|e| crate::table::plain_error(&e.to_string())));
                            results.lock_ok()[i].1 = Some(r);
                            ctx.request_repaint();
                        });
                    }
                    t.checks = Some(results);
                }
                ui.label(
                    RichText::new(if over > 0 {
                        format!("The first 200 links; {over} more are left out")
                    } else {
                        format!("{} link{}", links.len(), if links.len() == 1 { "" } else { "s" })
                    })
                    .size(12.0)
                    .color(p.text_dim),
                );
            });
            let Some(checks) = &t.checks else { return };
            let rows = checks.lock_ok().clone();
            ui.add_space(4.0);
            let mut good: Vec<NewDownload> = Vec::new();
            for (link, result) in &rows {
                ui.horizontal(|ui| match result {
                    None => {
                        ui.spinner();
                        ui.add(egui::Label::new(RichText::new(link).size(12.0).color(p.text_dim)).truncate());
                    }
                    Some(Ok(info)) => {
                        widgets::icon(ui, Icon::CheckCircle, 14.0, p.green);
                        let size = info.size.map_or("unknown size".to_owned(), format_bytes);
                        let resume = if info.resumable { "can resume" } else { "no resume" };
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{}  ·  {size}  ·  {resume}", info.file_name))
                                    .size(12.0)
                                    .color(p.text),
                            )
                            .truncate(),
                        );
                        good.push(NewDownload::new(link.clone()));
                    }
                    Some(Err(e)) => {
                        widgets::icon(ui, Icon::Alert, 14.0, p.red);
                        ui.add(
                            egui::Label::new(RichText::new(format!("{link}  —  {e}")).size(12.0).color(p.red))
                                .truncate(),
                        );
                    }
                });
            }
            if !good.is_empty()
                && rows.iter().all(|(_, r)| r.is_some())
                && widgets::button(
                    ui,
                    ButtonKind::Primary,
                    Some(Icon::Download),
                    &format!("Download the {} that work", good.len()),
                    true,
                    &p,
                )
                .clicked()
            {
                self.inbox.lock_ok().push_back(good);
                ui.ctx().request_repaint();
            }
        });
    }

    fn backup_card(&mut self, ui: &mut Ui, t: &mut ToolsState) {
        let p = self.palette;
        part(ui, &p, |ui| {
            widgets::caption(ui, "Backup and support", &p);
            ui.label(
                RichText::new("A backup holds your settings (without access tokens), history, statistics and download list. Restoring brings back the settings only.")
                    .size(12.0)
                    .color(p.text_dim),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Export), "Save a backup…", true, &p).clicked()
                    && let Some(dest) = rfd::FileDialog::new()
                        .set_file_name("downweave-backup.zip")
                        .add_filter("Backup", &["zip"])
                        .save_file()
                {
                    match self.engine.export_backup(&dest) {
                        Ok(()) => t.say(format!("Backup saved to {}", dest.display()), true),
                        Err(e) => t.say(format!("Could not save the backup: {e}"), false),
                    }
                }
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Import), "Restore settings…", true, &p).clicked()
                    && let Some(src) =
                        rfd::FileDialog::new().add_filter("Downweave backup", &["zip", "json"]).pick_file()
                {
                    match self.engine.import_settings(&src) {
                        Ok(()) => {
                            self.settings_draft = None;
                            t.say("Settings restored.", true);
                        }
                        Err(e) => t.say(format!("Could not restore: {e}"), false),
                    }
                }
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Info), "Report for a bug or question", true, &p)
                    .clicked()
                {
                    let engine = self.engine.clone();
                    t.diagnostics = Some(engine.diagnostics());
                }
            });
            if let Some(text) = t.diagnostics.as_mut() {
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::multiline(text)
                        .desired_rows(8)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
                ui.label(
                    RichText::new("It has no links, file names or tokens. Copy it into a bug report.")
                        .size(12.0)
                        .color(p.text_dim),
                );
                if widgets::button(ui, ButtonKind::Tool, Some(Icon::Copy), "Copy", true, &p).clicked() {
                    ui.ctx().copy_text(text.clone());
                }
            }
        });
    }
}
