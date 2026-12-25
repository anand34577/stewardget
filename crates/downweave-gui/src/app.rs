//! Application state and the window frame: toolbar, sidebar, status bar.

use downweave_core::util::LockExt;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use downweave_core::util::{PowerAction, format_bytes, format_speed};
use downweave_core::{
    ApiState, Capture, Category, CloseAction, Config, DownloadId, DownloadView, Engine, EngineSnapshot, MAIN_QUEUE,
    QueueId, Status, Theme,
};
use egui::{Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Sense, Stroke, Ui, vec2};
use tokio::runtime::Runtime;

use crate::capture::{CaptureWindow, Inbox};
use crate::details::HashJob;
use crate::dialogs::{AddDialog, ConfirmRemove, ConfirmRestart, PropertiesDialog, RefreshDialog, Welcome};
use crate::icons::{self, Icon};
use crate::lang::{Hint, RichText, Say, Tip};
use crate::queues::QueueDialog;
use crate::table::{SortKey, TableState};
use crate::theme::{self, Palette};
use crate::widgets::{self, ButtonKind, lerp_color};

/// Downloads that appear together and still get a progress window each;
/// more than this (a page's worth of links) get none.
pub const PROGRESS_WINDOWS_AT_ONCE: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListFilter {
    All,
    Active,
    Waiting,
    Completed,
    Failed,
    Category(Category),
    Queue(QueueId),
}

/// Downloads being dragged onto a queue in the sidebar.
pub struct DraggedDownloads(pub Vec<DownloadId>);

impl ListFilter {
    pub fn matches(self, d: &DownloadView) -> bool {
        match self {
            ListFilter::All => true,
            ListFilter::Active => d.status.is_active(),
            ListFilter::Waiting => matches!(d.status, Status::Queued | Status::Paused),
            ListFilter::Completed => d.status == Status::Completed,
            ListFilter::Failed => d.status == Status::Failed,
            ListFilter::Category(c) => d.category == c,
            ListFilter::Queue(q) => d.queue == q,
        }
    }

    pub fn title(self, config: &Config) -> String {
        match self {
            ListFilter::All => "All downloads".into(),
            ListFilter::Active => "Downloading".into(),
            ListFilter::Waiting => "Not running".into(),
            ListFilter::Completed => "Completed".into(),
            ListFilter::Failed => "Failed".into(),
            ListFilter::Category(c) => config.category_label(c),
            ListFilter::Queue(q) => config.queue(q).name.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Downloads,
    History,
    Stats,
    Tools,
    Settings,
}

/// What happens once every download has finished (this session only, like IDM).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AfterAll {
    Nothing,
    Quit,
    Sleep,
    Shutdown,
}

impl AfterAll {
    pub const ALL: [AfterAll; 4] = [AfterAll::Nothing, AfterAll::Quit, AfterAll::Sleep, AfterAll::Shutdown];

    pub fn label(self) -> &'static str {
        match self {
            AfterAll::Nothing => "Do nothing",
            AfterAll::Quit => "Quit Downweave",
            AfterAll::Sleep => "Sleep",
            AfterAll::Shutdown => "Shut down",
        }
    }
}

/// Downloads removed from the list a moment ago; they are only deleted for real
/// when the time is up, so "Undo" can bring them back untouched.
pub struct PendingRemoval {
    pub ids: Vec<DownloadId>,
    pub since: Instant,
}

const UNDO_WINDOW: Duration = Duration::from_secs(8);

pub struct Toast {
    pub text: String,
    pub color: Color32,
    pub born: Instant,
}

/// The rows of the list, the total they add up to, and what they were worked out for.
type CachedRows = (RowsKey, std::rc::Rc<Vec<usize>>, RowsTotal);

pub struct DownweaveApp {
    pub runtime: Runtime,
    pub engine: Engine,
    /// Shared, so that a page can hold on to it without copying thousands of downloads.
    pub snap: std::rc::Rc<EngineSnapshot>,
    /// Counts for the sidebar and the bars, taken once per snapshot.
    pub tally: Tally,
    /// Bumped whenever `snap` is replaced.
    pub snap_gen: u64,
    snap_taken: Instant,
    rows_cache: std::cell::RefCell<Option<CachedRows>>,
    /// The settings as of this frame (refreshed with `snap`).
    pub cfg: Config,
    pub palette: Palette,
    pub page: Page,
    pub history: crate::history::HistoryView,
    pub filter: ListFilter,
    /// The filter and search the selection was last checked against.
    selection_scope: (ListFilter, String),
    pub search: String,
    pub focus_search: bool,
    pub selection: BTreeSet<DownloadId>,
    pub anchor: Option<DownloadId>,
    /// Row the keyboard moves from (the last one clicked or reached with the arrows).
    pub cursor: Option<DownloadId>,
    /// Scroll the list so this download is visible (keyboard navigation).
    pub scroll_to: Option<DownloadId>,
    /// The list's scroll offset and visible height, from the last frame.
    pub table_view: (f32, f32),
    pub table: TableState,
    pub show_details: bool,
    pub sidebar_pref: Option<bool>,
    pub add: Option<AddDialog>,
    pub confirm: Option<ConfirmRemove>,
    pub restart: Option<ConfirmRestart>,
    pub refresh: Option<RefreshDialog>,
    pub properties: Option<PropertiesDialog>,
    pub settings_draft: Option<Config>,
    language: downweave_core::Language,
    /// The setup checklist was asked for, whether or not it is finished.
    pub checklist_open: bool,
    /// What the checklist learnt is saved once per run at most.
    pub setup_noted: (bool, bool),
    pub assist: crate::assist::Assist,
    pub settings_base: Option<Config>,
    pub settings_last_attempt: Option<Config>,
    pub settings_auto_error: Option<String>,
    pub settings_tab: crate::settings::Tab,
    pub settings_search: String,
    /// Every setting, for the search box and Ctrl+K, and the search text it was made for.
    pub settings_index: Option<(String, Vec<crate::settings::Entry>)>,
    /// The settings before "Reset this page" or deleting a category.
    pub settings_undo: Option<Config>,
    pub updates: crate::updates::Updates,
    pub palette_box: Option<crate::palette::Palette>,
    pub toasts: Vec<Toast>,
    /// What the messages in the corner said, newest last, for reading them later.
    pub message_log: std::collections::VecDeque<(u64, String, Color32)>,
    pub messages_open: bool,
    /// The monthly data limit is used up, as of the last snapshot.
    pub cap_hit: bool,
    /// Everything that ran or waited since "when all finish" was chosen.
    pub batch: std::collections::HashSet<DownloadId>,
    /// Said already that paused downloads hold up "when all finish".
    hold_told: bool,
    /// The speed limit being typed under "Custom\u{2026}" in the status bar.
    pub limit_dialog: Option<u64>,
    /// The page of the built-in guide that is open.
    pub help_open: Option<usize>,
    /// Outcomes of fresh links asked of yt-dlp ("Refresh link" on a video),
    /// reported as toasts on the next frame.
    renewals: std::sync::Arc<std::sync::Mutex<Vec<Result<(), String>>>>,
    pub pending_removal: Option<PendingRemoval>,
    /// Bumped when the set of hidden (pending removal) downloads changes.
    pub hidden_gen: u64,
    /// Open progress windows, one per download.
    pub progress: Vec<crate::progress::ProgressWindow>,
    /// The progress windows show the parts table (IDM's "Show details").
    pub progress_details: bool,
    /// The keyboard shortcuts sheet is open.
    pub shortcuts_open: bool,
    pub hashes: HashMap<DownloadId, HashJob>,
    pub after_all: AfterAll,
    pub power_countdown: Option<Instant>,
    /// First-run setup, shown once.
    pub welcome: Option<Welcome>,
    /// Where the browser extension was unpacked, or why it couldn't be.
    pub extension_dir: Result<PathBuf, String>,
    /// Browser picked on the extension setup page.
    pub setup_browser: crate::settings::Browser,
    /// Login item state, read from the OS when the settings open.
    pub autostart: Option<bool>,
    /// Downloads from the browser waiting for the new-download window.
    pub inbox: Inbox,
    /// The new-download window, while it is open.
    pub capture: Option<CaptureWindow>,
    pub queue_dialog: Option<QueueDialog>,
    /// The custom-category editor, opened from the Categories settings.
    pub category_dialog: Option<crate::categories::CategoryDialog>,
    /// The "find files on a web page" window.
    pub grab_dialog: Option<crate::grab::GrabDialog>,
    pub media_dialog: Option<crate::media::MediaDialog>,
    /// ZIPs, carrying on, repairs, the phone and other computers.
    pub extras: crate::extras::Extras,
    pub tools: crate::toolbox::ToolsState,
    /// Results of "Send test" in the notification settings.
    pub notify_tests: crate::push::TestResults,
    /// The speed explanation last shown per download and since when, so it holds still for a few seconds.
    pub insight_memo: std::cell::RefCell<HashMap<DownloadId, (std::time::Instant, downweave_core::Insight)>>,
    /// Queue whose deletion is being confirmed.
    pub delete_queue: Option<QueueId>,
    /// "Keep running?" prompt after the close button; holds "remember my choice".
    pub close_prompt: Option<bool>,
    /// The window is closing for real (not minimising to the background).
    quitting: bool,
    /// The main window is hidden in the tray (not just minimised).
    hidden: bool,
    /// Another program (e.g. the installer) asked Downweave to quit.
    quit_requested: Arc<AtomicBool>,
    /// Another launch of Downweave asked for the window.
    pub show_requested: Arc<AtomicBool>,
    /// Minimise on the first frame (`--background`).
    start_minimized: bool,
    /// The window is cloaked (Windows) until it has been put away, so a login
    /// start never shows even the first frame eframe insists on presenting.
    cloaked: Option<windows_hwnd::Hwnd>,
    /// The header is the title bar (the system one is hidden); fixed at start-up.
    pub(crate) custom_frame: bool,
    had_work: bool,
    /// The window has been checked against the screen's work area.
    fitted: bool,
    /// The window was just brought up: its screen may be gone since it was put away.
    maybe_lost: bool,
    window_state: crate::window_state::WindowState,
    /// The appearance currently applied, to notice changes (e.g. OS theme).
    applied_look: Option<(Palette, f32)>,
    /// The zoom last seen, to notice Ctrl + and Ctrl −.
    seen_zoom: f32,
    last_status: HashMap<DownloadId, Status>,
    clipboard: Option<arboard::Clipboard>,
    clipboard_last: Option<String>,
    clipboard_checked: Instant,
    /// Windows' clipboard change counter at the last look (reading is skipped while it stands still).
    clipboard_seq: Option<u32>,
    /// The tray / menu-bar icon (Windows and macOS).
    tray: Option<crate::tray::Tray>,
    tray_updated: Instant,
    /// The page on screen and since when, for its fade.
    page_shown: (Page, Instant),
}

