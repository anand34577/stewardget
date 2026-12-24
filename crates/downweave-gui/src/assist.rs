//! Small helpers around downloads that work by themselves: a pause that ends
//! on its own, opening a file when it is done, going on once a full drive has
//! room again, and the folder last used for a site.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use downweave_core::util::{format_timestamp, is_program, now_unix};
use downweave_core::{Category, DownloadId, DownloadView, Status};
use egui::Ui;

use crate::app::DownweaveApp;
use crate::icons::Icon;
use crate::lang::{RichText, Tip};
use crate::table::Problem;
use crate::widgets::{self, ButtonKind};

/// The pauses on offer: minutes and label.
pub const PAUSES: [(u64, &str); 4] = [(15, "15 minutes"), (30, "30 minutes"), (60, "1 hour"), (120, "2 hours")];

/// Room wanted beyond the rest of the file before a full drive is tried again.
const SPARE: u64 = 256 << 20;
const RETRY_FULL: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Assist {
    /// When the pause ends (Unix time), and what it paused.
    pause: Option<(u64, Vec<DownloadId>)>,
    paused_at: Option<Instant>,
    /// Files to open as soon as they are complete.
    open_done: HashSet<DownloadId>,
    /// Stopped by a full drive in this session → when it was last looked at.
    full: HashMap<DownloadId, Instant>,
}

/// "14:30" of a Unix time, in local time.
fn clock(at: u64) -> String {
    let text = format_timestamp(at);
    text.split_whitespace().nth(1).map_or(text.clone(), |t| t.chars().take(5).collect())
}

/// A program or script: never opened by itself.
fn runs(d: &DownloadView) -> bool {
    d.category == Category::Program || is_program(&d.path.to_string_lossy()) || is_program(&d.file_name)
}

/// Whether a download stopped by a full drive fits now.
fn fits(total: Option<u64>, downloaded: u64, free: u64) -> bool {
    total.is_some_and(|t| free >= t.saturating_sub(downloaded).saturating_add(SPARE))
}

