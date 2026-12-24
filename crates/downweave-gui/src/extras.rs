//! Windows for what goes beyond downloading a whole file: looking into a ZIP,
//! carrying a download to another computer, playing it early, repairing a file.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use downweave_core::util::{LockExt, format_bytes};
use downweave_core::{
    CARRY_EXTENSION, Carried, Checkup, DownloadId, DownloadOptions, DownloadView, Progress, RepairGuide, RepairMethod,
    RepairReport, Status, ZipListing, ZipLock,
};
use egui::Ui;

use crate::app::DownweaveApp;
use crate::dialogs::{FORM_W, WIDE_W, callout, dialog, footer, form_closed, hint, note, problem};
use crate::icons::Icon;
use crate::lang::{Hint, RichText, Tip};
use crate::table::plain_error;
use crate::theme::Palette;
use crate::widgets::{self, ButtonKind};

/// Work in the background that a window waits for. Closing the window stops it.
pub struct Job<T> {
    slot: Arc<Mutex<Option<Result<T, String>>>>,
    pub progress: Arc<Progress>,
}

impl<T: Send + 'static> Job<T> {
    pub fn start<F>(app: &DownweaveApp, ctx: &egui::Context, work: impl FnOnce(Arc<Progress>) -> F) -> Self
    where
        F: Future<Output = Result<T, downweave_core::Error>> + Send + 'static,
    {
        let (slot, progress) = (Arc::new(Mutex::new(None)), Arc::<Progress>::default());
        let (work, out, ctx) = (work(Arc::clone(&progress)), Arc::clone(&slot), ctx.clone());
        // Not aborted when the window closes: it is told to stop, and tidies up after itself.
        app.runtime.spawn(async move {
            let result = work.await.map_err(|e| plain_error(&e.to_string()));
            *out.lock_ok() = Some(result);
            ctx.request_repaint();
        });
        Self { slot, progress }
    }

    pub fn finished(&self) -> Option<Result<T, String>> {
        self.slot.lock_ok().take()
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

/// How a job is getting on: a bar, the amounts, and what it is busy with.
pub fn job_bar(ui: &mut Ui, p: &Palette, progress: &Progress) {
    let fraction = progress.fraction().unwrap_or(0.0);
    widgets::share_bar(ui, fraction, p.accent, p);
    let text = match progress.total() {
        0 => "Preparing…".to_owned(),
        total => {
            format!("{}% · {} of {}", (fraction * 100.0) as u32, format_bytes(progress.done()), format_bytes(total))
        }
    };
    let doing = progress.note();
    note(ui, text, p.text_dim);
    if !doing.is_empty() {
        widgets::path_label(ui, &doing, 12.0, p.text_dim);
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
}

pub fn busy_line(ui: &mut Ui, p: &Palette, text: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(15.0).color(p.accent));
        ui.label(RichText::new(text).color(p.text_dim));
    });
}

/// "1 file" / "12 files", which every language words in its own way.
pub fn files(n: usize) -> String {
    if n == 1 { "1 file".to_owned() } else { format!("{} files", widgets::grouped(n)) }
}

fn folder_text(dir: &str) -> PathBuf {
    PathBuf::from(dir.trim())
}

#[derive(Default)]
pub struct Extras {
    pub zip: Option<ZipDialog>,
    pub carry_out: Option<CarryOut>,
    pub carry_in: Option<CarryIn>,
    pub repair: Option<RepairDialog>,
    pub phone: Option<crate::together::PhoneDialog>,
    pub pair: Option<crate::together::PairDialog>,
    pub sends: Vec<crate::together::Send>,
    pub peers: crate::together::PeerChecks,
}

impl Extras {
    pub fn open(&self) -> bool {
        self.zip.is_some()
            || self.carry_out.is_some()
            || self.carry_in.is_some()
            || self.repair.is_some()
            || self.phone.is_some()
            || self.pair.is_some()
    }
}

// ---- Look inside a ZIP --------------------------------------------------------------

