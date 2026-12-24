//! Runs a single download from probe to final rename.

use crate::util::{LockExt, RwLockExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::Client;
use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::control::{self, ControlFile};
use crate::limiter::RateLimiter;
use crate::net::{LaneStat, Link, LinkPool};
use crate::probe::{self, Probe};
use crate::segment::{SegmentTable, UNBOUNDED};
use crate::{Config, DownloadOptions, Error, ExistingFile, Status, filename, fsio, ftp, util};

/// Bytes buffered per connection before a positional write.
const WRITE_BUFFER: usize = 512 * 1024;
/// How often the control file is checkpointed (each one flushes the file to disk).
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(3);

/// Callbacks into the engine.
pub(crate) trait Hooks: Send + Sync + 'static {
    /// The server has been probed; returns the destination path to use.
    fn on_probe(&self, probe: &Probe) -> PathBuf;
    fn on_status(&self, status: Status);
    fn on_notice(&self, _message: &str) {}
    /// Looks for the paired computer that should help, if one was chosen.
    fn find_helper(&self) -> Option<HelperSearch> {
        None
    }
}

pub(crate) type HelperSearch = std::pin::Pin<Box<dyn Future<Output = Result<crate::pair::PeerLink, Error>> + Send>>;

/// Live state of a running download, read by the engine's sampler.
pub(crate) struct Shared {
    pub table: Mutex<SegmentTable>,
    pub destination: Mutex<Option<PathBuf>>,
    /// `u64::MAX` while unknown.
    pub total: AtomicU64,
    pub resumable: AtomicBool,
    /// Raw bytes pulled off the network (drives speed and statistics).
    pub transferred: AtomicU64,
    /// Connections waiting to retry after an error (shown as "Reconnecting").
    pub retrying: AtomicUsize,
    pub retry_attempt: AtomicUsize,
    pub retry_limit: AtomicUsize,
    pub limiter: RateLimiter,
    /// Where connections go; see [`crate::net`].
    pub lanes: Mutex<Vec<Arc<LaneStat>>>,
    /// Connections the auto-tuner is currently allowing; `0` = not tuned.
    pub target_connections: AtomicUsize,
    /// Connections the user asked for while the download runs; `0` = none
    /// asked (the count it started with stands). See [`Shared::resize`].
    pub desired_connections: AtomicUsize,
    /// Connection tasks currently running.
    pub workers: AtomicUsize,
    /// Wakes the task when `desired_connections` changed or a lane was
    /// switched back on, so it can start connections right away.
    pub resized: tokio::sync::Notify,
    /// Data arrives again after network trouble: waiting connections retry now.
    pub recovered: tokio::sync::Notify,
    /// Network trouble hit while no other connection was getting data either.
    pub outage: AtomicBool,
    /// Someone plays the file while it arrives: the byte the player needs next.
    pub play_head: AtomicU64,
    /// When the player last asked, in Unix seconds; see [`Shared::playhead`].
    pub play_seen: AtomicU64,
    /// Goes up when the player jumped: connections drop what they fetch and
    /// go where it is now.
    pub play_epoch: AtomicUsize,
}

/// After this long without a request, a player no longer steers the download.
const PLAY_IDLE_SECS: u64 = 20;
/// A connection this close before the playhead stays: it gets there soonest.
const PLAY_NEAR: u64 = 2 << 20;
/// Written this often while someone plays the file, so a slow connection
/// doesn't keep them waiting for a full [`WRITE_BUFFER`].
const PLAY_BUFFER: usize = 64 * 1024;

impl Shared {
    pub fn new(speed_limit: u64) -> Self {
        Self {
            table: Mutex::new(SegmentTable::default()),
            destination: Mutex::new(None),
            total: AtomicU64::new(u64::MAX),
            resumable: AtomicBool::new(false),
            transferred: AtomicU64::new(0),
            retrying: AtomicUsize::new(0),
            retry_attempt: AtomicUsize::new(0),
            retry_limit: AtomicUsize::new(0),
            limiter: RateLimiter::new(speed_limit),
            lanes: Mutex::new(Vec::new()),
            target_connections: AtomicUsize::new(0),
            desired_connections: AtomicUsize::new(0),
            workers: AtomicUsize::new(0),
            resized: tokio::sync::Notify::new(),
            recovered: tokio::sync::Notify::new(),
            outage: AtomicBool::new(false),
            play_head: AtomicU64::new(0),
            play_seen: AtomicU64::new(0),
            play_epoch: AtomicUsize::new(0),
        }
    }

    /// Where a player is, while one is active.
    fn playhead(&self) -> Option<u64> {
        let seen = self.play_seen.load(Ordering::Relaxed);
        (util::now_unix() < seen + PLAY_IDLE_SECS).then(|| self.play_head.load(Ordering::Relaxed))
    }

    /// The player needs the bytes from `at` on; `jump` when they are neither
    /// there nor on their way.
    pub fn play_from(&self, at: u64, jump: bool) {
        self.play_head.store(at, Ordering::Relaxed);
        self.play_seen.store(util::now_unix(), Ordering::Relaxed);
        if jump {
            self.play_epoch.fetch_add(1, Ordering::Relaxed);
            // With idle connections gone, start some to fetch it.
            self.resized.notify_one();
        }
    }

    /// Asks a running download to use `connections` from now on. More are
    /// started at once; extra ones finish the bytes in hand, hand back the
    /// rest of their range and stop. No data is lost and nothing reconnects.
    pub fn resize(&self, connections: usize) {
        self.desired_connections.store(connections.clamp(1, 64), Ordering::Relaxed);
        // The user decided: the auto-tuner steps aside.
        self.target_connections.store(0, Ordering::Relaxed);
        self.resized.notify_one();
    }

    pub fn total(&self) -> Option<u64> {
        Some(self.total.load(Ordering::Relaxed)).filter(|&t| t != u64::MAX)
    }
}

pub(crate) struct Job {
    pub url: Url,
    pub options: DownloadOptions,
    pub config: Config,
    pub client: Client,
    /// The ways out to the network (one, unless several adapters are in use).
    pub links: Arc<LinkPool>,
    pub global_limiter: Arc<RateLimiter>,
    pub connection_budget: Arc<crate::net::ConnectionBudget>,
    /// Shared by the downloads of this download's queue.
    pub queue_limiter: Arc<RateLimiter>,
    pub shared: Arc<Shared>,
    pub cancel: CancellationToken,
    pub hooks: Arc<dyn Hooks>,
    /// Resume when only the size matches (the user replaced the link).
    pub relaxed_resume: bool,
}

#[derive(Debug)]
pub(crate) enum Outcome {
    Completed { path: PathBuf, total: u64, verified: bool },
    Cancelled,
    Failed(Error),
}

