//! The setup checklist on the Overview page: the few things that make
//! Downweave useful, what is done, and a button for what isn't.

use downweave_core::Config;
use egui::{Align, Layout, Ui, vec2};

use crate::app::DownweaveApp;
use crate::icons::Icon;
use crate::lang::{RichText, Tip};
use crate::settings::Tab;
use crate::widgets::{self, ButtonKind, part};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Folder,
    Browser,
    Autostart,
    First,
    Video,
}

struct Item {
    step: Step,
    icon: Icon,
    title: &'static str,
    why: &'static str,
    button: &'static str,
    /// Counts towards being finished.
    needed: bool,
}

const ITEMS: [Item; 5] = [
    Item {
        step: Step::Folder,
        icon: Icon::Folder,
        title: "Choose where downloads go",
        why: "Pick a folder that exists, so finished files have a place.",
        button: "Change folder",
        needed: true,
    },
    Item {
        step: Step::Browser,
        icon: Icon::Globe,
        title: "Connect your browser",
        why: "Downloads you start in the browser then come here by themselves.",
        button: "Set up browser",
        needed: true,
    },
    Item {
        step: Step::Autostart,
        icon: Icon::Power,
        title: "Start Downweave with your computer",
        why: "So it is ready whenever your browser has a download for it.",
        button: "Turn on",
        needed: true,
    },
    Item {
        step: Step::First,
        icon: Icon::Download,
        title: "Download your first file",
        why: "Copy a link anywhere, then paste it here.",
        button: "Paste links",
        needed: true,
    },
    Item {
        step: Step::Video,
        icon: Icon::Video,
        title: "Get ready for videos",
        why: "Optional. A free helper that finds the video on a web page.",
        button: "Set up",
        needed: false,
    },
];

/// Done and needed steps.
fn progress(done: &[bool; ITEMS.len()]) -> (usize, usize) {
    let needed = || ITEMS.iter().zip(done).filter(|(item, _)| item.needed);
    (needed().filter(|(_, done)| **done).count(), needed().count())
}

impl DownweaveApp {
    /// Remembers that a browser was connected once: the step stays done while
    /// the browser is closed.
    pub fn note_browser(&mut self) {
        if self.snap.extension.is_some() && !self.cfg.browser_connected && !self.setup_noted.0 {
            self.setup_noted.0 = true;
            let _ = self.engine.update_config(Config { browser_connected: true, ..self.engine.config() });
        }
    }

    fn finish_checklist(&mut self) {
        self.setup_noted.1 = true;
        if !self.cfg.setup_done {
            let _ = self.engine.update_config(Config { setup_done: true, ..self.engine.config() });
        }
    }

    pub(crate) fn checklist_card(&mut self, ui: &mut Ui) {
        if !self.checklist_open && (self.cfg.setup_done || self.setup_noted.1) {
            return;
        }
        let autostart = *self.autostart.get_or_insert_with(crate::autostart::is_enabled);
        // Looks on the disk, so not in every frame.
        let id = egui::Id::unique("checklist-disk");
        let now = ui.input(|i| i.time);
        let (_, folder, video) =
            ui.data(|d| d.get_temp::<(f64, bool, bool)>(id)).filter(|(at, _, _)| now - at < 3.0).unwrap_or_else(|| {
                let found = (now, self.cfg.download_dir.is_dir(), self.engine.media_tools().0.is_some());
                ui.data_mut(|d| d.insert_temp(id, found));
                found
            });
        let done = ITEMS.map(|item| match item.step {
            Step::Folder => folder,
            Step::Browser => self.cfg.browser_connected || self.snap.extension.is_some(),
            Step::Autostart => autostart,
            Step::First => self.snap.stats.completed > 0,
            Step::Video => video,
        });
        let (ready, needed) = progress(&done);
        if ready == needed && !self.checklist_open {
            self.finish_checklist();
            return;
        }

        let p = self.palette;
        let mut picked = None;
        let mut hide = false;
        part(ui, &p, |ui| {
            ui.horizontal(|ui| {
                widgets::caption(ui, "Setup checklist", &p);
                ui.label(RichText::new(format!("{ready} of {needed} done")).size(12.0).color(p.text_dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    hide = widgets::button(ui, ButtonKind::Tool, None, "Hide", true, &p)
                        .tip("Hide this checklist. Help › Setup checklist brings it back.")
                        .clicked();
                });
            });
            ui.add_space(4.0);
            for (item, done) in ITEMS.iter().zip(done) {
                if checklist_row(ui, item, done, &p) {
                    picked = Some(item.step);
                }
            }
        });
        if hide {
            self.checklist_open = false;
            self.finish_checklist();
        }
        match picked {
            Some(Step::Folder) => self.open_settings(Tab::General),
            Some(Step::Browser) => self.open_settings(Tab::Browser),
            Some(Step::Video) => self.open_settings(Tab::Integrations),
            Some(Step::First) => self.paste_links(),
            Some(Step::Autostart) => {
                let result = crate::autostart::set(true);
                self.autostart = Some(crate::autostart::is_enabled());
                match result {
                    Ok(()) => self.toast("Downweave starts with your computer from now on", p.green),
                    Err(e) => self.toast(format!("Could not change the login item: {e}"), p.red),
                }
            }
            None => {}
        }
    }
}

/// One step: its mark, what it is for, and its button while it is open.
fn checklist_row(ui: &mut Ui, item: &Item, done: bool, p: &crate::theme::Palette) -> bool {
    let mut clicked = false;
    let row = ui.horizontal(|ui| {
        ui.set_min_height(if done { 28.0 } else { 44.0 });
        ui.spacing_mut().item_spacing.x = 12.0;
        let (icon, color) = if done { (Icon::CheckCircle, p.green) } else { (item.icon, p.text_dim) };
        widgets::icon(ui, icon, 18.0, color);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !done {
                clicked = widgets::button(ui, ButtonKind::Ghost, None, item.button, true, p).clicked();
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                if done {
                    // Level with the mark.
                    ui.add_space(5.0);
                }
                let color = if done { p.text_dim } else { p.text };
                ui.add(egui::Label::new(RichText::new(item.title).color(color)).truncate());
                if !done {
                    ui.add(egui::Label::new(RichText::new(item.why).size(12.0).color(p.text_dim)).wrap());
                }
            });
        });
    });
    // The mark says it by colour and shape; a screen reader needs the word.
    let state = if done { "Done" } else { "To do" };
    row.response.widget_info(|| crate::lang::labeled(egui::Role::Label, true, format!("{state}: {}", item.title)));
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_optional_step_does_not_hold_the_checklist_open() {
        assert_eq!(progress(&[false; ITEMS.len()]), (0, 4));
        assert_eq!(progress(&ITEMS.map(|i| i.needed)), (4, 4));
        assert_eq!(progress(&ITEMS.map(|i| i.step == Step::Video)), (0, 4));
    }
}