pub struct ZipDialog {
    url: String,
    options: DownloadOptions,
    dir: String,
    focus: bool,
    /// Opened for a link: look at once, no need to ask twice.
    auto: bool,
    look: Option<Job<ZipListing>>,
    zip: Option<ZipListing>,
    picked: Vec<bool>,
    filter: String,
    /// The rows that match `filter`, and the text they were found for.
    shown: Option<(String, Vec<usize>)>,
    fetch: Option<Job<Vec<PathBuf>>>,
    saved: Option<Vec<PathBuf>>,
    error: Option<String>,
}

impl ZipDialog {
    pub fn new(url: String, options: DownloadOptions, dir: String) -> Self {
        Self {
            focus: url.is_empty(),
            auto: !url.is_empty(),
            url,
            options,
            dir,
            look: None,
            zip: None,
            picked: Vec::new(),
            filter: String::new(),
            shown: None,
            fetch: None,
            saved: None,
            error: None,
        }
    }
}

/// Whether a link or file name is of a ZIP (Office files are ZIPs as well, but nobody opens them so).
pub fn is_zip(name: &str) -> bool {
    let name = name.split(['?', '#']).next().unwrap_or(name).to_ascii_lowercase();
    [".zip", ".cbz", ".jar", ".apk"].iter().any(|e| name.ends_with(e))
}

impl DownweaveApp {
    /// Opens the window; a link that is already known is looked up at once.
    pub fn open_zip(&mut self, url: String, options: DownloadOptions) {
        let dir = self.engine.config().download_dir.display().to_string();
        self.extras.zip = Some(ZipDialog::new(url, options, dir));
    }

