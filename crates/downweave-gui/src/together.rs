//! Other devices of the user: files for the phone, and computers that
//! download together.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use downweave_core::util::{LockExt, format_bytes};
use downweave_core::{Adapter, Config, DownloadOptions, DownloadView, PeerState, PhoneShare, QrCode, Status};
use egui::{Color32, Rect, Ui, vec2};

use crate::app::{DownweaveApp, menu_item};
use crate::dialogs::{FORM_W, callout, dialog, footer, form_closed, note, problem};
use crate::extras::{Job, files, job_bar};
use crate::icons::Icon;
use crate::lang::{Hint, RichText, Tip};
use crate::settings::row;
use crate::table::plain_error;
use crate::theme::Palette;
use crate::widgets::{self, ButtonKind};

// ---- Send to phone ------------------------------------------------------------------

pub struct PhoneDialog {
    paths: Vec<PathBuf>,
    networks: Vec<Adapter>,
    network: usize,
    share: Result<PhoneShare, String>,
    code: Option<QrCode>,
}

/// The code on white, whatever the theme: cameras need dark on light.
fn paint_qr(ui: &mut Ui, code: &QrCode, wanted: f32) {
    // Whole pixels, so that no hairlines show between the modules, and the
    // quiet zone of four modules the standard asks for.
    let ppp = ui.ctx().pixels_per_point();
    let count = (code.size + 8) as f32;
    let module = (wanted * ppp / count).ceil() / ppp;
    let side = module * count;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::same(crate::theme::radius::MD), Color32::WHITE);
    let start = (rect.center() - egui::Vec2::splat(module * code.size as f32 / 2.0)) * ppp;
    let start = egui::pos2(start.x.round(), start.y.round()) / ppp;
    for y in 0..code.size {
        for x in 0..code.size {
            if code.is_dark(x, y) {
                let at = start + vec2(x as f32, y as f32) * module;
                painter.rect_filled(Rect::from_min_size(at, egui::Vec2::splat(module)), 0.0, Color32::BLACK);
            }
        }
    }
    response.widget_info(|| crate::lang::labeled(egui::Role::Image, true, "QR code with the address"));
}

impl DownweaveApp {
    /// Offers finished files to a phone on the same Wi-Fi.
    pub fn send_to_phone(&mut self, paths: Vec<PathBuf>) {
        let networks = downweave_core::home_addresses();
        self.extras.phone = Some(self.share_on(paths, networks, 0));
    }

    fn share_on(&self, paths: Vec<PathBuf>, networks: Vec<Adapter>, network: usize) -> PhoneDialog {
        let share = match networks.get(network) {
            Some(n) => self.engine.share_files(&paths, n.address).map_err(|e| plain_error(&e.to_string())),
            None => Err("This computer is in no home network. Connect it to the Wi-Fi your phone uses.".to_owned()),
        };
        let code = share.as_ref().ok().and_then(|s| QrCode::encode(&s.link()));
        PhoneDialog { paths, networks, network, share, code }
    }

    pub fn pick_for_phone(&mut self) {
        if let Some(paths) = rfd::FileDialog::new().pick_files() {
            self.send_to_phone(paths);
        }
    }