impl DownweaveApp {
    pub fn new(cc: &eframe::CreationContext<'_>, runtime: Runtime, engine: Engine, launch: crate::Launch) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let custom_frame = !engine.config().system_title_bar;
        if custom_frame {
            windows_hwnd::round_corners(cc);
        }
        let show_requested = Arc::new(AtomicBool::new(false));
        {
            let (flag, ctx) = (show_requested.clone(), cc.egui_ctx.clone());
            engine.set_show_handler(move || {
                flag.store(true, Ordering::SeqCst);
                ctx.request_repaint();
            });
        }
        let quit_requested = Arc::new(AtomicBool::new(false));
        {
            let (flag, ctx) = (quit_requested.clone(), cc.egui_ctx.clone());
            engine.set_quit_handler(move || {
                flag.store(true, Ordering::SeqCst);
                ctx.request_repaint();
            });
        }
        let inbox = Inbox::default();
        {
            let (inbox, ctx) = (inbox.clone(), cc.egui_ctx.clone());
            engine.set_capture_handler(move |batch| {
                inbox.lock_ok().push_back(batch);
                ctx.request_repaint();
            });
        }
        {
            // Wake up as soon as a download is added or changes state, also in
            // the tray, where the app otherwise only looks every few seconds:
            // its progress window must not wait for that.
            let (mut events, ctx) = (engine.subscribe(), cc.egui_ctx.clone());
            runtime.spawn(async move {
                use tokio::sync::broadcast::error::RecvError;
                while !matches!(events.recv().await, Err(RecvError::Closed)) {
                    ctx.request_repaint();
                }
            });
        }
        // Links on the command line ("Open with Downweave") go through the same window.
        let mut launched = Vec::new();
        if !launch.urls.is_empty() {
            let captures = launch.urls.iter().map(|url| Capture { url: url.clone(), ..Default::default() }).collect();
            launched =
                engine.capture_many(captures).map(|r| r.into_iter().map(|(id, _)| id).collect()).unwrap_or_default();
        }
        // Keep the unpacked extension in step with this version of the app.
        let extension_dir = match engine.data_dir() {
            Some(dir) => downweave_core::extension::unpack(&dir).map_err(|e| e.to_string()),
            None => Err("Downweave runs without a data folder".to_owned()),
        };
        // Only the user's own copy takes over from an earlier version, not a
        // portable one or one on a separate data folder.
        if engine.data_dir().is_some_and(|dir| downweave_core::EngineOptions::is_user_data_dir(&dir)) {
            downweave_core::extension::refresh_legacy_copy();
            crate::autostart::adopt_legacy();
        }
        let welcome = (engine.first_run() && !launch.background).then(|| Welcome::new(&engine.config()));
        let config = engine.config();
        let palette = Palette::new(config.theme, config.accent, system_dark(&cc.egui_ctx));
        let snap = engine.snapshot();
        // Links from the command line count as new, so they get a progress window like browser ones.
        let last_status =
            snap.downloads.iter().filter(|d| !launched.contains(&d.id)).map(|d| (d.id, d.status)).collect();
        let mut clipboard = arboard::Clipboard::new().ok();
        // Ignore whatever was on the clipboard before Downweave started.
        let clipboard_last = clipboard.as_mut().and_then(|c| c.get_text().ok());
        let mut app = Self {
            runtime,
            engine,
            tally: Tally::new(&snap.downloads),
            snap: std::rc::Rc::new(snap),
            snap_gen: 0,
            snap_taken: Instant::now(),
            rows_cache: std::cell::RefCell::new(None),
            cfg: config.clone(),
            palette,
            page: Page::Overview,
            history: Default::default(),
            filter: ListFilter::All,
            selection_scope: (ListFilter::All, String::new()),
            search: String::new(),
            focus_search: false,
            selection: BTreeSet::new(),
            anchor: None,
            cursor: None,
            scroll_to: None,
            table_view: (0.0, 0.0),
            table: TableState { sort: SortKey::Queue, ascending: true },
            show_details: true,
            sidebar_pref: None,
            add: None,
            confirm: None,
            restart: None,
            refresh: None,
            properties: None,
            settings_draft: None,
            language: Default::default(),
            checklist_open: false,
            setup_noted: (false, false),
            assist: Default::default(),
            settings_base: None,
            settings_last_attempt: None,
            settings_auto_error: None,
            settings_tab: crate::settings::Tab::General,
            settings_search: String::new(),
            settings_index: None,
            settings_undo: None,
            updates: Default::default(),
            palette_box: None,
            cap_hit: false,
            batch: Default::default(),
            hold_told: false,
            message_log: Default::default(),
            messages_open: false,
            limit_dialog: None,
            help_open: None,
            toasts: Vec::new(),
            renewals: Default::default(),
            pending_removal: None,
            hidden_gen: 0,
            progress: Vec::new(),
            progress_details: false,
            shortcuts_open: false,
            hashes: HashMap::new(),
            after_all: AfterAll::Nothing,
            power_countdown: None,
            welcome,
            extension_dir,
            setup_browser: crate::settings::Browser::Chrome,
            autostart: None,
            inbox,
            capture: None,
            queue_dialog: None,
            category_dialog: None,
            grab_dialog: None,
            extras: Default::default(),
            media_dialog: None,
            tools: Default::default(),
            notify_tests: Default::default(),
            insight_memo: Default::default(),
            delete_queue: None,
            close_prompt: None,
            quitting: false,
            hidden: false,
            quit_requested,
            show_requested,
            start_minimized: launch.background,
            cloaked: launch.background.then(|| windows_hwnd::cloak(cc)).flatten(),
            custom_frame,
            had_work: false,
            fitted: false,
            maybe_lost: false,
            window_state: crate::window_state::WindowState::new(cc.storage),
            applied_look: None,
            seen_zoom: 1.0,
            last_status,
            clipboard,
            clipboard_last,
            clipboard_checked: Instant::now(),
            clipboard_seq: clipboard_sequence(),
            tray: crate::tray::Tray::new(&cc.egui_ctx, crate::ICON_RGBA.to_vec(), 128),
            tray_updated: Instant::now(),
            page_shown: (Page::Overview, Instant::now()),
        };
        app.apply_appearance(&cc.egui_ctx);
        app.restore_view(&cc.egui_ctx);
        if launch.setup_extension {
            app.welcome = None;
            app.open_settings(crate::settings::Tab::Browser);
        }
        app
    }

    /// Ctrl + and Ctrl − zoom inside egui: keeps that size for the next start.
    fn keep_zoom(&mut self, ctx: &egui::Context) {
        let zoom = ctx.zoom_factor();
        if zoom == self.seen_zoom {
            return;
        }
        self.seen_zoom = zoom;
        let mut config = self.engine.config();
        if (zoom - config.ui_scale).abs() < 0.001 {
            return;
        }
        config.ui_scale = (zoom * 100.0).round() / 100.0;
        let saved = self.engine.update_config(config);
        self.report(saved);
        // Outside the range the settings allow, the size goes back to the nearest one.
        let scale = self.engine.config().ui_scale;
        ctx.set_zoom_factor(scale);
        self.applied_look = self.applied_look.map(|(p, _)| (p, scale));
        if let Some(draft) = &mut self.settings_draft {
            draft.ui_scale = scale;
        }
        if let Some(base) = &mut self.settings_base {
            base.ui_scale = scale;
        }
    }

    /// Applies theme, accent and zoom from the settings. Cheap when nothing changed.
    pub fn apply_appearance(&mut self, ctx: &egui::Context) {
        let config = self.engine.config();
        if self.language != config.language {
            self.language = config.language;
            crate::lang::set(config.language);
            // Its menu is made once, in one language.
            if self.tray.take().is_some() {
                self.tray = crate::tray::Tray::new(ctx, crate::ICON_RGBA.to_vec(), 128);
            }
        }
        let palette = Palette::new(config.theme, config.accent, system_dark(ctx));
        let scale = config.ui_scale;
        let unchanged =
            self.applied_look.is_some_and(|(p, s)| s == scale && p.accent == palette.accent && p.bg == palette.bg);
        if unchanged {
            return;
        }
        self.palette = palette;
        ctx.set_theme(if palette.dark { egui::Theme::Dark } else { egui::Theme::Light });
        palette.apply(ctx);
        ctx.set_zoom_factor(scale);
        self.applied_look = Some((palette, scale));
    }

    pub fn toast(&mut self, text: impl Into<String>, color: Color32) {
        let text = text.into();
        self.message_log.push_back((downweave_core::util::now_unix(), text.clone(), color));
        if self.message_log.len() > 100 {
            self.message_log.pop_front();
        }
        self.toasts.push(Toast { text, color, born: Instant::now() });
    }

    /// Opens a file or folder with the system's default program; says so when that fails.
    pub fn open_path(&mut self, path: &std::path::Path) {
        if let Err(e) = downweave_core::util::open_with_system(path) {
            let red = self.palette.red;
            self.toast(format!("Couldn't open it: {e}"), red);
        }
    }

    /// Shows a file in its folder; says so when that isn't possible.
    pub fn reveal(&mut self, path: &std::path::Path) {
        if let Err(e) = downweave_core::util::reveal_in_file_manager(path) {
            let red = self.palette.red;
            self.toast(format!("Couldn't open the folder: {e}"), red);
        }
    }

    pub fn report(&mut self, result: Result<(), downweave_core::Error>) {
        if let Err(e) = result {
            let red = self.palette.red;
            self.toast(crate::table::plain_error(&e.to_string()), red);
        }
    }

    /// Downloads matching the current filter and search, in display order.
    pub fn visible(&self) -> Vec<DownloadView> {
        self.visible_rows().iter().map(|&i| self.snap.downloads[i].clone()).collect()
    }

    /// [`Self::visible`] as positions in `snap.downloads`, without copying any
    /// download. Kept until the snapshot, filter, search or sort changes, so a
    /// list of thousands isn't filtered and sorted again every frame.
    pub fn visible_rows(&self) -> std::rc::Rc<Vec<usize>> {
        let key = RowsKey {
            snap: self.snap_gen,
            hidden: self.hidden_gen,
            filter: self.filter,
            search: self.search.clone(),
            sort: (self.table.sort, self.table.ascending),
        };
        if let Some((k, rows, _)) = &*self.rows_cache.borrow()
            && *k == key
        {
            return rows.clone();
        }
        let needle = self.search.to_lowercase();
        let all = &self.snap.downloads;
        let mut rows: Vec<usize> = (0..all.len())
            .filter(|&i| self.filter.matches(&all[i]))
            .filter(|&i| !self.pending_removal.as_ref().is_some_and(|p| p.ids.contains(&all[i].id)))
            .filter(|&i| {
                needle.is_empty()
                    || all[i].file_name.to_lowercase().contains(&needle)
                    || all[i].url.to_lowercase().contains(&needle)
            })
            .collect();
        self.table.sort(&mut rows, all);
        let rows = std::rc::Rc::new(rows);
        let total = RowsTotal {
            bytes: rows.iter().filter_map(|&i| all[i].total).sum(),
            active: rows.iter().filter(|&&i| all[i].status.is_active()).count(),
        };
        *self.rows_cache.borrow_mut() = Some((key, rows.clone(), total));
        rows
    }

    /// Size and running downloads of [`Self::visible_rows`].
    pub fn visible_total(&self) -> RowsTotal {
        self.visible_rows();
        self.rows_cache.borrow().as_ref().map(|c| c.2).unwrap_or_default()
    }

    /// Moves the keyboard cursor through the visible rows; with Shift the
    /// selection stretches from the anchor, otherwise it follows the cursor.
    fn move_cursor(&mut self, step: isize, extend: bool) {
        let rows = self.visible_rows();
        if rows.is_empty() {
            return;
        }
        let ids: Vec<DownloadId> = rows.iter().map(|&i| self.snap.downloads[i].id).collect();
        let from = self.cursor.or(self.anchor).and_then(|c| ids.iter().position(|&id| id == c));
        let to = match from {
            Some(at) => (at as isize + step).clamp(0, ids.len() as isize - 1) as usize,
            None if step < 0 => ids.len() - 1,
            None => 0,
        };
        let id = ids[to];
        if extend && let Some(anchor) = self.anchor.and_then(|a| ids.iter().position(|&x| x == a)) {
            let (lo, hi) = (anchor.min(to), anchor.max(to));
            self.selection = ids[lo..=hi].iter().copied().collect();
        } else {
            self.selection = [id].into();
            self.anchor = Some(id);
        }
        self.cursor = Some(id);
        self.scroll_to = Some(id);
    }

    pub fn selected_views(&self) -> Vec<&DownloadView> {
        self.snap.downloads.iter().filter(|d| self.selection.contains(&d.id)).collect()
    }

    pub fn single_selected(&self) -> Option<DownloadView> {
        match self.selection.len() {
            1 => self.snap.downloads.iter().find(|d| self.selection.contains(&d.id)).cloned(),
            _ => None,
        }
    }

    pub fn open_add(&mut self, urls: Option<String>) {
        let mut dialog = AddDialog::new(&self.engine.config());
        if let ListFilter::Queue(q) = self.filter {
            dialog.queue = q;
        }
        if let Some(text) = urls {
            dialog.urls = text.trim().to_owned();
        }
        self.add = Some(dialog);
    }

    /// The Add window, explaining how to write a numbered series of links.
    pub fn open_series(&mut self) {
        self.open_add(None);
        if let Some(add) = &mut self.add {
            add.series = true;
        }
    }

    pub fn open_refresh(&mut self, d: &DownloadView) {
        // A video found through yt-dlp: yt-dlp fetches the fresh link itself, so
        // there is no need to find the video in the browser again.
        if d.options.media.is_some() {
            let (engine, id) = (self.engine.clone(), d.id);
            let outcome = std::sync::Arc::clone(&self.renewals);
            let dim = self.palette.text_dim;
            self.toast("Asking yt-dlp for a fresh link…", dim);
            self.runtime.spawn(async move {
                let r = engine.renew_media_link(id).await.map_err(|e| e.to_string());
                outcome.lock_ok().push(r);
            });
            return;
        }
        self.refresh = Some(RefreshDialog::new(d));
    }

    pub fn open_properties(&mut self, d: &DownloadView) {
        self.properties = Some(PropertiesDialog::new(d, &self.engine.config()));
    }

    /// Whether answers from yt-dlp are still to be reported.
    fn renewing(renewals: &std::sync::Arc<std::sync::Mutex<Vec<Result<(), String>>>>) -> bool {
        std::sync::Arc::strong_count(renewals) > 1
    }