    pub fn zip_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.extras.zip.take() else { return };
        let p = self.palette;
        if let Some(result) = d.look.as_ref().and_then(Job::finished) {
            d.look = None;
            match result {
                Ok(zip) => {
                    d.picked = vec![false; zip.entries.len()];
                    d.shown = None;
                    d.zip = Some(zip);
                }
                Err(e) => d.error = Some(e),
            }
        }
        if let Some(result) = d.fetch.as_ref().and_then(Job::finished) {
            d.fetch = None;
            match result {
                Ok(paths) => d.saved = Some(paths),
                Err(e) => d.error = Some(e),
            }
        }
        let mut look = std::mem::take(&mut d.auto);
        let (mut close, mut fetch, mut reveal) = (false, false, None);
        let width = if d.zip.is_some() { WIDE_W } else { FORM_W };
        let m = dialog(ctx, &p, "downweave-zip", width, Icon::Archive, "Look inside an online ZIP", |ui| {
            if let Some(paths) = d.saved.clone() {
                callout(ui, &p, p.green, Icon::Check, |ui| {
                    note(ui, format!("{} saved.", files(paths.len())), p.text);
                    if let Some(first) = paths.first() {
                        widgets::path_label(ui, &first.display().to_string(), 12.0, p.text_dim);
                    }
                });
                footer(ui, |ui| {
                    if widgets::button(ui, ButtonKind::Primary, Some(Icon::FolderOpen), "Show in folder", true, &p)
                        .clicked()
                    {
                        reveal = paths.first().cloned();
                    }
                    if widgets::button(ui, ButtonKind::Ghost, None, "Take more files", true, &p).clicked() {
                        d.saved = None;
                        d.picked.fill(false);
                    }
                    close = widgets::button(ui, ButtonKind::Ghost, None, "Close", true, &p).clicked();
                });
                return;
            }
            if let Some(job) = &d.fetch {
                job_bar(ui, &p, &job.progress);
                footer(ui, |ui| {
                    close = widgets::button(ui, ButtonKind::Ghost, None, "Stop", true, &p).clicked();
                });
                return;
            }
            if let Some(zip) = &d.zip {
                widgets::path_label(ui, &zip.file_name, 13.0, p.text);
                let about = format!("{} in this ZIP ({})", files(zip.entries.len()), format_bytes(zip.size));
                note(ui, about, p.text_dim);
                let search =
                    widgets::input(&mut d.filter).hint("Find a file, for example .pdf").desired_width(f32::INFINITY);
                if ui.add(search).changed() {
                    d.shown = None;
                }
                let shown = match d.shown.take() {
                    Some((of, rows)) if of == d.filter => rows,
                    _ => {
                        let needle = d.filter.trim().to_lowercase();
                        (0..zip.entries.len())
                            .filter(|&i| needle.is_empty() || zip.entries[i].name.to_lowercase().contains(&needle))
                            .collect()
                    }
                };
                let free = |i: &usize| zip.entries[*i].locked.is_none();
                let mut all = shown.iter().any(free) && shown.iter().filter(|i| free(i)).all(|&i| d.picked[i]);
                if widgets::checkbox(ui, &mut all, "Select all shown", &p).changed() {
                    for &i in shown.iter().filter(|i| free(i)) {
                        d.picked[i] = all;
                    }
                }
                let height = (ctx.content_rect().height() - 360.0).clamp(110.0, 300.0);
                if shown.is_empty() {
                    note(ui, "No file has that in its name.", p.text_dim);
                }
                // Room for the scroll bar beside the sizes.
                ui.spacing_mut().scroll.floating_allocated_width = 14.0;
                egui::ScrollArea::vertical().max_height(height).auto_shrink([false, true]).show_rows(
                    ui,
                    26.0,
                    shown.len(),
                    |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for &i in &shown[range] {
                            zip_row(ui, &p, &zip.entries[i], &mut d.picked[i]);
                        }
                    },
                );
                d.shown = Some((d.filter.clone(), shown));
                widgets::form_row(ui, "Save to", &p, |ui| {
                    widgets::folder_field(ui, &mut d.dir, &self.cfg.recent_dirs, &p);
                });
                let chosen = d.picked.iter().filter(|on| **on).count();
                if chosen > 1 {
                    hint(ui, "They go into a folder named after the ZIP.", p.text_dim);
                }
                if let Some(e) = &d.error {
                    problem(ui, &p, e);
                }
                let size: u64 = zip.entries.iter().zip(&d.picked).filter(|(_, on)| **on).map(|(e, _)| e.packed).sum();
                footer(ui, |ui| {
                    let label = if chosen == 0 {
                        "Download".to_owned()
                    } else {
                        format!("Download {} ({})", files(chosen), format_bytes(size))
                    };
                    let ready = chosen > 0 && !d.dir.trim().is_empty();
                    fetch = widgets::button(ui, ButtonKind::Primary, Some(Icon::Download), &label, ready, &p).clicked();
                    close = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked();
                });
                return;
            }
            note(
                ui,
                "See which files a ZIP on a website holds and take only the ones you need, without downloading all of it.",
                p.text_dim,
            );
            widgets::form_row(ui, "Link", &p, |ui| {
                let r = ui.add_enabled(
                    d.look.is_none(),
                    widgets::input(&mut d.url).hint("https://… the address of the ZIP").desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut d.focus) {
                    r.request_focus();
                }
                look |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !d.url.trim().is_empty();
            });
            if d.look.is_some() {
                busy_line(ui, &p, "Reading its table of contents…");
            }
            if let Some(e) = &d.error {
                problem(ui, &p, e);
            }
            footer(ui, |ui| {
                let ready = d.look.is_none() && !d.url.trim().is_empty();
                look |=
                    widgets::button(ui, ButtonKind::Primary, Some(Icon::Search), "Look inside", ready, &p).clicked();
                close = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked();
            });
        });
        if let Some(path) = reveal {
            self.reveal(&path);
        }
        if close || form_closed(&m) {
            return;
        }
        if look {
            d.error = None;
            let (engine, url, options) = (self.engine.clone(), d.url.trim().to_owned(), d.options.clone());
            d.look = Some(Job::start(self, ctx, |_| async move { engine.peek_zip(&url, &options).await }));
        }
        if fetch && let Some(zip) = d.zip.clone() {
            d.error = None;
            let chosen: Vec<usize> = (0..d.picked.len()).filter(|&i| d.picked[i]).collect();
            let (engine, dir) = (self.engine.clone(), folder_text(&d.dir));
            d.fetch = Some(Job::start(self, ctx, |progress| async move {
                std::fs::create_dir_all(&dir)?;
                engine.take_from_zip(&zip, &chosen, &dir, progress).await
            }));
        }
        self.extras.zip = Some(d);
    }
}

