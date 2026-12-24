//! Download video or audio from a page (through yt-dlp) or a DASH manifest.

use downweave_core::util::LockExt;
use std::sync::{Arc, Mutex};

use downweave_core::MediaInfo;
use downweave_core::util::format_bytes;

use crate::app::DownweaveApp;
use crate::icons::Icon;
use crate::lang::{Hint, RichText, Tip};
use crate::widgets::{self, ButtonKind};

enum Phase {
    Idle,
    Looking,
    Found(Result<MediaInfo, String>),
}

pub struct MediaDialog {
    url: String,
    info: Option<MediaInfo>,
    choice: usize,
    dir: String,
    phase: Arc<Mutex<Phase>>,
    task: Option<tokio::task::JoinHandle<()>>,
    message: Option<String>,
    focus: bool,
    /// Look the address up without being asked, as soon as yt-dlp is there.
    auto: bool,
    /// yt-dlp being installed from this window.
    install: Option<crate::automation::YtdlpJob>,
}

impl MediaDialog {
    pub fn new(url: Option<String>, dir: String) -> Self {
        Self {
            auto: url.is_some(),
            url: url.unwrap_or_default(),
            info: None,
            choice: 0,
            dir,
            phase: Arc::new(Mutex::new(Phase::Idle)),
            task: None,
            message: None,
            focus: true,
            install: None,
        }
    }
}

/// The part of a choice's name that says its quality ("1080p mp4").
fn quality(label: &str) -> &str {
    label.split(" (").next().unwrap_or_default()
}

impl Drop for MediaDialog {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl DownweaveApp {
    pub fn media_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.media_dialog.take() else { return };
        let p = self.palette;
        let (ytdlp, ffmpeg) = self.engine.media_tools();

        let done = {
            let mut phase = d.phase.lock_ok();
            matches!(&*phase, Phase::Found(_)).then(|| std::mem::replace(&mut *phase, Phase::Idle))
        };
        if let Some(Phase::Found(result)) = done {
            d.task = None;
            match result {
                Ok(info) => {
                    // The quality picked last time, when this page has it too.
                    let last = self.engine.config().media_quality;
                    let usable = |o: &downweave_core::MediaOption| !o.needs_merge() || ffmpeg.is_some();
                    d.choice = info
                        .options
                        .iter()
                        .position(|o| usable(o) && last.as_deref() == Some(quality(&o.label)))
                        .or_else(|| info.options.iter().position(usable))
                        .unwrap_or(0);
                    d.message = info.options.is_empty().then(|| "Nothing downloadable was found there.".to_owned());
                    d.info = Some(info);
                }
                Err(e) => {
                    d.info = None;
                    d.message = Some(e);
                }
            }
        }

