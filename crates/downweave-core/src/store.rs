//! On-disk persistence: settings in a small JSON file written atomically, and
//! the download list, history and statistics in a SQLite database ([`crate::db`]).
//! Lists saved as JSON by earlier versions are moved into the database once.
//! An exclusive lock file prevents two front-ends from fighting over the same state.

use std::fs::File;
use std::path::{Path, PathBuf};

use crate::util::LockExt;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::db::{self, Db};
use crate::{Category, Config, DownloadOptions, Error, History, QueueId, Stats, Status, fsio};

const SETTINGS: &str = "settings.json";
const DOWNLOADS: &str = "downloads.json";
const STATS: &str = "stats.json";
const HISTORY: &str = "history.json";
const LOCK: &str = "downweave.lock";
/// The lock files of StewardGet and Velox, as the app was called before 0.17 and 0.7.
const LEGACY_LOCKS: [&str; 2] = ["stewardget.lock", "velox.lock"];

/// The persisted part of a download.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Record {
    pub id: u64,
    pub url: String,
    #[serde(default)]
    pub options: DownloadOptions,
    pub file_name: String,
    pub path: PathBuf,
    /// The path was chosen after probing and must not change anymore,
    /// otherwise the partial file would be orphaned.
    #[serde(default)]
    pub path_locked: bool,
    #[serde(default)]
    pub category: Category,
    /// Queue it belongs to; the main queue for lists written before queues existed.
    #[serde(default)]
    pub queue: QueueId,
    pub status: Status,
    pub total: Option<u64>,
    #[serde(default)]
    pub downloaded: u64,
    #[serde(default)]
    pub resumable: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub notices: Vec<String>,
    pub added_at: u64,
    pub finished_at: Option<u64>,
    #[serde(default)]
    pub checksum_verified: bool,
    /// Waiting for a fresh link from the browser.
    #[serde(default)]
    pub awaiting_link: bool,
    /// The link was replaced by the user: resume as long as the size matches,
    /// even if the new server reports different validators.
    #[serde(default)]
    pub relaxed_resume: bool,
    /// Seconds spent transferring so far.
    #[serde(default)]
    pub active_secs: f64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct DownloadList {
    pub next_id: u64,
    pub downloads: Vec<Record>,
}

pub(crate) struct Store {
    dir: Option<PathBuf>,
    _lock: Option<File>,
    _legacy_locks: Vec<File>,
    /// What went wrong reading a state file, for the user to be told.
    notice: std::sync::Mutex<Option<String>>,
    db: Option<std::sync::Mutex<Db>>,
    secrets: crate::secrets::Secrets,
}