    pub fn phone_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.extras.phone.take() else { return };
        let p = self.palette;
        let (mut close, mut retry) = (false, false);
        let before = d.network;
        let m = dialog(ctx, &p, "downweave-phone", FORM_W, Icon::Export, "Send to phone", |ui| {
            match &d.share {
                Err(e) => problem(ui, &p, e),
                Ok(share) if share.ended() => {
                    note(ui, "Nobody used the link for half an hour, so it was closed.", p.text);
                    retry =
                        widgets::button(ui, ButtonKind::Ghost, Some(Icon::Retry), "Offer it again", true, &p).clicked();
                }
                Ok(share) => {
                    let narrow = ui.available_width() < 400.0;
                    let layout = if narrow {
                        egui::Layout::top_down(egui::Align::Center)
                    } else {
                        egui::Layout::left_to_right(egui::Align::Min)
                    };
                    ui.with_layout(layout, |ui| {
                        if let Some(code) = &d.code {
                            paint_qr(ui, code, 180.0);
                        }
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            let text = "Point the phone's camera at the code and open the link. The phone has to be in the same Wi-Fi.";
                            ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
                            note(ui, "Without a camera, type this address in its browser:", p.text_dim);
                            ui.add(
                                egui::Label::new(egui::RichText::new(share.short_link()).monospace().color(p.text))
                                    .selectable(true),
                            );
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Code").size(12.0).color(p.text_dim));
                                ui.label(egui::RichText::new(share.code()).monospace().size(18.0).color(p.text));
                            });
                        });
                    });
                    phone_files(ui, &p, share);
                    if !share.visited() {
                        note(
                            ui,
                            "If Windows asks whether Downweave may use the network, allow it for private networks.",
                            p.text_dim,
                        );
                    }
                }
            }
            if d.networks.len() > 1 {
                widgets::form_row(ui, "Network", &p, |ui| {
                    let label = |n: &Adapter| format!("{} ({})", n.name, n.address);
                    widgets::dropdown(&p, "phone-network")
                        .width(ui.available_width().min(280.0))
                        .selected_text(d.networks.get(d.network).map(label).unwrap_or_default())
                        .show_ui(ui, |ui| {
                            for (i, network) in d.networks.iter().enumerate() {
                                ui.selectable_value(&mut d.network, i, label(network));
                            }
                        });
                })
            }
            note(
                ui,
                "The file goes straight over your Wi-Fi, not through the internet. The link ends when you close this window.",
                p.text_dim,
            );
            footer(ui, |ui| {
                close = widgets::button(ui, ButtonKind::Primary, None, "Done", true, &p).clicked();
            });
        });
        if close || form_closed(&m) {
            return; // dropping the share ends it
        }
        if d.network != before || retry {
            d = self.share_on(d.paths.clone(), d.networks.clone(), d.network);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(400));
        self.extras.phone = Some(d);
    }
}

fn phone_files(ui: &mut Ui, p: &Palette, share: &PhoneShare) {
    let all = share.files();
    if share.visited() {
        widgets::status(ui, "Your phone has opened the link", p.green, p);
    }
    for file in all.iter().take(4) {
        let sent = file.sent();
        widgets::split_row(
            ui,
            |ui| {
                widgets::path_label(ui, &file.name, 13.0, p.text);
            },
            |ui| {
                let text = match sent {
                    0 => format_bytes(file.size),
                    n if n >= file.size => "sent".to_owned(),
                    n => format!("{}% sent", n * 100 / file.size.max(1)),
                };
                let done = sent > 0 && sent >= file.size;
                ui.label(RichText::new(text).size(12.0).color(if done { p.green } else { p.text_dim }));
            },
        );
        if sent > 0 && sent < file.size {
            widgets::share_bar(ui, sent as f32 / file.size as f32, p.accent, p);
        }
    }
    if all.len() > 4 {
        note(ui, format!("…and {} more", all.len() - 4), p.text_dim);
    }
}

// ---- Other computers ----------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Show,
    Type,
}

pub struct PairDialog {
    side: Side,
    shown: Option<Result<String, String>>,
    /// Computers known when the code came up; one more means it worked.
    known: Vec<String>,
    typed: String,
    address: String,
    job: Option<Job<String>>,
    done: Option<String>,
    error: Option<String>,
}

type Answer = Arc<Mutex<Option<Result<(), String>>>>;

/// Answers to "is it there?", by computer.
#[derive(Default)]
pub struct PeerChecks(HashMap<String, Answer>);

/// A file on its way to another computer.
pub struct Send {
    name: String,
    to: String,
    job: Job<()>,
}

impl DownweaveApp {
    pub fn open_pairing(&mut self) {
        self.extras.pair = Some(PairDialog {
            side: Side::Show,
            shown: None,
            known: self.engine.config().peers.iter().map(|p| p.id.clone()).collect(),
            typed: String::new(),
            address: String::new(),
            job: None,
            done: None,
            error: None,
        });
    }

