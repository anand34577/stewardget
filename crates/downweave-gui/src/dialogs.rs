//! Modal dialogs: add downloads, properties, confirmations, link refresh,
//! completion notice and the "when all done" countdown.

use downweave_core::util::LockExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use downweave_core::util::{expand_pattern, format_bytes};
use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, Stroke, Ui};

use crate::lang::{Hint, RichText, Tip};
use crate::table::free_space;
use downweave_core::{
    Checksum, Config, DownloadId, DownloadOptions, DownloadView, ExistingFile, LinkInfo, MAIN_QUEUE, NewDownload,
    QueueId, Status,
};

use crate::app::{AfterAll, DownweaveApp, ListFilter, Page, capitalize};
use crate::icons::Icon;
use crate::theme::{self, Palette};
use crate::widgets::{self, ButtonKind};

/// Most links one dialog will add (batch patterns can explode).
const MAX_LINKS: usize = 5000;

// One layout for every dialog. Spacing lives here and nowhere else: dialogs
// stack rows, groups, notices and a footer, and never add space by hand.

/// A question with one or two answers.
pub(crate) const ASK_W: f32 = 380.0;
/// A form.
pub(crate) const FORM_W: f32 = 460.0;
/// A form with long values (links, headers).
pub(crate) const WIDE_W: f32 = 540.0;
/// Fields that hold a short value: a limit, a queue.
pub(crate) const SHORT_FIELD: f32 = 170.0;
/// Between rows.
const ROW_GAP: f32 = 8.0;
/// Between a field and the hint that belongs to it, and between lines of one block.
const LINE_GAP: f32 = 3.0;

fn modal_frame(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(theme::radius::XL))
        .inner_margin(Margin::same(18))
        .shadow(p.shadow(8, 28))
}

pub(crate) fn modal(id: &str, p: &Palette) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(id)).frame(modal_frame(p)).backdrop_color(p.backdrop())
}

/// A dialog of one of the standard widths, with its title; `add` stacks the rest.
pub(crate) fn dialog<R>(
    ctx: &egui::Context,
    p: &Palette,
    id: &str,
    width: f32,
    icon: Icon,
    title: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::ModalResponse<R> {
    modal(id, p).show(ctx, |ui| {
        ui.set_width(fit_width(ctx, width));
        fade_in(ui, id);
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        ui.horizontal(|ui| {
            widgets::icon(ui, icon, 18.0, p.text_dim);
            ui.label(RichText::new(title).size(theme::size::XL - 2.0).family(theme::semi()).color(p.text));
        });
        add(ui)
    })
}

/// The part of a long form that scrolls when the window is too short for it,
/// so the title and the buttons always stay in view.
pub(crate) fn scroll_body<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let max = (ui.ctx().content_rect().height() - 160.0).max(120.0);
    // Room for the scroll bar, so that it stands beside the fields and not on them.
    ui.spacing_mut().scroll.floating_allocated_width = 14.0;
    egui::ScrollArea::vertical().max_height(max).auto_shrink([false, true]).show(ui, add).inner
}

/// The heading of a group of rows inside a form.
pub(crate) fn group(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add_space(LINE_GAP);
    widgets::caption(ui, text, p);
}

/// Lines that belong together, set closer than rows are.
pub(crate) fn block<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = LINE_GAP;
        // A line is as high as its text, not as a button.
        ui.spacing_mut().interact_size.y = 0.0;
        add(ui)
    })
    .inner
}

/// A hint under the field of the row above, lined up with the field.
pub(crate) fn hint(ui: &mut Ui, text: impl Into<String>, color: Color32) {
    ui.add_space(LINE_GAP - ui.spacing().item_spacing.y);
    block(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(widgets::FORM_LABEL_W + ui.spacing().item_spacing.x);
            note(ui, text, color);
        });
    });
}

/// A switch with its explanation beside it.
pub(crate) fn switch(ui: &mut Ui, p: &Palette, on: &mut bool, text: &str) {
    ui.horizontal(|ui| {
        widgets::named(text, || widgets::toggle(ui, on, p));
        ui.label(RichText::new(text).color(p.text));
    });
}

/// Something went wrong: the message in a tinted box above the buttons.
pub(crate) fn problem(ui: &mut Ui, p: &Palette, text: &str) {
    callout(ui, p, p.red, Icon::Alert, |ui| note(ui, text, p.text));
}

/// Fades in what `ui` draws from here on, from the moment it first appears.
fn fade_in(ui: &mut Ui, key: &str) {
    const TIME: f64 = 0.12;
    if theme::reduced_motion() {
        return;
    }
    let id = egui::Id::unique(("downweave-dialog-in", key));
    let (now, pass) = (ui.input(|i| i.time), ui.ctx().cumulative_pass_nr());
    let (since, seen): (f64, u64) = ui.data(|d| d.get_temp(id)).unwrap_or((now, pass));
    // Not drawn for a few passes: it was closed, and this is a new opening.
    let since = if pass > seen + 2 { now } else { since };
    ui.data_mut(|d| d.insert_temp(id, (since, pass)));
    let t = ((now - since) / TIME) as f32;
    if t < 1.0 {
        ui.multiply_opacity(0.2 + 0.8 * t);
        ui.ctx().request_repaint();
    }
}

/// Right-aligned button row at the bottom of a dialog.
///
/// The row is wrapped in `horizontal` on purpose: a bare right-to-left layout
/// in a vertical dialog centres itself in *all* the height left in the
/// window, which pushed the buttons into the middle of a large empty band
/// (and grew the dialog with it) whenever the dialog sat high on the screen.
pub(crate) fn footer(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), add);
    });
}

/// Enter for a dialog's main button. Never while something has the keyboard
/// focus: then Enter presses that, so Enter on Cancel cancels.
pub(crate) fn enter(ui: &Ui) -> bool {
    ui.input(|i| i.key_pressed(egui::Key::Enter)) && ui.memory(|m| m.focused().is_none())
}

/// Whether a form should close without saving: Esc does, a stray click beside it doesn't.
pub(crate) fn form_closed<T>(modal: &egui::ModalResponse<T>) -> bool {
    modal.should_close() && !modal.backdrop_response.clicked()
}

pub(crate) fn note(ui: &mut Ui, text: impl Into<String>, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text.into()).size(12.0).color(color)).wrap());
}

/// A tinted inline message box.
pub(crate) fn callout(ui: &mut Ui, p: &Palette, color: Color32, icon: Icon, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(p.tint(color))
        .corner_radius(CornerRadius::same(theme::radius::MD))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                widgets::icon(ui, icon, 16.0, color);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    add(ui);
                });
            });
        });
}

// ---- Add ----------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Duplicates {
    Skip,
    AddAgain,
}

type CheckResult = Arc<Mutex<Option<Result<LinkInfo, String>>>>;

struct LinkCheck {
    url: String,
    options: DownloadOptions,
    since: Instant,
    started: bool,
    result: CheckResult,
}

pub struct AddDialog {
    pub urls: String,
    dir: String,
    default_dir: String,
    name: String,
    connections: usize,
    default_connections: usize,
    limit: u64,
    checksum: String,
    referrer: String,
    headers: String,
    proxy: String,
    allow_empty: bool,
    mirrors: String,
    advanced: bool,
    duplicates: Duplicates,
    /// What to do when the file is already there; `None` = the setting's choice.
    existing: Option<ExistingFile>,
    pub queue: QueueId,
    check: Option<LinkCheck>,
    error: Option<String>,
    focus_requested: bool,
    /// Opened by "Numbered series": explain how to write one.
    pub series: bool,
    /// `links()` for the text it was computed from; patterns can expand to
    /// thousands of links, too many to redo every frame.
    links_cache: Option<(String, Links)>,
}

/// What the text box of the Add window holds.
#[derive(Clone, Default)]
struct Links {
    links: Vec<String>,
    /// A batch pattern was expanded.
    expanded: bool,
    /// Pieces of text that are no links.
    ignored: usize,
    /// Links written more than once.
    repeated: usize,
}