pub(crate) async fn run(job: Job) -> Outcome {
    let result = match run_inner(&job, false).await {
        Err(Error::Http(416)) if !job.cancel.is_cancelled() => restart_rejected_ranges(&job).await,
        result => result,
    };
    match result {
        Ok(outcome) => outcome,
        Err(_) if job.cancel.is_cancelled() => Outcome::Cancelled,
        Err(Error::Cancelled) => Outcome::Cancelled,
        Err(e) if job.config.proxy.is_some() && matches!(e, Error::Network(_) | Error::Timeout) => {
            let proxy = job.config.proxy.as_deref().and_then(|value| Url::parse(value).ok());
            let host = proxy.as_ref().and_then(Url::host_str).unwrap_or("configured proxy");
            let port =
                proxy.as_ref().and_then(Url::port_or_known_default).map_or(String::new(), |port| format!(":{port}"));
            Outcome::Failed(Error::Network(format!(
                "Could not download through proxy {host}{port}. Check the proxy address and connection, then retry. {e}"
            )))
        }
        Err(e) => Outcome::Failed(e),
    }
}

/// A 416 invalidates saved offsets. Drain has completed before this one-time reset.
async fn restart_rejected_ranges(job: &Job) -> Result<Outcome, Error> {
    let destination = job.shared.destination.lock_ok().clone().ok_or(Error::Http(416))?;
    job.hooks.on_notice("The server rejected the saved byte ranges (HTTP 416). Downloading again from byte zero without range requests.");
    let paths = [control::part_path(&destination), control::meta_path(&destination)];
    tokio::task::spawn_blocking(move || {
        for path in paths {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    })
    .await
    .map_err(std::io::Error::other)??;
    *job.shared.table.lock_ok() = SegmentTable::single(job.shared.total().unwrap_or(UNBOUNDED));
    job.hooks.on_status(Status::Connecting);
    run_inner(job, true).await
}

/// Request headers for a download: custom headers, `Referer` and `User-Agent`.
pub(crate) fn request_headers(options: &DownloadOptions) -> HeaderMap {
    let mut headers = build_headers(&options.headers);
    if let Some(referrer) = options.referrer.as_deref().and_then(|r| HeaderValue::from_bytes(r.as_bytes()).ok()) {
        headers.insert(header::REFERER, referrer);
    }
    if let Some(ua) = options.user_agent.as_deref().and_then(|u| HeaderValue::from_bytes(u.as_bytes()).ok()) {
        headers.insert(header::USER_AGENT, ua);
    }
    headers
}

async fn run_inner(job: &Job, force_single_stream: bool) -> Result<Outcome, Error> {
    job.shared.retry_limit.store(job.config.max_retries as usize, Ordering::Relaxed);
    let headers = request_headers(&job.options);
    let probe = match probe_with_retry(job, &job.url, &headers).await {
        // The stable link stopped working (a one-time link the browser used
        // up): the address the browser was finally sent to may still work.
        Err(e @ Error::Http(400..=499)) => match fallback(job) {
            Some(url) => probe_with_retry(job, &url, &headers).await.map_err(|_| e)?,
            None => return Err(e),
        },
        other => other?,
    };
    if crate::hls::is_playlist(&job.url, &probe) {
        return crate::hls::run(job, &headers, probe).await;
    }
    if probe.total == Some(0) && !job.options.allow_empty {
        return Err(Error::Unsupported("The server offers an empty file. Check the link, or enable Allow empty file in Properties to confirm and retry.".into()));
    }
    let dest = job.hooks.on_probe(&probe);
    *job.shared.destination.lock_ok() = Some(dest.clone());
    let part = control::part_path(&dest);
    let meta = control::meta_path(&dest);
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)?;
    }

    let ranged = !force_single_stream && probe.ranges && probe.total.is_some_and(|t| t > 0);
    let min_split = job.config.min_split_size;
    let connections = job.options.connections.unwrap_or(job.config.connections).clamp(1, 64);

    // Partial data on disk is never thrown away silently: if it can't be
    // continued, stop and let the user decide (resume anyway, new link, restart).
    let existing = ControlFile::load(&meta).filter(|_| part.exists());
    let resumed = match existing {
        None => None,
        Some(_) if !ranged => return Err(Error::ResumeUnsupported),
        Some(c) if c.total != probe.total => {
            let show = |t: Option<u64>| t.map_or("unknown".into(), util::format_bytes);
            return Err(Error::SizeChanged { old: show(c.total), new: show(probe.total) });
        }
        Some(c)
            if !job.relaxed_resume
                && !c.matches(probe.total, probe.etag.as_deref(), probe.last_modified.as_deref()) =>
        {
            return Err(Error::RemoteChanged);
        }
        Some(c) => {
            let table = SegmentTable::from_persisted(&c.segments, probe.total.unwrap_or(0))
                .ok_or_else(|| Error::Io("the progress file is damaged".into()))?;
            // A partial file cut short or replaced since would finish with holes.
            let needed = c.segments.iter().map(|&(start, _, written)| start + written).max().unwrap_or(0);
            if std::fs::metadata(&part)?.len() < needed {
                return Err(Error::Io(
                    "the partial file is shorter than the progress file says; restart the download".into(),
                ));
            }
            Some(table)
        }
    };
    let fresh = resumed.is_none();
    // A ranged download always has a progress record beside its data, so data
    // without a usable one must not be overwritten. A server without ranges
    // never had one: its leftovers are simply downloaded again.
    if fresh {
        if (ranged || meta.exists()) && std::fs::metadata(&part).is_ok_and(|m| m.len() > 0) {
            return Err(Error::Io(
                "the partial file has data but no usable progress record; keep it or choose Start over to download again"
                    .into(),
            ));
        }
        fsio::remove_if_present(&part)?;
    }
    let table = match (resumed, probe.total) {
        (Some(t), _) => t,
        (None, Some(total)) if ranged => SegmentTable::split_evenly(total, connections, min_split),
        (None, total) => SegmentTable::single(total.unwrap_or(UNBOUNDED)),
    };

    // Fail early instead of filling the disk.
    if let Some(total) = probe.total {
        let needed = total.saturating_sub(table.written());
        let dir = dest.parent().unwrap_or(Path::new("."));
        // A sparse pre-allocated file doesn't reserve space, so count what's missing.
        if let Some(available) = fsio::free_space(dir)
            && available < needed.saturating_add(8 << 20)
        {
            return Err(Error::DiskFull {
                needed: util::format_bytes(needed),
                available: util::format_bytes(available),
            });
        }
    }

    let file = fsio::open_partial(&part, fresh)?;
    if fresh && ranged {
        fsio::preallocate(&file, probe.total.unwrap_or(0))?;
    }

    let remaining = probe.total.map_or(u64::MAX, |t| t.saturating_sub(table.written()));
    let shared = &job.shared;
    *shared.table.lock_ok() = table;
    shared.total.store(probe.total.unwrap_or(u64::MAX), Ordering::Relaxed);
    shared.resumable.store(ranged, Ordering::Relaxed);
    job.hooks.on_status(Status::Downloading);

    let mut ctl = ControlFile::new(job.url.to_string(), probe.total, probe.etag.clone(), probe.last_modified.clone());
    if ranged {
        ctl.segments = shared.table.lock_ok().to_persisted();
        ctl.save(&meta)?;
    }

    let mut max_workers = if ranged { (remaining / min_split).clamp(1, connections as u64) as usize } else { 1 };
    let lanes = build_lanes(job, &probe, &headers, ranged).await;
    // Every lane should get a connection, whatever the configured count.
    if ranged {
        max_workers = max_workers.max(lanes.len().min(64));
    }
    // Auto-tuning: begin modestly and grow while more connections still help.
    let start = TUNE_START.max(lanes.len());
    let mut tuned = ranged && job.config.auto_tune && job.options.connections.is_none() && max_workers > start;
    let mut spawned = if tuned { start } else { max_workers };
    // A change asked for before the connections even started.
    let early = shared.desired_connections.load(Ordering::Relaxed);
    if ranged && early > 0 {
        tuned = false;
        spawned = early.max(1);
        max_workers = spawned;
    }
    job.shared.target_connections.store(if tuned { spawned } else { 0 }, Ordering::Relaxed);
    *job.shared.lanes.lock_ok() = lanes.iter().map(|l| Arc::clone(&l.stat)).collect();
    let file = Arc::new(file);
    let ctx = Arc::new(WorkerCtx {
        client: job.client.clone(),
        url: std::sync::RwLock::new(probe.final_url.clone()),
        origin: job.url.clone(),
        redirected: probe.final_url != job.url,
        total: probe.total,
        relinks: tokio::sync::Mutex::new(0),
        headers,
        ranged,
        etag: probe.etag.clone(),
        file: Arc::clone(&file),
        shared: Arc::clone(shared),
        global: Arc::clone(&job.global_limiter),
        connection_budget: Arc::clone(&job.connection_budget),
        queue: Arc::clone(&job.queue_limiter),
        lanes,
        default_route: AtomicBool::new(false),
        stop: job.cancel.child_token(),
        since: Instant::now(),
        min_split,
        max_retries: job.config.max_retries,
        read_timeout: Duration::from_secs(job.config.read_timeout_secs),
        header_timeout: Duration::from_secs(job.config.read_timeout_secs.min(15)),
    });

    let mut set = JoinSet::new();
    for n in 0..spawned {
        set.spawn(worker(Arc::clone(&ctx), n));
    }
    // Spreads connections started later over the lanes, like the first ones.
    let mut next_index = spawned;
    let mut tuner = Tuner::default();
    let mut tick = tokio::time::interval(CHECKPOINT_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut first_error: Option<Error> = None;
    let mut tune_tick = tokio::time::interval(TUNE_INTERVAL);
    tune_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            joined = set.join_next() => match joined {
                None => break,
                Some(Ok(Ok(()))) => {}
                Some(Ok(Err(e))) => {
                    if !e.is_retryable() {
                        ctx.stop.cancel(); // fatal for the whole download
                    }
                    first_error.get_or_insert(e);
                }
                Some(Err(join)) => {
                    ctx.stop.cancel();
                    first_error.get_or_insert(Error::Io(format!("connection task failed: {join}")));
                }
            },
            _ = tick.tick(), if ranged => {
                if let Err(e) = checkpoint(&mut ctl, shared, &meta, &file).await {
                    ctx.stop.cancel();
                    first_error.get_or_insert(e);
                }
            },
            _ = tune_tick.tick(), if tuned && spawned < max_workers => {
                let moved = shared.transferred.load(Ordering::Relaxed);
                if !ctx.stop.is_cancelled() && !shared.table.lock_ok().is_complete() {
                    match tuner.step(moved, spawned, max_workers) {
                        Tune::Grow(add) => {
                            for _ in 0..add {
                                set.spawn(worker(Arc::clone(&ctx), next_index));
                                next_index += 1;
                            }
                            spawned += add;
                            shared.target_connections.store(spawned, Ordering::Relaxed);
                        }
                        // Growth stopped helping: this is the right count.
                        Tune::Settled => max_workers = spawned,
                        Tune::Wait => {}
                    }
                }
            }
            // The user changed the connection count, or switched a lane back on.
            _ = shared.resized.notified(), if ranged => {
                tuned = false;
                let want = shared.desired_connections.load(Ordering::Relaxed);
                if want > 0 {
                    max_workers = want;
                }
                let live = shared.workers.load(Ordering::Relaxed);
                if !ctx.stop.is_cancelled() && !shared.table.lock_ok().is_complete() {
                    // A lane switched back on gets connections of its own; the
                    // extra ones are trimmed from the busiest lanes as they retire.
                    let idle_lanes: Vec<usize> = ctx
                        .lanes
                        .iter()
                        .enumerate()
                        .filter(|(_, l)| l.stat.is_alive() && l.stat.workers.load(Ordering::Relaxed) == 0)
                        .map(|(i, _)| i)
                        .collect();
                    let mut add = max_workers.saturating_sub(live);
                    if add == 0 && !idle_lanes.is_empty() && live > 0 {
                        add = idle_lanes.len().min(max_workers);
                    }
                    for k in 0..add {
                        let first = idle_lanes.get(k).copied().unwrap_or(next_index);
                        set.spawn(worker(Arc::clone(&ctx), first));
                        next_index += 1;
                    }
                }
            }
        }
    }
    drop(ctx);

    if !shared.table.lock_ok().is_complete() {
        if ranged {
            // Keep every byte that made it to disk, whatever went wrong.
            checkpoint(&mut ctl, shared, &meta, &file).await?;
        }
        if job.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        return Err(first_error.unwrap_or_else(|| Error::Network("connections closed before completion".into())));
    }

    if ranged && job.options.checksum.is_some() {
        // Should the check fail (or be interrupted), nothing has to be fetched again.
        checkpoint(&mut ctl, shared, &meta, &file).await?;
    }
    finalize(job, &probe, file, &dest, &part, &meta).await
}