    /// Closes the window for real: no "keep running" prompt.
    pub fn quit(&mut self, ctx: &egui::Context) {
        self.commit_removal();
        self.leave_settings(ctx);
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// The queue the toolbar's start and stop buttons act on, when one is shown.
    fn shown_queue(&self) -> Option<QueueId> {
        match self.filter {
            ListFilter::Queue(q) if self.page == Page::Downloads => Some(q),
            _ => None,
        }
    }

    /// Adds every http(s) link from text files dropped onto the window.
    fn dropped_files(&mut self, ctx: &egui::Context) {
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        if files.is_empty() {
            return;
        }
        let mut links = Vec::new();
        for file in files {
            if file.path().extension().is_some_and(|e| e.eq_ignore_ascii_case(downweave_core::CARRY_EXTENSION)) {
                return self.open_carried(file.path());
            }
            // Big files are not link lists; don't read a dropped video into memory.
            if std::fs::metadata(file.path()).is_ok_and(|m| m.len() > 16 * 1024 * 1024) {
                continue;
            }
            let text = file.bytes().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            // An internet shortcut (.url) holds its address as "URL=https://…".
            let text = text.replace("\nURL=", "\n");
            links.extend(
                downweave_core::util::split_links(&text)
                    .into_iter()
                    .filter(|t| ["http://", "https://", "ftp://", "magnet:"].iter().any(|s| t.starts_with(s))),
            );
        }
        if links.is_empty() {
            let yellow = self.palette.yellow;
            self.toast("There are no links in the dropped file", yellow);
        } else {
            self.open_add(Some(links.join("\n")));
        }
    }

    pub fn open_settings(&mut self, tab: crate::settings::Tab) {
        self.settings_base = Some(self.engine.config());
        self.settings_draft = self.settings_base.clone();
        self.settings_last_attempt = None;
        self.settings_auto_error = None;
        self.autostart = Some(crate::autostart::is_enabled());
        self.settings_tab = tab;
        self.settings_search.clear();
        self.settings_undo = None;
        self.page = Page::Settings;
    }

    // ---- actions on the selection -------------------------------------------------

    pub fn resume_selected(&mut self) {
        let ids: Vec<_> = self.selected_views().iter().filter(|d| d.status.can_resume()).map(|d| d.id).collect();
        for id in ids {
            let r = self.engine.resume(id);
            self.report(r);
        }
    }

    pub fn pause_selected(&mut self) {
        let views: Vec<_> = self.selected_views().into_iter().filter(|d| d.status.can_pause()).cloned().collect();
        for d in views {
            self.pause_one(&d);
        }
    }

    /// Pauses a download, and says so when the site won't let it continue later.
    pub fn pause_one(&mut self, d: &DownloadView) {
        let starts_over = d.status == Status::Downloading && !d.resumable && d.downloaded > 0;
        let r = self.engine.pause(d.id);
        if r.is_ok() && starts_over {
            let yellow = self.palette.yellow;
            self.toast("Paused. This site doesn't allow continuing, so it will start from the beginning.", yellow);
        }
        self.report(r);
    }

    /// Restarting throws data away, so it is confirmed when there is any.
    pub fn restart_selected(&mut self) {
        let views: Vec<DownloadView> = self.selected_views().into_iter().cloned().collect();
        if views.is_empty() {
            return;
        }
        if views.iter().all(|d| d.downloaded == 0 || d.status == Status::Completed && !d.path.exists()) {
            for d in &views {
                let r = self.engine.restart(d.id);
                self.report(r);
            }
        } else {
            self.restart = Some(ConfirmRestart::new(&views));
        }
    }

    pub fn remove_selected(&mut self, delete_files: bool) {
        let views: Vec<DownloadView> = self.selected_views().into_iter().cloned().collect();
        if views.is_empty() {
            return;
        }
        // Nothing is lost by removing idle downloads (partial data stays), so skip the
        // question and offer Undo instead. Running ones and file deletion still ask.
        if !delete_files && views.iter().all(|d| !d.status.is_active() && d.retry_in.is_none()) {
            self.commit_removal();
            for d in &views {
                self.selection.remove(&d.id);
            }
            self.pending_removal =
                Some(PendingRemoval { ids: views.iter().map(|d| d.id).collect(), since: Instant::now() });
            self.hidden_gen += 1;
        } else {
            self.confirm = Some(ConfirmRemove::new(&views, delete_files));
        }
    }

    /// Takes the finished downloads off the list; their files stay, and Undo brings them back.
    pub fn clear_completed(&mut self) {
        self.commit_removal();
        let ids: Vec<DownloadId> =
            self.snap.downloads.iter().filter(|d| d.status == Status::Completed).map(|d| d.id).collect();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            self.selection.remove(id);
        }
        self.pending_removal = Some(PendingRemoval { ids, since: Instant::now() });
        self.hidden_gen += 1;
    }

    /// Another filter or search drops the selected rows it doesn't show, so that
    /// Remove and the like never act on something out of sight.
    fn trim_selection(&mut self) {
        if self.selection_scope.0 == self.filter && self.selection_scope.1 == self.search {
            return;
        }
        self.selection_scope = (self.filter, self.search.clone());
        let rows = self.visible_rows();
        let shown: BTreeSet<DownloadId> = rows.iter().map(|&i| self.snap.downloads[i].id).collect();
        // One that was only just added isn't in the snapshot yet; it stays selected.
        let listed: BTreeSet<DownloadId> = self.snap.downloads.iter().map(|d| d.id).collect();
        self.selection.retain(|id| shown.contains(id) || !listed.contains(id));
    }

    /// Remembers the open page and the sort order for the next start.
    fn remember_view(&self, ctx: &egui::Context) {
        let view = (self.page as u8, self.table.sort as u8, self.table.ascending);
        ctx.data_mut(|d| {
            let id = egui::Id::unique("downweave-view");
            if d.get_persisted::<(u8, u8, bool)>(id) != Some(view) {
                d.insert_persisted(id, view);
            }
        });
    }

    /// Goes back to the page and sort order of the last session.
    fn restore_view(&mut self, ctx: &egui::Context) {
        let Some((page, sort, ascending)) =
            ctx.data_mut(|d| d.get_persisted::<(u8, u8, bool)>(egui::Id::unique("downweave-view")))
        else {
            return;
        };
        // Settings and Tools are visited for a reason, not lived in: start on the overview instead.
        if let Some(p) = [Page::Downloads, Page::History, Page::Stats].into_iter().find(|&p| p as u8 == page) {
            self.page = p;
        }
        if let Some(key) = SortKey::ALL.into_iter().find(|&k| k as u8 == sort) {
            self.table = TableState { sort: key, ascending };
        }
    }

    /// Really removes what [`Self::remove_selected`] hid.
    pub fn commit_removal(&mut self) {
        if let Some(p) = self.pending_removal.take() {
            for id in p.ids {
                let r = self.engine.remove(id, false);
                self.report(r);
            }
            self.engine.save_now();
            self.hidden_gen += 1;
        }
    }

