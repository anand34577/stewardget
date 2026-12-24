//! Carries an unfinished download to another computer.
//!
//! The bytes that already arrived are packed into one `.downweave` file, with
//! what is needed to fetch the rest. It holds only what was downloaded, so
//! 3 GB of a 50 GB file need 3 GB on the USB drive.
//!
//! Layout: [`MAGIC`], the length of the description (`u32`, little-endian), the
//! description (JSON), the finished ranges one after the other, and the
//! SHA-256 of everything before it. A drive pulled out too early is noticed.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::control::{ControlFile, meta_path, part_path};
use crate::segment::SegmentTable;
use crate::{
    Checksum, DownloadId, DownloadOptions, Engine, Error, NewDownload, Progress, Status, filename, fsio, util,
};

/// The extension of a carried download.
pub const CARRY_EXTENSION: &str = "downweave";
const MAGIC: &[u8; 8] = b"DWCARRY1";
const MAX_HEAD: u32 = 16 << 20;
const BLOCK: usize = 1 << 20;
/// FAT32, the usual format of older USB drives, holds no bigger file.
const FAT32_LIMIT: u64 = u32::MAX as u64;

#[derive(Debug, Serialize, Deserialize)]
struct Head {
    url: String,
    file_name: String,
    total: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    /// `(start, end, written)` per range; the written bytes follow in this order.
    segments: Vec<(u64, u64, u64)>,
    referrer: Option<String>,
    user_agent: Option<String>,
    fallback_url: Option<String>,
    #[serde(default)]
    mirrors: Vec<String>,
    checksum: Option<Checksum>,
    /// It was sent with cookies or a password, which stay behind.
    signed_in: bool,
}

impl Head {
    fn written(&self) -> u64 {
        self.segments.iter().map(|&(_, _, w)| w).sum()
    }
}

/// What a `.downweave` file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carried {
    pub file_name: String,
    pub url: String,
    pub total: u64,
    /// Bytes that don't have to be downloaded again.
    pub downloaded: u64,
    /// The site may ask to sign in again on this computer.
    pub signed_in: bool,
}

/// Looks at a `.downweave` file without unpacking it.
pub fn peek_carried(file: &Path) -> Result<Carried, Error> {
    let (head, _) = read_head(&mut File::open(file)?, &mut sha2::Sha256::new())?;
    Ok(Carried {
        downloaded: head.written(),
        file_name: filename::sanitize(&head.file_name),
        url: head.url,
        total: head.total,
        signed_in: head.signed_in,
    })
}

impl Engine {
    /// Packs an unfinished download into `file`. It is paused first and stays
    /// paused here, with its data, until the user resumes or removes it.
    /// Cookies and passwords are not packed. Blocking parts run off the
    /// runtime's threads.
    pub async fn carry_out(
        &self,
        id: DownloadId,
        file: &Path,
        progress: std::sync::Arc<Progress>,
    ) -> Result<(), Error> {
        let view = self.download(id).ok_or(Error::NotFound)?;
        if view.status == Status::Completed {
            return Err(Error::Unsupported("This download is finished: just copy the file.".into()));
        }
        if view.options.mux.is_some() {
            return Err(Error::Unsupported(
                "This is one half of a video, picture or sound. Add the video on the other computer instead.".into(),
            ));
        }
        self.pause(id)?;
        self.wait_until_stopped(id).await?;
        let rec = self.hold_files(id)?;
        let (target, report) = (file.to_path_buf(), progress);
        let done = tokio::task::spawn_blocking(move || {
            let result = head_of(&rec).and_then(|head| pack(&head, &part_path(&rec.path), &target, &report));
            if report.is_cancelled() { Err(Error::Cancelled) } else { result }
        })
        .await;
        self.release_files(id);
        done.map_err(io::Error::other)?
    }

    /// Unpacks a carried download into `folder` and adds it to the list. It
    /// goes on where it stopped, unless `paused`. The `.downweave` file stays.
    pub async fn carry_in(
        &self,
        file: &Path,
        folder: &Path,
        paused: bool,
        progress: std::sync::Arc<Progress>,
    ) -> Result<DownloadId, Error> {
        let (source, folder) = (file.to_path_buf(), folder.to_path_buf());
        let (head, path) = tokio::task::spawn_blocking(move || {
            let result = unpack(&source, &folder, &progress);
            if progress.is_cancelled() { Err(Error::Cancelled) } else { result }
        })
        .await
        .map_err(io::Error::other)??;
        let options = DownloadOptions {
            file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
            directory: path.parent().map(Path::to_path_buf),
            referrer: head.referrer.clone(),
            user_agent: head.user_agent.clone(),
            fallback_url: head.fallback_url.clone(),
            mirrors: head.mirrors.clone(),
            checksum: head.checksum.clone(),
            ..Default::default()
        };
        let added = self.add(NewDownload { url: head.url.clone(), options, paused: true, queue: None });
        let id = match added {
            Ok(id) => id,
            Err(e) => {
                let _ = std::fs::remove_file(part_path(&path));
                let _ = std::fs::remove_file(meta_path(&path));
                return Err(e);
            }
        };
        self.adopt_partial(id, path, head.total, &head.segments)?;
        if !paused {
            self.resume(id)?;
        }
        Ok(id)
    }