fn zip_row(ui: &mut Ui, p: &Palette, entry: &downweave_core::ZipEntry, on: &mut bool) {
    let locked = match entry.locked {
        Some(ZipLock::Password) => Some("needs a password"),
        Some(ZipLock::Method) => Some("unusual packing"),
        None => None,
    };
    let row = |ui: &mut Ui| {
        ui.set_height(26.0);
        widgets::split_row(
            ui,
            |ui| {
                let room = ui.available_width() - 30.0;
                let name = widgets::elide_middle(ui.painter(), &entry.name, &egui::FontId::proportional(13.0), room);
                widgets::checkbox(ui, on, &name, p).tip(&entry.name);
            },
            |ui| {
                let text = locked.map_or_else(|| format_bytes(entry.size), str::to_owned);
                ui.label(RichText::new(text).size(12.0).color(p.text_dim));
            },
        );
    };
    ui.add_enabled_ui(locked.is_none(), row)
        .response
        .on_disabled_hover_text(crate::lang::own("Only the whole ZIP can be downloaded for this one."));
}

// ---- Carry on elsewhere -------------------------------------------------------------

pub struct CarryOut {
    id: DownloadId,
    name: String,
    downloaded: u64,
    signed_in: bool,
    job: Option<(PathBuf, Job<()>)>,
    done: Option<PathBuf>,
    error: Option<String>,
}

pub struct CarryIn {
    file: PathBuf,
    about: Carried,
    dir: String,
    job: Option<Job<DownloadId>>,
    error: Option<String>,
}

/// Whether something was fetched that another computer could go on from.
pub fn can_carry(d: &DownloadView) -> bool {
    d.status != Status::Completed && d.resumable && d.downloaded > 0 && d.options.mux.is_none()
}

impl DownweaveApp {
    pub fn open_carry_out(&mut self, d: &DownloadView) {
        self.extras.carry_out = Some(CarryOut {
            id: d.id,
            name: d.file_name.clone(),
            downloaded: d.downloaded,
            signed_in: d.options.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie")),
            job: None,
            done: None,
            error: None,
        });
    }

    /// Asks for a packed download and shows what is in it.
    pub fn pick_carried(&mut self) {
        let filter = crate::lang::own("Carried downloads");
        if let Some(file) = rfd::FileDialog::new().add_filter(filter, &[CARRY_EXTENSION]).pick_file() {
            self.open_carried(&file);
        }
    }

    pub fn open_carried(&mut self, file: &Path) {
        match downweave_core::peek_carried(file) {
            Ok(about) => {
                let dir = self.engine.folder_for(&about.file_name).display().to_string();
                self.extras.carry_in = Some(CarryIn { file: file.to_owned(), about, dir, job: None, error: None });
            }
            Err(e) => self.report(Err(e)),
        }
    }

    pub fn carry_dialogs(&mut self, ctx: &egui::Context) {
        self.carry_out_dialog(ctx);
        self.carry_in_dialog(ctx);
    }