    pub fn import_links(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("Text", &["txt", "lst", "csv"]).pick_file() else {
            return;
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let csv = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("csv"));
                let links = match downweave_core::util::import_links(&text, csv) {
                    Ok(links) => links,
                    Err(error) => {
                        self.toast(error, self.palette.red);
                        return;
                    }
                };
                if links.is_empty() {
                    let yellow = self.palette.yellow;
                    self.toast("There are no links in that file", yellow);
                } else {
                    self.open_add(Some(links.join("\n")));
                }
            }
            Err(e) => {
                let red = self.palette.red;
                self.toast(format!("Could not read the file: {e}"), red);
            }
        }
    }

    /// Writes the links of the selection (or of the current view) to a text file.
    pub fn export_links(&mut self) {
        let rows: Vec<DownloadView> = if self.selection.is_empty() {
            self.visible()
        } else {
            self.selected_views().into_iter().cloned().collect()
        };
        if rows.is_empty() {
            return;
        }
        let Some(path) = rfd::FileDialog::new().set_file_name("downweave-links.txt").save_file() else { return };
        let text: String = rows.iter().map(|d| format!("{}\n", d.url)).collect();
        match std::fs::write(&path, text) {
            Ok(()) => {
                let green = self.palette.green;
                self.toast(format!("Exported {} links", rows.len()), green);
            }
            Err(e) => {
                let red = self.palette.red;
                self.toast(format!("Could not write the file: {e}"), red);
            }
        }
    }

    fn track_transitions(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        // Downloads that appeared since the last look and are about to run.
        let mut new_running = Vec::new();
        let (mut finished_names, mut failed_names) = (Vec::new(), Vec::new());
        let mut finished_path = None;
        let completion_dialog = self.cfg.completion_dialog;
        // Finished downloads to show in their own "Download complete" window.
        let mut announce = Vec::new();
        let mut changed = Vec::new();
        for d in &self.snap.downloads {
            let prev = self.last_status.insert(d.id, d.status);
            if prev != Some(d.status) {
                // The file appears (finished), moves or goes away with a state
                // change: what was remembered about it is out of date.
                crate::table::forget_file(&d.path);
            }
            // A small file can be done, or a bad link have failed, before the
            // first look: it still gets its window, which then says "Download
            // complete" or what went wrong.
            let just_added = d.added_at + 15 >= downweave_core::util::now_unix();
            if prev.is_none()
                && (matches!(d.status, Status::Queued | Status::Connecting | Status::Downloading | Status::Verifying)
                    || (d.status.is_finished() && just_added))
            {
                new_running.push(d.id);
            }
            if prev.is_some_and(|p| p != d.status) {
                changed.push(d.clone());
                match d.status {
                    Status::Completed => {
                        finished_names.push(d.file_name.clone());
                        finished_path = Some(d.path.clone());
                        if completion_dialog {
                            announce.push(d.id);
                        } else {
                            events
                                .push((format!("Finished: {}", widgets::brief_name(&d.file_name)), self.palette.green));
                        }
                    }
                    Status::Failed => {
                        let why = d.error.as_deref().map_or_else(String::new, crate::table::plain_error);
                        let name = widgets::brief_name(&d.file_name);
                        let text = if why.is_empty() { name } else { format!("{name}: {why}") };
                        events.push((format!("Failed \u{2013} {text}"), self.palette.red));
                        failed_names.push(text);
                    }
                    _ => {}
                }
            }
        }
        // Like IDM: a download started on its own gets a progress window; a
        // batch doesn't get dozens. Two browser downloads arriving within the
        // same look still get one each.
        if self.cfg.progress_window && new_running.len() <= PROGRESS_WINDOWS_AT_ONCE {
            for id in new_running {
                self.open_progress(id);
            }
        }
        for id in announce {
            self.announce_completion(id);
        }
        for d in &changed {
            self.assist_changed(d);
        }
        self.assist_tick();
        let finished = !finished_names.is_empty();
        let in_background = !in_sight(ctx);
        if self.cfg.notifications
            && in_background
            && let Some((summary, body)) = crate::notify::describe(&finished_names, &failed_names)
        {
            // Buttons only make sense for one file.
            let file = finished_path.filter(|_| finished_names.len() == 1 && failed_names.is_empty());
            crate::notify::show(summary, body, file, self.show_requested.clone(), ctx.clone());
        }
        // One lookup set per frame: checking each id against the whole list was
        // quadratic and showed up with thousands of downloads.
        if self.last_status.len() != self.snap.downloads.len() || !self.selection.is_empty() {
            let ids: std::collections::HashSet<DownloadId> = self.snap.downloads.iter().map(|d| d.id).collect();
            self.last_status.retain(|id, _| ids.contains(id));
            self.selection.retain(|id| ids.contains(id));
        }
        for (text, color) in events {
            self.toast(text, color);
        }
        if finished && in_background && self.cfg.completion_sound {
            crate::notify::beep();
        }
        if finished && !ctx.input(|i| i.focused) {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
    }

    /// Starts the "when all done" countdown once the queue has drained.
    fn watch_queue_end(&mut self) {
        if self.after_all == AfterAll::Nothing {
            self.had_work = false;
            self.hold_told = false;
            self.batch.clear();
            self.power_countdown = None;
            return;
        }
        let mut busy = false;
        for d in &self.snap.downloads {
            // One that failed but tries again later is still to be done.
            if d.status.is_active() || d.status == Status::Queued || d.retry_in.is_some() {
                busy = true;
                self.batch.insert(d.id);
            }
        }
        if busy {
            self.had_work = true;
            self.hold_told = false;
            self.power_countdown = None;
            return;
        }
        if !self.had_work || self.power_countdown.is_some() {
            return;
        }
        // Paused by hand or for a decision: not finished, so nothing is shut down.
        let paused = self.snap.downloads.iter().any(|d| d.status == Status::Paused && self.batch.contains(&d.id));
        if paused {
            if !self.hold_told {
                self.hold_told = true;
                let (text, yellow) = (
                    format!("\u{201c}{}\u{201d} waits: a download is paused", self.after_all.label()),
                    self.palette.yellow,
                );
                self.toast(text, yellow);
            }
            return;
        }
        self.power_countdown = Some(Instant::now());
    }

    pub fn run_after_all(&mut self, ctx: &egui::Context) {
        let action = self.after_all;
        self.after_all = AfterAll::Nothing;
        self.power_countdown = None;
        self.had_work = false;
        self.batch.clear();
        let result = match action {
            AfterAll::Nothing => Ok(()),
            AfterAll::Quit => {
                self.quit(ctx);
                Ok(())
            }
            AfterAll::Sleep => downweave_core::util::power(PowerAction::Sleep),
            AfterAll::Shutdown => {
                let r = downweave_core::util::power(PowerAction::Shutdown);
                self.quit(ctx);
                r
            }
        };
        if let Err(e) = result {
            let red = self.palette.red;
            self.toast(format!("Could not {}: {e}", action.label().to_lowercase()), red);
        }
    }

    /// IDM-style clipboard monitoring: copying a file link offers to download it.
    /// Runs every pass, also while the window is minimised. In the background the
    /// offer comes in a small window that doesn't take the keyboard.
    fn watch_clipboard(&mut self, ctx: &egui::Context) {
        if self.clipboard_checked.elapsed() < Duration::from_millis(900) || self.add.is_some() {
            return;
        }
        self.clipboard_checked = Instant::now();
        if !self.cfg.clipboard_monitor {
            return;
        }
        // Opening the clipboard on every look disturbs other programs; Windows says whether it changed.
        let seq = clipboard_sequence();
        if seq.is_some() && seq == self.clipboard_seq {
            return;
        }
        self.clipboard_seq = seq;
        let Some(text) = self.clipboard.as_mut().and_then(|c| c.get_text().ok()) else { return };
        if self.clipboard_last.as_deref() == Some(text.as_str()) {
            return;
        }
        self.clipboard_last = Some(text.clone());
        let candidate = text.trim();
        if looks_like_file_link(candidate, &self.cfg) && !self.snap.downloads.iter().any(|d| d.url == candidate) {
            if !ctx.input(|i| i.focused) && self.capture.is_none() {
                // Offer it in the small new-download window and leave the main window where it is.
                self.inbox.lock_ok().push_back(vec![downweave_core::NewDownload::new(candidate)]);
                ctx.request_repaint();
            } else {
                self.open_add(Some(candidate.to_owned()));
            }
        }
    }

    fn any_dialog(&self) -> bool {
        self.add.is_some()
            || self.confirm.is_some()
            || self.restart.is_some()
            || self.refresh.is_some()
            || self.properties.is_some()
            || self.power_countdown.is_some()
            || self.queue_dialog.is_some()
            || self.category_dialog.is_some()
            || self.delete_queue.is_some()
            || self.close_prompt.is_some()
            || self.capture.is_some()
            || self.media_dialog.is_some()
            || self.extras.open()
            || self.grab_dialog.is_some()
            || self.history.confirm_clear
            || self.shortcuts_open
            || self.limit_dialog.is_some()
            || self.messages_open
            || self.help_open.is_some()
            || self.welcome.is_some()
            || self.palette_box.is_some()
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Q)) {
            self.quit(ctx);
            return;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::K)) {
            if self.palette_box.is_some() {
                self.palette_box = None;
            } else {
                self.open_palette();
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F1)) {
            self.shortcuts_open = !self.shortcuts_open;
        }
        if self.any_dialog() {
            return;
        }
        // A focused button is not typing: paste and the other shortcuts still work.
        let focused = ctx.memory(|m| m.focused());
        let typing = focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
        let keys = ctx.input(|i| {
            let paste = i.events.iter().find_map(|e| match e {
                egui::Event::Paste(text) => Some(text.clone()),
                _ => None,
            });
            let cmd = i.modifiers.command;
            Keys {
                new: cmd && i.key_pressed(egui::Key::N),
                find: cmd && i.key_pressed(egui::Key::F),
                import: cmd && i.key_pressed(egui::Key::O),
                settings: cmd && i.key_pressed(egui::Key::Comma),
                paste,
                space: focused.is_none() && i.key_pressed(egui::Key::Space),
                delete: i.key_pressed(egui::Key::Delete),
                shift: i.modifiers.shift,
                select_all: cmd && i.key_pressed(egui::Key::A),
                enter: focused.is_none() && i.key_pressed(egui::Key::Enter),
                properties: i.key_pressed(egui::Key::F2) || (i.modifiers.alt && i.key_pressed(egui::Key::Enter)),
                escape: i.key_pressed(egui::Key::Escape),
                step: if i.key_pressed(egui::Key::ArrowDown) {
                    1
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    -1
                } else if i.key_pressed(egui::Key::PageDown) {
                    10
                } else if i.key_pressed(egui::Key::PageUp) {
                    -10
                } else if i.key_pressed(egui::Key::End) {
                    isize::MAX / 2
                } else if i.key_pressed(egui::Key::Home) {
                    isize::MIN / 2
                } else {
                    0
                },
            }
        });
        if keys.new {
            self.open_add(None);
        }
        if keys.import {
            self.import_links();
        }
        if keys.settings {
            self.open_settings(crate::settings::Tab::General);
        }
        if keys.find {
            if self.page != Page::History {
                self.page = Page::Downloads;
            }
            self.focus_search = true;
        }
        if typing {
            return;
        }
        // Pasting a link works wherever you are.
        if let Some(text) = keys.paste {
            if crate::dialogs::has_links(&text) {
                self.open_add(Some(text));
            } else {
                let yellow = self.palette.yellow;
                self.toast("There is no link on the clipboard", yellow);
            }
        }
        if self.page != Page::Downloads {
            return;
        }
        if keys.escape {
            self.selection.clear();
        }
        if keys.step != 0 {
            self.move_cursor(keys.step, keys.shift);
        }
        if keys.select_all {
            self.selection = self.visible_rows().iter().map(|&i| self.snap.downloads[i].id).collect();
        }
        if keys.delete {
            self.remove_selected(keys.shift);
        }
        if keys.space {
            let any_running = self.selected_views().iter().any(|d| d.status.can_pause());
            if any_running { self.pause_selected() } else { self.resume_selected() }
        }
        if keys.properties {
            if let Some(d) = self.single_selected() {
                self.open_properties(&d);
            }
        } else if keys.enter
            && let Some(d) = self.single_selected()
        {
            if d.status == Status::Completed {
                self.open_path(&d.path);
            } else {
                self.open_progress(d.id);
            }
        }
    }

    // ---- frame ---------------------------------------------------------------------

    /// The header above the canvas: menus, search and the main actions. What to
    /// do with the selected downloads lives in the downloads page itself.
    fn toolbar(&mut self, ui: &mut Ui, compact: bool, collapsed: bool) {
        let p = self.palette;
        if self.custom_frame {
            crate::frame::drag_area(ui, ui.max_rect(), "header");
        }
        // Too narrow for four menu titles, the search box and the buttons: fold the menus.
        let fold_menus = ui.available_width() < 840.0;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let tip = if collapsed { "Expand sidebar" } else { "Collapse sidebar" };
            if widgets::icon_button(ui, Icon::Sidebar, tip, &p).clicked() {
                self.sidebar_pref = Some(!collapsed);
            }
            ui.add_space(2.0);
            let menus_end = ui
                .scope(|ui| {
                    // Menu titles read as quiet text until hovered.
                    let w = &mut ui.visuals_mut().widgets;
                    w.inactive.fg_stroke.color = p.text_dim;
                    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    w.hovered.weak_bg_fill = p.card_hover;
                    w.hovered.bg_stroke = Stroke::NONE;
                    w.open.weak_bg_fill = p.card_hover;
                    w.open.bg_stroke = Stroke::NONE;
                    ui.spacing_mut().button_padding = vec2(10.0, 6.0);
                    if fold_menus { self.menu_bar_compact(ui) } else { self.menu_bar(ui) }
                })
                .inner;

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.custom_frame && crate::frame::OWN_BUTTONS {
                    crate::frame::window_buttons(ui, &p);
                    ui.add_space(10.0);
                }
                ui.spacing_mut().item_spacing.x = 6.0;
                // The details panel only exists on the downloads page.
                if self.page == Page::Downloads
                    && widgets::icon_button(
                        ui,
                        Icon::PanelBottom,
                        if self.show_details { "Hide details" } else { "Show details" },
                        &p,
                    )
                    .clicked()
                {
                    self.show_details = !self.show_details;
                }
                let more = widgets::icon_button(ui, Icon::More, "More", &p);
                egui::Popup::menu(&more).show(|ui| self.more_menu(ui));
                ui.add_space(4.0);
                let add = if compact { "Add" } else { "Add download" };
                if widgets::button(ui, ButtonKind::Primary, Some(Icon::Plus), add, true, &p)
                    .tip("Add downloads (Ctrl+N)")
                    .clicked()
                {
                    self.open_add(None);
                }
                ui.add_space(6.0);
                // Whatever is left between the menus and the buttons, up to a comfortable width.
                let room = ui.available_rect_before_wrap().right() - menus_end - 16.0;
                if room < 120.0 {
                    // No room for the box: a button opens the command palette, which also finds downloads.
                    if widgets::button(ui, ButtonKind::Tool, Some(Icon::Search), "", true, &p)
                        .tip("Search (Ctrl+K)")
                        .clicked()
                    {
                        self.open_palette();
                    }
                } else {
                    let width = room.clamp(120.0, if compact { 240.0 } else { 320.0 });
                    self.search_box(ui, width);
                }
            });
        });
    }

    /// Start or stop everything in view: the shown queue, or all downloads.
    fn bulk_actions(&mut self, ui: &mut Ui, compact: bool) {
        let p = self.palette;
        let label = |s: &'static str| if compact { "" } else { s };
        if let Some(q) = self.shown_queue() {
            let name = self.engine.config().queue(q).name.clone();
            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Pause), label("Stop queue"), true, &p)
                .tip(format!("Pause every download of {name}"))
                .clicked()
            {
                self.engine.stop_queue(q);
            }
            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Play), label("Start queue"), true, &p)
                .tip(format!("Resume the paused and failed downloads of {name}"))
                .clicked()
            {
                self.engine.start_queue(q);
            }
        } else {
            // Offer only what would do something: nothing to pause while idle.
            let can_pause = self.tally.count(|s| s.is_active() || s == Status::Queued) > 0;
            let can_start = self.tally.count(|s| matches!(s, Status::Paused | Status::Failed)) > 0;
            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Pause), label("Pause all"), can_pause, &p)
                .tip("Pause everything")
                .clicked()
            {
                self.engine.pause_all();
            }
            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Play), label("Start all"), can_start, &p)
                .tip("Resume every paused or failed download")
                .clicked()
            {
                self.engine.resume_all();
            }
        }
    }

    /// What can be done with the selection; shown in place of the bulk actions
    /// while something is selected. Laid out right to left.
    pub(crate) fn selection_actions(&mut self, ui: &mut Ui, compact: bool) {
        let p = self.palette;
        let sel = self.selected_views();
        if sel.is_empty() {
            self.bulk_actions(ui, compact);
            return;
        }
        let can_resume = sel.iter().any(|d| d.status.can_resume());
        let can_pause = sel.iter().any(|d| d.status.can_pause());
        let can_refresh = sel.len() == 1 && sel[0].status != Status::Completed;
        let n = sel.len();
        let label = |s: &'static str| if compact { "" } else { s };
        if widgets::button(ui, ButtonKind::Tool, Some(Icon::Trash), label("Remove"), true, &p)
            .tip("Remove selected (Delete; Shift+Delete also deletes files)")
            .clicked()
        {
            self.remove_selected(false);
        }
        if can_refresh
            && widgets::button(ui, ButtonKind::Tool, Some(Icon::Link), label("Refresh link"), true, &p)
                .tip("The link expired? Capture a fresh one and continue where it stopped")
                .clicked()
            && let Some(d) = self.single_selected()
        {
            self.open_refresh(&d);
        }
        if widgets::button(ui, ButtonKind::Tool, Some(Icon::Retry), label("Start over"), true, &p)
            .tip("Download it again from the beginning")
            .clicked()
        {
            self.restart_selected();
        }
        if can_pause
            && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Pause), "Pause", true, &p)
                .tip("Pause selected (Space)")
                .clicked()
        {
            self.pause_selected();
        }
        if can_resume
            && widgets::button(ui, ButtonKind::Ghost, Some(Icon::Play), "Resume", true, &p)
                .tip("Resume selected (Space)")
                .clicked()
        {
            self.resume_selected();
        }
        // Room for the count, or none at all: it would run into the page title.
        if ui.available_width() < 90.0 {
            return;
        }
        ui.add_space(4.0);
        let r = ui
            .add(
                egui::Label::new(RichText::new(format!("{n} selected")).size(theme::size::SM).color(p.text_dim))
                    .extend()
                    .sense(Sense::click()),
            )
            .tip("Clear the selection (Esc)")
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.clicked() {
            self.selection.clear();
        }
    }

    fn search_box(&mut self, ui: &mut Ui, width: f32) {
        let p = self.palette;
        // Too narrow for the "Ctrl K" key cap: leave it out rather than draw over the text.
        let roomy = width >= 200.0;
        let r = ui
            .add_sized(
                vec2(width, theme::CONTROL_H),
                widgets::input(&mut self.search).hint("Search downloads").margin(Margin {
                    left: 34,
                    right: if roomy { 54 } else { 10 },
                    top: 5,
                    bottom: 5,
                }),
            )
            .tip("Search names and links (Ctrl+F). Ctrl+K finds any page, setting or action.");
        let focused = r.has_focus();
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(r.rect.left_center() + vec2(18.0, 0.0), vec2(15.0, 15.0)),
            Icon::Search,
            if focused { p.accent } else { p.text_dim },
        );
        if roomy && !r.has_focus() && self.search.is_empty() {
            // Keyboard hint, like a key cap.
            let galley = ui.painter().lay("Ctrl F".to_owned(), FontId::proportional(11.0), p.text_dim);
            let key = egui::Rect::from_min_size(
                egui::pos2(r.rect.right() - galley.size().x - 20.0, r.rect.center().y - 10.0),
                vec2(galley.size().x + 12.0, 20.0),
            );
            ui.painter().rect(
                key,
                CornerRadius::same(theme::radius::XS),
                p.card_hover,
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Inside,
            );
            ui.painter().galley(key.center() - galley.size() / 2.0, galley, p.text_dim);
        }
        if self.focus_search {
            r.request_focus();
            self.focus_search = false;
        }
        if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.search.clear();
            r.surrender_focus();
        }
    }

    fn more_menu(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if menu_item(ui, &p, Icon::Layers, "Numbered series of files…", true) {
            self.open_series();
            ui.close();
        }
        if menu_item(ui, &p, Icon::Import, "Import links from file…  Ctrl+O", true) {
            self.import_links();
            ui.close();
        }
        let n = if self.selection.is_empty() { self.visible_rows().len() } else { self.selection.len() };
        if menu_item(ui, &p, Icon::Export, &format!("Export {n} links…"), n > 0) {
            self.export_links();
            ui.close();
        }
        ui.separator();
        let done = self.tally.count(|s| s == Status::Completed);
        if menu_item(ui, &p, Icon::Checks, &format!("Clear {done} completed from the list"), done > 0) {
            self.clear_completed();
            ui.close();
        }
        if menu_item(ui, &p, Icon::Queue, "New queue…", true) {
            self.open_queue_dialog(None);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Calendar, "Queues & schedule…", true) {
            self.open_settings(crate::settings::Tab::Scheduler);
            ui.close();
        }
        ui.separator();
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            ui.label(RichText::new("When all downloads finish").size(12.0).color(p.text_dim));
        });
        for action in AfterAll::ALL {
            if menu_row(ui, &p, None, action.label(), true, self.after_all == action) {
                self.after_all = action;
                ui.close();
            }
        }
        ui.separator();
        if menu_item(ui, &p, Icon::Gear, "Settings  Ctrl+,", true) {
            self.open_settings(crate::settings::Tab::General);
            ui.close();
        }
        if menu_item(ui, &p, Icon::Power, "Quit Downweave  Ctrl+Q", true) {
            self.quit(ui.ctx());
            ui.close();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, collapsed: bool) {
        let p = self.palette;
        // Same height as the header, so the brand lines up with it.
        let (brand, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        if self.custom_frame {
            crate::frame::drag_area(ui, brand.expand2(vec2(10.0, 0.0)), "brand");
        }
        // The macOS traffic lights sit at the top left, over this row.
        let lights = if self.custom_frame { crate::frame::TRAFFIC_LIGHTS_W } else { 0.0 };
        ui.scope_builder(egui::UiBuilder::new().max_rect(brand), |ui| {
            ui.horizontal_centered(|ui| {
                if collapsed && lights > 0.0 {
                    return;
                }
                if collapsed {
                    ui.add_space((ui.available_width() - 28.0) / 2.0 - 4.0);
                } else {
                    ui.add_space(6.0 + lights);
                }
                widgets::logo(ui, 24.0);
                if !collapsed {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Downweave").size(theme::size::LG).family(theme::semi()).color(p.text));
                }
            });
        });
        ui.add_space(4.0);

        // The lists scroll when the window is short; Tools, Statistics and
        // Settings stay pinned. Each nav entry is 30 points plus item spacing.
        let entry_h = 30.0 + ui.spacing().item_spacing.y;
        let list_h = (ui.available_height() - 3.0 * entry_h - 8.0).max(60.0);
        ui.allocate_ui(vec2(ui.available_width(), list_h), |ui| {
            egui::ScrollArea::vertical().id_salt("nav-scroll").auto_shrink([false, false]).show(ui, |ui| {
                // Keep clear of the scroll bar, which floats over the right edge.
                ui.set_max_width(ui.available_width() - 8.0);
                if nav_item(ui, Icon::Gauge, None, "Overview", 0, self.page == Page::Overview, collapsed, &p).clicked()
                {
                    self.page = Page::Overview;
                }
                if nav_item(ui, Icon::History, None, "History", 0, self.page == Page::History, collapsed, &p).clicked()
                {
                    self.page = Page::History;
                }
                ui.add_space(6.0);
                let open = collapsed || widgets::section(ui, "Downloads", &p);
                if !collapsed {
                    ui.add_space(2.0);
                }
                let items = [
                    (Icon::Inbox, "All", ListFilter::All),
                    (Icon::Download, "Downloading", ListFilter::Active),
                    (Icon::Clock, "Not running", ListFilter::Waiting),
                    (Icon::CheckCircle, "Completed", ListFilter::Completed),
                    (Icon::Alert, "Failed", ListFilter::Failed),
                ];
                for (icon, label, filter) in items.into_iter().filter(|_| open) {
                    let selected = self.page == Page::Downloads && self.filter == filter;
                    if nav_item(ui, icon, None, label, self.tally.listed(filter), selected, collapsed, &p).clicked() {
                        self.page = Page::Downloads;
                        self.filter = filter;
                    }
                }
                ui.add_space(6.0);
                self.sidebar_queues(ui, collapsed);
                ui.add_space(6.0);
                let open = collapsed || widgets::section(ui, "Categories", &p);
                if !collapsed {
                    ui.add_space(2.0);
                }
                for c in self.cfg.categories().into_iter().filter(|_| open) {
                    let filter = ListFilter::Category(c);
                    let selected = self.page == Page::Downloads && self.filter == filter;
                    if nav_item(
                        ui,
                        Icon::for_category(c),
                        None,
                        &self.cfg.category_label(c),
                        self.tally.listed(filter),
                        selected,
                        collapsed,
                        &p,
                    )
                    .clicked()
                    {
                        self.page = Page::Downloads;
                        self.filter = filter;
                    }
                }
            });
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            // Same width as the scrolling list above, so every highlight lines up.
            ui.set_max_width(ui.available_width() - 8.0);
            if nav_item(ui, Icon::Gear, None, "Settings", 0, self.page == Page::Settings, collapsed, &p).clicked() {
                self.open_settings(self.settings_tab);
            }
            if nav_item(ui, Icon::Chart, None, "Statistics", 0, self.page == Page::Stats, collapsed, &p).clicked() {
                self.page = Page::Stats;
            }
            if nav_item(ui, Icon::Sliders, None, "Tools", 0, self.page == Page::Tools, collapsed, &p).clicked() {
                self.page = Page::Tools;
            }
        });
    }

    /// The QUEUES section: one entry per queue, a drop target for dragged downloads.
    fn sidebar_queues(&mut self, ui: &mut Ui, collapsed: bool) {
        let p = self.palette;
        let config = self.engine.config();
        let mut open = true;
        if !collapsed {
            ui.horizontal(|ui| {
                open = widgets::section(ui, "Queues", &p);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (rect, r) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::click());
                    let color = if r.hovered() { p.accent } else { p.text_dim };
                    icons::paint(
                        ui.painter(),
                        egui::Rect::from_center_size(rect.center(), vec2(13.0, 13.0)),
                        Icon::Plus,
                        color,
                    );
                    if r.tip("New queue").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.open_queue_dialog(None);
                    }
                });
            });
            ui.add_space(2.0);
        }
        let dragging = egui::DragAndDrop::has_payload_of_type::<DraggedDownloads>(ui.ctx());
        for q in config.queues.iter().filter(|_| open) {
            let filter = ListFilter::Queue(q.id);
            let count = self.tally.listed(filter);
            let active = self.tally.active_in(q.id);
            let selected = self.page == Page::Downloads && self.filter == filter;
            let tint = if active > 0 { Some(p.accent) } else { None };
            let response = nav_item(ui, Icon::Queue, tint, &q.name, count, selected, collapsed, &p);
            if dragging && response.contains_pointer() {
                ui.painter().rect_stroke(
                    response.rect,
                    CornerRadius::same(theme::radius::MD),
                    Stroke::new(1.5, p.accent),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(payload) = response.dnd_release_payload::<DraggedDownloads>() {
                let r = self.engine.set_queue(&payload.0, q.id);
                self.report(r);
                let n = payload.0.len();
                let accent = p.accent;
                self.toast(format!("Moved {n} download{} to {}", if n == 1 { "" } else { "s" }, q.name), accent);
            }
            let response = response.tip(crate::queues::summary(q));
            if response.clicked() {
                self.page = Page::Downloads;
                self.filter = filter;
            }
            response.context_menu(|ui| self.queue_menu(ui, q.id));
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let s = &self.snap;
        let speed = s.speed;
        let today = s.stats.today(downweave_core::util::now_unix());
        let (active, queued, paused, done, failed) = (
            self.tally.count(Status::is_active),
            self.tally.count(|x| x == Status::Queued),
            self.tally.count(|x| x == Status::Paused),
            self.tally.count(|x| x == Status::Completed),
            self.tally.count(|x| x == Status::Failed),
        );
        let n = widgets::grouped;
        let (active, queued, done, failed_n) = (n(active), n(queued), n(done), n(failed));
        let api = s.api.clone();
        let config = self.engine.config();
        let width = ui.available_width();
        let wide = width > 900.0;
        // Below this the right-hand items need the room: only what is running is counted.
        let roomy = width > 760.0;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let live = speed > 1.0;
            widgets::icon(ui, Icon::Download, 14.0, if live { p.accent } else { p.text_dim });
            ui.label(RichText::new(format_speed(speed)).size(12.0).family(theme::semi()).color(p.text));
            sep(ui, &p);
            let paused = if paused > 0 { format!(" · {} paused", n(paused)) } else { String::new() };
            let counts =
                if roomy { format!("{active} active · {queued} queued{paused} · {done} done") } else { format!("{active} active") };
            ui.label(RichText::new(counts).size(12.0).color(p.text_dim));
            if failed > 0 {
                ui.label(RichText::new(format!("· {failed_n} failed")).size(12.0).color(p.red));
            }
            if let Some(why) = &self.snap.save_error {
                sep(ui, &p);
                ui.label(RichText::new("Can't save progress").size(12.0).color(p.red)).tip(format!(
                    "Downweave could not write its download list: {why}. Free some disk space or check the data folder; it keeps trying."
                ));
            }
            if self.connection_lost() {
                sep(ui, &p);
                ui.label(RichText::new("Connection lost").size(12.0).color(p.yellow)).tip(
                    "None of the running downloads gets an answer. Nothing is lost: they continue by themselves as soon as the connection is back.",
                );
            }
            if let Some(until) = self.paused_until() {
                sep(ui, &p);
                let r = status_link(ui, &p, &format!("Paused {until}, resume now"), Some(p.accent));
                if r.tip("The downloads continue by themselves then, as long as Downweave stays open.").clicked()
                {
                    self.end_pause();
                }
            }
            if self.cap_hit {
                sep(ui, &p);
                let r = status_link(ui, &p, "Monthly limit reached", Some(p.yellow))
                    .tip("Downloads wait until next month, or until you raise the limit. Click to change it.");
                if r.clicked() {
                    self.open_settings(crate::settings::Tab::Connection);
                }
            }
            if config.insecure_tls {
                sep(ui, &p);
                ui.label(RichText::new("Security checks off").size(12.0).color(p.red)).tip(
                    "Sites don't have to prove who they are (Settings › Network, Accept invalid certificates). Switch it off unless you need it.",
                );
            }
            if let Some(note) = &self.snap.load_notice {
                sep(ui, &p);
                ui.label(RichText::new("Data restored").size(12.0).color(p.yellow)).tip(note.as_str());
            }
            if wide && self.assist_quiet() {
                sep(ui, &p);
                ui.label(RichText::new(format!("Today {}", format_bytes(today))).size(12.0).color(p.text_dim));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.limit_picker(ui);
                let limit_label = match self.snap.scheduled_limit {
                    Some(limit) => {
                        let now = if limit == 0 { "unlimited".to_owned() } else { format_speed(limit as f64) };
                        let r = status_link(ui, &p, &format!("Scheduled limit {now} \u{00b7} Limit"), Some(p.yellow))
                            .tip(
                                "A time-of-day speed limit is in force; the limit picked here applies outside its hours. Click to change the hours.",
                            );
                        if r.clicked() {
                            self.open_settings(crate::settings::Tab::Connection);
                        }
                        None
                    }
                    None => Some("Limit"),
                };
                if let Some(text) = limit_label.filter(|_| roomy) {
                    ui.label(RichText::new(text).size(12.0).color(p.text_dim));
                }
                sep(ui, &p);
                let connected = self.snap.extension.as_ref().is_some_and(|x| x.seen_secs < 150);
                let (color, text, tip) = match &api {
                    ApiState::Listening(port) if connected => (
                        p.green,
                        "Browser connected".to_owned(),
                        format!("Downloads you start in the browser come here (port {port})"),
                    ),
                    ApiState::Listening(_) => (
                        p.yellow,
                        "Connect browser".to_owned(),
                        "Let your browser hand its downloads to Downweave. Click to set it up.".to_owned(),
                    ),
                    ApiState::Disabled => {
                        (p.text_dim, "Browser off".to_owned(), "Browser integration is disabled in Settings".to_owned())
                    }
                    ApiState::Failed(e) => (p.red, "Browser error".to_owned(), e.clone()),
                };
                if status_link(ui, &p, &text, Some(color)).tip(tip).clicked() {
                    self.open_settings(crate::settings::Tab::Browser);
                }
                let scheduled: Vec<_> = config.queues.iter().filter(|q| q.schedule.enabled).collect();
                if !scheduled.is_empty() {
                    sep(ui, &p);
                    let text = match scheduled.as_slice() {
                        [q] => {
                            let stop = q.schedule.stop_minute.map_or(String::new(), |m| format!("–{}", hhmm(m)));
                            let who = if q.id == MAIN_QUEUE { "Scheduled".to_owned() } else { q.name.clone() };
                            format!("{who} {}{stop}", hhmm(q.schedule.start_minute))
                        }
                        many => format!("{} queues scheduled", many.len()),
                    };
                    let tip: Vec<String> =
                        scheduled.iter().map(|q| format!("{}: {}", q.name, crate::queues::summary(q))).collect();
                    if status_link(ui, &p, &text, None).tip(tip.join("\n")).clicked() {
                        self.open_settings(crate::settings::Tab::Scheduler);
                    }
                }
                let set = self.after_all != AfterAll::Nothing;
                if set || (wide && self.tally.count(Status::is_active) > 0) {
                    sep(ui, &p);
                    let text =
                        if set { format!("When done: {}", self.after_all.label()) } else { "When done: nothing".to_owned() };
                    let r = status_link(ui, &p, &text, set.then_some(p.yellow))
                        .tip("What Downweave does once every download has finished");
                    egui::Popup::menu(&r).show(|ui| {
                        ui.set_min_width(180.0);
                        for action in AfterAll::ALL {
                            if menu_row(ui, &p, None, action.label(), true, self.after_all == action) {
                                self.after_all = action;
                                ui.close();
                            }
                        }
                    });
                }
            });
        });
    }

    /// Whether every download that should be running has lost its connection.
    pub(crate) fn connection_lost(&self) -> bool {
        let mut lost = 0;
        for d in &self.snap.downloads {
            let offline =
                d.error.as_deref().is_some_and(|e| crate::table::problem(e) == crate::table::Problem::Offline);
            if (d.status == Status::Downloading && d.connections > 0 && d.reconnecting >= d.connections)
                || (d.retry_in.is_some() && offline)
            {
                lost += 1;
            } else if d.status == Status::Downloading {
                return false;
            }
        }
        lost > 0
    }

    /// Any speed limit, from "Custom\u{2026}" in the status bar.
    fn limit_window(&mut self, ctx: &egui::Context) {
        let Some(mut limit) = self.limit_dialog.take() else { return };
        let p = self.palette;
        let (mut save, mut close) = (false, false);
        let (id, width) = ("downweave-limit", crate::dialogs::ASK_W);
        let m = crate::dialogs::dialog(ctx, &p, id, width, Icon::Gauge, "Speed limit", |ui| {
            crate::dialogs::note(ui, "For all downloads together. Leave it empty for no limit.", p.text_dim);
            ui.horizontal(|ui| widgets::speed_input(ui, "status-bar", &mut limit, 190.0));
            crate::dialogs::footer(ui, |ui| {
                save = widgets::button(ui, ButtonKind::Primary, Some(Icon::Check), "Set limit", true, &p).clicked()
                    || crate::dialogs::enter(ui);
                close = widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked();
            });
        });
        if save {
            self.engine.set_speed_limit(limit);
        } else if !close && !m.should_close() {
            self.limit_dialog = Some(limit);
        }
    }

    /// Everything the messages in the corner said lately.
    fn messages_window(&mut self, ctx: &egui::Context) {
        if !self.messages_open {
            return;
        }
        let p = self.palette;
        let mut close = false;
        let (id, width) = ("downweave-messages", crate::dialogs::FORM_W);
        let m = crate::dialogs::dialog(ctx, &p, id, width, Icon::Inbox, "Recent messages", |ui| {
            crate::dialogs::scroll_body(ui, |ui| {
                if self.message_log.is_empty() {
                    ui.label(RichText::new("No messages yet.").color(p.text_dim));
                }
                let now = downweave_core::util::now_unix();
                for (at, text, color) in self.message_log.iter().rev() {
                    ui.horizontal_top(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, *color);
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
                            let when = downweave_core::util::format_relative(*at, now);
                            ui.label(RichText::new(when).size(12.0).color(p.text_dim));
                        });
                    });
                }
            });
            crate::dialogs::footer(ui, |ui| {
                close = widgets::button(ui, ButtonKind::Primary, None, "Close", true, &p).clicked();
            });
        });
        if close || m.should_close() {
            self.messages_open = false;
        }
    }

    fn limit_picker(&mut self, ui: &mut Ui) {
        const PRESETS: [u64; 9] = [0, 128 << 10, 256 << 10, 512 << 10, 1 << 20, 2 << 20, 5 << 20, 10 << 20, 50 << 20];
        let p = self.palette;
        let current = self.snap.speed_limit;
        let label = |v: u64| if v == 0 { "Unlimited".to_owned() } else { format_speed(v as f64) };
        let mut chosen = current;
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.spacing_mut().button_padding = vec2(8.0, 1.0);
            widgets::dropdown(&p, "speed-limit")
                .width(104.0)
                .selected_text(RichText::new(label(current)).size(12.0))
                .show_ui(ui, |ui| {
                    for v in PRESETS {
                        ui.selectable_value(&mut chosen, v, crate::lang::own(label(v)));
                    }
                    if ui.selectable_label(false, crate::lang::own("Custom\u{2026}")).clicked() {
                        self.limit_dialog = Some(current);
                    }
                });
        });
        if chosen != current {
            self.engine.set_speed_limit(chosen);
        }
    }

    fn draw_undo_bar(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_removal else { return };
        if pending.since.elapsed() >= UNDO_WINDOW {
            self.commit_removal();
            return;
        }
        let p = self.palette;
        let n = pending.ids.len();
        let mut undo = false;
        egui::Area::new(egui::Id::unique("downweave-undo"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -42.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(theme::radius::LG))
                    .inner_margin(Margin::symmetric(14, 8))
                    .shadow(p.shadow(3, 12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            widgets::icon(ui, Icon::Trash, 16.0, p.text_dim);
                            let what =
                                if n == 1 { "Download removed".to_owned() } else { format!("{n} downloads removed") };
                            ui.label(RichText::new(what).color(p.text));
                            // Seconds left to change one's mind.
                            let left = UNDO_WINDOW.saturating_sub(pending.since.elapsed()).as_secs() + 1;
                            ui.label(RichText::new(format!("{left}s")).size(12.0).color(p.text_dim));
                            if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Retry), "Undo", true, &p).clicked() {
                                undo = true;
                            }
                        });
                    });
            });
        if undo {
            self.pending_removal = None;
            self.hidden_gen += 1;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    fn draw_toasts(&mut self, ctx: &egui::Context) {
        let renewed: Vec<_> = std::mem::take(&mut *self.renewals.lock_ok());
        for r in renewed {
            let (green, red) = (self.palette.green, self.palette.red);
            match r {
                Ok(()) => self.toast("Got a fresh link; the download continues where it stopped", green),
                Err(e) => self.toast(format!("Couldn't renew the link: {e}"), red),
            }
        }
        if Self::renewing(&self.renewals) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.draw_undo_bar(ctx);
        let below = self.update_card(ctx);
        let red = self.palette.red;
        let life = |t: &Toast| {
            // Problems and long messages stay long enough to be read.
            let base: f32 = if t.color == red { 10.0 } else { 4.5 };
            base.max(t.text.chars().count() as f32 * 0.07)
        };
        self.toasts.retain(|t| t.born.elapsed().as_secs_f32() < life(t));
        if self.toasts.is_empty() {
            return;
        }
        let p = self.palette;
        egui::Area::new(egui::Id::unique("downweave-toasts"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -42.0 - below))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                for t in self.toasts.iter().rev().take(3) {
                    let age = t.born.elapsed().as_secs_f32();
                    let (arrive, leave) = if theme::reduced_motion() {
                        (1.0, 0.0)
                    } else {
                        ((age / 0.18).min(1.0), ((age - life(t) + 0.3) / 0.3).clamp(0.0, 1.0))
                    };
                    if arrive < 1.0 || leave > 0.0 {
                        ui.ctx().request_repaint();
                    }
                    let shown = (1.0 - (1.0 - arrive).powi(3)) * (1.0 - leave);
                    ui.scope(|ui| {
                        ui.multiply_opacity(shown);
                        Frame::new()
                            .fill(p.card)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(theme::radius::LG))
                            .inner_margin(Margin::symmetric(12, 9))
                            // Messages rise into place, and the ones above them make room.
                            .outer_margin(Margin { top: ((1.0 - shown) * 10.0) as i8, ..Margin::ZERO })
                            .shadow(p.shadow(3, 12))
                            .show(ui, |ui| {
                                ui.set_max_width(380.0);
                                ui.horizontal(|ui| {
                                    let icon = if t.color == p.red {
                                        Icon::Alert
                                    } else if t.color == p.green {
                                        Icon::CheckCircle
                                    } else if t.color == p.yellow {
                                        Icon::Warning
                                    } else {
                                        Icon::Info
                                    };
                                    widgets::icon(ui, icon, 16.0, t.color);
                                    ui.add(egui::Label::new(RichText::new(&t.text).color(p.text)).wrap());
                                });
                            });
                    });
                    ui.add_space(4.0);
                }
            });
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// How many downloads there are of each kind. The sidebar and the bars ask many
/// times a frame, and walking a list of thousands each time kept a core busy.
#[derive(Default)]
pub struct Tally {
    status: Vec<(Status, usize)>,
    category: std::collections::HashMap<Category, usize>,
    /// All and running downloads per queue.
    queue: std::collections::HashMap<u32, (usize, usize)>,
}