    async fn wait_until_stopped(&self, id: DownloadId) -> Result<(), Error> {
        for _ in 0..600 {
            if !self.is_running(id) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(Error::Io("the download did not stop in time; try again".into()))
    }
}

fn head_of(rec: &crate::store::Record) -> Result<Head, Error> {
    let nothing = || {
        Error::Unsupported(
            "There is nothing to carry yet, or this site can't continue a download. Add the link on the other computer instead."
                .into(),
        )
    };
    let control = ControlFile::load(&meta_path(&rec.path)).ok_or_else(nothing)?;
    let total = control.total.ok_or_else(nothing)?;
    let options = &rec.options;
    let secret_header = |name: &str| {
        ["cookie", "authorization", "proxy-authorization"].iter().any(|secret| name.trim().eq_ignore_ascii_case(secret))
    };
    let head = Head {
        url: rec.url.clone(),
        file_name: rec.file_name.clone(),
        total,
        etag: control.etag,
        last_modified: control.last_modified,
        segments: control.segments,
        referrer: options.referrer.clone(),
        user_agent: options.user_agent.clone(),
        fallback_url: options.fallback_url.clone(),
        mirrors: options.mirrors.clone(),
        checksum: options.checksum.clone(),
        signed_in: options.headers.iter().any(|(name, _)| secret_header(name)),
    };
    SegmentTable::from_persisted(&head.segments, total)
        .ok_or_else(|| Error::Io("the progress file is damaged".into()))?;
    if head.written() == 0 { Err(nothing()) } else { Ok(head) }
}

/// Copies `len` bytes, hashing them, in blocks so it can be stopped.
fn copy(
    from: &mut impl Read,
    to: &mut impl Write,
    mut len: u64,
    hash: &mut sha2::Sha256,
    progress: &Progress,
) -> Result<(), Error> {
    let mut buf = vec![0; BLOCK];
    while len > 0 {
        progress.check()?;
        let n = len.min(BLOCK as u64) as usize;
        from.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        to.write_all(&buf[..n])?;
        progress.add(n as u64);
        len -= n as u64;
    }
    Ok(())
}

fn pack(head: &Head, part: &Path, target: &Path, progress: &Progress) -> Result<(), Error> {
    let json = serde_json::to_vec(head).map_err(io::Error::other)?;
    let size = MAGIC.len() as u64 + 4 + json.len() as u64 + head.written() + 32;
    progress.start(head.written());
    progress.set_note(&head.file_name);
    if let Some(free) = target.parent().and_then(util::free_space)
        && free < size
    {
        return Err(Error::DiskFull { needed: util::format_bytes(size), available: util::format_bytes(free) });
    }
    let mut data = File::open(part)?;
    let temporary = part_path(target);
    fsio::remove_if_present(&temporary)?;
    let result = (|| {
        let file = fsio::open_partial(&temporary, true)?;
        // Known at once instead of after four gigabytes.
        if file.set_len(size).is_err() && size > FAT32_LIMIT {
            return Err(Error::Unsupported(
                "This drive can't hold files over 4 GB, because it is formatted as FAT32. Use a drive formatted as exFAT or NTFS."
                    .into(),
            ));
        }
        let mut out = BufWriter::with_capacity(BLOCK, file);
        let mut hash = sha2::Sha256::new();
        for piece in [&MAGIC[..], &(json.len() as u32).to_le_bytes(), &json] {
            hash.update(piece);
            out.write_all(piece)?;
        }
        for &(start, _, written) in &head.segments {
            data.seek(SeekFrom::Start(start))?;
            copy(&mut data, &mut out, written, &mut hash, progress)?;
        }
        out.write_all(&hash.finalize())?;
        // Written through to the drive, which may be pulled out next.
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        Ok(fsio::rename(&temporary, target)?)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn not_carried() -> Error {
    Error::Unsupported("This is not a download packed by Downweave, or the file is damaged.".into())
}

/// Reads the description and checks everything in it against the file's size.
fn read_head(file: &mut File, hash: &mut sha2::Sha256) -> Result<(Head, u64), Error> {
    let size = file.metadata()?.len();
    let mut start = [0; 12];
    file.read_exact(&mut start).map_err(|_| not_carried())?;
    let len = u32::from_le_bytes([start[8], start[9], start[10], start[11]]);
    if &start[..8] != MAGIC || len > MAX_HEAD {
        return Err(not_carried());
    }
    let mut json = vec![0; len as usize];
    file.read_exact(&mut json).map_err(|_| not_carried())?;
    hash.update(start);
    hash.update(&json);
    let head: Head = serde_json::from_slice(&json).map_err(|_| not_carried())?;
    if SegmentTable::from_persisted(&head.segments, head.total).is_none()
        || size != 12 + u64::from(len) + head.written() + 32
    {
        return Err(not_carried());
    }
    Ok((head, 12 + u64::from(len)))
}

fn unpack(source: &Path, folder: &Path, progress: &Progress) -> Result<(Head, std::path::PathBuf), Error> {
    let mut file = File::open(source)?;
    let mut hash = sha2::Sha256::new();
    let (head, _) = read_head(&mut file, &mut hash)?;
    progress.start(head.written());
    progress.set_note(&head.file_name);
    std::fs::create_dir_all(folder)?;
    if let Some(free) = util::free_space(folder)
        && free < head.total.saturating_add(8 << 20)
    {
        return Err(Error::DiskFull { needed: util::format_bytes(head.total), available: util::format_bytes(free) });
    }
    let path = filename::unique_path(folder, &filename::sanitize(&head.file_name), |p| {
        p.symlink_metadata().is_ok() || part_path(p).symlink_metadata().is_ok()
    });
    let part = part_path(&path);
    let result = (|| {
        let mut out = fsio::open_partial(&part, true)?;
        fsio::preallocate(&out, head.total)?;
        let mut data = BufReader::with_capacity(BLOCK, file);
        for &(start, _, written) in &head.segments {
            out.seek(SeekFrom::Start(start))?;
            copy(&mut data, &mut out, written, &mut hash, progress)?;
        }
        let mut sum = [0; 32];
        data.read_exact(&mut sum)?;
        if hash.finalize()[..] != sum {
            return Err(Error::Unsupported(
                "The packed file is damaged. The drive may have been pulled out too early: pack the download again."
                    .into(),
            ));
        }
        out.sync_all()?;
        let mut control =
            ControlFile::new(head.url.clone(), Some(head.total), head.etag.clone(), head.last_modified.clone());
        control.segments = head.segments.clone();
        Ok(control.save(&meta_path(&path))?)
    })();
    match result {
        Ok(()) => Ok((head, path)),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("downweave-carry-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn head(segments: Vec<(u64, u64, u64)>) -> Head {
        Head {
            url: "https://example.com/a.bin".into(),
            file_name: "../a.bin".into(),
            total: 3000,
            etag: None,
            last_modified: None,
            segments,
            referrer: None,
            user_agent: None,
            fallback_url: None,
            mirrors: Vec::new(),
            checksum: None,
            signed_in: true,
        }
    }

    #[test]
    fn only_the_finished_bytes_travel_and_damage_is_noticed() {
        let dir = folder("round");
        let data: Vec<u8> = (0..3000u32).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(dir.join("src.vxpart"), &data).unwrap();
        let packed = dir.join("a.bin.downweave");
        let progress = Progress::default();
        pack(&head(vec![(0, 1000, 400), (1000, 3000, 100)]), &dir.join("src.vxpart"), &packed, &progress).unwrap();
        assert!(std::fs::metadata(&packed).unwrap().len() < 1000);
        let seen = peek_carried(&packed).unwrap();
        assert_eq!((seen.file_name.as_str(), seen.downloaded, seen.total, seen.signed_in), ("a.bin", 500, 3000, true));

        let home = dir.join("home");
        let (_, path) = unpack(&packed, &home, &progress).unwrap();
        assert_eq!(path, home.join("a.bin"), "the name can't lead out of the folder");
        let part = std::fs::read(part_path(&path)).unwrap();
        assert_eq!(part.len(), 3000);
        assert!(part[..400] == data[..400] && part[1000..1100] == data[1000..1100] && part[400..1000] == [0; 600]);
        assert_eq!(ControlFile::load(&meta_path(&path)).unwrap().segments, [(0, 1000, 400), (1000, 3000, 100)]);
        // A second time it gets a name of its own instead of overwriting.
        assert_eq!(unpack(&packed, &home, &progress).unwrap().1, home.join("a (1).bin"));

        let mut bytes = std::fs::read(&packed).unwrap();
        let last = bytes.len() - 40;
        bytes[last] ^= 1;
        std::fs::write(&packed, &bytes).unwrap();
        assert!(unpack(&packed, &dir.join("bad"), &progress).unwrap_err().to_string().contains("damaged"));
        assert_eq!(std::fs::read_dir(dir.join("bad")).unwrap().count(), 0, "nothing is left behind");
        std::fs::write(&packed, &bytes[..bytes.len() - 5]).unwrap();
        assert!(peek_carried(&packed).is_err());
        std::fs::write(&packed, b"DWCARRY1\xff\xff\xff\xff").unwrap();
        assert!(peek_carried(&packed).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