        let looking = matches!(*d.phase.lock_ok(), Phase::Looking);
        let mut close = false;
        let mut start = d.auto && ytdlp.is_some();
        d.auto &= !start;
        let mut download = false;
        let mut setup = false;
        let (id, title) = ("downweave-media", "Video and audio from a page");
        let modal = crate::dialogs::dialog(ctx, &p, id, crate::dialogs::FORM_W, Icon::Video, title, |ui| {
            widgets::form_row(ui, "Page address", &p, |ui| {
                let r = ui.add_enabled(
                    !looking,
                    widgets::input(&mut d.url)
                        .hint("https://\u{2026} the page with the video")
                        .desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut d.focus) {
                    r.request_focus();
                }
            });
            let installing = d.install.as_ref().is_some_and(|j| j.lock_ok().is_none());
            match d.install.as_ref().and_then(|j| j.lock_ok().clone()) {
                Some(Ok(_)) => crate::dialogs::callout(ui, &p, p.green, Icon::Check, |ui| {
                    crate::dialogs::note(ui, "yt-dlp is installed.", p.text);
                }),
                Some(Err(e)) => crate::dialogs::problem(ui, &p, &e),
                None => {}
            }
            if ytdlp.is_none() {
                crate::dialogs::callout(ui, &p, p.yellow, Icon::Info, |ui| {
                    ui.label(RichText::new("Video pages need yt-dlp").family(crate::theme::semi()).color(p.text));
                    let text =
                        "A free helper that finds the video on a page. Without it, only .mpd manifests can be read.";
                    crate::dialogs::note(ui, text, p.text_dim);
                    ui.horizontal(|ui| {
                        if installing {
                            ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                            ui.label(RichText::new("Installing yt-dlp\u{2026}").color(p.text_dim));
                            return;
                        }
                        if downweave_core::ytdlp_asset().is_some()
                            && widgets::button(
                                ui,
                                ButtonKind::Primary,
                                Some(Icon::Download),
                                "Install yt-dlp",
                                true,
                                &p,
                            )
                            .tip("Downloads the official yt-dlp from GitHub and checks it. Takes a few seconds.")
                            .clicked()
                        {
                            d.install = Some(self.start_ytdlp_job(ctx, None));
                            d.auto = !d.url.trim().is_empty();
                        }
                        if widgets::button(ui, ButtonKind::Ghost, None, "Other ways\u{2026}", true, &p).clicked() {
                            setup = true;
                        }
                    });
                });
            }
            if let Some(info) = &d.info
                && !info.options.is_empty()
            {
                crate::dialogs::block(ui, |ui| {
                    let title = RichText::new(&info.title).family(crate::theme::semi()).color(p.text);
                    ui.add(egui::Label::new(title).truncate());
                    crate::dialogs::note(ui, format!("Found with {}", info.source), p.text_dim);
                });
                egui::ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (i, option) in info.options.iter().enumerate() {
                        let size = option.size().map(format_bytes).unwrap_or_default();
                        let blocked = option.needs_merge() && ffmpeg.is_none();
                        // How the file is put together is Downweave's business, not a reason to choose it.
                        let label = option.label.split(" (").next().unwrap_or_default();
                        if widgets::choice_row(ui, d.choice == i, !blocked, label, &size, &p).clicked() {
                            d.choice = i;
                        }
                        if blocked && i == d.choice {
                            d.choice = info.options.iter().position(|o| !o.needs_merge()).unwrap_or(0);
                        }
                    }
                });
                if ffmpeg.is_none() && info.options.iter().any(|o| o.needs_merge()) {
                    crate::dialogs::note(
                        ui,
                        "The sharpest choices keep picture and sound apart. A free helper, ffmpeg, joins them.",
                        p.text_dim,
                    );
                    crate::automation::ffmpeg_offer(ui, &p);
                }
                widgets::form_row(ui, "Save to", &p, |ui| {
                    widgets::folder_field(ui, &mut d.dir, &[], &p);
                });
            }
            if let Some(m) = &d.message {
                crate::dialogs::callout(ui, &p, p.yellow, Icon::Info, |ui| {
                    crate::dialogs::note(ui, m.as_str(), p.text)
                });
            }
            if looking {
                crate::dialogs::note(
                    ui,
                    "Asking the page what it offers\u{2026} this can take a few seconds.",
                    p.text_dim,
                );
            }
            crate::dialogs::footer(ui, |ui| {
                if d.info.as_ref().is_some_and(|i| !i.options.is_empty()) {
                    if widgets::button(ui, ButtonKind::Primary, Some(Icon::Download), "Download", true, &p).clicked() {
                        download = true;
                    }
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Search), "Look again", !looking, &p).clicked()
                    {
                        start = true;
                    }
                } else {
                    // Without yt-dlp only a DASH manifest can be read; offer nothing that must fail.
                    let can = !looking
                        && !d.url.trim().is_empty()
                        && (ytdlp.is_some()
                            || d.url.split(['?', '#']).next().is_some_and(|u| u.trim().ends_with(".mpd")));
                    if widgets::button(ui, ButtonKind::Primary, Some(Icon::Search), "Find", can, &p).clicked()
                        || (can && crate::dialogs::enter(ui))
                    {
                        start = true;
                    }
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked() {
                    close = true;
                }
            });
        });
        close |= modal.should_close();
        if setup {
            self.open_settings(crate::settings::Tab::Integrations);
            return;
        }
        if close {
            return;
        }
        if download && let Some(info) = &d.info {
            let dir = std::path::PathBuf::from(d.dir.trim());
            let dir = (!d.dir.trim().is_empty()).then_some(dir);
            match self.engine.add_media(info, d.choice, dir, None) {
                Ok(_) => {
                    self.engine.save_now();
                    if let Some(o) = info.options.get(d.choice) {
                        let picked = Some(quality(&o.label).to_owned());
                        let config = self.engine.config();
                        if config.media_quality != picked {
                            let _ =
                                self.engine.update_config(downweave_core::Config { media_quality: picked, ..config });
                        }
                    }
                    let green = p.green;
                    self.toast(format!("Downloading “{}”", info.title), green);
                    self.page = crate::app::Page::Downloads;
                    return;
                }
                Err(e) => d.message = Some(crate::table::plain_error(&e.to_string())),
            }
        }
        if start {
            let mut url = d.url.trim().to_owned();
            if !url.contains("://") {
                url = format!("https://{url}");
            }
            d.message = None;
            d.info = None;
            *d.phase.lock_ok() = Phase::Looking;
            let (engine, phase, ctx2) = (self.engine.clone(), Arc::clone(&d.phase), ctx.clone());
            d.task = Some(self.runtime.spawn(async move {
                let result = engine.inspect_media(&url).await.map_err(|e| crate::table::plain_error(&e.to_string()));
                *phase.lock_ok() = Phase::Found(result);
                ctx2.request_repaint();
            }));
        }
        if looking || d.install.as_ref().is_some_and(|j| j.lock_ok().is_none()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        self.media_dialog = Some(d);
    }
}