/// Whether a piece of text can be a link: it names a protocol, or starts with
/// something like `example.com/`, `localhost:8080` or `192.168.0.2`.
fn looks_like_link(text: &str) -> bool {
    if text.contains("://") || text.starts_with("magnet:") {
        return true;
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or_default();
    let (name, port) = host.split_once(':').unwrap_or((host, ""));
    if !port.chars().all(|c| c.is_ascii_digit()) || name.contains('@') {
        return false;
    }
    let ending = name.rsplit('.').next().unwrap_or_default();
    let address = name.split('.').count() == 4 && name.split('.').all(|n| n.parse::<u8>().is_ok());
    address
        || (name == "localhost" && text.len() > name.len())
        || (name.contains('.')
            && !name.starts_with('.')
            && ending.chars().count() >= 2
            && ending.chars().all(char::is_alphabetic)
            && name.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-'))
}

impl AddDialog {
    pub fn new(config: &Config) -> Self {
        let dir = config.download_dir.display().to_string();
        Self {
            urls: String::new(),
            default_dir: dir.clone(),
            dir,
            name: String::new(),
            connections: config.connections,
            default_connections: config.connections,
            limit: 0,
            checksum: String::new(),
            referrer: String::new(),
            headers: String::new(),
            proxy: String::new(),
            allow_empty: false,
            mirrors: String::new(),
            advanced: false,
            duplicates: Duplicates::Skip,
            existing: None,
            queue: MAIN_QUEUE,
            check: None,
            error: None,
            focus_requested: false,
            series: false,
            links_cache: None,
        }
    }

    /// Every link in the text box, with batch patterns expanded.
    fn links(&mut self) -> Links {
        if let Some((text, links)) = &self.links_cache
            && *text == self.urls
        {
            return links.clone();
        }
        let links = expand_links(&self.urls);
        self.links_cache = Some((self.urls.clone(), links.clone()));
        links
    }

    fn headers(&self) -> Result<Vec<(String, String)>, String> {
        parse_headers(&self.headers)
    }

    fn options(&self) -> Result<DownloadOptions, String> {
        let checksum = match self.checksum.trim() {
            "" => None,
            s => Some(s.parse::<Checksum>().map_err(|e| capitalize(&e.to_string()))?),
        };
        let dir = self.dir.trim();
        Ok(DownloadOptions {
            file_name: None,
            directory: (dir != self.default_dir).then(|| PathBuf::from(dir)),
            connections: (self.connections != self.default_connections).then_some(self.connections),
            speed_limit: self.limit,
            headers: self.headers()?,
            proxy: Some(self.proxy.trim().to_owned()).filter(|p| !p.is_empty()),
            allow_empty: self.allow_empty,
            checksum,
            referrer: Some(self.referrer.trim().to_owned()).filter(|r| !r.is_empty()),
            user_agent: None,
            fallback_url: None,
            mirrors: downweave_core::util::split_links(&self.mirrors),
            mux: None,
            media: None,
            existing: self.existing,
            helper: None,
            helper_copy: false,
        })
    }

    fn build(&self, links: &[String], paused: bool) -> Result<Vec<NewDownload>, String> {
        if links.is_empty() {
            return Err("Enter at least one link.".into());
        }
        let options = self.options()?;
        let single = links.len() == 1;
        if !single && !options.mirrors.is_empty() {
            return Err("Other links belong to one file. Add these links one at a time, or clear Other links.".into());
        }
        if !single && options.checksum.is_some() {
            return Err("A checksum belongs to one file. Add these links one at a time, or clear the checksum.".into());
        }
        Ok(links
            .iter()
            .map(|url| NewDownload {
                url: url.clone(),
                paused,
                queue: Some(self.queue),
                options: DownloadOptions {
                    file_name: Some(self.name.trim().to_owned()).filter(|n| single && !n.is_empty()),
                    ..options.clone()
                },
            })
            .collect())
    }

    /// The single link leads to a web page, not to a file: more likely than the
    /// page itself, the user wants the video or sound on it.
    fn is_page(&self) -> bool {
        let Some(check) = &self.check else { return false };
        let html = |t: &str| t.starts_with("text/html") || t.starts_with("application/xhtml");
        match check.result.lock_ok().as_ref() {
            Some(Ok(info)) => match &info.content_type {
                Some(t) => html(&t.to_ascii_lowercase()),
                None => info.file_name.ends_with(".html") || info.file_name.ends_with(".htm"),
            },
            // Many video sites turn a plain request away.
            Some(Err(_)) => {
                let path = check.url.split(['?', '#']).next().unwrap_or_default();
                !path.trim_end_matches('/').rsplit('/').next().is_some_and(|last| last.contains('.'))
            }
            None => false,
        }
    }

    fn checked(&self) -> Option<Result<LinkInfo, String>> {
        self.check.as_ref().and_then(|c| c.result.lock_ok().clone())
    }
}

/// Whether some text holds at least one link.
pub(crate) fn has_links(text: &str) -> bool {
    downweave_core::util::split_links(text).iter().any(|t| looks_like_link(t))
}

fn expand_links(text: &str) -> Links {
    let mut out = Links::default();
    let mut seen = std::collections::HashSet::new();
    for token in downweave_core::util::split_links(text) {
        if !looks_like_link(&token) {
            out.ignored += 1;
            continue;
        }
        let list = expand_pattern(&token, MAX_LINKS - out.links.len().min(MAX_LINKS));
        out.expanded |= list.len() > 1;
        for link in list {
            if seen.insert(link.clone()) {
                out.links.push(link);
            } else {
                out.repeated += 1;
            }
        }
        if out.links.len() >= MAX_LINKS {
            break;
        }
    }
    out
}

impl DownweaveApp {
    /// Probes a single link in the background (debounced) so the dialog can
    /// show the real file name, size and resume support before adding.
    fn run_link_check(&mut self, dialog: &mut AddDialog, link: Option<&String>) {
        let Some(url) = link else {
            dialog.check = None;
            return;
        };
        let options = DownloadOptions {
            headers: match dialog.headers() {
                Ok(headers) => headers,
                Err(error) => {
                    dialog.error = Some(error);
                    dialog.check = None;
                    return;
                }
            },
            proxy: Some(dialog.proxy.trim().to_owned()).filter(|proxy| !proxy.is_empty()),
            referrer: Some(dialog.referrer.trim().to_owned()).filter(|value| !value.is_empty()),
            ..Default::default()
        };
        if dialog.check.as_ref().is_none_or(|check| &check.url != url || check.options != options) {
            dialog.check = Some(LinkCheck {
                url: url.clone(),
                options: options.clone(),
                since: Instant::now(),
                started: false,
                result: Arc::default(),
            });
        }
        let Some(check) = dialog.check.as_mut() else { return };
        if !check.started && check.since.elapsed() > Duration::from_millis(450) {
            check.started = true;
            let (engine, url, slot) = (self.engine.clone(), url.clone(), Arc::clone(&check.result));
            self.runtime.spawn(async move {
                let result = engine.check_link(&url, &options).await.map_err(|e| capitalize(&e.to_string()));
                *slot.lock_ok() = Some(result);
            });
        }
    }

    pub fn add_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.add.take() else { return };
        let p = self.palette;
        let Links { links, expanded, ignored, repeated } = dialog.links();
        // Magnet links are for a torrent client; Downweave hands them over.
        let (magnets, links): (Vec<String>, Vec<String>) = links.into_iter().partition(|l| l.starts_with("magnet:"));
        self.run_link_check(&mut dialog, (links.len() == 1).then(|| &links[0]));
        let mut look_inside = false;
        let wanted: std::collections::HashSet<&str> = links.iter().map(String::as_str).collect();
        let existing: Vec<DownloadView> =
            self.snap.downloads.iter().filter(|d| wanted.contains(d.url.as_str())).cloned().collect();
        let mut submit: Option<bool> = None; // Some(paused)
        let mut close = false;
        let mut show_existing = None;

        // Something finished earlier that looks like this: same link, or the
        // same file name and size once the server has been asked.
        self.history.refresh(&self.engine);
        let earlier = if existing.is_empty() && links.len() == 1 {
            let (name, size) = match dialog.checked() {
                Some(Ok(info)) => (Some(info.file_name), info.size),
                _ => (None, None),
            };
            self.history
                .entries()
                .iter()
                .find(|e| {
                    e.status == downweave_core::Status::Completed
                        && (e.url == links[0]
                            || (size.is_some() && e.size == size && name.as_deref() == Some(e.file_name.as_str())))
                })
                .cloned()
        } else {
            None
        };

        // A file with this name is already on disk: the list has it finished,
        // the history remembers it, or the folder holds one by that name.
        let conflict: Option<PathBuf> = if links.len() == 1 {
            let by_name = match dialog.checked() {
                Some(Ok(info)) => {
                    Some(PathBuf::from(dialog.dir.trim()).join(downweave_core::filename::sanitize(&info.file_name)))
                }
                _ => None,
            };
            existing
                .iter()
                .find(|d| d.status == Status::Completed && d.path.exists())
                .map(|d| d.path.clone())
                .or_else(|| earlier.as_ref().filter(|e| e.path.exists()).map(|e| e.path.clone()))
                .or_else(|| by_name.filter(|p| p.exists()))
        } else {
            None
        };
        if conflict.is_none() {
            dialog.existing = None;
        }
        let mut open_existing: Option<PathBuf> = None;
        let default_existing = self.engine.config().existing_file;
        let page = dialog.is_page();
        let mut find_media = false;

        let modal = self::dialog(ctx, &p, "downweave-add", FORM_W, Icon::Download, "Add downloads", |ui| {
            scroll_body(ui, |ui| {
                let urls = ui.add(
                    widgets::input_multiline(&mut dialog.urls)
                        .hint("Paste one or more links, one per line.\nTip: photo[001-120].jpg adds a numbered series.")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                if !dialog.focus_requested {
                    urls.request_focus();
                    dialog.focus_requested = true;
                }
                if dialog.series {
                    note(
                        ui,
                        "Paste the link of one file, then put the number that changes in brackets, from the first to the last: photo[001-120].jpg stands for 120 files.",
                        p.text_dim,
                    );
                }
                let n = links.len();
                if n == 0 && magnets.is_empty() && !dialog.urls.trim().is_empty() {
                    note(ui, "That isn't a link. A link looks like https://example.com/file.zip", p.yellow);
                } else if n > 1 || expanded || ignored > 0 || repeated > 0 {
                    let mut text = if n == 1 { "1 link".to_owned() } else { format!("{n} links") };
                    if expanded {
                        text.push_str(" from a numbered series");
                    }
                    if n >= MAX_LINKS {
                        text.push_str(&format!(" (at most {MAX_LINKS} at once; the rest is left out)"));
                    }
                    if repeated > 0 {
                        text.push_str(&format!(" · {repeated} repeated, added once"));
                    }
                    if ignored > 0 {
                        text.push_str(" · other text is ignored");
                    }
                    note(ui, text, p.text_dim);
                }

                if !magnets.is_empty() {
                    callout(ui, &p, p.accent, Icon::Info, |ui| {
                        ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{} magnet link{}: torrents are downloaded by a BitTorrent client, which Downweave does not include. Your default torrent app can take {}.",
                                magnets.len(),
                                if magnets.len() == 1 { "" } else { "s" },
                                if magnets.len() == 1 { "it" } else { "them" }
                            ))
                            .color(p.text),
                        )
                        .wrap(),
                    );
                        if widgets::button(ui, ButtonKind::Ghost, Some(Icon::External), "Open in torrent app", true, &p)
                            .clicked()
                        {
                            for m in &magnets {
                                let _ = downweave_core::util::open_url(m);
                            }
                        }
                    });
                }

                // Link info, as reported by the server.
                if n == 1 {
                    look_inside |= self.link_card(ui, &dialog);
                }

                // Duplicates.
                if !existing.is_empty() && conflict.is_none() {
                    callout(ui, &p, p.yellow, Icon::Info, |ui| {
                        let text = if existing.len() == 1 {
                            format!("Already in your list: {} ({})", existing[0].file_name, existing[0].status.label())
                        } else {
                            format!("{} of these links are already in your list.", existing.len())
                        };
                        ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
                        ui.horizontal_wrapped(|ui| {
                            widgets::segmented(
                                ui,
                                &mut dialog.duplicates,
                                &[
                                    (Duplicates::Skip, if existing.len() == 1 { "Skip it" } else { "Skip them" }),
                                    (Duplicates::AddAgain, "Download again"),
                                ],
                                &p,
                            );
                            if existing.len() == 1
                                && widgets::button(ui, ButtonKind::Tool, Some(Icon::Eye), "Show it", true, &p).clicked()
                            {
                                show_existing = Some(existing[0].id);
                            }
                        });
                    });
                }

                if let Some(path) = &conflict {
                    callout(ui, &p, p.yellow, Icon::Warning, |ui| {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let folder = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("“{name}” is already downloaded"))
                                    .family(theme::semi())
                                    .color(p.text),
                            )
                            .truncate(),
                        );
                        widgets::path_label(ui, &folder, 12.0, p.text_dim);
                        let mut choice = dialog.existing.unwrap_or(default_existing);
                        ui.horizontal_wrapped(|ui| {
                            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Open existing", true, &p)
                                .tip("Show the file in its folder and cancel this download")
                                .clicked()
                            {
                                open_existing = Some(path.clone());
                            }
                            widgets::segmented(
                                ui,
                                &mut choice,
                                &[
                                    (ExistingFile::Rename, "Save with another name"),
                                    (ExistingFile::Overwrite, "Replace it"),
                                ],
                                &p,
                            );
                        });
                        dialog.existing = Some(choice);
                        let hint = match choice {
                            ExistingFile::Rename => {
                                "Both files are kept; the new one gets a number in its name.".to_owned()
                            }
                            ExistingFile::Overwrite => {
                                "The old file is replaced when the download finishes.".to_owned()
                            }
                        };
                        ui.label(RichText::new(hint).size(12.0).color(p.text_dim));
                    });
                } else if let Some(e) = &earlier {
                    callout(ui, &p, p.accent, Icon::Info, |ui| {
                        let when =
                            downweave_core::util::format_relative(e.finished_at, downweave_core::util::now_unix());
                        let text =
                            format!("You downloaded “{}” {when}, but the file has been moved or deleted.", e.file_name);
                        ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
                    });
                }
                let detected = match dialog.checked() {
                    Some(Ok(info)) => info.file_name,
                    _ => String::new(),
                };
                let config = self.engine.config();
                widgets::form_row(ui, "Save to", &p, |ui| {
                    widgets::folder_field(ui, &mut dialog.dir, &config.recent_dirs, &p);
                });
                if dialog.dir.trim() == dialog.default_dir
                    && let Some(link) = links.first()
                    && let Some(folder) = self.site_folder_offer(ui, link, &dialog.dir, widgets::FORM_LABEL_W)
                {
                    dialog.dir = folder;
                }
                let size = match dialog.checked() {
                    Some(Ok(info)) => info.size,
                    _ => None,
                };
                // Unless a folder was picked, each kind of file goes to a folder of its own: say which.
                if dialog.dir.trim() == dialog.default_dir
                    && (config.auto_categorize || !config.category_dirs.is_empty())
                {
                    let named = if dialog.name.trim().is_empty() { detected.as_str() } else { dialog.name.trim() };
                    if n > 1 {
                        hint(ui, "Each file goes to the folder of its category, such as Video or Music.", p.text_dim);
                    } else if !named.is_empty() {
                        let folder = self.engine.folder_for(named);
                        if folder != std::path::Path::new(dialog.dir.trim()) {
                            let inside = folder.strip_prefix(dialog.dir.trim()).unwrap_or(&folder);
                            hint(ui, format!("This file goes to the folder {}", inside.display()), p.text_dim);
                        }
                    }
                }
                if let Some(free) = free_space(std::path::Path::new(dialog.dir.trim())) {
                    {
                        let short = size.is_some_and(|s| s > free);
                        let text = if let Some(needed) = size.filter(|s| *s > free) {
                            format!("Not enough space: {} free, {} needed", format_bytes(free), format_bytes(needed))
                        } else {
                            format!("{} free on this drive", format_bytes(free))
                        };
                        hint(ui, text, if short { p.red } else { p.text_dim });
                    }
                }
                widgets::form_row(ui, "File name", &p, |ui| {
                    let hint = match n {
                        0 | 1 if !detected.is_empty() => detected.clone(),
                        0 | 1 => "filled in automatically".to_owned(),
                        _ => "each file keeps its own name".to_owned(),
                    };
                    ui.add_enabled(n <= 1, widgets::input(&mut dialog.name).hint(hint).desired_width(f32::INFINITY));
                });
                widgets::form_row(ui, "Queue", &p, |ui| {
                    widgets::dropdown(&p, "add-queue")
                        .width(SHORT_FIELD)
                        .selected_text(crate::lang::own(&config.queue(dialog.queue).name))
                        .show_ui(ui, |ui| {
                            for q in &config.queues {
                                ui.selectable_value(&mut dialog.queue, q.id, crate::lang::own(&q.name));
                            }
                        });
                });

                if dialog.advanced {
                    widgets::form_row(ui, "Connections", &p, |ui| {
                        widgets::slider(ui, &mut dialog.connections, 1..=32, "", None, &p);
                    });
                    widgets::form_row(ui, "Speed limit", &p, |ui| {
                        widgets::speed_input(ui, "add", &mut dialog.limit, SHORT_FIELD);
                    });
                    widgets::form_row(ui, "Checksum", &p, |ui| {
                        ui.add(
                            widgets::input(&mut dialog.checksum)
                                .hint("the code the site lists, to check the file is intact")
                                .desired_width(f32::INFINITY),
                        );
                    });
                    widgets::form_row(ui, "From page", &p, |ui| {
                        ui.add(
                            widgets::input(&mut dialog.referrer)
                                .hint("the page the link is on, if the site asks for it")
                                .desired_width(f32::INFINITY),
                        );
                    });
                    widgets::form_area(ui, "Other links", &p, |ui| {
                        ui.add(
                            widgets::input_multiline(&mut dialog.mirrors)
                                .hint(
                                    "More links to this same file, one per line.\nThey are used together to go faster.",
                                )
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                    });
                    widgets::form_row(ui, "Proxy", &p, |ui| {
                        ui.add(
                            widgets::input(&mut dialog.proxy)
                                .password(true)
                                .hint("the one from Settings, or another address")
                                .desired_width(f32::INFINITY),
                        );
                    });
                    widgets::form_area(ui, "Headers", &p, |ui| {
                        widgets::header_rows(ui, &mut dialog.headers, &p);
                    });
                }
                if dialog.checked().is_some_and(|result| result.as_ref().is_ok_and(|info| info.size == Some(0))) {
                    switch(ui, &p, &mut dialog.allow_empty, "The server offers an empty file. Save it anyway.");
                }
                if let Some(err) = &dialog.error {
                    problem(ui, &p, err);
                }
            });
            let n = links.len();
            let to_add = match dialog.duplicates {
                _ if conflict.is_some() => n,
                Duplicates::Skip => links.iter().filter(|l| !existing.iter().any(|d| &d.url == *l)).count(),
                Duplicates::AddAgain => n,
            };
            footer(ui, |ui| {
                let label = match to_add {
                    _ if page => "Save the page".to_owned(),
                    0 if n > 0 => "Already in your list".to_owned(),
                    0 | 1 => "Download".to_owned(),
                    n => format!("Download {n} files"),
                };
                if page
                    && widgets::button(ui, ButtonKind::Primary, Some(Icon::Video), "Find video", true, &p)
                        .tip("Ctrl+Enter")
                        .clicked()
                {
                    find_media = true;
                }
                let kind = if page { ButtonKind::Ghost } else { ButtonKind::Primary };
                let hint = if page { "Saves the web page itself" } else { "Ctrl+Enter" };
                if widgets::button(ui, kind, Some(Icon::Download), &label, to_add > 0, &p).tip(hint).clicked() {
                    submit = Some(false);
                }
                if !page
                    && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Clock), "Download later", to_add > 0, &p)
                    .tip(
                        "Adds them to the queue paused. They start when you start the queue, or at its scheduled time.",
                    )
                    .clicked()
                {
                    submit = Some(true);
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked() {
                    close = true;
                }
                // A disclosure, not an action: it sits apart at the left edge.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if widgets::disclosure(ui, "Advanced", dialog.advanced, &p).clicked() {
                        dialog.advanced = !dialog.advanced;
                    }
                });
            });
        });

        if let Some(path) = open_existing {
            self.reveal(&path);
            return;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) {
            if page {
                find_media = true;
            } else if !links.is_empty() {
                submit = Some(false);
            }
        }
        // A stray click beside the window must not throw the pasted links away.
        close |= if dialog.urls.trim().is_empty() { modal.should_close() } else { form_closed(&modal) };
        if find_media && let Some(url) = links.first() {
            self.media_dialog = Some(crate::media::MediaDialog::new(Some(url.clone()), dialog.dir.clone()));
            return;
        }
        if let Some(id) = show_existing {
            self.page = Page::Downloads;
            self.filter = ListFilter::All;
            self.selection = [id].into();
            return;
        }
        if let Some(paused) = submit {
            dialog.error = None;
            let wanted: Vec<String> = match dialog.duplicates {
                _ if conflict.is_some() => links.clone(),
                Duplicates::Skip => links.iter().filter(|l| !existing.iter().any(|d| &d.url == *l)).cloned().collect(),
                Duplicates::AddAgain => links.clone(),
            };
            if wanted.is_empty() {
                self.add = Some(dialog);
                return;
            }
            match dialog.build(&wanted, paused) {
                Ok(requests) => {
                    if let Some(error) =
                        requests.iter().find_map(|request| downweave_core::Engine::validate_download(request).err())
                    {
                        dialog.error = Some(capitalize(&error.to_string()));
                        self.add = Some(dialog);
                        return;
                    }
                    let mut ids = Vec::new();
                    for req in requests {
                        match self.engine.add(req) {
                            Ok(id) => ids.push(id),
                            Err(e) => {
                                dialog.error = Some(capitalize(&e.to_string()));
                                break;
                            }
                        }
                    }
                    // On disk before the window says it is added.
                    self.engine.save_now();
                    if dialog.error.is_none() {
                        let dir = PathBuf::from(dialog.dir.trim());
                        if dialog.dir.trim() != dialog.default_dir {
                            let mut config = self.engine.config();
                            config.remember_dir(dir);
                            let r = self.engine.update_config(config);
                            self.report(r);
                        }
                        let accent = p.accent;
                        let verb = if paused { "Added" } else { "Started" };
                        self.toast(
                            format!("{verb} {} download{}", ids.len(), if ids.len() == 1 { "" } else { "s" }),
                            accent,
                        );
                        self.page = Page::Downloads;
                        self.filter = ListFilter::All;
                        self.selection = ids.into_iter().collect();
                        if dialog.error.is_none() {
                            return;
                        }
                    }
                }
                Err(e) => dialog.error = Some(e),
            }
        }
        if look_inside && let Some(check) = dialog.check.take() {
            self.open_zip(check.url, check.options);
            return;
        }
        if !close {
            self.add = Some(dialog);
        }
    }

    /// What is behind the link. Returns whether its content should be listed (a ZIP).
    fn link_card(&self, ui: &mut Ui, dialog: &AddDialog) -> bool {
        let p = self.palette;
        let mut look_inside = false;
        Frame::new()
            .fill(p.card_hover)
            .corner_radius(CornerRadius::same(theme::radius::MD))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match dialog.checked() {
                    None => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                            ui.label(RichText::new("Checking the link…").color(p.text_dim));
                        });
                        ui.ctx().request_repaint_after(Duration::from_millis(150));
                    }
                    Some(_) if dialog.is_page() => {
                        ui.horizontal(|ui| {
                            widgets::icon(ui, Icon::Globe, 22.0, p.text_dim);
                            block(ui, |ui| {
                                ui.label(RichText::new("This is a web page").family(theme::semi()).color(p.text));
                                note(ui, "Downweave can look for the video or audio on it.", p.text_dim);
                            });
                        });
                    }
                    Some(Ok(info)) => {
                        let category = self.cfg.categorize(&info.file_name);
                        ui.horizontal(|ui| {
                            widgets::icon(ui, Icon::for_category(category), 22.0, p.text_dim);
                            block(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&info.file_name).family(theme::semi()).color(p.text),
                                    )
                                    .truncate(),
                                );
                                ui.spacing_mut().interact_size.y = 22.0;
                                ui.horizontal(|ui| {
                                    let size = info.size.map_or("Unknown size".to_owned(), format_bytes);
                                    ui.label(RichText::new(size).size(12.0).color(p.text_dim));
                                    if info.resumable {
                                        widgets::status(ui, "Can be paused", p.green, &p)
                                            .tip("Pausing keeps the progress, and it downloads over several connections at once.");
                                    } else {
                                        widgets::status(ui, "Can't be paused", p.yellow, &p)
                                            .tip("This site doesn't let a download continue where it stopped: pausing it means starting from zero.");
                                    }
                                });
                            });
                            if info.resumable && crate::extras::is_zip(&info.file_name) {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    look_inside =
                                        widgets::button(ui, ButtonKind::Ghost, Some(Icon::Archive), "Look inside", true, &p)
                                            .tip("See the files in this ZIP and take only the ones you need")
                                            .clicked();
                                });
                            }
                        });
                    }
                    Some(Err(e)) => {
                        ui.horizontal(|ui| {
                            widgets::icon(ui, Icon::Warning, 16.0, p.yellow);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{}. You can still add it.", crate::table::plain_error(&e)))
                                        .size(12.0)
                                        .color(p.text_dim),
                                )
                                .wrap(),
                            );
                        });
                    }
                }
            });
        look_inside
    }
}