    pub fn pair_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.extras.pair.take() else { return };
        let p = self.palette;
        match d.job.as_ref().and_then(Job::finished) {
            Some(Ok(name)) => d.done = Some(name),
            Some(Err(e)) => {
                d.job = None;
                d.error = Some(e);
            }
            None => {}
        }
        if d.done.is_none()
            && let Some(new) = self.engine.config().peers.iter().find(|peer| !d.known.contains(&peer.id))
        {
            d.done = Some(new.name.clone());
        }
        if d.side == Side::Show && d.shown.is_none() && d.done.is_none() {
            d.shown = Some(self.engine.start_pairing().map_err(|e| plain_error(&e.to_string())));
        }
        let (mut close, mut connect) = (false, false);
        let m = dialog(ctx, &p, "downweave-pair", FORM_W, Icon::Monitor, "Connect another computer", |ui| {
            if let Some(name) = &d.done {
                callout(ui, &p, p.green, Icon::Check, |ui| note(ui, format!("Connected with “{name}”."), p.text));
                note(
                    ui,
                    "Right-click a download and choose Share to let the other computer help with it, or to send it a finished file.",
                    p.text_dim,
                );
                footer(ui, |ui| {
                    close = widgets::button(ui, ButtonKind::Primary, None, "Done", true, &p).clicked();
                });
                return;
            }
            note(
                ui,
                "Open this window on both computers, in the same network. One shows a code, you type it on the other. This is needed only once.",
                p.text_dim,
            );
            widgets::segmented(ui, &mut d.side, &[(Side::Show, "Show a code"), (Side::Type, "Type a code")], &p);
            match (d.side, &d.shown) {
                (Side::Show, Some(Ok(code))) => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(6.0);
                        let text = egui::RichText::new(code).monospace().size(24.0).color(p.text);
                        ui.add(egui::Label::new(text).selectable(true));
                        ui.add_space(6.0);
                    });
                    if self.engine.is_pairing() {
                        crate::extras::busy_line(ui, &p, "Waiting for the other computer…");
                    } else {
                        note(ui, "This code no longer works.", p.yellow);
                    }
                    let port = self.cfg.peer_port;
                    if let Some(home) = home_address(ui) {
                        note(ui, format!("If it asks for an address: {home}:{port}"), p.text_dim);
                    }
                    note(
                        ui,
                        "If Windows asks whether Downweave may use the network, allow it for private networks.",
                        p.text_dim,
                    );
                }
                (Side::Show, Some(Err(e))) => problem(ui, &p, e),
                (Side::Show, None) => {}
                (Side::Type, _) => {
                    widgets::form_row(ui, "Code", &p, |ui| {
                        let r = ui.add_enabled(
                            d.job.is_none(),
                            widgets::input(&mut d.typed).hint("ABCD-EFGH-JKLM").desired_width(f32::INFINITY),
                        );
                        connect |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    });
                    widgets::form_row(ui, "Address", &p, |ui| {
                        ui.add_enabled(
                            d.job.is_none(),
                            widgets::input(&mut d.address).hint("found automatically").desired_width(f32::INFINITY),
                        );
                    });
                    if d.job.is_some() {
                        crate::extras::busy_line(ui, &p, "Looking for the other computer…");
                    }
                }
            }
            if let Some(e) = d.error.as_ref().filter(|_| d.side == Side::Type) {
                problem(ui, &p, e);
            }
            footer(ui, |ui| {
                if d.side == Side::Type {
                    let ready = d.job.is_none() && !d.typed.trim().is_empty();
                    connect |=
                        widgets::button(ui, ButtonKind::Primary, Some(Icon::Link), "Connect", ready, &p).clicked();
                } else if !self.engine.is_pairing()
                    && widgets::button(ui, ButtonKind::Primary, Some(Icon::Refresh), "New code", true, &p).clicked()
                {
                    d.shown = None;
                }
                close = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked();
            });
        });
        if connect && d.job.is_none() && !d.typed.trim().is_empty() {
            d.error = None;
            let (engine, code) = (self.engine.clone(), d.typed.clone());
            let address = Some(d.address.trim().to_owned()).filter(|a| !a.is_empty());
            d.job = Some(Job::start(self, ctx, |_| async move { engine.pair_with(&code, address.as_deref()).await }));
        }
        if close || form_closed(&m) {
            self.engine.stop_pairing();
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(400));
        self.extras.pair = Some(d);
    }

    /// The settings of working together: a switch, this computer's name, and
    /// the computers it knows.
    pub fn peers_settings(&mut self, ui: &mut Ui, draft: &mut Config) {
        let p = self.palette;
        row(
            ui,
            &p,
            "Work with my other computers",
            "They can fetch part of a download through their own internet and send each other finished files. While this is on, computers you connected can reach Downweave in your home network. Everything between them is encrypted.",
            |ui| {
                widgets::toggle(ui, &mut draft.peer_sharing, &p);
            },
        );
        if !draft.peer_sharing {
            return;
        }
        row(ui, &p, "Name of this computer", "What the others see.", |ui| {
            ui.add(
                widgets::input(&mut draft.device_label)
                    .hint(downweave_core::computer_name())
                    .desired_width(ui.available_width().min(220.0)),
            );
        });
        row(ui, &p, "Connect another computer", "Downweave has to be open on both.", |ui| {
            let ready = matches!(self.engine.peer_state(), PeerState::Listening(_));
            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Plus), "Connect…", ready, &p).clicked() {
                self.open_pairing();
            }
        });
        if let PeerState::Failed(why) = self.engine.peer_state() {
            problem(ui, &p, &format!("Other computers can't reach this one: {why}"));
        }
        for peer in self.engine.config().peers {
            let answer = self.extras.peers.0.get(&peer.id).cloned();
            let state = answer.map(|a| a.lock_ok().clone());
            row(ui, &p, &peer.name, "", |ui| {
                match &state {
                    Some(None) => {
                        ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                    }
                    Some(Some(Ok(()))) => {
                        widgets::status(ui, "It answers", p.green, &p);
                    }
                    Some(Some(Err(why))) => {
                        widgets::status(ui, "No answer", p.yellow, &p).tip(why);
                    }
                    None => {}
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Check", !matches!(state, Some(None)), &p).clicked() {
                    let slot = Answer::default();
                    self.extras.peers.0.insert(peer.id.clone(), Arc::clone(&slot));
                    let (engine, id, ctx) = (self.engine.clone(), peer.id.clone(), ui.ctx().clone());
                    self.runtime.spawn(async move {
                        let result = engine.reach_peer(&id).await.map_err(|e| plain_error(&e.to_string()));
                        *slot.lock_ok() = Some(result);
                        ctx.request_repaint();
                    });
                }
                if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Close), "Disconnect", true, &p)
                    .tip("It can't reach this computer any more until you connect it again")
                    .clicked()
                {
                    let r = self.engine.forget_peer(&peer.id);
                    self.report(r);
                }
            });
        }
    }

    /// "Share" in a download's menu: the phone, a USB drive, other computers.
    pub fn share_menu(&mut self, ui: &mut Ui, d: &DownloadView) {
        let p = self.palette;
        let done: Vec<PathBuf> = {
            let chosen = self.selected_views();
            let all = if chosen.iter().any(|v| v.id == d.id) { chosen } else { vec![d] };
            all.into_iter()
                .filter(|v| v.status == Status::Completed && v.path.is_file())
                .map(|v| v.path.clone())
                .collect()
        };
        let single = self.selection.len() <= 1;
        let carry = single && crate::extras::can_carry(d);
        let peers = if self.cfg.peer_sharing { self.cfg.peers.clone() } else { Vec::new() };
        ui.menu_button(crate::lang::own("        Share"), |ui| {
            ui.set_min_width(240.0);
            if !done.is_empty() {
                let label = if done.len() == 1 {
                    "Send to phone…".to_owned()
                } else {
                    format!("Send {} to phone…", files(done.len()))
                };
                if menu_item(ui, &p, Icon::Export, &label, true) {
                    self.send_to_phone(done.clone());
                    ui.close();
                }
            }
            if carry && menu_item(ui, &p, Icon::Drive, "Carry on elsewhere (USB drive)…", true) {
                self.open_carry_out(d);
                ui.close();
            }
            for peer in &peers {
                if !done.is_empty() {
                    if menu_item(ui, &p, Icon::Monitor, &format!("Send to “{}”", peer.name), true) {
                        for path in &done {
                            let url = self.snap.downloads.iter().find(|v| v.path == *path).map(|v| v.url.clone());
                            self.send_to_peer(ui.ctx(), &peer.id, &peer.name, path.clone(), url.unwrap_or_default());
                        }
                        ui.close();
                    }
                } else if single && d.status != Status::Completed && d.options.mux.is_none() {
                    let helps = d.options.helper.as_deref() == Some(&peer.id);
                    let copies = helps && d.options.helper_copy;
                    let icon = |on| if on { Icon::Check } else { Icon::Monitor };
                    if menu_item(ui, &p, icon(helps && !copies), &format!("“{}” helps to download", peer.name), true)
                    {
                        self.set_helper(d, (!helps || copies).then_some(&peer.id), false);
                        ui.close();
                    }
                    if menu_item(ui, &p, icon(copies), &format!("“{}” helps and gets a copy", peer.name), true) {
                        self.set_helper(d, (!copies).then_some(&peer.id), true);
                        ui.close();
                    }
                }
            }
            if peers.is_empty() && menu_item(ui, &p, Icon::Monitor, "Set up another computer…", true) {
                self.open_settings(crate::settings::Tab::Network);
                ui.close();
            }
        });
    }

    fn set_helper(&mut self, d: &DownloadView, peer: Option<&String>, copy: bool) {
        let options =
            DownloadOptions { helper: peer.cloned(), helper_copy: copy && peer.is_some(), ..d.options.clone() };
        let r = self.engine.update_options(d.id, options);
        self.report(r);
    }

    fn send_to_peer(&mut self, ctx: &egui::Context, id: &str, to: &str, path: PathBuf, url: String) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (engine, id) = (self.engine.clone(), id.to_owned());
        let job =
            Job::start(self, ctx, |progress| async move { engine.send_to_peer(&id, &path, &url, progress).await });
        self.extras.sends.push(Send { name, to: to.to_owned(), job });
    }

    /// Files on their way to other computers, in a small window that doesn't get in the way.
    pub fn sends_window(&mut self, ctx: &egui::Context) {
        if self.extras.sends.is_empty() {
            return;
        }
        let p = self.palette;
        let mut sends = std::mem::take(&mut self.extras.sends);
        sends.retain(|s| match s.job.finished() {
            Some(Ok(())) => {
                let text = format!("“{}” was sent to “{}”", s.name, s.to);
                self.toast(text, p.green);
                false
            }
            Some(Err(e)) => {
                if !s.job.progress.is_cancelled() {
                    self.toast(format!("“{}” was not sent: {e}", s.name), p.red);
                }
                false
            }
            None => true,
        });
        if !sends.is_empty() {
            let frame = egui::Frame::new()
                .fill(p.card)
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(egui::CornerRadius::same(crate::theme::radius::LG))
                .inner_margin(egui::Margin::same(14))
                .shadow(p.shadow(6, 20));
            egui::Window::new("downweave-sends")
                .title_bar(false)
                .resizable(false)
                .frame(frame)
                .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-16.0, -44.0))
                .show(ctx, |ui| {
                    ui.set_width(300.0);
                    for s in &sends {
                        widgets::split_row(
                            ui,
                            |ui| {
                                ui.label(RichText::new(format!("Sending to “{}”", s.to)).color(p.text));
                            },
                            |ui| {
                                if widgets::icon_button(ui, Icon::Close, "Stop sending", &p).clicked() {
                                    s.job.progress.cancel();
                                }
                            },
                        );
                        job_bar(ui, &p, &s.job.progress);
                    }
                });
        }
        sends.append(&mut self.extras.sends);
        self.extras.sends = sends;
    }
}

/// This computer's address at home, looked up now and then rather than every frame.
fn home_address(ui: &Ui) -> Option<String> {
    let id = egui::Id::unique("downweave-home-address");
    let now = ui.input(|i| i.time);
    let known: Option<(f64, Option<String>)> = ui.data(|d| d.get_temp(id));
    if let Some((_, address)) = known.filter(|(at, _)| now - at < 10.0) {
        return address;
    }
    let address = downweave_core::home_addresses().first().map(|a| a.address.to_string());
    ui.data_mut(|d| d.insert_temp(id, (now, address.clone())));
    address
}