impl Store {
    /// Opens (creating if needed) a data directory and takes its lock.
    pub fn open(dir: PathBuf) -> Result<Self, Error> {
        fsio::create_private_dir(&dir)?;
        let lock = File::options().create(true).truncate(false).write(true).open(dir.join(LOCK))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(Error::Locked(dir.display().to_string())),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        // An earlier version still running on its old folder, which is then used as is (see `adopt_legacy_dir`).
        let legacy: Vec<File> =
            LEGACY_LOCKS.iter().filter_map(|l| File::options().write(true).open(dir.join(l)).ok()).collect();
        for legacy in &legacy {
            match legacy.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Err(Error::Locked(dir.display().to_string())),
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        let opened = Db::open(&dir)?;
        Ok(Self {
            secrets: secrets_for(&dir),
            dir: Some(dir),
            _lock: Some(lock),
            _legacy_locks: legacy,
            notice: std::sync::Mutex::new(opened.notice),
            db: Some(std::sync::Mutex::new(opened.db)),
        })
    }

    /// A store that never touches the disk (used by one-shot CLI downloads).
    pub fn memory() -> Self {
        Self {
            dir: None,
            _lock: None,
            _legacy_locks: Vec::new(),
            notice: Default::default(),
            db: None,
            secrets: crate::secrets::Secrets::new(Path::new("")),
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    pub fn load_config(&self) -> Result<Option<Config>, Error> {
        // Settings that exist but can't be read right now (locked, no permission)
        // must stop the start: going on would save the defaults over them.
        if let Some(dir) = &self.dir
            && let Err(e) = std::fs::read(dir.join(SETTINGS))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(Error::Io(format!("the settings file {} can't be read: {e}", dir.join(SETTINGS).display())));
        }
        self.read(SETTINGS).map(|value: Config| self.secrets.reveal(value)).transpose()
    }

    pub fn save_config(&self, config: &Config) -> Result<(), Error> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        self.write(SETTINGS, &self.secrets.protect(config)?)?;
        let saved: Config =
            serde_json::from_slice(&std::fs::read(dir.join(SETTINGS))?).map_err(std::io::Error::other)?;
        if self.secrets.reveal(saved)? != *config {
            return Err(Error::Io(
                "The protected settings could not be verified. The previous backup is kept; retry saving.".into(),
            ));
        }
        Ok(())
    }

    pub fn load_downloads(&self) -> Result<Option<DownloadList>, Error> {
        let Some(db) = &self.db else {
            return Ok(None);
        };
        {
            let db = db.lock_ok();
            if db.has_data("downloads") {
                let list = DownloadList { next_id: db.meta("next_id")?.unwrap_or(0), downloads: db.download_rows()? };
                return self.secrets.reveal(list).map(Some);
            }
        }
        let Some(legacy) = self.read::<DownloadList>(DOWNLOADS) else {
            return Ok(None);
        };
        let legacy = self.secrets.reveal(legacy)?;
        self.save_downloads(&legacy)?;
        self.retire(DOWNLOADS);
        Ok(Some(legacy))
    }

    pub fn save_downloads(&self, list: &DownloadList) -> Result<(), Error> {
        let Some(db) = &self.db else { return Ok(()) };
        let protected: DownloadList =
            serde_json::from_value(self.secrets.protect(list)?).map_err(std::io::Error::other)?;
        let rows: Vec<(u64, &Record)> = protected.downloads.iter().map(|r| (r.id, r)).collect();
        let mut db = db.lock_ok();
        db.save_downloads(&rows)?;
        db.set_meta("next_id", &list.next_id)
    }

    pub fn load_stats(&self) -> Result<Option<Stats>, Error> {
        let Some(db) = &self.db else {
            return Ok(None);
        };
        if let Some(stats) = db.lock_ok().meta("stats")? {
            return Ok(Some(stats));
        }
        let Some(legacy) = self.read::<Stats>(STATS) else {
            return Ok(None);
        };
        if self.save_stats(&legacy).is_ok() {
            self.retire(STATS);
        }
        Ok(Some(legacy))
    }

    pub fn save_stats(&self, stats: &Stats) -> Result<(), Error> {
        let Some(db) = &self.db else { return Ok(()) };
        db.lock_ok().set_meta("stats", stats)
    }

    pub fn load_history(&self) -> Result<Option<History>, Error> {
        let Some(db) = &self.db else {
            return Ok(None);
        };
        {
            let db = db.lock_ok();
            if db.has_data("history") {
                return self.secrets.reveal(History { entries: db.history_rows()? }).map(Some);
            }
        }
        let Some(legacy) = self.read::<History>(HISTORY) else {
            return Ok(None);
        };
        let legacy = self.secrets.reveal(legacy)?;
        self.save_history(&legacy)?;
        self.retire(HISTORY);
        Ok(Some(legacy))
    }

    pub fn save_history(&self, history: &History) -> Result<(), Error> {
        let Some(db) = &self.db else { return Ok(()) };
        let protected: History =
            serde_json::from_value(self.secrets.protect(history)?).map_err(std::io::Error::other)?;
        let rows: Vec<(u64, &crate::HistoryEntry)> = protected.entries.iter().map(|e| (e.id, e)).collect();
        db.lock_ok().save_history(&rows)
    }

    /// Sets a JSON file aside once its contents live in the database.
    fn retire(&self, name: &str) {
        if let Some(dir) = &self.dir {
            let path = dir.join(name);
            let mut moved = path.as_os_str().to_owned();
            moved.push(".migrated");
            let _ = std::fs::rename(&path, moved);
        }
    }

    /// Reads a state file. A damaged file is set aside (never overwritten)
    /// and the most recent backup is used instead.
    fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let dir = self.dir.as_ref()?;
        let path = dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(value) => return Some(value),
                Err(_) => {
                    let aside = dir.join(format!("{name}.corrupt-{}", crate::util::now_unix()));
                    let _ = std::fs::rename(&path, &aside);
                    let restored = std::fs::read(backup_path(&path)).ok().and_then(|b| serde_json::from_slice(&b).ok());
                    *self.notice.lock_ok() = Some(if restored.is_some() {
                        format!(
                            "{name} was damaged and was restored from the latest backup; the damaged file is kept as {}",
                            aside.display()
                        )
                    } else {
                        format!(
                            "{name} was damaged and no usable backup exists; the damaged file is kept as {}",
                            aside.display()
                        )
                    });
                    return restored;
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        serde_json::from_slice(&std::fs::read(backup_path(&path)).ok()?).ok()
    }

    /// A problem found while loading the state files, if any.
    pub fn notice(&self) -> Option<String> {
        self.notice.lock_ok().clone()
    }

    fn write<T: Serialize>(&self, name: &str, value: &T) -> Result<(), Error> {
        let Some(dir) = &self.dir else { return Ok(()) };
        // Settings stay readable for hand edits; the lists grow with the library, so they are compact.
        let json = if name == SETTINGS { serde_json::to_vec_pretty(value) } else { serde_json::to_vec(value) }
            .map_err(|e| Error::Io(e.to_string()))?;
        let path = dir.join(name);
        // Keep a rolling backup, refreshed at most once a minute.
        let backup = backup_path(&path);
        let stale = std::fs::metadata(&backup)
            .and_then(|m| m.modified())
            .map_or(true, |t| t.elapsed().unwrap_or_default() > std::time::Duration::from_secs(60));
        if stale && path.exists() {
            let _ = std::fs::copy(&path, &backup);
        }
        fsio::write_atomic(&path, &json)?;
        Ok(())
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".bak");
    PathBuf::from(s)
}

/// Reads a data directory without locking it (for read-only CLI commands).
pub(crate) fn peek<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    serde_json::from_slice(&std::fs::read(dir.join(name)).ok()?).ok()
}