impl Tally {
    fn new(downloads: &[DownloadView]) -> Self {
        let mut t = Self::default();
        for d in downloads {
            match t.status.iter_mut().find(|(s, _)| *s == d.status) {
                Some((_, n)) => *n += 1,
                None => t.status.push((d.status, 1)),
            }
            *t.category.entry(d.category).or_default() += 1;
            let queue = t.queue.entry(d.queue).or_default();
            queue.0 += 1;
            queue.1 += usize::from(d.status.is_active());
        }
        t
    }

    pub fn count(&self, pred: impl Fn(Status) -> bool) -> usize {
        self.status.iter().filter(|(s, _)| pred(*s)).map(|(_, n)| n).sum()
    }

    /// Downloads a sidebar entry lists.
    pub fn listed(&self, filter: ListFilter) -> usize {
        match filter {
            ListFilter::Category(c) => self.category.get(&c).copied().unwrap_or(0),
            ListFilter::Queue(q) => self.queue.get(&q).map_or(0, |n| n.0),
            ListFilter::All => self.count(|_| true),
            ListFilter::Active => self.count(Status::is_active),
            ListFilter::Waiting => self.count(|s| matches!(s, Status::Queued | Status::Paused)),
            ListFilter::Completed => self.count(|s| s == Status::Completed),
            ListFilter::Failed => self.count(|s| s == Status::Failed),
        }
    }