    fn carry_out_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.extras.carry_out.take() else { return };
        let p = self.palette;
        if let Some((file, result)) = d.job.as_ref().and_then(|(file, job)| Some((file.clone(), job.finished()?))) {
            d.job = None;
            match result {
                Ok(()) => d.done = Some(file),
                Err(e) => d.error = Some(e),
            }
        }
        let (mut close, mut choose, mut reveal, mut remove) = (false, false, false, false);
        let m = dialog(ctx, &p, "downweave-carry", FORM_W, Icon::Drive, "Carry on elsewhere", |ui| {
            if let Some(file) = &d.done {
                callout(ui, &p, p.green, Icon::Check, |ui| {
                    note(ui, "Packed. You can take the drive with you once Windows says it is safe to remove.", p.text);
                    widgets::path_label(ui, &file.display().to_string(), 12.0, p.text_dim);
                });
                note(
                    ui,
                    "On the other computer, open Downweave and choose File › Carry on a download from another computer. It goes on where this one stopped.",
                    p.text_dim,
                );
                note(ui, "Here the download stays paused.", p.text_dim);
                footer(ui, |ui| {
                    close = widgets::button(ui, ButtonKind::Primary, None, "Done", true, &p).clicked();
                    reveal = widgets::button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Show in folder", true, &p)
                        .clicked();
                    remove = widgets::button(ui, ButtonKind::Ghost, Some(Icon::Trash), "Remove it here", true, &p)
                        .tip("Removes the download and its unfinished file from this computer")
                        .clicked();
                });
                return;
            }
            widgets::path_label(ui, &d.name, 13.0, p.text);
            if let Some((_, job)) = &d.job {
                job_bar(ui, &p, &job.progress);
                footer(ui, |ui| {
                    close = widgets::button(ui, ButtonKind::Ghost, None, "Stop", true, &p).clicked();
                });
                return;
            }
            note(
                ui,
                format!(
                    "What is already here ({}) is packed into one file. Take it on a USB drive and finish the download on another computer.",
                    format_bytes(d.downloaded)
                ),
                p.text_dim,
            );
            note(ui, "The download is paused here meanwhile.", p.text_dim);
            if d.signed_in {
                callout(ui, &p, p.yellow, Icon::Lock, |ui| {
                    note(
                        ui,
                        "This site knew you were signed in. Your sign-in is not packed: if the site refuses there, sign in and use Refresh link.",
                        p.text,
                    );
                });
            }
            if let Some(e) = &d.error {
                problem(ui, &p, e);
            }
            footer(ui, |ui| {
                choose = widgets::button(ui, ButtonKind::Primary, Some(Icon::Drive), "Choose where to save…", true, &p)
                    .clicked();
                close = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked();
            });
        });
        if choose
            && let Some(file) = rfd::FileDialog::new()
                .set_file_name(format!("{}.{CARRY_EXTENSION}", d.name))
                .add_filter(crate::lang::own("Carried downloads"), &[CARRY_EXTENSION])
                .save_file()
        {
            d.error = None;
            let (engine, id, target) = (self.engine.clone(), d.id, file.clone());
            let job = Job::start(self, ctx, |progress| async move { engine.carry_out(id, &target, progress).await });
            d.job = Some((file, job));
        }
        if reveal && let Some(file) = &d.done {
            self.reveal(file);
        }
        if remove {
            let r = self.engine.remove(d.id, true);
            self.report(r);
            return;
        }
        if !close && !form_closed(&m) {
            self.extras.carry_out = Some(d);
        }
    }

    fn carry_in_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.extras.carry_in.take() else { return };
        let p = self.palette;
        match d.job.as_ref().and_then(Job::finished) {
            Some(Ok(id)) => {
                self.engine.save_now();
                let green = p.green;
                self.toast(format!("Carrying on with “{}”", d.about.file_name), green);
                self.show_in_list(ctx, id);
                return;
            }
            Some(Err(e)) => {
                d.job = None;
                d.error = Some(e);
            }
            None => {}
        }
        let (mut close, mut go) = (false, false);
        let m = dialog(ctx, &p, "downweave-carried", FORM_W, Icon::Drive, "Carry on a download", |ui| {
            widgets::path_label(ui, &d.about.file_name, 13.0, p.text);
            let share = d.about.downloaded as f32 / d.about.total.max(1) as f32;
            if let Some(job) = &d.job {
                job_bar(ui, &p, &job.progress);
            } else {
                widgets::share_bar(ui, share, p.accent, &p);
                let (have, total) = (format_bytes(d.about.downloaded), format_bytes(d.about.total));
                note(ui, format!("{have} of {total} come with it; only the rest is downloaded."), p.text_dim);
                widgets::form_row(ui, "Save to", &p, |ui| {
                    widgets::folder_field(ui, &mut d.dir, &self.cfg.recent_dirs, &p);
                });
                if d.about.signed_in {
                    callout(ui, &p, p.yellow, Icon::Lock, |ui| {
                        note(
                            ui,
                            "The site may ask you to sign in on this computer. If the download is refused, use Refresh link.",
                            p.text,
                        );
                    });
                }
                if let Some(e) = &d.error {
                    problem(ui, &p, e);
                }
            }
            footer(ui, |ui| {
                if d.job.is_none() {
                    let ready = !d.dir.trim().is_empty();
                    go = widgets::button(ui, ButtonKind::Primary, Some(Icon::Play), "Carry on", ready, &p).clicked();
                }
                close = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked();
            });
        });
        if go {
            d.error = None;
            let (engine, file, dir) = (self.engine.clone(), d.file.clone(), folder_text(&d.dir));
            d.job =
                Some(Job::start(
                    self,
                    ctx,
                    |progress| async move { engine.carry_in(&file, &dir, false, progress).await },
                ));
        }
        if !close && !form_closed(&m) {
            self.extras.carry_in = Some(d);
        }
    }

    // ---- Play while downloading -----------------------------------------------------

    /// Whether "Play now" is worth offering.
    pub fn can_play(d: &DownloadView) -> bool {
        d.status != Status::Completed && d.options.mux.is_none() && downweave_core::is_media_file(&d.file_name)
    }

    /// Plays a file that is still arriving: in the browser, or in VLC for
    /// kinds browsers can't show.
    pub fn play_now(&mut self, d: &DownloadView) {
        let links = match self.engine.play(d.id) {
            Ok(links) => links,
            Err(e) => return self.report(Err(e)),
        };
        let vlc = (!downweave_core::plays_in_browser(&d.file_name)).then(find_vlc).flatten();
        let started = match vlc {
            Some(vlc) => std::process::Command::new(vlc).arg(&links.file).spawn().map(|_| ()),
            None => downweave_core::util::open_url(&links.page),
        };
        match started {
            Ok(()) => {
                let color = self.palette.accent;
                self.toast(format!("Playing “{}” while it downloads", d.file_name), color);
            }
            Err(e) => {
                let red = self.palette.red;
                self.toast(format!("Couldn't open it: {e}"), red);
            }
        }
    }
}