pub(crate) fn try_peek_downloads(dir: &Path) -> Result<Option<DownloadList>, Error> {
    let list = if let Some(db) = db::peek(dir)?.filter(|db| db.has_data("downloads")) {
        Some(DownloadList { next_id: db.meta("next_id")?.unwrap_or(0), downloads: db.download_rows()? })
    } else {
        peek(dir, DOWNLOADS)
    };
    list.map(|value| crate::secrets::Secrets::new(dir).reveal(value)).transpose()
}

pub(crate) fn try_peek_stats(dir: &Path) -> Result<Option<Stats>, Error> {
    if let Some(db) = db::peek(dir)?
        && let Some(stats) = db.meta("stats")?
    {
        return Ok(Some(stats));
    }
    Ok(peek(dir, STATS))
}

pub(crate) fn peek_stats(dir: &Path) -> Option<Stats> {
    try_peek_stats(dir).ok().flatten()
}

pub(crate) fn try_peek_history(dir: &Path) -> Result<Option<History>, Error> {
    let history = if let Some(db) = db::peek(dir)?.filter(|db| db.has_data("history")) {
        Some(History { entries: db.history_rows()? })
    } else {
        peek(dir, HISTORY)
    };
    history.map(|value| crate::secrets::Secrets::new(dir).reveal(value)).transpose()
}

pub(crate) fn try_peek_config(dir: &Path) -> Result<Option<Config>, Error> {
    peek(dir, SETTINGS).map(|value: Config| crate::secrets::Secrets::new(dir).reveal(value)).transpose()
}

pub(crate) fn peek_config(dir: &Path) -> Option<Config> {
    try_peek_config(dir).ok().flatten()
}

/// The data folder of a portable copy: `data` beside the executable, when a
/// file named `portable` sits there (the Windows portable zip ships one).
pub(crate) fn portable_data_dir(exe: &Path) -> Option<PathBuf> {
    let folder = exe.parent()?;
    folder.join("portable").is_file().then(|| folder.join("data"))
}

/// A portable folder moves between computers, so its secrets cannot be tied to
/// one computer's credential store.
fn secrets_for(dir: &Path) -> crate::secrets::Secrets {
    let portable = dir.file_name().is_some_and(|name| name == "data")
        && dir.parent().is_some_and(|folder| folder.join("portable").is_file());
    let secrets = crate::secrets::Secrets::new(dir);
    if portable { secrets.without_sealing() } else { secrets }
}