// ---- Remove -------------------------------------------------------------------------

pub struct ConfirmRemove {
    items: Vec<(DownloadId, String, Status, u64)>,
    delete_files: bool,
    /// Cancel still has to get the keyboard focus, so that Enter never deletes files.
    focus_cancel: bool,
}

impl ConfirmRemove {
    pub fn new(views: &[DownloadView], delete_files: bool) -> Self {
        Self {
            items: views.iter().map(|d| (d.id, d.file_name.clone(), d.status, d.downloaded)).collect(),
            delete_files,
            focus_cancel: delete_files,
        }
    }
}

impl DownweaveApp {
    pub fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut c) = self.confirm.take() else { return };
        let p = self.palette;
        let mut done = false;
        let n = c.items.len();
        let title = if n == 1 { "Remove download?".to_owned() } else { format!("Remove {n} downloads?") };
        let modal = dialog(ctx, &p, "downweave-remove", ASK_W, Icon::Trash, &title, |ui| {
            name_list(ui, &p, c.items.iter().map(|i| i.1.as_str()));
            let partial: u64 = c.items.iter().filter(|i| i.2 != Status::Completed).map(|i| i.3).sum();
            let has_done = c.items.iter().any(|i| i.2 == Status::Completed);
            let what = match (has_done, partial > 0) {
                (true, true) => "Also delete the files and partial data",
                (true, false) if n == 1 => "Also delete the downloaded file",
                (true, false) => "Also delete the downloaded files",
                _ => "Also delete the partial data",
            };
            switch(ui, &p, &mut c.delete_files, what);
            if partial > 0 && !c.delete_files {
                note(
                    ui,
                    format!(
                        "{} of partial data stays on disk. Add the same link again later to continue it.",
                        format_bytes(partial)
                    ),
                    p.text_dim,
                );
            } else if c.delete_files && (partial > 0 || has_done) {
                // The riskier choice states its consequence, and keeps the dialog's height steady.
                let (text, color) = match (self.cfg.use_recycle_bin && has_done, partial > 0) {
                    (true, false) => ("The files go to the Recycle Bin, where you can restore them.", p.text_dim),
                    (true, true) => {
                        ("Finished files go to the Recycle Bin. Partial data is deleted for good.", p.yellow)
                    }
                    (false, _) => ("Deleted for good: this can't be undone.", p.red),
                };
                note(ui, text, color);
            }
            footer(ui, |ui| {
                let label = if c.delete_files { "Delete" } else { "Remove" };
                if widgets::button(ui, ButtonKind::Danger, Some(Icon::Trash), label, true, &p).clicked()
                    || (!c.delete_files && enter(ui))
                {
                    for (id, _, _, _) in &c.items {
                        let r = self.engine.remove(*id, c.delete_files);
                        self.report(r);
                        self.selection.remove(id);
                    }
                    self.engine.save_now();
                    done = true;
                }
                let cancel = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p);
                if std::mem::take(&mut c.focus_cancel) {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    done = true;
                }
            });
        });
        if !done && !modal.should_close() {
            self.confirm = Some(c);
        }
    }
}