fn find_vlc() -> Option<PathBuf> {
    let installed = ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|dir| Path::new(&dir).join("VideoLAN").join("VLC").join("vlc.exe"))
        .find(|p| p.is_file());
    installed.or_else(|| downweave_core::find_tool(None, "vlc"))
}

// ---- Check and repair ---------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Against {
    Itself,
    List,
    Peer(usize),
}

pub struct RepairDialog {
    file: String,
    link: String,
    options: DownloadOptions,
    against: Against,
    list: String,
    check: Option<Job<Checkup>>,
    checkup: Option<Checkup>,
    repair: Option<Job<RepairReport>>,
    report: Option<RepairReport>,
    error: Option<String>,
}

impl DownweaveApp {
    pub fn open_repair(&mut self, d: Option<&DownloadView>) {
        self.extras.repair = Some(RepairDialog {
            file: d.map(|d| d.path.display().to_string()).unwrap_or_default(),
            link: d.map(|d| d.url.clone()).unwrap_or_default(),
            options: d.map(|d| d.options.clone()).unwrap_or_default(),
            against: Against::Itself,
            list: String::new(),
            check: None,
            checkup: None,
            repair: None,
            report: None,
            error: None,
        });
    }

    pub fn repair_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.extras.repair.take() else { return };
        let p = self.palette;
        if let Some(result) = d.check.as_ref().and_then(Job::finished) {
            d.check = None;
            match result {
                Ok(checkup) => {
                    if d.link.trim().is_empty() {
                        d.link = checkup.link.clone().unwrap_or_default();
                    }
                    d.checkup = Some(checkup);
                }
                Err(e) => d.error = Some(e),
            }
        }
        if let Some(result) = d.repair.as_ref().and_then(Job::finished) {
            d.repair = None;
            match result {
                Ok(report) => d.report = Some(report),
                Err(e) => d.error = Some(e),
            }
        }
        let peers = self.cfg.peers.clone();
        let (mut close, mut check, mut repair, mut again) = (false, false, false, false);
        let m = dialog(ctx, &p, "downweave-repair", WIDE_W, Icon::Checks, "Check and repair a file", |ui| {
            let running = d.check.as_ref().map(|j| &j.progress).or(d.repair.as_ref().map(|j| &j.progress));
            if let Some(progress) = running {
                let what = if d.check.is_some() {
                    "Checking the file. Nothing is changed."
                } else {
                    "Fetching the damaged parts…"
                };
                note(ui, what, p.text_dim);
                job_bar(ui, &p, progress);
                footer(ui, |ui| {
                    close = widgets::button(ui, ButtonKind::Ghost, None, "Stop", true, &p).clicked();
                });
                return;
            }
            if let Some(report) = &d.report {
                if report.failed == 0 {
                    callout(ui, &p, p.green, Icon::Check, |ui| {
                        note(ui, format!("Repaired: {} fetched again.", parts(report.fixed)), p.text);
                    });
                } else {
                    let text = format!(
                        "{} repaired. For {} the source has something else, so nothing was changed there. Try another link.",
                        parts(report.fixed),
                        parts(report.failed)
                    );
                    callout(ui, &p, p.yellow, Icon::Warning, |ui| note(ui, text, p.text));
                }
                footer(ui, |ui| {
                    close = widgets::button(ui, ButtonKind::Primary, None, "Done", true, &p).clicked();
                    again = widgets::button(ui, ButtonKind::Ghost, None, "Check again", true, &p).clicked();
                });
                return;
            }
            if let Some(found) = &d.checkup {
                widgets::path_label(ui, &d.file, 13.0, p.text);
                checkup_result(ui, &p, found);
                let sound = found.broken == 0;
                if !sound && !matches!(d.against, Against::Peer(_)) {
                    widgets::form_row(ui, "Fetch from", &p, |ui| {
                        ui.add(
                            widgets::input(&mut d.link)
                                .hint("https://… the link of the file")
                                .desired_width(f32::INFINITY),
                        );
                    });
                }
                if let Some(e) = &d.error {
                    problem(ui, &p, e);
                }
                footer(ui, |ui| {
                    if sound {
                        close = widgets::button(ui, ButtonKind::Primary, None, "Done", true, &p).clicked();
                    } else {
                        let ready = !d.link.trim().is_empty() || matches!(d.against, Against::Peer(_));
                        let label = format!("Repair ({})", format_bytes(found.damaged));
                        repair =
                            widgets::button(ui, ButtonKind::Primary, Some(Icon::Check), &label, ready, &p).clicked();
                    }
                    again = widgets::button(ui, ButtonKind::Ghost, None, "Back", true, &p).clicked();
                    if !sound {
                        close = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked();
                    }
                });
                return;
            }
            note(
                ui,
                "Finds the damaged parts of a file and downloads only those, instead of the whole file again.",
                p.text_dim,
            );
            widgets::form_row(ui, "File", &p, |ui| {
                if let Some(file) = file_field(ui, &mut d.file, &p, &[]) {
                    d.file = file;
                }
            });
            let mut options = vec![(Against::Itself, "Itself"), (Against::List, "Checksum list")];
            options.extend(peers.iter().enumerate().map(|(i, peer)| (Against::Peer(i), peer.name.as_str())));
            widgets::form_row(ui, "Compare with", &p, |ui| {
                if options.len() > 3 {
                    let name = options.iter().find(|(a, _)| *a == d.against).map_or("", |(_, n)| *n);
                    widgets::dropdown(&p, "repair-against").selected_text(crate::lang::own(name)).show_ui(ui, |ui| {
                        for (against, name) in &options {
                            ui.selectable_value(&mut d.against, *against, crate::lang::own(*name));
                        }
                    });
                } else {
                    widgets::segmented(ui, &mut d.against, &options, &p);
                }
            });
            match d.against {
                Against::Itself => {
                    hint(
                        ui,
                        "A ZIP carries checksums for its files. Of other files, a missing end is found.",
                        p.text_dim,
                    );
                }
                Against::List => {
                    hint(
                        ui,
                        "Many big downloads come with a .torrent, .meta4 or .metalink file. It lists a checksum for every part.",
                        p.text_dim,
                    );
                    widgets::form_row(ui, "List", &p, |ui| {
                        if let Some(file) = file_field(ui, &mut d.list, &p, &["torrent", "meta4", "metalink"]) {
                            d.list = file;
                        }
                    });
                }
                Against::Peer(_) => {
                    hint(
                        ui,
                        "That computer needs a good copy with the same name, downloaded with Downweave.",
                        p.text_dim,
                    );
                }
            }
            if !matches!(d.against, Against::Peer(_)) {
                widgets::form_row(ui, "Link", &p, |ui| {
                    ui.add(
                        widgets::input(&mut d.link).hint("https://… the link of the file").desired_width(f32::INFINITY),
                    );
                });
            }
            if let Some(e) = &d.error {
                problem(ui, &p, e);
            }
            footer(ui, |ui| {
                let ready = !d.file.trim().is_empty() && (d.against != Against::List || !d.list.trim().is_empty());
                check = widgets::button(ui, ButtonKind::Primary, Some(Icon::Search), "Check", ready, &p).clicked();
                close = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked();
            });
        });
        if again {
            (d.checkup, d.report, d.error) = (None, None, None);
        }
        if check {
            d.error = None;
            let link = d.link.trim();
            let guide = RepairGuide {
                link: (!link.is_empty()).then(|| (link.to_owned(), d.options.clone())),
                list: (d.against == Against::List).then(|| folder_text(&d.list)),
                peer: match d.against {
                    Against::Peer(i) => peers.get(i).map(|peer| peer.id.clone()),
                    _ => None,
                },
            };
            let (engine, file) = (self.engine.clone(), folder_text(&d.file));
            d.check =
                Some(Job::start(self, ctx, |progress| async move { engine.check_file(&file, guide, progress).await }));
        }
        if repair && let Some(found) = &d.checkup {
            d.error = None;
            let (engine, mut found) = (self.engine.clone(), found.clone());
            let link = d.link.trim();
            if !link.is_empty() {
                found.fetch_from(link.to_owned(), d.options.clone());
            }
            d.repair =
                Some(Job::start(self, ctx, |progress| async move { engine.repair_file(&found, progress).await }));
        }
        if !close && !form_closed(&m) {
            self.extras.repair = Some(d);
        }
    }
}