    pub fn active_in(&self, queue: u32) -> usize {
        self.queue.get(&queue).map_or(0, |n| n.1)
    }
}

/// Sums over the rows in view.
#[derive(Clone, Copy, Default)]
pub struct RowsTotal {
    pub bytes: u64,
    pub active: usize,
}

/// What [`DownweaveApp::visible_rows`] was computed for.
#[derive(PartialEq)]
struct RowsKey {
    snap: u64,
    hidden: u64,
    filter: ListFilter,
    search: String,
    sort: (SortKey, bool),
}

struct Keys {
    new: bool,
    find: bool,
    import: bool,
    settings: bool,
    paste: Option<String>,
    space: bool,
    delete: bool,
    shift: bool,
    select_all: bool,
    enter: bool,
    properties: bool,
    escape: bool,
    /// Rows to move the cursor by (arrows, Page Up/Down, Home/End).
    step: isize,
}

fn system_dark(ctx: &egui::Context) -> bool {
    ctx.system_theme().is_none_or(|t| t == egui::Theme::Dark)
}

pub fn hhmm(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Plausible "file" link: http(s) with a known downloadable extension.
fn looks_like_file_link(text: &str, config: &Config) -> bool {
    if text.contains(char::is_whitespace) || !(text.starts_with("http://") || text.starts_with("https://")) {
        return false;
    }
    let Ok(url) = url_lite(text) else { return false };
    let name = url.rsplit('/').next().unwrap_or("");
    config.categorize(name) != Category::Other
}

/// Path part of a URL without pulling in a parser.
fn url_lite(text: &str) -> Result<&str, ()> {
    let rest = text.split_once("://").ok_or(())?.1;
    let path = rest.split_once('/').map(|(_, p)| p).unwrap_or("");
    Ok(path.split(['?', '#']).next().unwrap_or(""))
}

fn sep(ui: &mut Ui, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 14.0), Sense::hover());
    ui.painter().line_segment([rect.center_top(), rect.center_bottom()], Stroke::new(1.0, p.border));
}

/// Clickable status-bar text with an optional leading dot.
/// Whether the main window has the user's attention: focused and not minimised.
pub(crate) fn in_sight(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.focused && !i.raw.viewports.get(&egui::ViewportId::ROOT).and_then(|v| v.minimized).unwrap_or(false))
}

