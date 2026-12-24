//! Looks inside a ZIP that is still on the server and takes out single files.
//!
//! A ZIP keeps its table of contents at the end. With byte ranges a few
//! kilobytes are enough to list it, and each file inside can then be fetched
//! and unpacked on its own.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{DownloadOptions, Engine, Error, Progress, filename, fsio, util};

/// The end record: 22 bytes, a comment of up to 64 KiB, and the ZIP64 locator before it.
const TAIL: u64 = 22 + 65_535 + 20;
/// A table of contents bigger than this is not one (it would be ~600,000 files).
const MAX_DIRECTORY: u64 = 64 << 20;
/// Files this close together are fetched in one go.
const JOIN_GAP: u64 = 128 << 10;

/// One file inside a ZIP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    /// Path inside the ZIP, with `/` between folders.
    pub name: String,
    pub size: u64,
    /// Bytes to download for it.
    pub packed: u64,
    /// Why it can't be taken out on its own, if so.
    pub locked: Option<ZipLock>,
    pub(crate) crc: u32,
    pub(crate) method: u16,
    /// Where its local header starts.
    pub(crate) at: u64,
    /// Where the next thing in the ZIP starts.
    pub(crate) until: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipLock {
    /// Protected with a password.
    Password,
    /// Packed in a way Downweave can't unpack.
    Method,
}

/// What an online ZIP holds.
#[derive(Clone)]
pub struct ZipListing {
    pub file_name: String,
    pub size: u64,
    /// Files only, in the order of the ZIP; folders are part of their names.
    pub entries: Vec<ZipEntry>,
    /// What it was asked for with: links expire while the user chooses.
    asked: (String, DownloadOptions),
    from_internet: bool,
}

impl std::fmt::Debug for ZipListing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZipListing").field("file_name", &self.file_name).field("entries", &self.entries.len()).finish()
    }
}

impl Engine {
    /// Lists the files inside a ZIP on a server without downloading it.
    pub async fn peek_zip(&self, url: &str, options: &DownloadOptions) -> Result<ZipListing, Error> {
        let info = self.check_link(url, options).await?;
        let source = self.ranged(&info, url, options).ok_or_else(|| {
            Error::Unsupported(
                "This server only sends the whole file, so Downweave can't look inside. Download the ZIP instead."
                    .into(),
            )
        })?;
        let stop = CancellationToken::new();
        let start = source.total.saturating_sub(TAIL);
        let tail = source.read(start, source.total, &stop).await?;
        let end = find_end(&tail, start)?;
        let end = match end.zip64 {
            Some(at) => read_zip64(&source.read(at, at + 56, &stop).await?, at)?,
            None => end,
        };
        if end.size > MAX_DIRECTORY || end.size > end.at {
            return Err(damaged());
        }
        let first = end.at - end.size;
        let directory = if first >= start {
            tail.slice((first - start) as usize..(end.at - start) as usize)
        } else {
            source.read(first, end.at, &stop).await?
        };
        // Bytes in front of the ZIP (a self-extracting program) shift every address.
        let entries = read_directory(&directory, first.checked_sub(end.offset).ok_or_else(damaged)?, first)?;
        let from_internet = self.config().mark_from_internet && !crate::task::is_this_computer(&source.url);
        Ok(ZipListing {
            file_name: info.file_name,
            size: source.total,
            entries,
            asked: (url.to_owned(), options.clone()),
            from_internet,
        })
    }

