//! Tells the user about new stable releases, unless they switched that off.

use downweave_core::util::LockExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use downweave_core::update::{self, Release};
use egui::{Align, Align2, CornerRadius, Frame, Layout, Margin, Stroke, Ui, vec2};

use crate::app::DownweaveApp;
use crate::icons::Icon;
use crate::lang::{RichText, Tip};
use crate::settings::row;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// Between two automatic checks, and after one that failed.
const EVERY: Duration = Duration::from_secs(24 * 3600);
const RETRY: Duration = Duration::from_secs(3600);

type Slot = Arc<Mutex<Option<Result<Release, String>>>>;

#[derive(Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Failed(String),
}

#[derive(Default)]
pub struct Updates {
    pub state: UpdateState,
    slot: Slot,
    /// When the last check began, and whether it failed.
    checked: Option<Instant>,
    failed: bool,
    /// The check in flight was not asked for by the user.
    automatic: bool,
    /// The version already announced in this run.
    told: Option<String>,
    /// The announcement is on screen.
    card: bool,
}

impl DownweaveApp {
    /// Starts a check. An automatic one keeps quiet unless there is news.
    pub fn check_for_updates(&mut self, ctx: &egui::Context, automatic: bool) {
        if matches!(self.updates.state, UpdateState::Checking) {
            return;
        }
        self.updates.state = UpdateState::Checking;
        self.updates.automatic = automatic;
        self.updates.checked = Some(Instant::now());
        let (slot, ctx) = (self.updates.slot.clone(), ctx.clone());
        self.runtime.spawn(async move {
            let result = update::latest().await;
            *slot.lock_ok() = Some(result);
            ctx.request_repaint();
        });
    }

    /// Checks at start and once a day while the user allows it, and picks up
    /// finished checks. Runs in every pass, so also while the window is away.
    pub fn poll_updates(&mut self, ctx: &egui::Context) {
        let due = match self.updates.checked {
            None => true,
            Some(at) => at.elapsed() >= if self.updates.failed { RETRY } else { EVERY },
        };
        if due && self.cfg.notify_updates {
            self.check_for_updates(ctx, true);
        }
        let Some(result) = self.updates.slot.lock_ok().take() else { return };
        self.updates.failed = result.is_err();
        self.updates.state = match result {
            Ok(r) if update::is_newer(&r.version, env!("CARGO_PKG_VERSION")) => {
                let skipped = self.cfg.skipped_update.as_ref().is_some_and(|s| !update::is_newer(&r.version, s));
                // Once per version and run; the Settings page keeps showing it.
                let told = self.updates.told.as_deref() == Some(r.version.as_str());
                if self.updates.automatic && !skipped && !told {
                    self.updates.told = Some(r.version.clone());
                    self.updates.card = true;
                    if self.cfg.notifications && !crate::app::in_sight(ctx) {
                        crate::notify::show(
                            format!("Downweave {} is out", r.version),
                            "Click to read what is new and get it.".into(),
                            None,
                            self.show_requested.clone(),
                            ctx.clone(),
                        );
                    }
                }
                UpdateState::Available(r)
            }
            Ok(_) => UpdateState::UpToDate,
            // An automatic check that fails (no network yet) is nobody's problem.
            Err(_) if self.updates.automatic => UpdateState::Idle,
            Err(e) => UpdateState::Failed(e),
        };
    }

    /// The card in the corner that announces a new release. Returns the room
    /// it takes there, so that other messages can stand above it.
    pub fn update_card(&mut self, ctx: &egui::Context) -> f32 {
        let UpdateState::Available(release) = &self.updates.state else { return 0.0 };
        if !self.updates.card || !self.cfg.notify_updates {
            return 0.0;
        }
        let (p, release) = (self.palette, release.clone());
        let mut close = false;
        let mut skip = false;
        let shown = egui::Area::new(egui::Id::unique("downweave-update"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -42.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(theme::radius::LG))
                    .inner_margin(Margin::same(14))
                    .shadow(p.shadow(3, 12))
                    .show(ui, |ui| {
                        ui.set_width(290.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        crate::dialogs::block(ui, |ui| {
                            let title = format!("Downweave {} is out", release.version);
                            ui.label(RichText::new(title).size(14.0).family(theme::semi()).color(p.text));
                            let text =
                                concat!("You have ", env!("CARGO_PKG_VERSION"), ". Nothing is installed by itself.");
                            ui.label(RichText::new(text).size(12.0).color(p.text_dim));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::button(ui, ButtonKind::Primary, Some(Icon::External), "Get it", true, &p)
                                .tip("Opens the release page: what is new, and the installer")
                                .clicked()
                            {
                                let _ = downweave_core::util::open_url(&release.url);
                                close = true;
                            }
                            if widgets::button(ui, ButtonKind::Ghost, None, "Later", true, &p)
                                .tip("Reminds you the next time Downweave starts")
                                .clicked()
                            {
                                close = true;
                            }
                            skip = widgets::button(ui, ButtonKind::Tool, None, "Skip this one", true, &p)
                                .tip("Stays quiet until a newer version is out")
                                .clicked();
                        });
                    });
            });
        if skip {
            let mut config = self.engine.config();
            config.skipped_update = Some(release.version);
            let saved = self.engine.update_config(config);
            self.report(saved);
        }
        self.updates.card = !(close || skip);
        shown.response.rect.height() + 8.0
    }

    /// The "Updates" card of the Privacy tab.
    pub fn updates_section(&mut self, ui: &mut Ui, notify_updates: &mut bool) {
        let p = self.palette;
        row(
            ui,
            &p,
            "Tell me about new versions",
            "Asks the project's GitHub page for the newest stable version, at start and once a day. Nothing about you or your downloads is sent, and nothing is installed by itself.",
            |ui| {
                widgets::toggle(ui, notify_updates, &p);
            },
        );
        row(ui, &p, "Check now", "Look once, right now.", |ui| {
            let ctx = ui.ctx().clone();
            let checking = matches!(self.updates.state, UpdateState::Checking);
            match &self.updates.state {
                UpdateState::Checking => {
                    ui.label(RichText::new("Checking…").color(p.text_dim));
                }
                UpdateState::UpToDate => {
                    ui.label(RichText::new("You have the newest version.").color(p.green));
                }
                UpdateState::Failed(e) => {
                    ui.label(RichText::new(format!("Couldn't check: {e}")).color(p.red));
                }
                UpdateState::Available(r) => {
                    ui.label(RichText::new(format!("Version {} is available.", r.version)).color(p.accent));
                    if widgets::button(ui, ButtonKind::Primary, Some(Icon::Globe), "Open download page", true, &p)
                        .clicked()
                    {
                        let _ = downweave_core::util::open_url(&r.url);
                    }
                }
                UpdateState::Idle => {}
            }
            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Retry), "Check now", !checking, &p).clicked() {
                self.check_for_updates(&ctx, false);
            }
        });
    }
}