fn status_link(ui: &mut Ui, p: &Palette, text: &str, dot: Option<Color32>) -> egui::Response {
    let r = ui
        .add(egui::Label::new(RichText::new(text).size(12.0).color(p.text_dim)).sense(Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if let Some(color) = dot {
        let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
        widgets::dot(ui.painter(), dot_rect.center(), color);
    }
    r
}

/// A menu row: icon, label and an optional shortcut after two spaces
/// ("Open  Ctrl+O"). Returns whether it was clicked.
pub fn menu_item(ui: &mut Ui, p: &Palette, icon: Icon, text: &str, enabled: bool) -> bool {
    menu_row(ui, p, Some(icon), text, enabled, false)
}

fn menu_row(ui: &mut Ui, p: &Palette, icon: Option<Icon>, text: &str, enabled: bool, checked: bool) -> bool {
    let (label, shortcut) = match text.split_once("  ") {
        Some((l, s)) => (l, Some(s)),
        None => (text, None),
    };
    let width = ui.available_width().clamp(220.0, 280.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), sense);
    let painter = ui.painter();
    if enabled && response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(theme::radius::SM), p.card_hover);
    }
    let fg = if enabled { p.text } else { p.text_dim.gamma_multiply(0.6) };
    let icon = if checked { Some(Icon::Check) } else { icon };
    if let Some(icon) = icon {
        let color = if checked {
            p.accent
        } else if enabled {
            p.text_dim
        } else {
            p.text_dim.gamma_multiply(0.4)
        };
        icons::paint(
            painter,
            egui::Rect::from_center_size(rect.left_center() + vec2(16.0, 0.0), vec2(15.0, 15.0)),
            icon,
            color,
        );
    }
    painter.say(rect.left_center() + vec2(34.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(13.0), fg);
    if let Some(s) = shortcut {
        painter.say(
            rect.right_center() - vec2(10.0, 0.0),
            Align2::RIGHT_CENTER,
            s,
            FontId::proportional(12.0),
            p.text_dim,
        );
    }
    if enabled && response.has_focus() {
        painter.rect_stroke(
            rect,
            CornerRadius::same(theme::radius::SM),
            Stroke::new(1.5, p.accent.gamma_multiply(0.85)),
            egui::StrokeKind::Inside,
        );
    }
    response.widget_info(|| crate::lang::selected(egui::Role::MenuItem, enabled, checked, label));
    let response = if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response };
    response.clicked()
}

/// Where the wash behind the chosen navigation entry is right now: at `top`, or
/// on its way there from the entry chosen before.
fn nav_slide(ui: &Ui, entry: egui::Id, top: f32) -> f32 {
    const TIME: f64 = 0.16;
    let id = egui::Id::unique("downweave-nav-wash");
    let now = ui.input(|i| i.time);
    // The entry, where the wash was last drawn, where it came from and when it set off.
    let (was, last, mut from, mut since): (egui::Id, f32, f32, f64) =
        ui.data(|d| d.get_temp(id)).unwrap_or((entry, top, top, f64::MIN));
    if was != entry {
        (from, since) = (last, now);
    }
    let t = if theme::reduced_motion() { 1.0 } else { ((now - since) / TIME).clamp(0.0, 1.0) as f32 };
    let y = if t < 1.0 {
        ui.ctx().request_repaint();
        egui::lerp(from..=top, 1.0 - (1.0 - t).powi(3))
    } else {
        top
    };
    ui.data_mut(|d| d.insert_temp(id, (entry, y, from, since)));
    y
}

#[allow(clippy::too_many_arguments)]
fn nav_item(
    ui: &mut Ui,
    icon: Icon,
    tint: Option<Color32>,
    label: &str,
    count: usize,
    selected: bool,
    collapsed: bool,
    p: &Palette,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let rect = rect.shrink2(vec2(0.0, 1.0));
    // Explicit ids keep navigation stable regardless of layout nesting; the
    // icon tells a queue called "Video" from the Video category.
    let response = ui.interact(rect, egui::Id::unique(("downweave-nav", label, format!("{icon:?}"))), Sense::click());
    let painter = ui.painter();
    let corner = CornerRadius::same(theme::radius::MD);
    let hover_t = widgets::fade(ui, response.id.with("hover"), response.hovered());
    if selected {
        // One wash that slides from the entry left to the one chosen. It may cross
        // from the scrolling list to the pinned entries, so it is clipped to neither.
        let y = nav_slide(ui, response.id, rect.top());
        let wash = egui::Rect::from_min_size(egui::pos2(rect.left(), y), rect.size());
        let clip = if y == rect.top() { ui.clip_rect() } else { ui.ctx().content_rect() };
        painter.with_clip_rect(clip).rect_filled(wash, corner, p.selected_fill());
    } else if hover_t > 0.0 {
        painter.rect_filled(rect, corner, p.track.gamma_multiply(0.7 * hover_t));
    }
    let fg = if selected { p.text } else { lerp_color(lerp_color(p.text_dim, p.text, 0.35), p.text, hover_t) };
    let icon_color = tint.unwrap_or(if selected { p.accent } else { p.text_dim });
    let icon_x = if collapsed { rect.center().x } else { rect.left() + 20.0 };
    icons::paint(
        painter,
        egui::Rect::from_center_size(egui::pos2(icon_x, rect.center().y), vec2(17.0, 17.0)),
        icon,
        icon_color,
    );
    if !collapsed {
        let family = if selected { theme::semi() } else { egui::FontFamily::Proportional };
        let text_rect =
            egui::Rect::from_min_max(rect.left_top() + vec2(38.0, 0.0), rect.right_bottom() - vec2(40.0, 0.0));
        let font = FontId::new(theme::size::MD - 0.5, family);
        let text = widgets::fit_text(painter, label, &font, text_rect.width());
        painter.say(text_rect.left_center(), Align2::LEFT_CENTER, text, font, fg);
        if count > 0 {
            widgets::paint_count(painter, rect.right_center() - vec2(12.0, 0.0), count, p.text_dim);
        }
    } else if count > 0 && selected {
        painter.circle_filled(rect.right_top() + vec2(-8.0, 8.0), 3.0, p.accent);
    }
    if response.has_focus() {
        widgets::focus_ring(ui, rect, theme::radius::MD, p);
    }
    response.widget_info(|| crate::lang::selected(egui::Role::Tab, true, selected, label));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    // Collapsed, the name (and the count, where there is one) shows on hover.
    match (collapsed, count) {
        (false, _) => response,
        (true, 0) => response.tip(label),
        (true, n) => response.tip(format!("{label} ({n})")),
    }
}

/// Cloaking a window with the DWM keeps it from being drawn without hiding it.
mod windows_hwnd {
    /// A window handle, where there are such things.
    #[cfg(windows)]
    pub type Hwnd = isize;
    /// Never made where windows can't be cloaked ([`cloak`] returns `None`);
    /// a plain unit type, so calls to [`uncloak`] stay reachable code.
    #[cfg(not(windows))]
    pub type Hwnd = ();

    /// Cloaks the new main window. `None` where that isn't possible.
    #[cfg(windows)]
    pub fn cloak(cc: &eframe::CreationContext<'_>) -> Option<Hwnd> {
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
        let RawWindowHandle::Win32(handle) = cc.window_handle().ok()?.as_raw() else { return None };
        let hwnd = handle.hwnd.get();
        set(hwnd, true).then_some(hwnd)
    }

    #[cfg(not(windows))]
    pub fn cloak(_cc: &eframe::CreationContext<'_>) -> Option<Hwnd> {
        None
    }

    #[cfg(windows)]
    pub fn uncloak(hwnd: Hwnd) {
        set(hwnd, false);
    }

    #[cfg(not(windows))]
    pub fn uncloak(_hwnd: Hwnd) {}

    /// Asks Windows 11 to round the corners of the frameless window, as it
    /// does for windows with a system frame. Older Windows ignores it.
    #[cfg(windows)]
    pub fn round_corners(cc: &eframe::CreationContext<'_>) {
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
        let Some(RawWindowHandle::Win32(handle)) = cc.window_handle().ok().map(|h| h.as_raw()) else { return };
        let value = DWMWCP_ROUND;
        // SAFETY: the handle is the window's own and `value` is a DWM_WINDOW_CORNER_PREFERENCE, as the attribute expects.
        unsafe {
            DwmSetWindowAttribute(
                handle.hwnd.get() as _,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&raw const value).cast(),
                size_of_val(&value) as u32,
            );
        }
    }

    #[cfg(not(windows))]
    pub fn round_corners(_cc: &eframe::CreationContext<'_>) {}

    #[cfg(windows)]
    fn set(hwnd: Hwnd, cloaked: bool) -> bool {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
        let value = i32::from(cloaked);
        // SAFETY: `hwnd` came from the window's own handle and `value` is a BOOL, as DWMWA_CLOAK expects.
        unsafe {
            DwmSetWindowAttribute(hwnd as _, DWMWA_CLOAK as u32, (&raw const value).cast(), size_of::<i32>() as u32)
                >= 0
        }
    }
}

/// Shrinks and moves the window so it fits the screen's work area: the
/// default (or remembered) size can be taller than a laptop screen minus the
/// taskbar, which hid the status bar. With `only_lost`, a window that is on
/// some screen stays as the user left it. Returns `true` once the check is done.
fn fit_to_work_area(ctx: &egui::Context, only_lost: bool) -> bool {
    let (outer, inner, maximized, ppp) = ctx.input(|i| {
        let v = i.viewport();
        (v.outer_rect, v.inner_rect, v.maximized.unwrap_or(false), v.native_pixels_per_point)
    });
    let (Some(outer), Some(inner), Some(ppp)) = (outer, inner, ppp) else { return false };
    if maximized {
        return true;
    }
    // Still where Windows parks minimised windows: look again once it is back.
    if outer.left() * ppp < -30000.0 {
        return false;
    }
    // Only the primary screen's work area is known; a window on another screen is left alone,
    // unless that screen has been unplugged.
    let lost = all_screens(ppp).is_some_and(|all| !all.contains(outer.center()));
    if only_lost && !lost {
        return true;
    }
    let Some(work) = work_area(ppp).filter(|w| lost || w.contains(outer.center())) else { return true };
    let margin = 8.0;
    let max_h = work.height() - 2.0 * margin;
    let max_w = work.width() - 2.0 * margin;
    let fits = outer.height() <= max_h && outer.width() <= max_w && work.contains_rect(outer);
    if fits {
        return true;
    }
    let chrome = outer.size() - inner.size();
    let size = vec2(outer.width().min(max_w), outer.height().min(max_h));
    let x = outer.left().clamp(work.left() + margin, (work.right() - margin - size.x).max(work.left() + margin));
    let y = outer.top().clamp(work.top() + margin, (work.bottom() - margin - size.y).max(work.top() + margin));
    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size - chrome));
    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
    true
}

/// The primary screen minus the taskbar, in points.
#[cfg(windows)]
fn work_area(ppp: f32) -> Option<egui::Rect> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: SPI_GETWORKAREA writes one RECT to the valid pointer passed.
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut r).cast(), 0) } != 0;
    (ok && r.right > r.left && r.bottom > r.top).then(|| {
        egui::Rect::from_min_max(
            egui::pos2(r.left as f32 / ppp, r.top as f32 / ppp),
            egui::pos2(r.right as f32 / ppp, r.bottom as f32 / ppp),
        )
    })
}

/// The rectangle around all connected screens, in points.
#[cfg(windows)]
fn all_screens(ppp: f32) -> Option<egui::Rect> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    // SAFETY: plain Win32 calls without pointers.
    let metric = |index| unsafe { GetSystemMetrics(index) } as f32 / ppp;
    let size = vec2(metric(SM_CXVIRTUALSCREEN), metric(SM_CYVIRTUALSCREEN));
    (size.x > 0.0 && size.y > 0.0)
        .then(|| egui::Rect::from_min_size(egui::pos2(metric(SM_XVIRTUALSCREEN), metric(SM_YVIRTUALSCREEN)), size))
}

#[cfg(not(windows))]
fn all_screens(_ppp: f32) -> Option<egui::Rect> {
    None
}

#[cfg(not(windows))]
fn work_area(_ppp: f32) -> Option<egui::Rect> {
    None
}

/// Windows' clipboard change counter; `None` elsewhere.
fn clipboard_sequence() -> Option<u32> {
    #[cfg(windows)]
    {
        // SAFETY: plain Win32 call without arguments.
        let n = unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        (n != 0).then_some(n)
    }
    #[cfg(not(windows))]
    None
}

impl DownweaveApp {
    /// The close button: quit, or keep running minimised, as the settings say.
    fn handle_close(&mut self, ctx: &egui::Context) {
        if self.quitting || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        match self.engine.config().close_action {
            CloseAction::Quit => self.quitting = true,
            CloseAction::Background => {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.park(ctx);
            }
            CloseAction::Ask => {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_prompt = Some(true);
            }
        }
    }

    /// While downloads are dragged: a label at the pointer, and a hint when files hover the window.
    fn drag_overlay(&mut self, ctx: &egui::Context) {
        let p = self.palette;
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("downweave-drag")));
        if let Some(payload) = egui::DragAndDrop::payload::<DraggedDownloads>(ctx)
            && let Some(pos) = ctx.pointer_hover_pos()
        {
            let n = payload.0.len();
            let text =
                if n == 1 { "Move 1 download to a queue".to_owned() } else { format!("Move {n} downloads to a queue") };
            let galley = painter.lay(text, FontId::proportional(12.0), p.text);
            let rect = egui::Rect::from_min_size(pos + vec2(14.0, 10.0), galley.size() + vec2(20.0, 10.0));
            painter.rect(
                rect,
                CornerRadius::same(theme::radius::MD),
                p.card,
                Stroke::new(1.0, p.accent),
                egui::StrokeKind::Inside,
            );
            painter.galley(rect.min + vec2(10.0, 5.0), galley, p.text);
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.content_rect();
            painter.rect_filled(screen, CornerRadius::ZERO, p.backdrop());
            let card = egui::Rect::from_center_size(screen.center(), vec2(360.0, 90.0));
            painter.rect(
                card,
                CornerRadius::same(theme::radius::XL),
                p.card,
                Stroke::new(1.5, p.accent),
                egui::StrokeKind::Inside,
            );
            painter.say(
                card.center() - vec2(0.0, 10.0),
                Align2::CENTER_CENTER,
                "Drop to add the links",
                FontId::new(16.0, theme::semi()),
                p.text,
            );
            painter.say(
                card.center() + vec2(0.0, 14.0),
                Align2::CENTER_CENTER,
                "Text files with one link per line",
                FontId::proportional(12.0),
                p.text_dim,
            );
        }
    }
}