    /// Fetches and unpacks the files at `chosen` (positions in
    /// [`ZipListing::entries`]) into `folder`. One file is put right there;
    /// several keep their folders inside one named after the ZIP. Returns
    /// where they went. A name that is taken gets a number.
    pub async fn take_from_zip(
        &self,
        zip: &ZipListing,
        chosen: &[usize],
        folder: &Path,
        progress: Arc<Progress>,
    ) -> Result<Vec<PathBuf>, Error> {
        let mut wanted: Vec<ZipEntry> = chosen.iter().filter_map(|&i| zip.entries.get(i).cloned()).collect();
        wanted.retain(|e| e.locked.is_none());
        wanted.sort_by_key(|e| e.at);
        wanted.dedup_by_key(|e| e.at);
        let needed: u64 = wanted.iter().map(|e| e.size).sum();
        if let Some(free) = util::free_space(folder)
            && free < needed.saturating_add(8 << 20)
        {
            return Err(Error::DiskFull { needed: util::format_bytes(needed), available: util::format_bytes(free) });
        }
        let info = self.check_link(&zip.asked.0, &zip.asked.1).await?;
        let source = self.ranged(&info, &zip.asked.0, &zip.asked.1).filter(|s| s.total == zip.size);
        let mut source = source.ok_or(Error::RemoteChanged)?;
        source.report = Some(Arc::clone(&progress));
        let folder = match wanted.len() {
            0 | 1 => folder.to_path_buf(),
            _ => {
                let stem = zip.file_name.rsplit_once('.').map_or(&*zip.file_name, |(stem, _)| stem);
                filename::unique_path(folder, &filename::sanitize(stem), Path::exists)
            }
        };
        let runs = group(wanted);
        progress.start(runs.iter().map(|r| r.end - r.start).sum());
        let mut saved = Vec::new();
        for run in runs {
            let (tx, rx) = mpsc::channel::<Bytes>(4);
            let (into, report, mark) = (folder.clone(), Arc::clone(&progress), zip.from_internet);
            let (start, end, flat) = (run.start, run.end, chosen.len() == 1);
            let unpack = tokio::task::spawn_blocking(move || {
                unpack_run(Feed { rx, current: Bytes::new(), at: run.start }, &run.entries, &into, flat, mark, &report)
            });
            let mut parts = std::pin::pin!(source.ordered(start, end, progress.token()));
            let mut failed = None;
            while let Some(part) = parts.next().await {
                match part {
                    Ok(part) => {
                        if tx.send(part).await.is_err() {
                            break; // unpacking stopped; it says why
                        }
                    }
                    Err(e) => {
                        failed = Some(e);
                        break;
                    }
                }
            }
            drop(tx);
            let (paths, result) = unpack.await.map_err(io::Error::other)?;
            saved.extend(paths);
            match (failed, result) {
                (Some(e), _) | (None, Err(e)) => return Err(e),
                (None, Ok(())) => {}
            }
        }
        Ok(saved)
    }
}