/// The downloads a question is about: the first few names, then how many more.
fn name_list<'a>(ui: &mut Ui, p: &Palette, names: impl ExactSizeIterator<Item = &'a str>) {
    const SHOWN: usize = 5;
    let more = names.len().saturating_sub(SHOWN);
    block(ui, |ui| {
        for name in names.take(SHOWN) {
            ui.add(egui::Label::new(RichText::new(name).color(p.text)).truncate());
        }
        if more > 0 {
            note(ui, format!("\u{2026}and {more} more"), p.text_dim);
        }
    });
}

// ---- Restart ------------------------------------------------------------------------

pub struct ConfirmRestart {
    items: Vec<(DownloadId, String)>,
    discarded: u64,
    focus_cancel: bool,
}

impl ConfirmRestart {
    pub fn new(views: &[DownloadView]) -> Self {
        Self {
            items: views.iter().map(|d| (d.id, d.file_name.clone())).collect(),
            discarded: views.iter().filter(|d| d.status != Status::Completed).map(|d| d.downloaded).sum(),
            focus_cancel: true,
        }
    }
}

impl DownweaveApp {
    pub fn restart_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut c) = self.restart.take() else { return };
        let p = self.palette;
        let mut done = false;
        let n = c.items.len();
        let title = if n == 1 { "Start over?".to_owned() } else { format!("Start {n} downloads over?") };
        let modal = dialog(ctx, &p, "downweave-restart", ASK_W, Icon::Retry, &title, |ui| {
            name_list(ui, &p, c.items.iter().map(|i| i.1.as_str()));
            let text = if c.discarded > 0 {
                format!(
                    "{} already downloaded will be discarded and everything is fetched again. To keep it, use Resume or Refresh link instead.",
                    format_bytes(c.discarded)
                )
            } else {
                "Finished files stay where they are; a new copy is downloaded.".to_owned()
            };
            note(ui, text, p.text_dim);
            footer(ui, |ui| {
                if widgets::button(ui, ButtonKind::Danger, Some(Icon::Retry), "Start over", true, &p).clicked() {
                    for (id, _) in &c.items {
                        let r = self.engine.restart(*id);
                        self.report(r);
                    }
                    done = true;
                }
                let cancel = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p);
                if std::mem::take(&mut c.focus_cancel) {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    done = true;
                }
            });
        });
        if !done && !modal.should_close() {
            self.restart = Some(c);
        }
    }
}