fn parts(n: usize) -> String {
    if n == 1 { "1 part".to_owned() } else { format!("{} parts", widgets::grouped(n)) }
}

fn checkup_result(ui: &mut Ui, p: &Palette, found: &Checkup) {
    let (color, icon, text) = if found.broken == 0 {
        (p.green, Icon::Check, "The file is sound: every part is right.".to_owned())
    } else if found.method == RepairMethod::Length {
        (
            p.yellow,
            Icon::Warning,
            format!("The end is missing: {} of {}.", format_bytes(found.damaged), format_bytes(found.size)),
        )
    } else {
        let text = format!(
            "{} of {} damaged: {} of {}.",
            widgets::grouped(found.broken),
            parts(found.parts),
            format_bytes(found.damaged),
            format_bytes(found.size)
        );
        (p.yellow, Icon::Warning, text)
    };
    callout(ui, p, color, icon, |ui| {
        note(ui, text, p.text);
        if found.damaged > found.size / 2 && found.parts > 3 && found.method != RepairMethod::Length {
            note(
                ui,
                "Most of it differs, so this may simply be another version of the file. Repairing would turn it into the one on the list.",
                p.text,
            );
        }
        if found.method == RepairMethod::Length {
            note(ui, "What is there can't be checked, only completed.", p.text_dim);
        } else if found.unchecked > 0 {
            note(ui, format!("{} could not be checked.", format_bytes(found.unchecked)), p.text_dim);
        }
    });
}

/// A path to a file with a "Browse" button; returns the file picked with it.
fn file_field(ui: &mut Ui, text: &mut String, p: &Palette, types: &[&str]) -> Option<String> {
    let mut picked = None;
    ui.horizontal(|ui| {
        let browse = widgets::button_width(ui, true, "Browse", false);
        let width = (ui.available_width() - browse - ui.spacing().item_spacing.x).max(80.0);
        widgets::ending_input(ui, text, "", width, p);
        if widgets::button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Browse", true, p).clicked() {
            let mut dialog = rfd::FileDialog::new();
            if !types.is_empty() {
                dialog = dialog.add_filter(crate::lang::own("Checksum list"), types);
            }
            if let Some(dir) = Path::new(text.trim()).parent().filter(|d| d.is_dir()) {
                dialog = dialog.set_directory(dir);
            }
            picked = dialog.pick_file().map(|f| f.display().to_string());
        }
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_links_are_recognised() {
        assert!(is_zip("https://example.com/a/Photos.ZIP?token=1"));
        assert!(!is_zip("https://example.com/zip/a.iso"));
    }
}
