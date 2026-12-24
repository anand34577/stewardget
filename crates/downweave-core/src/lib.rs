//! # downweave-core
//!
//! The download engine that powers every Downweave front-end (GUI, TUI and CLI).
//!
//! Highlights:
//!
//! * **Dynamic segmentation** – a file is split across several HTTP/1.1
//!   connections. When a connection finishes its range it *steals* half of the
//!   largest remaining range from a busy connection, so every connection stays
//!   busy until the very last byte.
//! * **Crash-safe resume** – progress is persisted in a small control file next
//!   to the partial download and is validated against `ETag`/`Last-Modified`
//!   before resuming.
//! * **Token-bucket rate limiting** – global and per-download, adjustable live.
//! * **Robust retries** – exponential back-off with jitter, per connection.
//! * **Integrity checks** – optional MD5/SHA-1/SHA-256/SHA-512 verification.
//! * **Browser integration** – a local, loopback-only API the browser
//!   extension hands downloads to, including expired-link *recapture*.
//! * **No telemetry** – the engine only ever talks to the servers you ask it to.
//!
//! ```no_run
//! # async fn demo() -> Result<(), downweave_core::Error> {
//! use downweave_core::{Engine, EngineOptions, NewDownload};
//!
//! let engine = Engine::start(EngineOptions::in_memory())?;
//! let id = engine.add(NewDownload::new("https://example.com/big.iso"))?;
//! let mut events = engine.subscribe();
//! while let Ok(event) = events.recv().await {
//!     if event.id() == id && event.is_terminal() {
//!         break;
//!     }
//! }
//! # Ok(()) }
//! ```

mod actions;
mod api;
mod awake;
mod carry;
mod category;
mod checksum;
mod config;
mod control;
mod crawl;
mod db;
mod engine;
mod error;
pub mod extension;
pub mod filename;
mod fsio;
mod ftp;
mod history;
mod hls;
mod insight;
mod limiter;
pub mod mcp;
mod media;
mod model;
mod net;
pub mod notifiers;
mod pair;
mod peek;
mod probe;
mod progress;
mod qr;
mod ranged;
pub mod remote;
mod repair;
mod secrets;
mod segment;
mod serve;
mod stats;
mod store;
mod task;
mod tools;
pub mod update;
pub mod util;

pub use actions::{
    Action as PostAction, Outcome as ActionOutcome, Report as ActionReport, Rule as PostRule, run_rules,
};
pub use carry::{CARRY_EXTENSION, Carried, peek_carried};
pub use category::{Category, CustomCategory};
pub use checksum::{Checksum, HashAlgo, hash_file};
pub use config::{
    Accent, CloseAction, Config, DEFAULT_API_PORT, ExistingFile, Language, MAIN_QUEUE, Queue, QueueId, Schedule,
    SpeedSchedule, Theme,
};
pub use crawl::{GrabOptions, GrabResult};
pub use engine::{Engine, EngineOptions};
pub use error::Error;
pub use history::{History, HistoryEntry, HostSummary, host_of, quietest_in};
pub use insight::{
    Fix, Insight, InsightContext, Kind as InsightKind, Tone as InsightTone, explain as explain_speed, limit_notices,
};
pub use media::{
    MediaContext, MediaInfo, MediaOption, MediaPart, MediaSource, Mux, Stream as MuxStream, find_tool,
    merge as merge_media, tool_version, update_ytdlp, ytdlp_asset,
};
pub use model::{
    ApiState, Capture, CaptureAction, DownloadId, DownloadOptions, DownloadView, EngineSnapshot, Event, ExtensionInfo,
    LinkInfo, NewDownload, SegmentView, Status,
};
pub use net::{Adapter, LaneView, LinkView, NetworkLink, adapters};
pub use pair::{DEFAULT_PEER_PORT, Peer, PeerState, computer_name};
pub use peek::{ZipEntry, ZipListing, ZipLock};
pub use progress::Progress;
pub use qr::QrCode;
pub use repair::{Checkup, RepairGuide, RepairMethod, RepairReport};
pub use serve::{PhoneShare, PlayLinks, SharedFile, home_addresses, is_media_file, plays_in_browser};
pub use stats::{DayTotal, Stats};
pub use tools::{
    DupGroup, Leftover, delete_leftovers, export_backup, find_duplicates, read_backup_settings, shareable_settings,
};

/// Number of speed samples kept per download and globally (one every 500 ms).
pub const HISTORY_LEN: usize = 120;

/// Interval between speed samples.
pub const SAMPLE_INTERVAL_MS: u64 = 500;