// ---- Properties ---------------------------------------------------------------------

pub struct PropertiesDialog {
    id: DownloadId,
    name: String,
    dir: String,
    url: String,
    connections: usize,
    default_connections: usize,
    limit: u64,
    checksum: String,
    referrer: String,
    user_agent: String,
    headers: String,
    proxy: String,
    allow_empty: bool,
    mirrors: String,
    error: Option<String>,
    /// The fields few people need are shown.
    more: bool,
    /// Saving is moving the file in the background; its result lands here.
    job: Option<SaveJob>,
}

/// Where a background save puts its result.
type SaveJob = std::sync::Arc<std::sync::Mutex<Option<Result<(), String>>>>;

impl PropertiesDialog {
    pub fn new(d: &DownloadView, config: &Config) -> Self {
        let o = &d.options;
        Self {
            id: d.id,
            name: d.file_name.clone(),
            dir: d.path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
            url: d.url.clone(),
            connections: o.connections.unwrap_or(config.connections),
            default_connections: config.connections,
            limit: o.speed_limit,
            checksum: o.checksum.as_ref().map(ToString::to_string).unwrap_or_default(),
            referrer: o.referrer.clone().unwrap_or_default(),
            user_agent: o.user_agent.clone().unwrap_or_default(),
            headers: o.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect::<String>().trim_end().to_owned(),
            proxy: o.proxy.clone().unwrap_or_default(),
            allow_empty: o.allow_empty,
            mirrors: o.mirrors.join("\n"),
            error: None,
            // Anything set there must be seen.
            more: o.referrer.is_some()
                || o.user_agent.is_some()
                || !o.mirrors.is_empty()
                || o.proxy.is_some()
                || !o.headers.is_empty()
                || o.checksum.is_some()
                || o.allow_empty,
            job: None,
        }
    }