impl DownweaveApp {
    /// Acts on clicks in the tray menu and keeps its tooltip current.
    fn handle_tray(&mut self, ctx: &egui::Context) {
        let Some(tray) = &mut self.tray else { return };
        let actions = tray.poll();
        if self.tray_updated.elapsed() >= Duration::from_secs(1) || !actions.is_empty() {
            // After a click, look again soon: what it changed is applied below.
            self.tray_updated = Instant::now();
            let active = self.tally.count(Status::is_active);
            let tip = match active {
                0 => "Downweave \u{2014} idle".to_owned(),
                n => format!("Downweave \u{2014} {n} downloading, {}", format_speed(self.snap.speed)),
            };
            tray.set_tooltip(crate::lang::own(tip));
            tray.sync(self.snap.speed_limit, self.after_all, !actions.is_empty());
        }
        for action in actions {
            match action {
                crate::tray::TrayAction::Show => self.show_window(ctx),
                crate::tray::TrayAction::Add => {
                    self.show_window(ctx);
                    self.page = Page::Downloads;
                    if self.add.is_none() {
                        self.open_add(None);
                    }
                }
                crate::tray::TrayAction::PauseAll => self.engine.pause_all(),
                crate::tray::TrayAction::PauseFor(minutes) => self.pause_for(minutes),
                crate::tray::TrayAction::ResumeAll => self.engine.resume_all(),
                crate::tray::TrayAction::Limit(limit) => self.engine.set_speed_limit(limit),
                crate::tray::TrayAction::After(action) => self.after_all = action,
                crate::tray::TrayAction::OpenFolder => {
                    let dir = self.cfg.download_dir.clone();
                    self.open_path(&dir);
                }
                crate::tray::TrayAction::Quit => self.quit(ctx),
            }
        }
    }
}

/// Where a small window of `size` opens: centred on the screen a little above
/// the middle, like IDM's, and `nth` steps down and right of the previous ones
/// so several don't hide each other.
pub fn screen_spot(ctx: &egui::Context, size: egui::Vec2, nth: usize) -> egui::Pos2 {
    let screen = ctx.input(|i| i.viewport().monitor_size).unwrap_or(egui::vec2(1366.0, 768.0));
    let step = 28.0 * (nth % 6) as f32;
    egui::pos2(((screen.x - size.x) / 2.0).max(0.0) + step, ((screen.y - size.y) * 0.4).max(0.0) + step)
}

impl DownweaveApp {
    /// Brings the main window up on the download list with `id` selected.
    pub(crate) fn show_in_list(&mut self, ctx: &egui::Context, id: DownloadId) {
        self.page = Page::Downloads;
        self.filter = ListFilter::All;
        self.search.clear();
        self.selection = std::iter::once(id).collect();
        self.anchor = Some(id);
        self.show_details = true;
        self.show_window(ctx);
    }

    /// Restores and focuses the main window, from the tray or the taskbar.
    pub(crate) fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        self.maybe_lost = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Puts the main window away: into the tray when there is one (and the
    /// setting allows), otherwise onto the taskbar.
    pub(crate) fn park(&mut self, ctx: &egui::Context) {
        if self.tray.is_some() && self.cfg.minimize_to_tray {
            self.hidden = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            // Visible first: a login start without a tray begins hidden.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }
}

impl eframe::App for DownweaveApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.engine.config().theme == Theme::System || self.applied_look.is_none() {
            self.apply_appearance(&ctx);
        }
        self.keep_zoom(&ctx);
        self.handle_close(&ctx);
        self.dropped_files(&ctx);
        self.shortcuts(&ctx);
        let p = self.palette;
        let width = ui.available_width();
        let compact = width < 1180.0;
        let collapsed = self.sidebar_pref.unwrap_or(width < 940.0);

        // The shell (sidebar, header, status bar) shares one colour; the page fills
        // the rest, edge to edge, with a hairline where the two meet.
        egui::Panel::left("downweave-nav")
            .exact_size(if collapsed { 52.0 } else { 204.0 })
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(p.sidebar).inner_margin(Margin { left: 10, right: 10, top: 0, bottom: 10 }))
            .show(ui, |ui| ui.push_id("nav", |ui| self.sidebar(ui, collapsed)));

        egui::Panel::top("downweave-toolbar")
            .exact_size(46.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(p.sidebar).inner_margin(Margin { left: 0, right: 12, top: 0, bottom: 0 }))
            .show(ui, |ui| ui.push_id("toolbar", |ui| self.toolbar(ui, compact, collapsed)));

        egui::Panel::bottom("downweave-status")
            .exact_size(28.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(14, 0)))
            .show(ui, |ui| ui.push_id("status", |ui| self.status_bar(ui)));

        egui::CentralPanel::no_frame().frame(Frame::new().fill(p.bg)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let canvas = ui.max_rect();
            let rule = Stroke::new(1.0, p.border);
            let details = self.page == Page::Downloads && self.show_details && !self.selection.is_empty();
            if details && canvas.width() >= 900.0 {
                egui::Panel::right("downweave-inspector")
                    .resizable(true)
                    .default_size(if canvas.width() >= 1020.0 { 340.0 } else { 320.0 })
                    .size_range(300.0..=500.0)
                    .frame(Frame::new().fill(p.bg).inner_margin(Margin { left: 18, right: 12, top: 12, bottom: 8 }))
                    .show(ui, |ui| ui.push_id("details", |ui| self.details_pane(ui)));
            } else if details {
                egui::Panel::bottom("downweave-details")
                    .resizable(true)
                    // At most about 40% of a short window, so the list keeps some rows.
                    .default_size((canvas.height() * 0.4).clamp(170.0, 272.0))
                    .size_range(150.0..=540.0)
                    .frame(Frame::new().fill(p.bg).inner_margin(Margin { left: 20, right: 16, top: 14, bottom: 12 }))
                    .show(ui, |ui| ui.push_id("details", |ui| self.details_pane(ui)));
            }
            egui::CentralPanel::no_frame().show(ui, |ui| {
                // A new page fades in.
                if self.page_shown.0 != self.page {
                    self.page_shown = (self.page, Instant::now());
                }
                let age = self.page_shown.1.elapsed().as_secs_f32() / 0.14;
                if age < 1.0 && !theme::reduced_motion() {
                    ui.multiply_opacity(0.25 + 0.75 * age);
                    ui.ctx().request_repaint();
                }
                ui.push_id("central", |ui| match self.page {
                    Page::Overview => self.overview_page(ui),
                    Page::Downloads => self.downloads_page(ui),
                    Page::History => self.history_page(ui),
                    Page::Stats => self.stats_page(ui),
                    Page::Tools => self.tools_page(ui),
                    Page::Settings => self.settings_page(ui),
                })
            });
            ui.painter().hline(canvas.x_range(), canvas.top() + 0.5, rule);
            ui.painter().hline(canvas.x_range(), canvas.bottom() - 0.5, rule);
            ui.painter().vline(canvas.left() + 0.5, canvas.y_range(), rule);
        });

        if self.page != Page::Settings {
            self.leave_settings(&ctx);
        }
        self.add_dialog(&ctx);
        self.confirm_dialog(&ctx);
        self.restart_dialog(&ctx);
        self.refresh_dialog(&ctx);
        self.properties_dialog(&ctx);
        self.power_dialog(&ctx);
        self.welcome_dialog(&ctx);
        self.queue_dialog(&ctx);
        self.category_dialog(&ctx);
        self.grab_dialog(&ctx);
        self.media_dialog(&ctx);
        self.zip_dialog(&ctx);
        self.carry_dialogs(&ctx);
        self.repair_dialog(&ctx);
        self.phone_dialog(&ctx);
        self.pair_dialog(&ctx);
        self.sends_window(&ctx);
        self.delete_queue_dialog(&ctx);
        self.close_prompt(&ctx);
        self.capture_window(&ctx);
        self.limit_window(&ctx);
        self.messages_window(&ctx);
        self.help_window(&ctx);
        self.shortcuts_dialog(&ctx);
        self.palette_dialog(&ctx);
        self.progress_windows(&ctx);
        self.remember_view(&ctx);
        self.trim_selection();
        self.drag_overlay(&ctx);
        self.draw_toasts(&ctx);
        if self.custom_frame {
            crate::frame::resize_edges(&ctx);
            crate::frame::outline(&ctx, &p);
        }
    }

    /// Runs every pass, also while the window is minimised (when `ui` is skipped),
    /// so finished downloads, "when done" actions and show requests are never missed.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // At most ten snapshots a second: moving the mouse repaints far more often.
        // Copying a list of thousands takes a while, so those get three.
        let every = if self.snap.downloads.len() > 2000 { 330 } else { 100 };
        let fresh = self.snap_taken.elapsed() >= Duration::from_millis(every);
        if fresh {
            self.snap = std::rc::Rc::new(self.engine.snapshot());
            self.tally = Tally::new(&self.snap.downloads);
            self.snap_gen += 1;
            self.cap_hit = self.engine.month_usage().2;
            self.snap_taken = Instant::now();
        }
        self.cfg = self.engine.config();
        self.note_browser();
        let minimized =
            ctx.input(|i| i.raw.viewports.get(&egui::ViewportId::ROOT).and_then(|v| v.minimized).unwrap_or(false));
        if std::mem::take(&mut self.start_minimized) {
            self.park(ctx);
        } else if let Some(hwnd) = self.cloaked.filter(|_| self.hidden || minimized) {
            // Put away: it can be shown normally from now on.
            windows_hwnd::uncloak(hwnd);
            self.cloaked = None;
        } else if minimized && !self.hidden {
            // The minimise button: go to the tray instead of the taskbar.
            if self.tray.is_some() && self.cfg.minimize_to_tray {
                self.park(ctx);
            }
        }
        if !self.fitted && !self.hidden && !minimized {
            self.fitted = fit_to_work_area(ctx, false);
        } else if self.maybe_lost && !self.hidden && !minimized {
            self.maybe_lost = !fit_to_work_area(ctx, true);
        }
        if self.show_requested.swap(false, Ordering::SeqCst) {
            self.show_window(ctx);
        }
        if self.quit_requested.swap(false, Ordering::SeqCst) {
            self.quit(ctx);
        }
        self.next_capture();
        if fresh {
            self.track_transitions(ctx);
        }
        // The small windows (new download, progress) are drawn from the main
        // window's pass, which eframe skips while that window is away. Ask for
        // the pass anyway, so they appear on their own, like IDM's, and the
        // main window stays where it is.
        let small_windows = self.capture.is_some() || !self.progress.is_empty();
        let away = self.hidden || minimized;
        if away && small_windows {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
        self.watch_clipboard(ctx);
        self.poll_updates(ctx);
        self.handle_tray(ctx);
        let counting = self.power_countdown.is_some();
        self.watch_queue_end();
        if !counting && self.power_countdown.is_some() {
            // Show the countdown so it can be seen and cancelled.
            self.show_window(ctx);
        }
        let busy = self.snap.downloads.iter().any(|d| d.status.is_active() || d.retry_in.is_some());
        // Out of sight there is little to redraw: wake rarely, and only about
        // once a second while the clipboard is watched. A progress window on
        // screen counts as in sight.
        let away = away && !small_windows;
        let wait = match (busy, away) {
            (true, false) => 120,
            (true, true) => 500,
            (false, false) => 1500,
            (false, true) if self.cfg.clipboard_monitor => 1000,
            (false, true) => 5000,
        };
        ctx.request_repaint_after(Duration::from_millis(wait));
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.window_state.save(storage);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Removed a moment ago and still inside the Undo window: closing the
        // app (whichever way) must not bring those downloads back.
        self.commit_removal();
        // The browser already let go of downloads waiting in the new-download
        // window: keep single ones, paused, rather than lose them.
        let mut waiting: Vec<Vec<downweave_core::NewDownload>> = self.inbox.lock_ok().drain(..).collect();
        if let Some(w) = self.capture.take() {
            waiting.push(w.into_downloads());
        }
        for batch in waiting.into_iter().filter(|b| b.len() == 1) {
            for mut new in batch {
                new.paused = true;
                let _ = self.engine.add(new);
            }
        }
        self.engine.save_now();
        self.runtime.block_on(self.engine.shutdown());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn file_links() {
        let config = downweave_core::Config::default();
        let file = |t: &str| super::looks_like_file_link(t, &config);
        assert!(file("https://example.com/a/b/setup.exe?x=1"));
        assert!(file("http://cdn.example.com/movie.mkv"));
        assert!(!file("https://example.com/page.html"));
        assert!(!file("https://example.com/"));
        assert!(!file("see https://example.com/a.zip"));
        // Extensions of custom categories count as files too.
        let config = downweave_core::Config {
            custom_categories: vec![downweave_core::CustomCategory {
                id: 1,
                name: "Fonts".into(),
                extensions: vec!["woff2".into()],
            }],
            ..downweave_core::Config::default()
        };
        assert!(super::looks_like_file_link("https://example.com/inter.woff2", &config));
    }
}