impl DownweaveApp {
    /// Pauses what is running or queued and continues it after `minutes`.
    pub fn pause_for(&mut self, minutes: u64) {
        let running = self.snap.downloads.iter().filter(|d| d.status.can_pause()).map(|d| d.id);
        // A second pause on top of the first one also brings back what that one stopped.
        let mut ids = self.assist.pause.take().map(|(_, ids)| ids).unwrap_or_default();
        ids.extend(running);
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            let color = self.palette.text_dim;
            self.toast("Nothing is downloading, so there is nothing to pause", color);
            return;
        }
        self.engine.pause_all();
        let until = now_unix() + minutes * 60;
        self.assist.pause = Some((until, ids));
        self.assist.paused_at = Some(Instant::now());
        let color = self.palette.accent;
        self.toast(format!("Paused until {}. The downloads then continue by themselves.", clock(until)), color);
    }

    /// Continues what [`Self::pause_for`] stopped, except what the user has changed since.
    pub fn end_pause(&mut self) {
        let Some((_, ids)) = self.assist.pause.take() else { return };
        let still = self.snap.downloads.iter().filter(|d| d.status == Status::Paused && ids.contains(&d.id));
        for id in still.map(|d| d.id).collect::<Vec<_>>() {
            let r = self.engine.resume(id);
            self.report(r);
        }
    }

    /// "until 14:30" while a timed pause runs.
    pub fn paused_until(&self) -> Option<String> {
        self.assist.pause.as_ref().map(|(until, _)| format!("until {}", clock(*until)))
    }

    /// No timed pause: the status bar has room for less urgent things.
    pub fn assist_quiet(&self) -> bool {
        self.assist.pause.is_none()
    }

    /// Called with every look at the downloads.
    pub fn assist_tick(&mut self) {
        if let Some((until, ids)) = &self.assist.pause {
            if now_unix() >= *until {
                self.end_pause();
            } else if self.assist.paused_at.is_some_and(|t| t.elapsed() > Duration::from_secs(3))
                && !self.snap.downloads.iter().any(|d| ids.contains(&d.id) && d.status == Status::Paused)
            {
                self.assist.pause = None; // the user has resumed or removed all of it
            }
        }
        if self.assist.full.is_empty() {
            return;
        }
        let mut go = Vec::new();
        for d in &self.snap.downloads {
            let Some(looked) = self.assist.full.get_mut(&d.id) else { continue };
            if d.status != Status::Failed {
                self.assist.full.remove(&d.id);
            } else if looked.elapsed() >= RETRY_FULL {
                *looked = Instant::now();
                let free = d.path.parent().and_then(crate::table::free_space).unwrap_or(0);
                if fits(d.total, d.downloaded, free) {
                    go.push((d.id, widgets::brief_name(&d.file_name)));
                }
            }
        }
        for (id, name) in go {
            self.assist.full.remove(&id);
            if self.engine.resume(id).is_ok() {
                let color = self.palette.accent;
                self.toast(format!("The drive has room again: {name} continues"), color);
            }
        }
    }

    /// A download changed its state while the app was looking.
    pub fn assist_changed(&mut self, d: &DownloadView) {
        match d.status {
            Status::Completed if self.assist.open_done.remove(&d.id) => {
                // A program is shown, never started: running it is for the user to do.
                if runs(d) {
                    self.reveal(&d.path);
                } else {
                    self.open_path(&d.path);
                }
            }
            Status::Failed if crate::table::problem_of(d) == Some(Problem::DiskFull) => {
                self.assist.full.insert(d.id, Instant::now());
            }
            _ => {}
        }
    }

    /// Whether `d` is opened when it is complete, and the menu entry's text for it.
    pub fn open_done_label(d: &DownloadView) -> &'static str {
        if runs(d) { "Show in folder when finished" } else { "Open when finished" }
    }

    pub fn opens_when_done(&self, id: DownloadId) -> bool {
        self.assist.open_done.contains(&id)
    }

    pub fn toggle_open_done(&mut self, id: DownloadId) {
        if !self.assist.open_done.remove(&id) {
            self.assist.open_done.insert(id);
        }
    }

    /// Offers the folder used last for files from the site of `url`. Returns it when chosen.
    pub fn site_folder_offer(&self, ui: &mut Ui, url: &str, current: &str, indent: f32) -> Option<String> {
        let folder = self.engine.last_folder_for(url)?;
        let text = folder.display().to_string();
        if Path::new(current.trim()) == folder || !folder.is_dir() {
            return None;
        }
        let p = self.palette;
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.add_space(indent + ui.spacing().item_spacing.x);
            ui.label(RichText::new("Last time for this site:").size(12.0).color(p.text_dim));
            let name = folder.file_name().map_or(text.clone(), |n| n.to_string_lossy().into_owned());
            let r = widgets::button(ui, ButtonKind::Ghost, Some(Icon::Folder), &format!("Use {name}"), true, &p);
            if r.tip(&text).clicked() {
                chosen = Some(text.clone());
            }
        });
        chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_drive_is_tried_again_only_with_room_to_spare() {
        let gb = 1 << 30;
        assert!(fits(Some(5 * gb), 4 * gb, 2 * gb));
        assert!(!fits(Some(5 * gb), 4 * gb, gb), "the bare rest is not enough");
        assert!(!fits(None, 0, u64::MAX), "without a size nobody knows");
    }

    #[test]
    fn scripts_count_as_programs() {
        for name in ["setup.exe", "run.BAT", "a.pdf.js", "tool.ps1. ", "x.lnk"] {
            assert!(is_program(name), "{name}");
        }
        assert!(!is_program("film.mkv") && !is_program("exe"));
    }

    #[test]
    fn clock_is_hours_and_minutes() {
        let text = clock(1_766_500_000);
        assert_eq!((text.len(), text.as_bytes()[2]), (5, b':'), "{text}");
    }
}