    fn options(&self, current: &DownloadOptions) -> Result<DownloadOptions, String> {
        let checksum = match self.checksum.trim() {
            "" => None,
            s => Some(s.parse::<Checksum>().map_err(|e| capitalize(&e.to_string()))?),
        };
        let headers = parse_headers(&self.headers)?;
        Ok(DownloadOptions {
            connections: (self.connections != self.default_connections || current.connections.is_some())
                .then_some(self.connections),
            speed_limit: self.limit,
            headers,
            proxy: Some(self.proxy.trim().to_owned()).filter(|p| !p.is_empty()),
            allow_empty: self.allow_empty,
            checksum,
            referrer: Some(self.referrer.trim().to_owned()).filter(|r| !r.is_empty()),
            user_agent: Some(self.user_agent.trim().to_owned()).filter(|r| !r.is_empty()),
            mirrors: downweave_core::util::split_links(&self.mirrors),
            ..current.clone()
        })
    }
}

impl DownweaveApp {
    pub fn properties_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.properties.take() else { return };
        let Some(view) = self.snap.downloads.iter().find(|v| v.id == d.id).cloned() else { return };
        let p = self.palette;
        let mut close = false;
        let mut save = false;
        let running = view.status.is_active();
        // A save that moves the file to another drive takes a while; it reports here.
        let finished = d.job.as_ref().and_then(|job| job.lock_ok().take());
        if let Some(result) = finished {
            d.job = None;
            match result {
                Ok(()) => {
                    let green = p.green;
                    self.toast("Properties saved", green);
                    return;
                }
                Err(e) => d.error = Some(e),
            }
        }
        let busy = d.job.is_some();
        let modal = dialog(ctx, &p, "downweave-properties", WIDE_W, Icon::Sliders, "Download properties", |ui| {
            scroll_body(ui, |ui| {
                ui.horizontal(|ui| {
                    let (label, color) = crate::table::status_label(&view, &p);
                    widgets::status(ui, &label, color, &p);
                    let size = match view.total {
                        Some(t) => format!("{} of {}", format_bytes(view.downloaded), format_bytes(t)),
                        None if view.downloaded == 0 => "Size not known yet".to_owned(),
                        None => format_bytes(view.downloaded),
                    };
                    ui.label(RichText::new(size).size(12.0).color(p.text_dim));
                });
                group(ui, &p, "File");
                ui.add_enabled_ui(!running && !busy, |ui| {
                    widgets::form_row(ui, "File name", &p, |ui| {
                        ui.add(widgets::input(&mut d.name).desired_width(f32::INFINITY));
                    });
                    widgets::form_row(ui, "Folder", &p, |ui| {
                        let (_, browse) =
                            widgets::input_with_button(ui, &mut d.dir, "", Icon::FolderOpen, "Browse", &p);
                        if browse && let Some(folder) = rfd::FileDialog::new().set_directory(&d.dir).pick_folder() {
                            d.dir = folder.display().to_string();
                        }
                    });
                });
                if running {
                    hint(ui, "Pause the download to rename or move it. Files on disk are moved with it.", p.text_dim);
                }
                group(ui, &p, "Connection");
                ui.add_enabled_ui(view.status != Status::Completed, |ui| {
                    widgets::form_row(ui, "Link", &p, |ui| {
                        ui.add(widgets::input(&mut d.url).desired_width(f32::INFINITY));
                    });
                });
                widgets::form_row(ui, "Connections", &p, |ui| {
                    widgets::slider(ui, &mut d.connections, 1..=32, "", None, &p);
                });
                widgets::form_row(ui, "Speed limit", &p, |ui| {
                    widgets::speed_input(ui, "properties", &mut d.limit, SHORT_FIELD);
                });
                if widgets::disclosure(ui, "Advanced", d.more, &p).clicked() {
                    d.more = !d.more;
                }
                if !d.more {
                    return;
                }
                widgets::form_row(ui, "From page", &p, |ui| {
                    ui.add(
                        widgets::input(&mut d.referrer).hint("the page the link was on").desired_width(f32::INFINITY),
                    );
                });
                widgets::form_row(ui, "Identify as", &p, |ui| {
                    ui.add(
                        widgets::input(&mut d.user_agent)
                            .hint("the browser name from Settings")
                            .desired_width(f32::INFINITY),
                    );
                });
                widgets::form_area(ui, "Other links", &p, |ui| {
                    ui.add(
                        widgets::input_multiline(&mut d.mirrors)
                            .hint("More links to this same file, one per line")
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                });
                widgets::form_row(ui, "Proxy", &p, |ui| {
                    ui.add(
                        widgets::input(&mut d.proxy)
                            .password(true)
                            .hint("the one from Settings, or another address")
                            .desired_width(f32::INFINITY),
                    );
                });
                widgets::form_area(ui, "Headers", &p, |ui| {
                    widgets::header_rows(ui, &mut d.headers, &p);
                });
                widgets::form_row(ui, "Checksum", &p, |ui| {
                    ui.add(widgets::input(&mut d.checksum).hint("sha256:…").desired_width(f32::INFINITY));
                });
                widgets::form_row(ui, "Empty file", &p, |ui| {
                    switch(ui, &p, &mut d.allow_empty, "Accept a file without content");
                });
            });
            if let Some(e) = &d.error {
                problem(ui, &p, e);
            }
            if busy {
                note(ui, "Moving the file\u{2026} This can take a while when it goes to another drive.", p.text_dim);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
            }
            footer(ui, |ui| {
                let label = if busy { "Moving\u{2026}" } else { "Save" };
                if widgets::button(ui, ButtonKind::Primary, Some(Icon::Check), label, !busy, &p).clicked() {
                    save = true;
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Cancel", !busy, &p).clicked() {
                    close = true;
                }
            });
        });
        // A move in flight can't be abandoned half-way: the window stays until it is done.
        close |= form_closed(&modal) && !busy;
        if save {
            match self.apply_properties(&mut d, &view, ctx) {
                Ok(true) => {
                    let green = p.green;
                    self.toast("Properties saved", green);
                    close = true;
                }
                Ok(false) => {}
                Err(e) => d.error = Some(e),
            }
        }
        if !close {
            self.properties = Some(d);
        }
    }