/// Whether `dir` is a data folder in use, not just the copy of the browser
/// extension that stays behind when one has moved.
pub(crate) fn holds_data(dir: &Path) -> bool {
    dir.join(SETTINGS).is_file() || dir.join(crate::db::FILE).is_file()
}

/// Moves the data folder the app used under an earlier name to `new` and
/// returns the folder to use. Nothing moves once `new` exists, or while the
/// earlier version still runs on it: that folder is used meanwhile, and
/// [`Store::open`] keeps the two apps from sharing it.
pub(crate) fn adopt_legacy_dir(legacy: &Path, new: &Path) -> PathBuf {
    if new.exists() || !legacy.is_dir() {
        return new.to_path_buf();
    }
    let running = LEGACY_LOCKS.iter().any(|lock| {
        File::options()
            .write(true)
            .open(legacy.join(lock))
            .is_ok_and(|lock| matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
    });
    let moved = !running
        && new.parent().is_none_or(|parent| std::fs::create_dir_all(parent).is_ok())
        && std::fs::rename(legacy, new).is_ok();
    if !moved {
        return legacy.to_path_buf();
    }
    for lock in LEGACY_LOCKS {
        let _ = std::fs::remove_file(new.join(lock));
    }
    // Windows keeps it in `stewardget\StewardGet\data`: drop the folders left empty.
    for dir in legacy.ancestors().skip(1).take(2) {
        if std::fs::remove_dir(dir).is_err() {
            break;
        }
    }
    // A browser may have loaded the extension from the old folder.
    if new.join(crate::extension::FOLDER).is_dir() {
        crate::extension::keep_copy(&legacy.join(crate::extension::FOLDER));
    }
    new.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_data_moves_to_the_new_folder_once() {
        for (legacy, lock) in [("stewardget/StewardGet/data", LEGACY_LOCKS[0]), ("velox/Velox/data", LEGACY_LOCKS[1])] {
            adopts(legacy, lock);
        }
    }

    fn adopts(old: &str, lock_name: &str) {
        let root = std::env::temp_dir().join(format!("downweave-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (legacy, new) = (root.join(old), root.join("downweave/Downweave/data"));
        std::fs::create_dir_all(legacy.join(crate::extension::FOLDER)).unwrap();
        std::fs::write(legacy.join(SETTINGS), b"{}").unwrap();
        std::fs::write(legacy.join(lock_name), b"").unwrap();

        // Not while the earlier version holds its lock: the old folder stays in use, and shared with nobody.
        let running = File::options().write(true).open(legacy.join(lock_name)).unwrap();
        running.lock().unwrap();
        assert_eq!(adopt_legacy_dir(&legacy, &new), legacy);
        assert!(matches!(Store::open(legacy.clone()), Err(Error::Locked(_))));
        drop(running);

        assert_eq!(adopt_legacy_dir(&legacy, &new), new);
        assert!(new.join(SETTINGS).is_file() && !new.join(lock_name).exists());
        assert!(!root.join(old).join(SETTINGS).exists());
        // The extension stays loadable from where the browser found it.
        assert!(legacy.join(crate::extension::FOLDER).join("manifest.json").is_file());
        assert!(holds_data(&new) && !holds_data(&legacy));
        // Later starts leave both folders alone.
        assert_eq!(adopt_legacy_dir(&legacy, &new), new);
        assert!(new.join(SETTINGS).is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn damaged_database_recovers_from_backup() {
        let dir = std::env::temp_dir().join(format!("downweave-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(dir.clone()).unwrap();
        let list = DownloadList { next_id: 7, downloads: Vec::new() };
        store.save_downloads(&list).unwrap();
        store.db.as_ref().unwrap().lock_ok().backup_now().unwrap();
        drop(store);
        std::fs::write(dir.join(db::FILE), b"this is not a database").unwrap();
        let _ = std::fs::remove_file(dir.join(format!("{}-wal", db::FILE)));
        let store = Store::open(dir.clone()).unwrap();
        assert_eq!(store.load_downloads().unwrap().unwrap().next_id, 7);
        let aside =
            std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(aside, "the damaged file is kept for inspection");
        assert!(store.notice().is_some_and(|n| n.contains("restored")), "the user is told");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_lists_move_into_the_database_once() {
        let dir = std::env::temp_dir().join(format!("downweave-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(DOWNLOADS), br#"{"next_id":42,"downloads":[]}"#).unwrap();
        let store = Store::open(dir.clone()).unwrap();
        assert_eq!(store.load_downloads().unwrap().unwrap().next_id, 42);
        assert!(!dir.join(DOWNLOADS).exists() && dir.join("downloads.json.migrated").exists());
        drop(store);
        let store = Store::open(dir.clone()).unwrap();
        assert_eq!(store.load_downloads().unwrap().unwrap().next_id, 42, "read from the database now");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_keeps_its_order_and_only_changes_are_written() {
        let dir = std::env::temp_dir().join(format!("downweave-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(dir.clone()).unwrap();
        let entry = |id: u64| crate::HistoryEntry {
            id,
            url: format!("http://x/{id}"),
            host: "x".into(),
            file_name: format!("{id}.bin"),
            path: PathBuf::from(format!("/{id}.bin")),
            category: Category::Other,
            size: Some(id),
            status: Status::Completed,
            error: None,
            added_at: 0,
            finished_at: 0,
            active_secs: 0,
            connections: 1,
            checksum_verified: false,
            tags: Vec::new(),
            notes: Vec::new(),
        };
        let mut history = History { entries: vec![entry(3), entry(1), entry(2)] };
        store.save_history(&history).unwrap();
        history.entries.remove(1);
        history.entries.push(entry(9));
        store.save_history(&history).unwrap();
        let ids: Vec<u64> = store.load_history().unwrap().unwrap().entries.iter().map(|e| e.id).collect();
        assert_eq!(ids, [3, 2, 9]);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, windows))]
mod credential_tests {
    use super::*;

    #[test]
    fn a_portable_copy_keeps_its_data_beside_the_program_and_unsealed() {
        let folder = std::env::temp_dir().join(format!("downweave-portable-{}", crate::util::random_token()));
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("downweave.exe");
        assert_eq!(portable_data_dir(&exe), None);
        std::fs::write(folder.join("portable"), b"").unwrap();
        let data = portable_data_dir(&exe).unwrap();
        assert_eq!(data, folder.join("data"));
        let store = Store::open(data.clone()).unwrap();
        let config = Config { api_token: Some("carried-token".into()), ..Default::default() };
        store.save_config(&config).unwrap();
        let text = std::fs::read_to_string(data.join(SETTINGS)).unwrap();
        assert!(text.contains("carried-token") && !text.contains("stewardget-secret:"));
        drop(store);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn plaintext_settings_migrate_and_invalid_envelopes_cannot_reset_them() {
        let dir = std::env::temp_dir().join(format!("downweave-credential-migration-{}", crate::util::random_token()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = Config {
            proxy: Some("http://user:private-password@localhost:8080".into()),
            api_token: Some("private-token".into()),
            ..Default::default()
        };
        std::fs::write(dir.join(SETTINGS), serde_json::to_vec(&config).unwrap()).unwrap();
        let store = Store::open(dir.clone()).unwrap();
        let loaded = store.load_config().unwrap().unwrap();
        assert_eq!(loaded, config);
        store.save_config(&loaded).unwrap();
        let bytes = std::fs::read(dir.join(SETTINGS)).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(!text.contains("private-password") && !text.contains("private-token"));
        assert!(text.contains("stewardget-secret:v1:"));
        assert_eq!(store.load_config().unwrap().unwrap(), config);
        assert!(backup_path(&dir.join(SETTINGS)).exists(), "the original protected backup is retained");
        let mut damaged: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        damaged["api_token"] = "stewardget-secret:v1:bad:bad:bad".into();
        let damaged = serde_json::to_vec(&damaged).unwrap();
        std::fs::write(dir.join(SETTINGS), &damaged).unwrap();
        assert!(store.load_config().is_err());
        assert_eq!(std::fs::read(dir.join(SETTINGS)).unwrap(), damaged, "failure must preserve settings");
        drop(store);
        // This test owns a unique namespace. Remove only its newly created key.
        use sha2::Digest;
        let id: String = sha2::Sha256::digest(dir.canonicalize().unwrap().to_string_lossy().as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        keyring::Entry::new("dev.stewardget.StewardGet", &format!("data-{id}")).unwrap().delete_credential().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