/// A login or "link expired" page that arrived under the name of a file that
/// can't be a page, like `photos.zip`.
fn is_stray_web_page(part: &Path, dest: &Path) -> bool {
    use std::io::Read;
    const NEVER_PAGES: &[&str] = &[
        "zip", "rar", "7z", "gz", "tgz", "bz2", "xz", "zst", "tar", "exe", "msi", "msix", "dmg", "pkg", "deb", "rpm",
        "appimage", "apk", "ipa", "jar", "iso", "img", "bin", "pdf", "epub", "doc", "docx", "xls", "xlsx", "ppt",
        "pptx", "mp4", "m4v", "mkv", "webm", "avi", "mov", "wmv", "flv", "ts", "mp3", "m4a", "aac", "flac", "wav",
        "ogg", "opus", "jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "psd", "ttf", "otf", "torrent",
    ];
    let ext = dest.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !NEVER_PAGES.contains(&ext.as_str()) {
        return false;
    }
    let mut head = Vec::new();
    if std::fs::File::open(part).and_then(|f| f.take(512).read_to_end(&mut head)).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&head).trim_start_matches('\u{feff}').trim_start().to_ascii_lowercase();
    text.starts_with("<!doctype html") || text.starts_with("<html")
}

/// Whether a link points at this very computer.
pub(crate) fn is_this_computer(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    }
}