    /// Applies the dialog. `Ok(false)` when the file has to move on disk: that
    /// runs on its own thread (a copy to another drive can take minutes, and the
    /// window must not freeze meanwhile) and reports through `d.job`.
    fn apply_properties(
        &mut self,
        d: &mut PropertiesDialog,
        view: &DownloadView,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let err = |e: downweave_core::Error| capitalize(&e.to_string());
        let options = d.options(&view.options)?;
        let dir = PathBuf::from(d.dir.trim());
        let name = d.name.trim().to_owned();
        let moved = name != view.file_name || Some(dir.as_path()) != view.path.parent();
        if moved && name.is_empty() {
            return Err("The file name can't be empty.".into());
        }
        let new_url = (d.url.trim() != view.url && view.status != Status::Completed).then(|| d.url.trim().to_owned());
        let (engine, id) = (self.engine.clone(), d.id);
        let apply = move || -> Result<(), String> {
            if moved {
                engine.relocate(id, dir, &name).map_err(err)?;
            }
            engine.update_options(id, options).map_err(err)?;
            if let Some(url) = new_url {
                engine.set_url(id, &url).map_err(err)?;
            }
            Ok(())
        };
        if !moved {
            return apply().map(|()| true);
        }
        d.error = None;
        let job = SaveJob::default();
        let (slot, ctx) = (std::sync::Arc::clone(&job), ctx.clone());
        std::thread::spawn(move || {
            *slot.lock_ok() = Some(apply());
            ctx.request_repaint();
        });
        d.job = Some(job);
        Ok(false)
    }
}

// ---- Refresh link ---------------------------------------------------------------------

pub struct RefreshDialog {
    id: DownloadId,
    name: String,
    progress: String,
    page: Option<String>,
    url: String,
    new_url: String,
    waiting_since: Option<Instant>,
    error: Option<String>,
}

impl RefreshDialog {
    pub fn new(d: &DownloadView) -> Self {
        let progress = match d.total {
            Some(t) if t > 0 => format!(
                "{:.1}% ({} of {}) is already downloaded and will be kept.",
                d.downloaded as f64 / t as f64 * 100.0,
                format_bytes(d.downloaded),
                format_bytes(t)
            ),
            _ if d.downloaded == 0 => {
                "Nothing has been downloaded yet, so the new link starts from the beginning.".to_owned()
            }
            _ => format!("{} is already downloaded and will be kept.", format_bytes(d.downloaded)),
        };
        Self {
            id: d.id,
            name: crate::widgets::display_name(&d.file_name, &d.url),
            progress,
            page: d.options.referrer.clone(),
            url: d.url.clone(),
            new_url: String::new(),
            waiting_since: d.awaiting_link.then(Instant::now),
            error: None,
        }
    }
}

impl DownweaveApp {
    pub fn refresh_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut r) = self.refresh.take() else { return };
        let p = self.palette;
        let Some(current) = self.snap.downloads.iter().find(|d| d.id == r.id).cloned() else { return };

        // The browser delivered a fresh link: the engine already resumed it.
        if r.waiting_since.is_some() && !current.awaiting_link {
            let green = p.green;
            self.toast(format!("Link refreshed — resuming {}", widgets::brief_name(&r.name)), green);
            return;
        }

        let mut close = false;
        let modal = dialog(ctx, &p, "downweave-refresh", FORM_W, Icon::Link, "Refresh download link", |ui| {
            block(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&r.name).family(theme::semi()).color(p.text)).truncate());
                note(ui, &r.progress, p.text_dim);
            });

            group(ui, &p, "From the browser");
            note(
                ui,
                "Downweave opens the download page. Start the download there again (log in first if needed) and Downweave catches the new link automatically and continues.",
                p.text_dim,
            );
            match r.waiting_since {
                None => {
                    let target = r.page.clone().unwrap_or_else(|| r.url.clone());
                    if widgets::button(
                        ui,
                        ButtonKind::Primary,
                        Some(Icon::Globe),
                        "Open page & wait for link",
                        true,
                        &p,
                    )
                    .clicked()
                    {
                        let res = self.engine.await_new_link(r.id, true);
                        self.report(res);
                        let _ = downweave_core::util::open_url(&target);
                        r.waiting_since = Some(Instant::now());
                    }
                    if r.page.is_none() {
                        note(ui, "No source page is known, so the original link is opened instead.", p.text_dim);
                    }
                }
                Some(since) => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                        ui.label(
                            RichText::new(format!("Waiting for the browser… {}s", since.elapsed().as_secs()))
                                .color(p.accent),
                        );
                    });
                    if matches!(self.snap.api, downweave_core::ApiState::Disabled | downweave_core::ApiState::Failed(_))
                    {
                        note(
                            ui,
                            "Downweave isn't connected to the browser. Turn it on in Settings › Browser, or paste the new link below.",
                            p.yellow,
                        );
                    }
                    ctx.request_repaint_after(Duration::from_millis(500));
                }
            }
            group(ui, &p, "Or paste a new link");
            let (field, clicked) =
                widgets::input_with_button(ui, &mut r.new_url, "https://…", Icon::Check, "Use link", &p);
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (clicked || enter) && !r.new_url.trim().is_empty() {
                match self.engine.set_url(r.id, r.new_url.trim()) {
                    Ok(()) => {
                        let green = p.green;
                        self.toast(format!("Link updated — resuming {}", widgets::brief_name(&r.name)), green);
                        close = true;
                    }
                    Err(e) => r.error = Some(capitalize(&e.to_string())),
                }
            }
            if let Some(e) = &r.error {
                problem(ui, &p, e);
            }
            footer(ui, |ui| {
                if r.waiting_since.is_some() {
                    if widgets::button(ui, ButtonKind::Ghost, None, "Hide", true, &p)
                        .tip("Downweave keeps waiting for the link in the background")
                        .clicked()
                    {
                        close = true;
                    }
                    if widgets::button(ui, ButtonKind::Tool, None, "Stop waiting", true, &p).clicked() {
                        let res = self.engine.await_new_link(r.id, false);
                        self.report(res);
                        close = true;
                    }
                } else if widgets::button(ui, ButtonKind::Ghost, None, "Close", true, &p).clicked() {
                    close = true;
                }
            });
        });
        if modal.should_close() {
            close = true;
        }
        if !close {
            self.refresh = Some(r);
        }
    }
}

// ---- Completion & power ---------------------------------------------------------------

impl DownweaveApp {
    /// Countdown before quitting, sleeping or shutting down.
    pub fn power_dialog(&mut self, ctx: &egui::Context) {
        // Longer when something went wrong, so that it can be noticed.
        let failed = self.snap.downloads.iter().filter(|d| self.batch.contains(&d.id) && d.status == Status::Failed);
        let failed = failed.count();
        let secs: u64 = if failed > 0 { 120 } else { 30 };
        let Some(since) = self.power_countdown else { return };
        let left = secs.saturating_sub(since.elapsed().as_secs());
        if left == 0 {
            self.run_after_all(ctx);
            return;
        }
        let p = self.palette;
        let action = self.after_all;
        let mut cancel = false;
        let mut now = false;
        let verb = match action {
            AfterAll::Quit => "Downweave will close",
            AfterAll::Sleep => "The computer will go to sleep",
            AfterAll::Shutdown => "The computer will shut down",
            AfterAll::Nothing => "",
        };
        let title = if failed == 0 { "All downloads are finished" } else { "Some downloads failed" };
        dialog(ctx, &p, "downweave-power", ASK_W, Icon::Power, title, |ui| {
            if failed > 0 {
                let what = if failed == 1 { "1 download".to_owned() } else { format!("{failed} downloads") };
                note(ui, format!("{what} could not be finished. The rest is done."), p.yellow);
            }
            ui.label(RichText::new(format!("{verb} in {left} seconds.")).color(p.text));
            let frac = since.elapsed().as_secs_f32() / secs as f32;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(3), p.track);
            let fill = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * frac.min(1.0), rect.height()));
            ui.painter().rect_filled(fill, CornerRadius::same(3), p.accent);
            footer(ui, |ui| {
                if widgets::button(ui, ButtonKind::Primary, None, action.label(), true, &p).clicked() {
                    now = true;
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked() {
                    cancel = true;
                }
            });
        });
        ctx.request_repaint_after(Duration::from_millis(250));
        if now {
            self.run_after_all(ctx);
        } else if cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.after_all = AfterAll::Nothing;
            self.power_countdown = None;
        }
    }
}

