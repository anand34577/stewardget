//! SQLite storage for the lists that grow with the library: the download list,
//! the history of finished downloads and the statistics.
//!
//! Each download and history entry is one row holding its JSON, so a save only
//! writes the rows that changed instead of rewriting everything. Settings stay
//! in `settings.json`, which people edit by hand.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Error;

pub(crate) const FILE: &str = "state.db";
/// The copy kept next to the database, refreshed at most this often.
const BACKUP_EVERY: Duration = Duration::from_secs(600);

fn err(e: rusqlite::Error) -> Error {
    Error::Io(e.to_string())
}

fn json_err(e: serde_json::Error) -> Error {
    Error::Io(e.to_string())
}

/// The open database and what was last written, so saves only touch changes.
pub(crate) struct Db {
    conn: Connection,
    path: PathBuf,
    downloads: HashMap<u64, String>,
    history: HashMap<u64, (i64, String)>,
    meta: HashMap<String, String>,
    last_backup: Option<Instant>,
}

/// What opening the database found.
pub(crate) struct Opened {
    pub db: Db,
    /// Set when the file was damaged and had to be replaced.
    pub notice: Option<String>,
}

impl Db {
    pub fn open(dir: &Path) -> Result<Opened, Error> {
        let path = dir.join(FILE);
        let marker = dir.join("state.db.recovery");
        if marker.try_exists()? {
            if !path.try_exists()? {
                return Err(Error::Io("Database recovery was interrupted. The original files are kept beside state.db.recovery. Restore a valid database backup before starting again.".into()));
            }
            let conn = Self::connect(&path).map_err(err)?;
            let db = Self::load(conn, path)?;
            std::fs::remove_file(marker)?;
            return Ok(Opened { db, notice: Some("An interrupted database recovery completed. The original damaged files are kept beside the database.".into()) });
        }
        let mut notice = None;
        let conn = match Self::connect(&path) {
            Ok(conn) => conn,
            Err(error)
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
                ) =>
            {
                let aside = dir.join(format!("{FILE}.corrupt-{}", crate::util::now_unix()));
                crate::fsio::write_atomic(&marker, aside.file_name().unwrap_or_default().to_string_lossy().as_bytes())?;
                let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
                for suffix in ["", "-wal", "-shm"] {
                    let from = PathBuf::from(format!("{}{suffix}", path.display()));
                    let to = PathBuf::from(format!("{}{suffix}", aside.display()));
                    if from.try_exists()? {
                        if let Err(error) = std::fs::rename(&from, &to) {
                            let mut rollback_failed = false;
                            for (original, preserved) in moved.iter().rev() {
                                rollback_failed |= std::fs::rename(preserved, original).is_err();
                            }
                            if !rollback_failed {
                                std::fs::remove_file(&marker)?;
                            }
                            return Err(Error::Io(format!(
                                "could not preserve the database for recovery: {error}. Existing files are kept; close programs using them and retry."
                            )));
                        }
                        moved.push((from, to));
                    }
                }
                let backup = backup_path(&path);
                let restored = if backup.try_exists()? {
                    let checked =
                        Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
                    let integrity: String =
                        checked.query_row("PRAGMA quick_check", [], |row| row.get(0)).map_err(err)?;
                    if integrity != "ok" {
                        return Err(Error::Io("The database backup is also damaged. All files are kept; restore another backup before starting again.".into()));
                    }
                    drop(checked);
                    crate::fsio::write_atomic_with(&path, |file| {
                        std::io::copy(&mut std::fs::File::open(&backup)?, file).map(|_| ())
                    })?;
                    true
                } else {
                    false
                };
                notice = Some(if restored {
                    format!(
                        "The download database was damaged and was restored from the latest backup; the damaged file is kept as {}",
                        aside.display()
                    )
                } else {
                    format!(
                        "The download database was damaged and no usable backup exists; the damaged file is kept as {}",
                        aside.display()
                    )
                });
                let connection = Self::connect(&path).map_err(err)?;
                std::fs::remove_file(&marker)?;
                connection
            }
            Err(error) => return Err(err(error)),
        };
        Ok(Opened { db: Self::load(conn, path)?, notice })
    }

    fn connect(path: &Path) -> Result<Connection, rusqlite::Error> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        // Write-ahead logging keeps the file consistent through a crash or power cut.
        let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        conn.execute_batch(
            "PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS downloads (id INTEGER PRIMARY KEY, json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS history (id INTEGER PRIMARY KEY, seq INTEGER NOT NULL, json TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS history_seq ON history (seq);
             CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, json TEXT NOT NULL);",
        )?;
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                Some(format!("integrity check failed: {check}")),
            ));
        }
        Ok(conn)
    }

    fn load(conn: Connection, path: PathBuf) -> Result<Db, Error> {
        let mut db = Db {
            conn,
            path,
            downloads: HashMap::new(),
            history: HashMap::new(),
            meta: HashMap::new(),
            last_backup: None,
        };
        db.refresh_cache()?;
        Ok(db)
    }

    /// Re-reads what is stored, so the next save writes only what differs from it.
    fn refresh_cache(&mut self) -> Result<(), Error> {
        let mut statement = self.conn.prepare("SELECT id, json FROM downloads").map_err(err)?;
        self.downloads = statement
            .query_map([], |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, String>(1)?)))
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        let mut statement = self.conn.prepare("SELECT id, seq, json FROM history").map_err(err)?;
        self.history = statement
            .query_map([], |row| Ok((row.get::<_, i64>(0)? as u64, (row.get::<_, i64>(1)?, row.get::<_, String>(2)?))))
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        let mut statement = self.conn.prepare("SELECT name, json FROM meta").map_err(err)?;
        self.meta = statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        Ok(())
    }

    /// Whether anything was ever saved in the given table (`downloads`, `history` or a meta name).
    pub fn has_data(&self, table: &str) -> bool {
        match table {
            "downloads" => !self.downloads.is_empty() || self.meta.contains_key("next_id"),
            "history" => !self.history.is_empty() || self.meta.contains_key("history"),
            name => self.meta.contains_key(name),
        }
    }

    pub fn meta<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, Error> {
        self.meta
            .get(name)
            .map(|json| {
                serde_json::from_str(json).map_err(|error| {
                    Error::Io(format!("database metadata {name} is damaged; restore a backup. {error}"))
                })
            })
            .transpose()
    }

    pub fn set_meta<T: Serialize>(&mut self, name: &str, value: &T) -> Result<(), Error> {
        let json = serde_json::to_string(value).map_err(json_err)?;
        if self.meta.get(name) == Some(&json) {
            return Ok(());
        }
        self.conn
            .execute(
                "INSERT INTO meta (name, json) VALUES (?1, ?2) ON CONFLICT(name) DO UPDATE SET json = ?2",
                params![name, json],
            )
            .map_err(err)?;
        self.meta.insert(name.to_owned(), json);
        self.backup_if_due()?;
        Ok(())
    }

    /// Every stored row of `downloads`, in id order.
    pub fn download_rows<T: DeserializeOwned>(&self) -> Result<Vec<T>, Error> {
        let mut ids = self.meta::<Vec<u64>>("download_order")?.unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        ids.retain(|id| self.downloads.contains_key(id) && seen.insert(*id));
        let mut remaining: Vec<_> = self.downloads.keys().copied().filter(|id| !seen.contains(id)).collect();
        remaining.sort_unstable();
        ids.extend(remaining);
        ids.iter()
            .map(|id| {
                serde_json::from_str(&self.downloads[id])
                    .map_err(|error| Error::Io(format!("download record #{id} is damaged; restore a backup. {error}")))
            })
            .collect()
    }

    /// Replaces the stored downloads with `rows` (id and value), writing only what changed.
    pub fn save_downloads<T: Serialize>(&mut self, rows: &[(u64, &T)]) -> Result<(), Error> {
        let mut next: HashMap<u64, String> = HashMap::with_capacity(rows.len());
        for (id, value) in rows {
            next.insert(*id, serde_json::to_string(value).map_err(json_err)?);
        }
        let tx = self.conn.transaction().map_err(err)?;
        {
            let mut upsert = tx
                .prepare_cached(
                    "INSERT INTO downloads (id, json) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET json = ?2",
                )
                .map_err(err)?;
            for (id, json) in &next {
                if self.downloads.get(id) != Some(json) {
                    upsert.execute(params![*id as i64, json]).map_err(err)?;
                }
            }
            let mut delete = tx.prepare_cached("DELETE FROM downloads WHERE id = ?1").map_err(err)?;
            for id in self.downloads.keys().filter(|id| !next.contains_key(id)) {
                delete.execute(params![*id as i64]).map_err(err)?;
            }
        }
        let order = serde_json::to_string(&rows.iter().map(|(id, _)| *id).collect::<Vec<_>>()).map_err(json_err)?;
        tx.execute(
            "INSERT INTO meta (name, json) VALUES ('download_order', ?1) ON CONFLICT(name) DO UPDATE SET json = ?1",
            params![order],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        self.meta.insert("download_order".into(), order);
        self.downloads = next;
        self.backup_if_due()?;
        Ok(())
    }

    /// Every stored history entry, oldest first.
    pub fn history_rows<T: DeserializeOwned>(&self) -> Result<Vec<T>, Error> {
        let mut rows: Vec<_> = self.history.values().collect();
        rows.sort_by_key(|(seq, _)| *seq);
        rows.iter()
            .map(|(_, json)| {
                serde_json::from_str(json)
                    .map_err(|error| Error::Io(format!("a history record is damaged; restore a backup. {error}")))
            })
            .collect()
    }

    /// Replaces the stored history with `rows` (id and value, oldest first).
    pub fn save_history<T: Serialize>(&mut self, rows: &[(u64, &T)]) -> Result<(), Error> {
        let mut next: HashMap<u64, (i64, String)> = HashMap::with_capacity(rows.len());
        for (seq, (id, value)) in rows.iter().enumerate() {
            next.insert(*id, (seq as i64, serde_json::to_string(value).map_err(json_err)?));
        }
        let tx = self.conn.transaction().map_err(err)?;
        {
            let mut upsert = tx
                .prepare_cached(
                    "INSERT INTO history (id, seq, json) VALUES (?1, ?2, ?3)
                     ON CONFLICT(id) DO UPDATE SET seq = ?2, json = ?3",
                )
                .map_err(err)?;
            for (id, row) in &next {
                if self.history.get(id) != Some(row) {
                    upsert.execute(params![*id as i64, row.0, row.1]).map_err(err)?;
                }
            }
            let mut delete = tx.prepare_cached("DELETE FROM history WHERE id = ?1").map_err(err)?;
            for id in self.history.keys().filter(|id| !next.contains_key(id)) {
                delete.execute(params![*id as i64]).map_err(err)?;
            }
        }
        tx.commit().map_err(err)?;
        self.history = next;
        // Marks the (possibly empty) history as saved.
        self.set_meta("history", &true)?;
        self.backup_if_due()?;
        Ok(())
    }

    /// Copies the database next to itself when the last copy is old.
    fn backup_if_due(&mut self) -> Result<(), Error> {
        if self.last_backup.is_some_and(|t| t.elapsed() < BACKUP_EVERY) {
            return Ok(());
        }
        self.backup_now()?;
        self.last_backup = Some(Instant::now());
        Ok(())
    }

    pub fn backup_now(&self) -> Result<(), Error> {
        let backup = backup_path(&self.path);
        let tmp = PathBuf::from(format!("{}.{}.tmp", backup.display(), crate::util::random_token()));
        let result = (|| {
            self.conn.execute("VACUUM INTO ?1", params![tmp.to_string_lossy()]).map_err(err)?;
            let file = std::fs::OpenOptions::new().read(true).write(true).open(&tmp)?;
            file.sync_all()?;
            crate::fsio::rename(&tmp, &backup)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

fn backup_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bak", path.display()))
}

/// Reads a table without taking the data folder's lock (for read-only commands).
/// `None` when there is no database yet.
pub(crate) fn peek(dir: &Path) -> Result<Option<Db>, Error> {
    let path = dir.join(FILE);
    if !path.try_exists()? {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
    conn.busy_timeout(Duration::from_secs(2)).map_err(err)?;
    Db::load(conn, path).map(Some)
}

#[cfg(test)]
mod access_tests {
    use super::*;

    #[test]
    fn a_busy_database_is_never_quarantined_as_corrupt() {
        let directory = std::env::temp_dir().join(format!("stewardget-busy-db-{}", crate::util::random_token()));
        std::fs::create_dir_all(&directory).unwrap();
        let opened = Db::open(&directory).unwrap();
        opened.db.conn.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; CREATE TABLE sentinel(value TEXT); INSERT INTO sentinel VALUES ('kept');").unwrap();
        assert!(Db::open(&directory).is_err());
        assert!(directory.join(FILE).exists());
        assert!(
            !std::fs::read_dir(&directory)
                .unwrap()
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().contains("corrupt"))
        );
        opened.db.conn.execute_batch("COMMIT").unwrap();
        drop(opened);
        let reopened = Db::open(&directory).unwrap();
        let value: String = reopened.db.conn.query_row("SELECT value FROM sentinel", [], |row| row.get(0)).unwrap();
        assert_eq!(value, "kept");
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod damaged_row_tests {
    use super::*;
    #[test]
    fn invalid_rows_are_reported_and_kept() {
        let directory = std::env::temp_dir().join(format!("stewardget-bad-row-{}", crate::util::random_token()));
        std::fs::create_dir_all(&directory).unwrap();
        let opened = Db::open(&directory).unwrap();
        opened.db.conn.execute("INSERT INTO downloads(id,json) VALUES(1,'{broken')", []).unwrap();
        drop(opened);
        let opened = Db::open(&directory).unwrap();
        assert!(opened.db.download_rows::<serde_json::Value>().is_err());
        let saved: String =
            opened.db.conn.query_row("SELECT json FROM downloads WHERE id=1", [], |row| row.get(0)).unwrap();
        assert_eq!(saved, "{broken");
        drop(opened);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod backup_tests {
    use super::*;

    #[test]
    fn failed_backup_is_visible_and_retried_without_touching_prior_copy() {
        let directory = std::env::temp_dir().join(format!("stewardget-backup-{}", crate::util::random_token()));
        std::fs::create_dir_all(&directory).unwrap();
        let mut opened = Db::open(&directory).unwrap().db;
        let backup = backup_path(&directory.join(FILE));
        std::fs::create_dir(&backup).unwrap();

        assert!(opened.backup_if_due().is_err());
        assert!(opened.last_backup.is_none());
        assert!(
            !std::fs::read_dir(&directory)
                .unwrap()
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        );

        std::fs::remove_dir(&backup).unwrap();
        opened.backup_if_due().unwrap();
        assert!(backup.is_file());
        let check = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let integrity: String = check.query_row("PRAGMA quick_check", [], |row| row.get(0)).unwrap();
        assert_eq!(integrity, "ok");
        drop(check);
        drop(opened);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