fn damaged() -> Error {
    Error::Unsupported("This file is not a ZIP, or its table of contents is damaged.".into())
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Where the table of contents is.
#[derive(Debug)]
pub(crate) struct End {
    /// Bytes it takes.
    pub size: u64,
    /// Where the ZIP says it starts.
    pub offset: u64,
    /// The record that follows it, counted from the start of the file.
    pub at: u64,
    /// A big ZIP: the address of the record that has the real numbers.
    pub zip64: Option<u64>,
}

/// Finds the end record in the last bytes of a ZIP, which start at `base`.
pub(crate) fn find_end(tail: &[u8], base: u64) -> Result<End, Error> {
    let at = (0..=tail.len().saturating_sub(22))
        .rev()
        .find(|&i| {
            tail[i..].starts_with(b"PK\x05\x06")
                && u16_at(tail, i + 20).is_some_and(|comment| i + 22 + comment as usize <= tail.len())
        })
        .ok_or_else(damaged)?;
    let (Some(size), Some(offset)) = (u32_at(tail, at + 12), u32_at(tail, at + 16)) else { return Err(damaged()) };
    let big = size == u32::MAX || offset == u32::MAX || u16_at(tail, at + 10) == Some(u16::MAX);
    let locator = at.checked_sub(20).filter(|&i| tail[i..].starts_with(b"PK\x06\x07"));
    let zip64 = locator.filter(|_| big).and_then(|i| u64_at(tail, i + 8));
    Ok(End { size: size.into(), offset: offset.into(), at: base + at as u64, zip64 })
}

pub(crate) fn read_zip64(record: &[u8], at: u64) -> Result<End, Error> {
    match (record.starts_with(b"PK\x06\x06"), u64_at(record, 40), u64_at(record, 48)) {
        (true, Some(size), Some(offset)) => Ok(End { size, offset, at, zip64: None }),
        _ => Err(damaged()),
    }
}

/// Reads the table of contents. `shift` is added to every address in it;
/// `limit` is where the files end.
pub(crate) fn read_directory(mut b: &[u8], shift: u64, limit: u64) -> Result<Vec<ZipEntry>, Error> {
    let mut all = Vec::new();
    while b.starts_with(b"PK\x01\x02") {
        let field = |at| u16_at(b, at).ok_or_else(damaged);
        let long = |at| u32_at(b, at).ok_or_else(damaged);
        let (flags, method) = (field(8)?, field(10)?);
        let crc = long(16)?;
        let (mut packed, mut size) = (u64::from(long(20)?), u64::from(long(24)?));
        let (name_len, extra_len, comment_len) = (field(28)? as usize, field(30)? as usize, field(32)? as usize);
        let mut at = u64::from(long(42)?);
        let name = b.get(46..46 + name_len).ok_or_else(damaged)?;
        let mut extra = b.get(46 + name_len..46 + name_len + extra_len).ok_or_else(damaged)?;
        while let (Some(id), Some(len)) = (u16_at(extra, 0), u16_at(extra, 2)) {
            let Some(body) = extra.get(4..4 + len as usize) else { break };
            if id == 1 {
                // Only the numbers that didn't fit above are here, in this order.
                let mut next = 0;
                for value in [&mut size, &mut packed, &mut at] {
                    if *value == u64::from(u32::MAX) {
                        *value = u64_at(body, next).ok_or_else(damaged)?;
                        next += 8;
                    }
                }
            }
            extra = &extra[4 + len as usize..];
        }
        let at = at.checked_add(shift).filter(|&at| at < limit).ok_or_else(damaged)?;
        let locked = match method {
            _ if flags & 1 != 0 => Some(ZipLock::Password),
            0 | 8 => None,
            _ => Some(ZipLock::Method),
        };
        let name = match std::str::from_utf8(name) {
            Ok(name) => name.to_owned(),
            Err(_) => name.iter().map(|&c| if c.is_ascii() { char::from(c) } else { '_' }).collect(),
        };
        all.push(ZipEntry { name: name.replace('\\', "/"), size, packed, locked, crc, method, at, until: limit });
        b = b.get(46 + name_len + extra_len + comment_len..).ok_or_else(damaged)?;
    }
    if all.is_empty() && !b.is_empty() && !b.starts_with(b"PK\x05\x06") {
        return Err(damaged());
    }
    let mut starts: Vec<u64> = all.iter().map(|e| e.at).collect();
    starts.sort_unstable();
    for entry in &mut all {
        if let Some(&next) = starts.get(starts.partition_point(|&s| s <= entry.at)) {
            entry.until = next;
        }
        if entry.until - entry.at < 30 + entry.packed.min(u64::MAX - 30) {
            return Err(damaged());
        }
    }
    all.retain(|e| !e.name.ends_with('/'));
    Ok(all)
}

/// Files next to each other in the ZIP, fetched as one stretch.
struct Run {
    start: u64,
    end: u64,
    entries: Vec<ZipEntry>,
}

/// `entries` must be in the order of the ZIP.
fn group(entries: Vec<ZipEntry>) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for entry in entries {
        match runs.last_mut() {
            Some(run) if entry.at - run.end <= JOIN_GAP => {
                run.end = entry.until;
                run.entries.push(entry);
            }
            _ => runs.push(Run { start: entry.at, end: entry.until, entries: vec![entry] }),
        }
    }
    runs
}