// ---- First run ----------------------------------------------------------------------

/// First-run setup: download folder, start with the computer, browser.
pub struct Welcome {
    download_dir: String,
    autostart: bool,
    error: Option<String>,
}

impl Welcome {
    pub fn new(config: &Config) -> Self {
        // After the Windows installer, keep what was chosen there; elsewhere suggest it.
        let from_setup = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("unins000.exe").is_file()))
            .unwrap_or(false);
        let autostart = if from_setup { crate::autostart::is_enabled() } else { true };
        Self { download_dir: config.download_dir.display().to_string(), autostart, error: None }
    }
}

impl Welcome {
    /// Opened again from the Help menu: shows things as they are, not as suggested.
    pub fn again(config: &Config) -> Self {
        Self { autostart: crate::autostart::is_enabled(), ..Self::new(config) }
    }
}

impl DownweaveApp {
    pub fn welcome_dialog(&mut self, ctx: &egui::Context) {
        let Some(w) = self.welcome.as_mut() else { return };
        let p = self.palette;
        let mut finish = None;
        let mut language = self.cfg.language;
        modal("downweave-welcome", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ctx, FORM_W));
            fade_in(ui, "downweave-welcome");
            ui.spacing_mut().item_spacing.y = ROW_GAP;
            ui.horizontal(|ui| {
                widgets::logo(ui, 40.0);
                ui.add_space(4.0);
                block(ui, |ui| {
                    ui.label(RichText::new("Welcome to Downweave").size(theme::size::XL - 2.0).family(theme::semi()).color(p.text));
                    ui.label(
                        RichText::new("Three quick choices. You can change them any time in Settings.")
                            .size(12.0)
                            .color(p.text_dim),
                    );
                });
            });
            ui.add_space(LINE_GAP);

            let choices = downweave_core::Language::ALL.map(|l| (l, l.label()));
            widgets::segmented(ui, &mut language, &choices, &p);
            ui.add_space(LINE_GAP);

            step(ui, &p, Icon::Folder, "Save downloads to", |ui| {
                let (_, browse) = widgets::input_with_button(ui, &mut w.download_dir, "", Icon::FolderOpen, "Browse", &p);
                if browse && let Some(folder) = rfd::FileDialog::new().set_directory(&w.download_dir).pick_folder() {
                    w.download_dir = folder.display().to_string();
                }
            });
            step(ui, &p, Icon::Power, "Start Downweave with your computer", |ui| {
                ui.horizontal(|ui| {
                    widgets::toggle(ui, &mut w.autostart, &p);
                    note(ui, "Recommended. Browser downloads reach Downweave only while it runs. It starts minimised.", p.text_dim);
                });
            });
            step(ui, &p, Icon::Globe, "Connect your browser", |ui| {
                note(
                    ui,
                    "Chrome, Edge, Brave, Opera, Vivaldi and Firefox can hand their downloads to Downweave. Setting it up takes about a minute.",
                    p.text_dim,
                );
            });
            if let Some(e) = &w.error {
                problem(ui, &p, e);
            }
            footer(ui, |ui| {
                if widgets::button(ui, ButtonKind::Primary, Some(Icon::Globe), "Set up browser", true, &p).clicked() {
                    finish = Some(true);
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Not now", true, &p)
                    .tip("Start using Downweave. You can connect the browser later in Settings.")
                    .clicked()
                {
                    finish = Some(false);
                }
            });
        });
        if language != self.cfg.language {
            // Seen right away, so the rest of the questions can be read.
            if let Err(e) = self.engine.update_config(Config { language, ..self.engine.config() }) {
                w.error = Some(capitalize(&e.to_string()));
            }
            self.apply_appearance(ctx);
            return;
        }
        let Some(setup_browser) = finish else { return };

        let dir = PathBuf::from(w.download_dir.trim());
        if dir.as_os_str().is_empty() {
            w.error = Some("Choose a folder for your downloads.".into());
            return;
        }
        if let Err(e) = std::fs::create_dir_all(&dir) {
            w.error = Some(format!("Downweave can't use this folder: {e}"));
            return;
        }
        let autostart = w.autostart;
        let config = Config { download_dir: dir, ..self.engine.config() };
        // Saving also marks the first run as done.
        if let Err(e) = self.engine.update_config(config) {
            w.error = Some(capitalize(&e.to_string()));
            return;
        }
        if autostart != crate::autostart::is_enabled()
            && let Err(e) = crate::autostart::set(autostart)
        {
            let red = self.palette.red;
            self.toast(format!("Could not change the login item: {e}"), red);
        }
        self.autostart = Some(crate::autostart::is_enabled());
        self.welcome = None;
        if setup_browser {
            self.open_settings(crate::settings::Tab::Browser);
        }
    }
}

/// One numbered choice in the welcome dialog.
fn step(ui: &mut Ui, p: &Palette, icon: Icon, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        widgets::icon(ui, icon, 18.0, p.text_dim);
        ui.add_space(LINE_GAP);
        block(ui, |ui| {
            ui.label(RichText::new(label).family(theme::semi()).color(p.text));
            add(ui);
        });
    });
    ui.add_space(LINE_GAP);
}

/// A dialog's preferred width, narrowed to fit a small window.
pub(crate) fn fit_width(ctx: &egui::Context, wanted: f32) -> f32 {
    wanted.min(ctx.content_rect().width() - 56.0).max(260.0)
}

/// The headers typed in a form, one `Name: value` per line.
fn parse_headers(text: &str) -> Result<Vec<(String, String)>, String> {
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    lines
        .map(|line| {
            let (name, value) = line.split_once(':').unwrap_or((line, ""));
            let (name, value) = (name.trim(), value.trim());
            match (name, value) {
                ("", _) => Err(format!("The header value \u{201c}{value}\u{201d} needs a name in front of it.")),
                (_, "") => Err(format!("The header \u{201c}{name}\u{201d} needs a value.")),
                _ => Ok((name.to_owned(), value.to_owned())),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_count_as_links() {
        for link in [
            "https://example.com/a.zip",
            "example.com/a.zip",
            "files.example.co.uk",
            "localhost:8080/x",
            "192.168.0.2/x",
            "magnet:?xt=urn",
            "ftp://host/file",
        ] {
            assert!(looks_like_link(link), "{link}");
        }
        for text in ["not", "a", "link.", "me@example.com", "1.5", "hello,world.x", "localhost"] {
            assert!(!looks_like_link(text), "{text}");
        }
    }

    #[test]
    fn links_are_counted_once_and_other_text_is_ignored() {
        let l = expand_links("not a link\nhttps://e.com/a\nhttps://e.com/a\nhttps://e.com/f[1-3].jpg");
        assert_eq!(l.links.len(), 4);
        assert_eq!((l.repeated, l.ignored, l.expanded), (1, 3, true));
        assert!(expand_links("not a link").links.is_empty());
    }

    #[test]
    fn headers_need_a_name_and_a_value() {
        assert_eq!(parse_headers("").unwrap(), []);
        assert_eq!(parse_headers("Cookie: a=b:c\n").unwrap(), [("Cookie".to_owned(), "a=b:c".to_owned())]);
        assert!(parse_headers("Cookie: ").is_err());
        assert!(parse_headers(": abc").is_err());
    }
}