pub(crate) async fn finalize(
    job: &Job,
    probe: &Probe,
    file: Arc<std::fs::File>,
    dest: &Path,
    part: &Path,
    meta: &Path,
) -> Result<Outcome, Error> {
    let written = job.shared.table.lock_ok().written();
    if let Some(expected) = probe.total
        && expected != written
    {
        return Err(Error::SizeMismatch { expected, actual: written });
    }
    job.shared.total.store(written, Ordering::Relaxed);

    // Without a known size, a retry starts over at byte 0; an attempt that got
    // further before it broke must not leave its tail behind. Then flush and
    // close the handle (Windows can't rename an open file).
    let size_unknown = probe.total.is_none();
    tokio::task::spawn_blocking(move || {
        if size_unknown {
            file.set_len(written)?;
        }
        file.sync_all()
    })
    .await
    .map_err(std::io::Error::other)??;

    let (check, name) = (part.to_path_buf(), dest.to_path_buf());
    if tokio::task::spawn_blocking(move || is_stray_web_page(&check, &name)).await.map_err(std::io::Error::other)? {
        // Worth nothing as partial data either: a fresh link starts from zero.
        let _ = std::fs::remove_file(part);
        let _ = std::fs::remove_file(meta);
        return Err(Error::WebPage);
    }

    let verified = match job.options.checksum.clone() {
        Some(checksum) => {
            job.hooks.on_status(Status::Verifying);
            let path = part.to_path_buf();
            let res =
                tokio::task::spawn_blocking(move || checksum.verify(&path)).await.map_err(std::io::Error::other)?;
            // Both files stay on a mismatch: with a corrected checksum the data
            // is only checked again, and "Start over" fetches it anew.
            res?;
            true
        }
        None => false,
    };

    let requested_destination = dest.to_path_buf();
    let (from, dest) = (part.to_path_buf(), dest.to_path_buf());
    let overwrite = job.options.existing.unwrap_or(job.config.existing_file) == ExistingFile::Overwrite;
    let final_path = tokio::task::spawn_blocking(move || {
        if overwrite {
            fsio::rename(&from, &dest)?;
            return Ok::<_, std::io::Error>(dest);
        }
        let dir = dest.parent().unwrap_or(Path::new("."));
        let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        loop {
            let candidate = filename::unique_path(dir, &name, |p| p.symlink_metadata().is_ok());
            match fsio::rename_noreplace(&from, &candidate) {
                Ok(()) => return Ok(candidate),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    })
    .await
    .map_err(std::io::Error::other)??;
    if final_path != requested_destination {
        job.hooks.on_notice(&format!(
            "The destination name was already in use. Saved as {}.",
            final_path.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    let _ = std::fs::remove_file(meta);
    if let Some(lm) = &probe.last_modified {
        fsio::set_mtime_from_http(&final_path, lm);
    }
    if job.config.mark_from_internet && !is_this_computer(&job.url) {
        fsio::mark_from_internet(&final_path);
    }
    Ok(Outcome::Completed { path: final_path, total: written, verified })
}

/// Records the finished ranges. They are read first and the data is flushed
/// afterwards, so the control file never claims bytes a crash or power cut
/// could still lose. The flush runs on the blocking pool.
async fn checkpoint(
    ctl: &mut ControlFile,
    shared: &Shared,
    meta: &Path,
    file: &Arc<std::fs::File>,
) -> Result<(), Error> {
    let segments = shared.table.lock_ok().to_persisted();
    let flushed = Arc::clone(file);
    tokio::task::spawn_blocking(move || flushed.sync_data()).await.map_err(std::io::Error::other)??;
    ctl.segments = segments;
    let (ctl, meta) = (ctl.clone(), meta.to_path_buf());
    tokio::task::spawn_blocking(move || ctl.save(&meta)).await.map_err(std::io::Error::other)??;
    Ok(())
}

/// Same scheme, host and port.
pub(crate) fn same_origin(a: &Url, b: &Url) -> bool {
    a.origin() == b.origin()
}

/// The request headers minus the ones that carry credentials.
pub(crate) fn without_credentials(mut headers: HeaderMap) -> HeaderMap {
    headers.remove(header::COOKIE);
    headers.remove(header::AUTHORIZATION);
    headers.remove(header::PROXY_AUTHORIZATION);
    headers
}

pub(crate) fn build_headers(pairs: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        if let (Ok(k), Ok(v)) =
            (HeaderName::from_bytes(k.trim().as_bytes()), HeaderValue::from_bytes(v.trim().as_bytes()))
        {
            map.append(k, v);
        }
    }
    map
}

/// The browser's final address for a captured download, if there is one.
fn fallback(job: &Job) -> Option<Url> {
    job.options.fallback_url.as_deref().and_then(|u| Url::parse(u).ok()).filter(|u| *u != job.url)
}

/// Quick tries at first contact while the engine can come back to it later.
const PROBE_RETRIES: u32 = 2;
/// Longest wait a server can ask for while the download keeps its slot.
const PROBE_WAIT_SECS: u64 = 5;

/// Asks the server about the file. With automatic retries on, a server that
/// can't be reached fails after a few seconds: the download then waits outside
/// the queue's slots, with its reason shown, and the next one gets its turn.
async fn probe_with_retry(job: &Job, url: &Url, headers: &HeaderMap) -> Result<Probe, Error> {
    let comes_back = job.config.auto_retry > 0;
    let retries = if comes_back { job.config.max_retries.min(PROBE_RETRIES) } else { job.config.max_retries };
    job.shared.retry_limit.store(retries as usize, Ordering::Relaxed);
    let mut attempt = 0;
    loop {
        let result = tokio::select! {
            biased;
            _ = job.cancel.cancelled() => return Err(Error::Cancelled),
            // A server that accepts the connection and never answers must not
            // leave the download "Connecting" forever.
            r = tokio::time::timeout(Duration::from_secs(job.config.read_timeout_secs), probe::probe(&job.client, url, headers)) => r.unwrap_or(Err(Error::Timeout)),
        };
        match result {
            Ok(p) => {
                job.shared.retry_attempt.store(0, Ordering::Relaxed);
                job.shared.retry_limit.store(job.config.max_retries as usize, Ordering::Relaxed);
                return Ok(p);
            }
            Err(e)
                if e.is_retryable()
                    && attempt < retries
                    && !(comes_back && (e == Error::Timeout || e.retry_after() > Some(PROBE_WAIT_SECS))) =>
            {
                attempt += 1;
                job.shared.retry_attempt.store(attempt as usize, Ordering::Relaxed);
                job.shared.retrying.fetch_add(1, Ordering::Relaxed);
                let retry = backoff(attempt, e.retry_after(), &job.cancel).await;
                job.shared.retrying.fetch_sub(1, Ordering::Relaxed);
                retry?;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Exponential back-off (0.5 s · 2ⁿ, capped at 30 s) with up to 50 % jitter.
pub(crate) async fn backoff(attempt: u32, server_asked: Option<u64>, cancel: &CancellationToken) -> Result<(), Error> {
    let base = (500u64 << attempt.min(6)).min(30_000);
    let mut delay = Duration::from_millis(base + util::jitter_ms(base / 2));
    // A server that says how long to wait is obeyed.
    if let Some(secs) = server_asked {
        delay = delay.max(Duration::from_secs(secs));
    }
    tokio::select! {
        _ = cancel.cancelled() => Err(Error::Cancelled),
        _ = tokio::time::sleep(delay) => Ok(()),
    }
}

struct WorkerCtx {
    client: Client,
    /// Where segments are fetched: the link after redirects. A signed link
    /// that expires (GitHub, S3) is replaced by a fresh one, see [`relink`].
    url: std::sync::RwLock<Url>,
    /// The link as added, which hands out fresh redirects.
    origin: Url,
    redirected: bool,
    total: Option<u64>,
    /// Fresh redirects fetched so far.
    relinks: tokio::sync::Mutex<u32>,
    /// All request headers; credentials are dropped for other hosts.
    headers: HeaderMap,
    ranged: bool,
    etag: Option<String>,
    file: Arc<std::fs::File>,
    shared: Arc<Shared>,
    global: Arc<RateLimiter>,
    connection_budget: Arc<crate::net::ConnectionBudget>,
    queue: Arc<RateLimiter>,
    lanes: Vec<Lane>,
    /// The chosen adapters can't reach the server (one lost its address or
    /// its internet): connections leave through the system's default route.
    default_route: AtomicBool,
    stop: CancellationToken,
    since: Instant,
    min_split: u64,
    max_retries: u32,
    read_timeout: Duration,
    /// Time allowed until response headers arrive; stalled servers are detected sooner.
    header_timeout: Duration,
}

/// Most fresh redirects fetched for one run of a download.
const MAX_RELINKS: u32 = 50;

impl WorkerCtx {
    fn table(&self) -> std::sync::MutexGuard<'_, SegmentTable> {
        self.shared.table.lock_ok()
    }

    fn current_url(&self) -> Url {
        self.url.read_ok().clone()
    }

    /// Where `lane` fetches from.
    fn lane_url(&self, lane: &Lane) -> Url {
        lane.mirror_url.clone().unwrap_or_else(|| self.current_url())
    }

    /// The client `lane` connects with.
    fn lane_client<'a>(&'a self, lane: &'a Lane) -> &'a Client {
        if self.default_route.load(Ordering::Relaxed) { &self.client } else { &lane.link.client }
    }

    /// The local address `lane` connects from, if it is tied to one.
    fn lane_address(&self, lane: &Lane) -> Option<std::net::IpAddr> {
        lane.link.address.filter(|_| !self.default_route.load(Ordering::Relaxed))
    }

    fn alive_lanes(&self) -> usize {
        self.lanes.iter().filter(|l| l.stat.is_alive()).count()
    }

    /// The first lane at or after `from` (wrapping) that is still alive.
    fn alive_lane(&self, from: usize) -> usize {
        let n = self.lanes.len();
        (0..n).map(|i| (from + i) % n).find(|&i| self.lanes[i].stat.is_alive()).unwrap_or(from % n)
    }

    /// Request headers for `url`: cookies and passwords belong to the host
    /// they were meant for, not to wherever a redirect ends up.
    fn headers_for(&self, url: &Url) -> HeaderMap {
        if same_origin(&self.origin, url) { self.headers.clone() } else { without_credentials(self.headers.clone()) }
    }

    /// Whether `e` may mean that the redirected link expired. Signed links
    /// (GitHub release assets, S3, CDNs) stop working after a few minutes;
    /// open connections keep going, but every new range request is refused.
    fn link_expired(&self, e: &Error) -> bool {
        self.redirected && matches!(e, Error::Http(401 | 403 | 404 | 410))
    }

    /// Asks the original link for a fresh redirect, after `failed` stopped
    /// working, and checks that it still serves the same file. Several
    /// connections may fail at once: only the first one asks.
    async fn relink(&self, failed: &Url) -> Result<(), Error> {
        let mut count = self.relinks.lock().await;
        if self.current_url() != *failed {
            return Ok(()); // another connection already got a fresh one
        }
        if *count >= MAX_RELINKS {
            return Err(Error::Http(403));
        }
        *count += 1;
        let probe = tokio::select! {
            biased;
            _ = self.stop.cancelled() => return Err(Error::Cancelled),
            r = tokio::time::timeout(self.read_timeout, probe::probe(&self.client, &self.origin, &self.headers)) => {
                r.map_err(|_| Error::Timeout)??
            }
        };
        if probe.total != self.total {
            let show = |t: Option<u64>| t.map_or("unknown".into(), util::format_bytes);
            return Err(Error::SizeChanged { old: show(self.total), new: show(probe.total) });
        }
        if let (Some(a), Some(b)) = (&self.etag, &probe.etag)
            && a != b
        {
            return Err(Error::RemoteChanged);
        }
        *self.url.write_ok() = probe.final_url;
        Ok(())
    }
}

/// One connection: claims segments (stealing work when idle) until none are left.
/// `first_lane` spreads connections over the lanes; a connection moves to
/// another lane when its own keeps failing.
async fn worker(ctx: Arc<WorkerCtx>, first_lane: usize) -> Result<(), Error> {
    let mut lane = ctx.alive_lane(first_lane);
    ctx.lanes[lane].stat.workers.fetch_add(1, Ordering::Relaxed);
    ctx.shared.workers.fetch_add(1, Ordering::Relaxed);
    let mut flow = Flow::Run;
    let result = work(&ctx, &mut lane, &mut flow).await;
    ctx.lanes[lane].stat.workers.fetch_sub(1, Ordering::Relaxed);
    // A retiring connection already gave up its place in the count.
    if flow != Flow::Retire {
        ctx.shared.workers.fetch_sub(1, Ordering::Relaxed);
    }
    result
}

/// Why a connection stopped streaming its segment early, apart from errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Run,
    /// Fewer connections were asked for: this one stops.
    Retire,
    /// Its lane was switched off: it carries on over another one.
    LaneOff,
    /// A player jumped elsewhere: its bytes come first.
    Play,
}

impl WorkerCtx {
    fn claim(&self) -> Option<usize> {
        let mut table = self.table();
        if let Some(head) = self.shared.playhead().filter(|_| self.ranged) {
            // About two seconds of work each: the connections then fill the
            // stretch right after the playhead together, however slow one is.
            let moved = self.shared.transferred.load(Ordering::Relaxed) as f64;
            let each = moved / self.since.elapsed().as_secs_f64().max(0.5) / table.active().max(1) as f64;
            let chunk = ((each * 2.0) as u64).clamp(128 << 10, 8 << 20);
            if let Some(i) = table.claim_from(head, chunk) {
                return Some(i);
            }
        }
        table.claim(self.min_split)
    }

    /// Whether this connection should stop because the user lowered the
    /// connection count. Connections on the lanes with the most of them go
    /// first, so the remaining ones stay spread over every link. Takes its
    /// place out of the count when it says yes, so exactly the surplus stops.
    fn should_retire(&self, lane: usize) -> bool {
        let want = self.shared.desired_connections.load(Ordering::Relaxed);
        if want == 0 {
            return false;
        }
        let workers = &self.shared.workers;
        if workers.load(Ordering::Relaxed) <= want {
            return false;
        }
        let mine = self.lanes[lane].stat.workers.load(Ordering::Relaxed);
        let busier =
            self.lanes.iter().filter(|l| l.stat.is_alive()).any(|l| l.stat.workers.load(Ordering::Relaxed) > mine);
        if self.lanes[lane].stat.is_alive() && busier {
            return false; // a busier lane gives one up first
        }
        let mut live = workers.load(Ordering::Relaxed);
        while live > want {
            match workers.compare_exchange_weak(live, live - 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return true,
                Err(now) => live = now,
            }
        }
        false
    }
}

async fn work(ctx: &Arc<WorkerCtx>, lane: &mut usize, flow: &mut Flow) -> Result<(), Error> {
    loop {
        if ctx.stop.is_cancelled() {
            return Ok(());
        }
        // Between segments is the cheapest moment to bow out.
        if ctx.ranged && ctx.should_retire(*lane) {
            *flow = Flow::Retire;
            return Ok(());
        }
        let Some(idx) = ctx.claim() else { return Ok(()) };
        let mut attempt = 0;
        // Bytes of the whole download at this connection's last failure.
        let mut moved_by = u64::MAX;
        loop {
            if !ctx.lanes[*lane].stat.is_alive() {
                let next = ctx.alive_lane(*lane);
                ctx.lanes[*lane].stat.workers.fetch_sub(1, Ordering::Relaxed);
                ctx.lanes[next].stat.workers.fetch_add(1, Ordering::Relaxed);
                *lane = next;
            }
            let this = &ctx.lanes[*lane];
            let before = ctx.table().segments[idx].written;
            let url = ctx.lane_url(this);
            let adapter_bound = ctx.lane_address(this).is_some();
            match fetch_segment(ctx, idx, this, *lane, &url, flow).await {
                Ok(()) => {
                    ctx.table().segments[idx].active = false;
                    break;
                }
                // Its lane was switched off: the top of the loop moves it to a
                // live lane and it continues the same range from where it got.
                Err(Error::Cancelled) if *flow == Flow::LaneOff && !ctx.stop.is_cancelled() => {
                    *flow = Flow::Run;
                    attempt = 0;
                }
                Err(Error::Cancelled) if *flow == Flow::Play && !ctx.stop.is_cancelled() => {
                    *flow = Flow::Run;
                    ctx.table().release(idx);
                    break; // the outer loop claims what the player needs
                }
                Err(Error::Cancelled) => {
                    ctx.table().release(idx);
                    return Ok(());
                }
                Err(e) if this.mirror_url.is_none() && this.helper.is_none() && ctx.link_expired(&e) => {
                    match ctx.relink(&url).await {
                        Ok(()) => {} // try again with the fresh link
                        Err(Error::Cancelled) => {
                            ctx.table().release(idx);
                            return Ok(());
                        }
                        Err(fresh) => {
                            ctx.table().release(idx);
                            // The original error explains more than a failed second look.
                            return Err(if fresh.is_retryable() { e } else { fresh });
                        }
                    }
                }
                Err(e) => {
                    let progressed = ctx.table().segments[idx].written > before;
                    if progressed {
                        attempt = 0; // made progress: the connection is flaky, not dead
                    }
                    // Another lane can carry on where this one gave up: a mirror
                    // that serves something else, a network link that went down.
                    if ctx.alive_lanes() > 1 && (!e.is_retryable() || (!progressed && attempt >= 2)) {
                        this.stat.failed.store(true, Ordering::Relaxed);
                        *this.stat.reason.lock_ok() = Some(e.to_string());
                        attempt = 0;
                        continue; // the top of the loop moves to a live lane
                    }
                    // No adapter left that works, but the computer may still be
                    // online: Wi-Fi that reconnected has a new address.
                    if adapter_bound && !progressed && attempt >= 2 && matches!(e, Error::Network(_) | Error::Timeout) {
                        ctx.default_route.store(true, Ordering::Relaxed);
                        attempt = 0;
                        continue;
                    }
                    if !e.is_retryable() || attempt >= ctx.max_retries {
                        ctx.table().release(idx);
                        return Err(e);
                    }
                    // Servers that cap connections per client stall or reject the
                    // extra ones. If this connection keeps failing while siblings
                    // are healthy, bow out; they will steal its range.
                    // In an outage nobody is, so everyone stays and waits.
                    let moved = ctx.shared.transferred.load(Ordering::Relaxed);
                    let siblings_healthy = moved > moved_by;
                    moved_by = moved;
                    if !progressed && attempt >= 2 && siblings_healthy {
                        let mut t = ctx.table();
                        if t.active() > 1 {
                            t.release(idx);
                            return Ok(());
                        }
                    }
                    attempt += 1;
                    ctx.shared.retry_attempt.fetch_max(attempt as usize, Ordering::Relaxed);
                    ctx.shared.retrying.fetch_add(1, Ordering::Relaxed);
                    // After an outage, the first connection that gets through
                    // tells the others, so the speed is back at once.
                    let outage = !siblings_healthy && matches!(e, Error::Network(_) | Error::Timeout);
                    if outage {
                        ctx.shared.outage.store(true, Ordering::Relaxed);
                    }
                    let waited = tokio::select! {
                        w = backoff(attempt, e.retry_after(), &ctx.stop) => w,
                        () = ctx.shared.recovered.notified(), if outage => Ok(()),
                    };
                    ctx.shared.retrying.fetch_sub(1, Ordering::Relaxed);
                    if waited.is_err() {
                        ctx.table().release(idx);
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// Streams one segment into the file. Returns `Ok` once the segment's
/// (possibly shrunk) end is reached.
async fn fetch_segment(
    ctx: &WorkerCtx,
    idx: usize,
    lane: &Lane,
    lane_idx: usize,
    url: &Url,
    flow: &mut Flow,
) -> Result<(), Error> {
    let (offset, end) = {
        let mut t = ctx.table();
        let s = &mut t.segments[idx];
        if !ctx.ranged {
            s.written = 0; // can't resume without range support
        }
        s.received = s.written;
        (s.cursor(), s.end)
    };
    if offset >= end {
        return Ok(());
    }
    let epoch = ctx.shared.play_epoch.load(Ordering::Relaxed);

    let _permits = ctx.connection_budget.acquire(url, &ctx.stop).await?;
    let mut stream: ftp::ByteStream = if url.scheme() == "ftp" {
        tokio::select! {
            biased;
            _ = ctx.stop.cancelled() => return Err(Error::Cancelled),
            r = tokio::time::timeout(ctx.header_timeout, ftp::open(url, offset, ctx.lane_address(lane))) => {
                r.map_err(|_| Error::Timeout)??
            }
        }
    } else {
        open_http(ctx, lane, url, offset, end).await?
    };
    let mut buf = Vec::with_capacity(WRITE_BUFFER);
    let mut buf_offset = offset;
    let result = loop {
        let next = tokio::select! {
            biased;
            _ = ctx.stop.cancelled() => break Err(Error::Cancelled),
            n = tokio::time::timeout(ctx.read_timeout, stream.next()) => n,
        };
        let chunk = match next {
            Err(_) => break Err(Error::Timeout),
            Ok(None) => break Ok(false),
            Ok(Some(Err(e))) => break Err(e),
            Ok(Some(Ok(chunk))) => chunk,
        };
        if ctx.shared.outage.load(Ordering::Relaxed) && ctx.shared.outage.swap(false, Ordering::Relaxed) {
            ctx.shared.recovered.notify_waiters();
        }
        // Speed limits may make this wait a while; pausing must not.
        tokio::select! {
            biased;
            _ = ctx.stop.cancelled() => break Err(Error::Cancelled),
            _ = async {
                ctx.shared.limiter.acquire(chunk.len()).await;
                lane.link.limiter.acquire(chunk.len()).await;
                ctx.queue.acquire(chunk.len()).await;
                ctx.global.acquire(chunk.len()).await;
            } => {}
        }

        let (take, reached_end) = {
            let mut t = ctx.table();
            let s = &mut t.segments[idx];
            // `end` may have shrunk because another connection stole our tail.
            let take = s.remaining().min(chunk.len() as u64) as usize;
            s.received += take as u64;
            (take, s.cursor() >= s.end)
        };
        ctx.shared.transferred.fetch_add(take as u64, Ordering::Relaxed);
        lane.stat.bytes.fetch_add(take as u64, Ordering::Relaxed);
        lane.link.bytes.fetch_add(take as u64, Ordering::Relaxed);
        buf.extend_from_slice(&chunk[..take]);

        let enough = if ctx.shared.playhead().is_some() { PLAY_BUFFER } else { WRITE_BUFFER };
        if buf.len() >= enough || reached_end {
            let len = buf.len() as u64;
            match flush(ctx, idx, buf_offset, std::mem::take(&mut buf)).await {
                Ok(b) => {
                    buf = b;
                    buf_offset += len;
                }
                Err(e) => break Err(e),
            }
        }
        if reached_end {
            break Ok(true);
        }
        // Live changes from the user. The bytes in hand are written below.
        if ctx.ranged {
            if lane.stat.disabled.load(Ordering::Relaxed) && ctx.alive_lanes() > 0 {
                *flow = Flow::LaneOff;
                break Err(Error::Cancelled);
            }
            if ctx.should_retire(lane_idx) {
                *flow = Flow::Retire;
                break Err(Error::Cancelled);
            }
            if ctx.shared.play_epoch.load(Ordering::Relaxed) != epoch {
                let head = ctx.shared.play_head.load(Ordering::Relaxed);
                let (at, end) = {
                    let t = ctx.table();
                    (t.segments[idx].cursor(), t.segments[idx].end)
                };
                if !(at <= head && head < end && head - at < PLAY_NEAR) {
                    *flow = Flow::Play;
                    break Err(Error::Cancelled);
                }
            }
        }
    };

    // Whatever arrived before an error is valid data; keep it.
    if !buf.is_empty() {
        flush(ctx, idx, buf_offset, buf).await?;
    }
    match result {
        Ok(true) => Ok(()),
        Ok(false) if end == UNBOUNDED => {
            let mut t = ctx.table();
            let s = &mut t.segments[idx];
            s.end = s.start + s.written;
            Ok(())
        }
        Ok(false) => Err(Error::Network("connection closed early".into())),
        Err(e) => Err(e),
    }
}

/// Sends the ranged request for a segment and checks the answer.
async fn open_http(ctx: &WorkerCtx, lane: &Lane, url: &Url, offset: u64, end: u64) -> Result<ftp::ByteStream, Error> {
    if let Some(helper) = &lane.helper {
        // It follows the original link itself: a signed redirect may only work here.
        let headers = ctx.headers_for(&ctx.origin);
        let part = (offset, end, ctx.total.unwrap_or(end));
        return tokio::select! {
            biased;
            _ = ctx.stop.cancelled() => Err(Error::Cancelled),
            r = helper.fetch(&ctx.origin, &headers, part, ctx.etag.clone()) => r,
        };
    }
    let mut req = ctx.lane_client(lane).get(url.clone()).headers(ctx.headers_for(url));
    if ctx.ranged {
        req = req.header(header::RANGE, format!("bytes={offset}-{}", end - 1));
        if let Some(etag) = &ctx.etag {
            req = req.header(header::IF_RANGE, etag);
        }
    }
    let resp = tokio::select! {
        biased;
        _ = ctx.stop.cancelled() => return Err(Error::Cancelled),
        r = tokio::time::timeout(ctx.header_timeout, req.send()) => r.map_err(|_| Error::Timeout)??,
    };
    if ctx.ranged {
        crate::ranged::check_range(&resp, offset, ctx.total, ctx.etag.is_some())?;
    } else if !resp.status().is_success() {
        return Err(probe::http_error(&resp));
    }

    Ok(Box::pin(resp.bytes_stream().map(|r| r.map_err(Error::from))))
}

async fn flush(ctx: &WorkerCtx, idx: usize, offset: u64, buf: Vec<u8>) -> Result<Vec<u8>, Error> {
    let len = buf.len() as u64;
    let mut buf = fsio::write_at(&ctx.file, offset, buf).await?;
    ctx.table().segments[idx].written += len;
    buf.clear();
    Ok(buf)
}

/// Connections a download starts with when auto-tuning.
const TUNE_START: usize = 4;
/// How often the tuner looks at the speed.
const TUNE_INTERVAL: Duration = Duration::from_millis(1500);
/// A step must gain at least this much to be worth another one.
const TUNE_GAIN: f64 = 1.10;
/// How long a mirror gets to answer the check before being skipped.
const MIRROR_CHECK: Duration = Duration::from_secs(10);

/// One network link talking to one source.
pub(crate) struct Lane {
    pub link: Arc<Link>,
    /// `None` for the file's own address (which may be refreshed), otherwise a mirror.
    pub mirror_url: Option<Url>,
    /// Another computer of the user that fetches for this one.
    pub helper: Option<crate::pair::PeerLink>,
    pub stat: Arc<LaneStat>,
}

/// Lanes of a download: every network link times every usable source. A
/// mirror is only used once it answered a range request with the same size.
async fn build_lanes(job: &Job, probe: &Probe, headers: &HeaderMap, ranged: bool) -> Vec<Lane> {
    let mut mirrors: Vec<Url> = Vec::new();
    if ranged && !job.options.mirrors.is_empty() {
        let checker = job.links.links.first().map_or_else(|| job.client.clone(), |l| l.client.clone());
        let mut seen = vec![job.url.clone(), probe.final_url.clone()];
        let candidates: Vec<Url> = job
            .options
            .mirrors
            .iter()
            .filter_map(|m| Url::parse(m.trim()).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
            .filter(|u| {
                let fresh = !seen.contains(u);
                seen.push(u.clone());
                fresh
            })
            .take(8)
            .collect();
        let checks = candidates.iter().map(|url| {
            let (client, url) = (checker.clone(), url.clone());
            let headers =
                if same_origin(&job.url, &url) { headers.clone() } else { without_credentials(headers.clone()) };
            async move {
                let result = tokio::time::timeout(MIRROR_CHECK, probe::probe(&client, &url, &headers)).await;
                (url, result)
            }
        });
        for (_url, result) in futures_util::future::join_all(checks).await {
            if let Ok(Ok(p)) = result
                && p.ranges
                && crate::net::same_content(probe.total, p.total)
            {
                mirrors.push(p.final_url);
            }
        }
    }
    let sources: Vec<Option<Url>> = std::iter::once(None).chain(mirrors.into_iter().map(Some)).collect();
    let mut lanes = Vec::new();
    for source in &sources {
        for link in &job.links.links {
            let host = source.as_ref().unwrap_or(&probe.final_url).host_str().unwrap_or("").to_lowercase();
            lanes.push(Lane {
                stat: Arc::new(LaneStat::new(&link.label, &host, source.is_some())),
                link: Arc::clone(link),
                mirror_url: source.clone(),
                helper: None,
            });
        }
    }
    if ranged
        && matches!(probe.final_url.scheme(), "http" | "https")
        && let Some(search) = job.hooks.find_helper()
    {
        let found = tokio::select! {
            _ = job.cancel.cancelled() => return lanes,
            found = search => found,
        };
        match found {
            Ok(helper) => {
                let host = probe.final_url.host_str().unwrap_or("").to_lowercase();
                lanes.push(Lane {
                    stat: Arc::new(LaneStat::new(&helper.name, &host, false)),
                    // Not one of this computer's ways out: it has no limit or address here.
                    link: Arc::new(Link::new(helper.name.clone(), None, job.client.clone(), 0)),
                    mirror_url: None,
                    helper: Some(helper),
                });
            }
            Err(e) => job.hooks.on_notice(&format!("Downloading without the other computer. {e}")),
        }
    }
    lanes
}

/// What the auto-tuner decided.
#[derive(Debug, PartialEq, Eq)]
enum Tune {
    /// Start this many more connections.
    Grow(usize),
    /// More connections no longer help.
    Settled,
    Wait,
}

/// Grows the connection count while the speed keeps improving. Servers and
/// links differ: some give a single stream the whole line, others hand out a
/// slice per connection. Measuring beats guessing.
struct Tuner {
    last_moved: u64,
    last_at: Instant,
    /// Speed seen before the latest step.
    baseline: Option<f64>,
    flat: u32,
}

impl Default for Tuner {
    fn default() -> Self {
        Self { last_moved: 0, last_at: Instant::now(), baseline: None, flat: 0 }
    }
}

impl Tuner {
    fn step(&mut self, moved: u64, spawned: usize, max: usize) -> Tune {
        let now = Instant::now();
        let secs = now.duration_since(self.last_at).as_secs_f64().max(0.05);
        let speed = moved.saturating_sub(self.last_moved) as f64 / secs;
        self.last_moved = moved;
        self.last_at = now;
        if speed < 1.0 {
            return Tune::Wait; // nothing flowing yet
        }
        let better = self.baseline.is_none_or(|b| speed >= b * TUNE_GAIN);
        if better {
            self.baseline = Some(speed);
            self.flat = 0;
            return Tune::Grow((spawned / 2).max(2).min(max - spawned));
        }
        self.flat += 1;
        if self.flat >= 2 { Tune::Settled } else { Tune::Wait }
    }
}

#[cfg(test)]
mod tune_tests {
    use super::*;

    /// One reading, as if a second had passed since the last one.
    fn second(t: &mut Tuner, moved: u64, spawned: usize, max: usize) -> Tune {
        t.last_at = Instant::now() - Duration::from_secs(1);
        t.step(moved, spawned, max)
    }

    #[test]
    fn grows_until_the_speed_stops_improving() {
        let mut t = Tuner::default();
        assert_eq!(second(&mut t, 0, 4, 16), Tune::Wait);
        assert_eq!(second(&mut t, 1_000_000, 4, 16), Tune::Grow(2)); // 1 MB/s, first reading
        assert_eq!(second(&mut t, 3_000_000, 6, 16), Tune::Grow(3)); // 2 MB/s: better
        assert_eq!(second(&mut t, 5_050_000, 9, 16), Tune::Wait); // 2.05 MB/s: flat once
        assert_eq!(second(&mut t, 7_100_000, 9, 16), Tune::Settled);
    }

    #[test]
    fn never_exceeds_the_maximum() {
        let mut t = Tuner::default();
        assert_eq!(second(&mut t, 1_000_000, 15, 16), Tune::Grow(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_stay_on_their_origin() {
        let a = Url::parse("https://files.example.com/a.zip").unwrap();
        assert!(same_origin(&a, &Url::parse("https://files.example.com/b/c.zip?x=1").unwrap()));
        assert!(!same_origin(&a, &Url::parse("https://cdn.example.net/a.zip").unwrap()));
        assert!(!same_origin(&a, &Url::parse("http://files.example.com/a.zip").unwrap()));
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("session=1"));
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer x"));
        h.insert(header::REFERER, HeaderValue::from_static("https://files.example.com/"));
        let h = without_credentials(h);
        assert!(h.get(header::COOKIE).is_none() && h.get(header::AUTHORIZATION).is_none());
        assert!(h.get(header::REFERER).is_some(), "the referrer is not a credential");
    }

    struct SaveTo(PathBuf);

    impl Hooks for SaveTo {
        fn on_probe(&self, _probe: &Probe) -> PathBuf {
            self.0.clone()
        }
        fn on_status(&self, _status: Status) {}
    }

    /// Serves `data` with byte ranges on the loopback address.
    async fn serve(data: Arc<Vec<u8>>) -> Url {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let data = Arc::clone(&data);
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    let mut tmp = [0u8; 2048];
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => req.extend_from_slice(&tmp[..n]),
                        }
                    }
                    let req = String::from_utf8_lossy(&req).to_ascii_lowercase();
                    let (a, b) = req
                        .lines()
                        .find_map(|l| l.strip_prefix("range: bytes="))
                        .and_then(|r| r.trim().split_once('-'))
                        .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)))
                        .unwrap();
                    let b = b.min(data.len() - 1);
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\ncontent-length: {}\r\ncontent-range: bytes {a}-{b}/{}\r\nconnection: close\r\n\r\n",
                        b - a + 1,
                        data.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&data[a..=b]).await;
                });
            }
        });
        Url::parse(&format!("http://{addr}/file.bin")).unwrap()
    }

    /// The saved adapter's address is gone (Wi-Fi reconnected and was given a
    /// new one), yet the file is reachable over the default connection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vanished_adapter_address_falls_back_to_the_default_connection() {
        let data: Arc<Vec<u8>> = Arc::new((0..512 * 1024).map(|i| (i % 251) as u8).collect());
        let url = serve(Arc::clone(&data)).await;
        let dir = std::env::temp_dir().join(format!("downweave-stale-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 192.0.2.0/24 is reserved for documentation: never a local address.
        let gone: std::net::IpAddr = "192.0.2.1".parse().unwrap();
        let bound = Client::builder().local_address(gone).build().unwrap();
        let job = Job {
            url,
            options: DownloadOptions::default(),
            config: Config {
                connections: 2,
                min_split_size: 64 * 1024,
                max_retries: 3,
                auto_tune: false,
                ..Config::default()
            },
            client: Client::new(),
            links: Arc::new(LinkPool { links: vec![Arc::new(Link::new("Wi-Fi", Some(gone), bound, 0))] }),
            global_limiter: Arc::new(RateLimiter::new(0)),
            connection_budget: Arc::new(crate::net::ConnectionBudget::new()),
            queue_limiter: Arc::new(RateLimiter::new(0)),
            shared: Arc::new(Shared::new(0)),
            cancel: CancellationToken::new(),
            hooks: Arc::new(SaveTo(dir.join("file.bin"))),
            relaxed_resume: false,
        };

        let outcome = tokio::time::timeout(Duration::from_secs(45), run(job)).await.expect("the download finishes");
        let Outcome::Completed { path, .. } = outcome else { panic!("{outcome:?}") };
        assert!(std::fs::read(path).unwrap() == *data, "the file is intact");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