/// Hands the downloaded pieces to code that reads them like a file.
struct Feed {
    rx: mpsc::Receiver<Bytes>,
    current: Bytes,
    at: u64,
}

impl Read for Feed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.current.is_empty() {
            match self.rx.blocking_recv() {
                Some(next) => self.current = next,
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.current.len());
        buf[..n].copy_from_slice(&self.current.split_to(n));
        self.at += n as u64;
        Ok(n)
    }
}

/// Unpacks the files of one stretch. What was saved before an error stays.
fn unpack_run(
    mut feed: Feed,
    entries: &[ZipEntry],
    folder: &Path,
    flat: bool,
    mark: bool,
    progress: &Progress,
) -> (Vec<PathBuf>, Result<(), Error>) {
    let mut saved = Vec::new();
    for entry in entries {
        let result = progress.check().and_then(|()| {
            progress.set_note(&entry.name);
            let gap = entry.at - feed.at;
            io::copy(&mut (&mut feed).take(gap), &mut io::sink())?;
            unpack_entry(&mut feed, entry, folder, flat)
        });
        match result {
            Ok(path) => {
                if mark {
                    fsio::mark_from_internet(&path);
                }
                saved.push(path);
            }
            Err(e) => return (saved, Err(if progress.is_cancelled() { Error::Cancelled } else { e })),
        }
    }
    (saved, Ok(()))
}

/// `folder` plus the entry's own path, made safe: no part of a name in a ZIP
/// may lead out of the folder.
fn place(folder: &Path, name: &str, flat: bool) -> (PathBuf, String) {
    let mut parts: Vec<String> =
        name.split('/').filter(|p| !p.is_empty() && *p != "." && *p != "..").map(filename::sanitize).collect();
    let file = parts.pop().unwrap_or_else(|| "file".into());
    let dir = if flat { folder.to_path_buf() } else { parts.iter().fold(folder.to_path_buf(), |dir, p| dir.join(p)) };
    (dir, file)
}

fn unpack_entry(feed: &mut Feed, entry: &ZipEntry, folder: &Path, flat: bool) -> Result<PathBuf, Error> {
    let (dir, name) = place(folder, &entry.name, flat);
    std::fs::create_dir_all(&dir)?;
    let path = filename::unique_path(&dir, &name, |p| p.symlink_metadata().is_ok());
    let temporary = crate::control::part_path(&path);
    let mut file = fsio::open_partial(&temporary, true)?;
    let result = read_entry(feed, entry, &mut file).and_then(|()| Ok(file.sync_all()?));
    drop(file);
    if let Err(e) = result.and_then(|()| Ok(fsio::rename_noreplace(&temporary, &path)?)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(e);
    }
    Ok(path)
}

/// Reads one entry from its local header on, unpacks it into `out` and
/// compares it with the checksum in the table of contents.
pub(crate) fn read_entry(feed: &mut impl Read, entry: &ZipEntry, out: &mut impl Write) -> Result<(), Error> {
    let broken = || Error::Unsupported(format!("“{}” arrived damaged. Try again.", entry.name));
    let mut header = [0; 30];
    feed.read_exact(&mut header).map_err(|_| broken())?;
    let (Some(name), Some(extra)) = (u16_at(&header, 26), u16_at(&header, 28)) else { return Err(broken()) };
    if !header.starts_with(b"PK\x03\x04") {
        return Err(broken());
    }
    let skip = u64::from(name) + u64::from(extra);
    io::copy(&mut (&mut *feed).take(skip), &mut io::sink())?;
    let mut packed = feed.take(entry.packed);
    let mut check = Checked { out, crc: flate2::Crc::new() };
    // One byte more than expected is enough to notice a file that never ends.
    let limit = entry.size + 1;
    let copied = match entry.method {
        8 => io::copy(&mut flate2::read::DeflateDecoder::new(&mut packed).take(limit), &mut check),
        _ => io::copy(&mut (&mut packed).take(limit), &mut check),
    };
    let copied = match copied {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            return Err(broken());
        }
        other => other?,
    };
    let sum = check.crc.sum();
    io::copy(&mut packed, &mut io::sink())?;
    if copied != entry.size || sum != entry.crc { Err(broken()) } else { Ok(()) }
}

struct Checked<'a, W> {
    out: &'a mut W,
    crc: flate2::Crc,
}

impl<W: Write> Write for Checked<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.out.write(buf)?;
        self.crc.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ZIP with a stored file, a packed one, a folder and a name that climbs out.
    fn sample(prefix: &[u8]) -> Vec<u8> {
        use zip::write::SimpleFileOptions;
        let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        w.start_file("a.txt", stored).unwrap();
        w.write_all(b"plain").unwrap();
        w.add_directory("docs/", stored).unwrap();
        w.start_file("docs/b.txt", SimpleFileOptions::default()).unwrap();
        w.write_all(&b"packed ".repeat(5000)).unwrap();
        w.start_file("../../evil.txt", stored).unwrap();
        w.write_all(b"x").unwrap();
        let _ = w.set_comment("PK\u{5}\u{6} a comment that looks like an end record");
        let mut all = prefix.to_vec();
        all.extend(w.finish().unwrap().into_inner());
        all
    }

    fn list(data: &[u8]) -> Result<Vec<ZipEntry>, Error> {
        let end = find_end(data, 0)?;
        let first = end.at.checked_sub(end.size).ok_or_else(damaged)?;
        let shift = first.checked_sub(end.offset).ok_or_else(damaged)?;
        read_directory(&data[first as usize..end.at as usize], shift, first)
    }

    #[test]
    fn lists_and_unpacks_with_and_without_something_in_front() {
        for prefix in [&b""[..], b"MZ a small program"] {
            let data = sample(prefix);
            let entries = list(&data).unwrap();
            assert_eq!(entries.iter().map(|e| &*e.name).collect::<Vec<_>>(), ["a.txt", "docs/b.txt", "../../evil.txt"]);
            let mut out = Vec::new();
            read_entry(&mut &data[entries[1].at as usize..], &entries[1], &mut out).unwrap();
            assert_eq!(out, b"packed ".repeat(5000));
        }
    }

    #[test]
    fn damage_is_noticed() {
        let mut data = sample(b"");
        let entries = list(&data).unwrap();
        data[entries[0].at as usize + 36] ^= 1;
        assert!(read_entry(&mut &data[..], &entries[0], &mut Vec::new()).is_err());
        assert!(list(b"not a zip at all, but long enough to look").is_err());
        assert!(list(&data[..data.len() / 2]).is_err());
        assert!(list(b"").is_err());
    }

    #[test]
    fn names_stay_inside_the_folder() {
        let root = Path::new("root");
        assert_eq!(place(root, "../../evil.txt", false), (root.to_path_buf(), "evil.txt".into()));
        assert_eq!(place(root, "/etc/./x/../passwd", false), (root.join("etc").join("x"), "passwd".into()));
        let (dir, file) = place(root, "C:/Windows/con", false);
        assert!(dir.starts_with(root) && !dir.to_string_lossy().contains(':') && file == "_con");
        assert_eq!(place(root, "docs/b.txt", true).0, root);
    }

    #[test]
    fn neighbours_are_fetched_together() {
        let entry = |at, until| ZipEntry {
            name: String::new(),
            size: 0,
            packed: 0,
            locked: None,
            crc: 0,
            method: 0,
            at,
            until,
        };
        let runs = group(vec![entry(0, 100), entry(100, 200), entry(10 << 20, 11 << 20)]);
        assert_eq!(
            runs.iter().map(|r| (r.start, r.end, r.entries.len())).collect::<Vec<_>>(),
            [(0, 200, 2), (10 << 20, 11 << 20, 1)]
        );
    }
}
