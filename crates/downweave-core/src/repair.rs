//! Repairs a damaged file by fetching only its broken parts.
//!
//! That needs something that knows what the good file looks like:
//!
//! * a list of checksums published with it (a `.torrent`, `.meta4` or
//!   `.metalink` file),
//! * the copy on a paired computer,
//! * the file itself, if it is a ZIP: every file inside has a checksum,
//! * or just the link, when the file is merely cut off at the end.
//!
//! A part is fetched to a file of its own first and checked; only then does it replace
//! the bytes known to be bad. So a repair that fails halfway, or a server that
//! has something else by now, never makes the file worse.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use futures_util::StreamExt;
use sha2::Digest;

use crate::pair::{PART, PeerLink};
use crate::peek::{ZipEntry, find_end, read_directory, read_entry, read_zip64};
use crate::ranged::Ranged;
use crate::{DownloadOptions, Engine, Error, HashAlgo, Progress, fsio, util};

/// Checksums lists are small; a huge file is something else.
const MAX_LIST: u64 = 64 << 20;
const BLOCK: usize = 1 << 20;

/// What the check may use. Without a list or computer, a ZIP is checked by
/// its own checksums.
#[derive(Debug, Clone, Default)]
pub struct RepairGuide {
    /// Where the good parts come from, and how to ask for them.
    pub link: Option<(String, DownloadOptions)>,
    /// A `.torrent`, `.meta4` or `.metalink` file.
    pub list: Option<PathBuf>,
    /// A paired computer with a good copy ([`crate::Peer::id`]).
    pub peer: Option<String>,
}

/// How the damage was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairMethod {
    List,
    Peer,
    Zip,
    /// Only the size was compared: the end is missing.
    Length,
}

/// The result of [`Engine::check_file`].
#[derive(Clone)]
pub struct Checkup {
    pub path: PathBuf,
    pub method: RepairMethod,
    /// The size the file should have.
    pub size: u64,
    /// Bytes that have to be fetched again.
    pub damaged: u64,
    /// Parts that are broken, and all parts there are.
    pub broken: usize,
    pub parts: usize,
    /// Bytes nothing is known about (files with a password in a ZIP).
    pub unchecked: u64,
    /// An address the checksum list names for the file.
    pub link: Option<String>,
    bad: Vec<Part>,
    guide: RepairGuide,
}

impl Checkup {
    /// Takes the good parts from this link when repairing.
    pub fn fetch_from(&mut self, url: String, options: DownloadOptions) {
        self.guide.link = Some((url, options));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepairReport {
    pub fixed: usize,
    /// Parts for which the source had nothing that fits either.
    pub failed: usize,
    pub fetched: u64,
}

#[derive(Debug, Clone)]
struct Part {
    start: u64,
    end: u64,
    proof: Proof,
}

/// How to tell that a part is right.
#[derive(Debug, Clone)]
enum Proof {
    Hash(HashAlgo, Vec<u8>),
    Entry(ZipEntry),
    /// The end of a ZIP, with its table of contents.
    Directory,
    /// Nothing to compare with.
    None,
}

fn digest(algo: HashAlgo, data: &[u8]) -> Vec<u8> {
    match algo {
        HashAlgo::Md5 => md5::Md5::digest(data).to_vec(),
        HashAlgo::Sha1 => sha1::Sha1::digest(data).to_vec(),
        HashAlgo::Sha256 => sha2::Sha256::digest(data).to_vec(),
        HashAlgo::Sha512 => sha2::Sha512::digest(data).to_vec(),
    }
}

impl Engine {
    /// Finds the damaged parts of `path`. Nothing is changed.
    pub async fn check_file(&self, path: &Path, guide: RepairGuide, progress: Arc<Progress>) -> Result<Checkup, Error> {
        let have = std::fs::metadata(path)?.len();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        progress.set_note(&name);
        let checkup = |method, size, parts: Vec<Part>, count, unchecked, link| Checkup {
            path: path.to_path_buf(),
            method,
            size,
            damaged: parts.iter().map(|p| p.end - p.start).sum(),
            broken: parts.len(),
            parts: count,
            unchecked,
            link,
            bad: parts,
            guide: guide.clone(),
        };
        if let Some(list) = &guide.list {
            if std::fs::metadata(list)?.len() > MAX_LIST {
                return Err(unknown_list());
            }
            let list = read_list(&std::fs::read(list)?, &name, have)?;
            let covered: u64 = list.parts.iter().map(|p| p.end - p.start).sum();
            let (count, size) = (list.parts.len(), list.size);
            let bad = compare(path, list.parts, Arc::clone(&progress)).await?;
            return Ok(checkup(RepairMethod::List, size, bad, count, size - covered, list.link));
        }
        if let Some(peer) = &guide.peer {
            let link = PeerLink::find(self, peer).await?;
            let mut sums = link.sums(&name, have).await?;
            let count = have.div_ceil(PART);
            progress.start(have);
            let (mut bad, mut at) = (Vec::new(), 0);
            let mut file = File::open(path)?;
            while let Some(sum) = sums.next().await {
                let sum = sum?;
                progress.check()?;
                let len = (have - at).min(PART);
                let mut block = vec![0; len as usize];
                (file, block) =
                    tokio::task::spawn_blocking(move || file.read_exact(&mut block).map(|()| (file, block)))
                        .await
                        .map_err(io::Error::other)??;
                if digest(HashAlgo::Sha256, &block) != sum[..] {
                    bad.push(Part { start: at, end: at + len, proof: Proof::Hash(HashAlgo::Sha256, sum.to_vec()) });
                }
                at += len;
                progress.add(len);
            }
            if at != have {
                return Err(Error::Network("the other computer stopped answering".into()));
            }
            return Ok(checkup(RepairMethod::Peer, have, bad, count as usize, 0, None));
        }
        let remote = match &guide.link {
            Some((url, options)) => {
                let info = self.check_link(url, options).await?;
                self.ranged(&info, url, options)
            }
            None => None,
        };
        let mut start = [0; 4];
        let is_zip = File::open(path)?.read_exact(&mut start).is_ok() && &start == b"PK\x03\x04";
        if is_zip {
            // A whole ZIP lists itself; for one that is cut off or broken at
            // the end, the server's table of contents is used.
            let own = local_directory(path).ok();
            let (entries, size, tail) = match (own, &remote) {
                (Some((entries, _)), remote) if remote.as_ref().is_none_or(|r| r.total == have) => {
                    (entries, have, None)
                }
                (_, Some(remote)) => {
                    let (entries, first) = remote_directory(remote, &progress).await?;
                    let tail = Part { start: first, end: remote.total, proof: Proof::Directory };
                    (entries, remote.total, Some(tail))
                }
                _ => {
                    return Err(Error::Unsupported(
                        "The table of contents of this ZIP is damaged. Enter the link it came from, so it can be compared."
                            .into(),
                    ));
                }
            };
            let count = entries.len() + usize::from(tail.is_some());
            let unchecked = entries.iter().filter(|e| e.locked.is_some()).map(|e| e.packed).sum();
            let mut parts: Vec<Part> = entries
                .into_iter()
                .filter(|e| e.locked.is_none())
                .map(|e| Part { start: e.at, end: e.until, proof: Proof::Entry(e) })
                .collect();
            parts.extend(tail);
            let bad = compare(path, parts, progress).await?;
            return Ok(checkup(RepairMethod::Zip, size, bad, count, unchecked, None));
        }
        match remote {
            Some(remote) if remote.total > have => {
                let end = Part { start: have, end: remote.total, proof: Proof::None };
                Ok(checkup(RepairMethod::Length, remote.total, vec![end], 1, have, None))
            }
            Some(remote) if remote.total == have => Err(Error::Unsupported(
                "The size is right, but without a checksum list or a good copy on another computer nothing can tell which part is damaged."
                    .into(),
            )),
            Some(_) => Err(Error::Unsupported("The file behind this link is another one: it is smaller than yours.".into())),
            None => Err(Error::Unsupported(
                "To find the damage, Downweave needs a checksum list, a good copy on a paired computer, or the link the file came from."
                    .into(),
            )),
        }
    }

    /// Fetches the damaged parts found by [`Engine::check_file`] and puts them
    /// into the file, each only once it is proven good.
    pub async fn repair_file(&self, checkup: &Checkup, progress: Arc<Progress>) -> Result<RepairReport, Error> {
        let source = match (&checkup.guide.peer, &checkup.guide.link, &checkup.link) {
            (Some(peer), ..) => {
                let name = checkup.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                Source::Peer(PeerLink::find(self, peer).await?, name, checkup.size)
            }
            (None, Some((url, options)), _) => Source::Web(self.repair_source(url, options, checkup.size).await?),
            (None, None, Some(url)) => {
                Source::Web(self.repair_source(url, &DownloadOptions::default(), checkup.size).await?)
            }
            _ => return Err(Error::Unsupported("Enter the link the file came from, to fetch the good parts.".into())),
        };
        let folder = checkup.path.parent().unwrap_or(Path::new("."));
        let largest = checkup.bad.iter().map(|p| p.end - p.start).max().unwrap_or(0);
        let grows = checkup.size.saturating_sub(std::fs::metadata(&checkup.path)?.len());
        if let Some(free) = util::free_space(folder)
            && free < largest + grows + (8 << 20)
        {
            return Err(Error::DiskFull {
                needed: util::format_bytes(largest + grows),
                available: util::format_bytes(free),
            });
        }
        progress.start(checkup.damaged);
        let source = match source {
            Source::Web(remote) => Source::Web(Ranged { report: Some(Arc::clone(&progress)), ..remote }),
            peer => peer,
        };
        let mut report = RepairReport { fixed: 0, failed: 0, fetched: 0 };
        let spare = {
            let mut name = checkup.path.clone().into_os_string();
            name.push(".repair.vxpart");
            PathBuf::from(name)
        };
        // Taken before anything is fetched: a file that is open elsewhere is noticed now.
        let mut target = Arc::new(File::options().read(true).write(true).open(&checkup.path)?);
        let result: Result<(), Error> = async {
            for part in &checkup.bad {
                progress.check()?;
                fsio::remove_if_present(&spare)?;
                let mut out = fsio::open_partial(&spare, true)?;
                let mut at = part.start;
                while at < part.end {
                    let until = part.end.min(at + (8 << 20));
                    let block = tokio::select! {
                        () = progress.token().cancelled() => return Err(Error::Cancelled),
                        r = source.read(at, until, &progress) => r?,
                    };
                    report.fetched += block.len() as u64;
                    at = until;
                    out = tokio::task::spawn_blocking(move || out.write_all(&block).map(|()| out))
                        .await
                        .map_err(io::Error::other)??;
                }
                let (part, whole) = (part.clone(), checkup.size);
                let done;
                (target, done) = tokio::task::spawn_blocking(move || {
                    let good = proven(&mut out, 0, &part, whole);
                    if good {
                        out.seek(SeekFrom::Start(0))?;
                        let mut block = vec![0; BLOCK];
                        let mut at = part.start;
                        while at < part.end {
                            let len = (part.end - at).min(BLOCK as u64) as usize;
                            out.read_exact(&mut block[..len])?;
                            fsio::write_all_at(&target, &block[..len], at)?;
                            at += len as u64;
                        }
                        target.sync_data()?;
                    }
                    Ok::<_, io::Error>((target, good))
                })
                .await
                .map_err(io::Error::other)??;
                if done {
                    report.fixed += 1;
                } else {
                    report.failed += 1;
                }
            }
            // What hangs over the end of a file that is too long.
            if report.failed == 0 && target.metadata()?.len() > checkup.size {
                target.set_len(checkup.size)?;
            }
            Ok(())
        }
        .await;
        let _ = std::fs::remove_file(&spare);
        result.map(|()| report)
    }

    async fn repair_source(&self, url: &str, options: &DownloadOptions, size: u64) -> Result<Ranged, Error> {
        let info = self.check_link(url, options).await?;
        let source = self.ranged(&info, url, options).ok_or_else(|| {
            Error::Unsupported("This server only sends the whole file, so single parts can't be fetched.".into())
        })?;
        if source.total != size {
            return Err(Error::SizeChanged { old: util::format_bytes(size), new: util::format_bytes(source.total) });
        }
        Ok(source)
    }
}

enum Source {
    Web(Ranged),
    Peer(PeerLink, String, u64),
}

impl Source {
    async fn read(&self, start: u64, end: u64, progress: &Progress) -> Result<Bytes, Error> {
        match self {
            Source::Web(remote) => remote.read(start, end, progress.token()).await,
            Source::Peer(link, name, size) => {
                link.read(name, *size, start, end).await.inspect(|block| progress.add(block.len() as u64))
            }
        }
    }
}

/// The parts of `path` that are not what they should be.
async fn compare(path: &Path, parts: Vec<Part>, progress: Arc<Progress>) -> Result<Vec<Part>, Error> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut file = File::open(path)?;
        let have = file.metadata()?.len();
        progress.start(parts.iter().map(|p| p.end - p.start).sum());
        let mut bad = Vec::new();
        for part in parts {
            progress.check()?;
            if part.end > have || !proven(&mut file, part.start, &part, have) {
                bad.push(part.clone());
            }
            progress.add(part.end - part.start);
        }
        Ok(bad)
    })
    .await
    .map_err(io::Error::other)?
}

/// Whether the bytes of `part`, found at `at` in `file`, are right. `whole` is
/// the size of the complete file. Unreadable counts as wrong.
fn proven(file: &mut File, at: u64, part: &Part, whole: u64) -> bool {
    let len = part.end - part.start;
    if file.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    match &part.proof {
        Proof::Hash(algo, sum) => {
            let mut block = vec![0; len as usize];
            file.read_exact(&mut block).is_ok() && digest(*algo, &block) == *sum
        }
        Proof::Entry(entry) => {
            read_entry(&mut BufReader::with_capacity(BLOCK, &mut *file).take(len), entry, &mut io::sink()).is_ok()
        }
        Proof::Directory => {
            let mut tail = Vec::new();
            if (&mut *file).take(len).read_to_end(&mut tail).is_err() || tail.len() as u64 != len {
                return false;
            }
            part.end == whole
                && find_end(&tail, part.start).is_ok()
                && read_directory(&tail, 0, part.start).is_ok_and(|entries| !entries.is_empty())
        }
        Proof::None => true,
    }
}

/// The table of contents of a ZIP on disk, and where it starts.
fn local_directory(path: &Path) -> Result<(Vec<ZipEntry>, u64), Error> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut read = |from: u64, to: u64| -> Result<Vec<u8>, Error> {
        if from > to || to > len || to - from > MAX_LIST {
            return Err(Error::Unsupported("damaged".into()));
        }
        let mut all = vec![0; (to - from) as usize];
        file.seek(SeekFrom::Start(from))?;
        file.read_exact(&mut all)?;
        Ok(all)
    };
    let start = len.saturating_sub(66_000);
    let mut end = find_end(&read(start, len)?, start)?;
    if let Some(at) = end.zip64 {
        end = read_zip64(&read(at, at.saturating_add(56))?, at)?;
    }
    let first = end.at.saturating_sub(end.size);
    let shift = first.checked_sub(end.offset).ok_or(Error::NotFound)?;
    Ok((read_directory(&read(first, end.at)?, shift, first)?, first))
}

async fn remote_directory(remote: &Ranged, progress: &Progress) -> Result<(Vec<ZipEntry>, u64), Error> {
    let stop = progress.token();
    let start = remote.total.saturating_sub(66_000);
    let mut end = find_end(&remote.read(start, remote.total, stop).await?, start)?;
    if let Some(at) = end.zip64 {
        end = read_zip64(&remote.read(at, at.saturating_add(56), stop).await?, at)?;
    }
    let first = end.at.checked_sub(end.size).filter(|_| end.size <= MAX_LIST).ok_or(Error::NotFound)?;
    let shift = first.checked_sub(end.offset).ok_or(Error::NotFound)?;
    Ok((read_directory(&remote.read(first, end.at, stop).await?, shift, first)?, first))
}

/// A published list of checksums for the parts of one file.
#[derive(Debug)]
struct List {
    size: u64,
    parts: Vec<Part>,
    link: Option<String>,
}

fn unknown_list() -> Error {
    Error::Unsupported("This is not a checksum list Downweave can read (.torrent, .meta4 or .metalink).".into())
}

fn other_file() -> Error {
    Error::Unsupported("The checksum list is for another file.".into())
}

fn read_list(data: &[u8], name: &str, have: u64) -> Result<List, Error> {
    if data.first() == Some(&b'd') {
        return read_torrent(data, name, have);
    }
    read_metalink(std::str::from_utf8(data).map_err(|_| unknown_list())?, name, have)
}

/// Parts of `piece` bytes each, the last one shorter.
fn even_parts(size: u64, piece: u64, algo: HashAlgo, sums: Vec<Vec<u8>>) -> Result<Vec<Part>, Error> {
    if piece == 0 || piece > 256 << 20 || sums.len() as u64 != size.div_ceil(piece) {
        return Err(unknown_list());
    }
    Ok(sums
        .into_iter()
        .zip(0u64..)
        .map(|(sum, i)| Part { start: i * piece, end: ((i + 1) * piece).min(size), proof: Proof::Hash(algo, sum) })
        .collect())
}

fn read_metalink(text: &str, name: &str, have: u64) -> Result<List, Error> {
    let xml = roxmltree::Document::parse(text).map_err(|_| unknown_list())?;
    let child = |n: roxmltree::Node, tag: &str| {
        n.descendants()
            .find(|c| c.has_tag_name((n.tag_name().namespace().unwrap_or(""), tag)) || c.tag_name().name() == tag)
            .and_then(|c| c.text())
            .map(str::trim)
            .map(str::to_owned)
    };
    let files: Vec<_> = xml.descendants().filter(|n| n.tag_name().name() == "file").collect();
    if files.is_empty() {
        return Err(unknown_list());
    }
    let size_of = |n: roxmltree::Node| child(n, "size").and_then(|s| s.parse::<u64>().ok());
    let file = files
        .iter()
        .find(|n| {
            n.attribute("name").is_some_and(|f| f.rsplit('/').next().is_some_and(|f| f.eq_ignore_ascii_case(name)))
        })
        .or_else(|| files.iter().find(|n| size_of(**n) == Some(have)))
        .or(files.first().filter(|_| files.len() == 1))
        .ok_or_else(other_file)?;
    let size = size_of(*file).ok_or_else(unknown_list)?;
    let pieces = file.descendants().find(|n| n.tag_name().name() == "pieces").ok_or_else(|| {
        Error::Unsupported("This list only has a checksum for the whole file, not for its parts.".into())
    })?;
    let algo = match pieces.attribute("type").unwrap_or("").to_ascii_lowercase().replace('-', "").as_str() {
        "sha1" => HashAlgo::Sha1,
        "sha256" => HashAlgo::Sha256,
        "sha512" => HashAlgo::Sha512,
        "md5" => HashAlgo::Md5,
        _ => return Err(unknown_list()),
    };
    let piece = pieces.attribute("length").and_then(|l| l.parse().ok()).ok_or_else(unknown_list)?;
    let sums = pieces
        .children()
        .filter(|n| n.tag_name().name() == "hash")
        .map(|n| n.text().map(str::trim).and_then(unhex))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(unknown_list)?;
    let link = file
        .descendants()
        .filter(|n| n.tag_name().name() == "url")
        .filter_map(|n| n.text().map(str::trim))
        .find(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(str::to_owned);
    Ok(List { size, parts: even_parts(size, piece, algo, sums)?, link })
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()).collect()
}

/// The values a `.torrent` file is made of.
#[derive(Debug)]
enum Bencode<'a> {
    Int(u64),
    Text(&'a [u8]),
    List(Vec<Bencode<'a>>),
    Dict(Vec<(&'a [u8], Bencode<'a>)>),
}

impl<'a> Bencode<'a> {
    fn parse(rest: &mut &'a [u8], depth: usize) -> Option<Self> {
        if depth > 12 {
            return None;
        }
        match rest.first()? {
            b'i' => {
                let end = rest.iter().position(|&b| b == b'e')?;
                let number = std::str::from_utf8(&rest[1..end]).ok()?.parse::<i64>().ok()?;
                *rest = &rest[end + 1..];
                Some(Bencode::Int(number.try_into().unwrap_or(0)))
            }
            b'l' => {
                *rest = &rest[1..];
                let mut all = Vec::new();
                while *rest.first()? != b'e' {
                    all.push(Self::parse(rest, depth + 1)?);
                }
                *rest = &rest[1..];
                Some(Bencode::List(all))
            }
            b'd' => {
                *rest = &rest[1..];
                let mut all = Vec::new();
                while *rest.first()? != b'e' {
                    let Bencode::Text(key) = Self::parse(rest, depth + 1)? else { return None };
                    all.push((key, Self::parse(rest, depth + 1)?));
                }
                *rest = &rest[1..];
                Some(Bencode::Dict(all))
            }
            _ => {
                let colon = rest.iter().take(12).position(|&b| b == b':')?;
                let len: usize = std::str::from_utf8(&rest[..colon]).ok()?.parse().ok()?;
                let text = rest.get(colon + 1..(colon + 1).checked_add(len)?)?;
                *rest = &rest[colon + 1 + len..];
                Some(Bencode::Text(text))
            }
        }
    }

    fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Bencode::Dict(all) => all.iter().find(|(k, _)| *k == key.as_bytes()).map(|(_, v)| v),
            _ => None,
        }
    }

    fn int(&self) -> Option<u64> {
        if let Bencode::Int(n) = self { Some(*n) } else { None }
    }

    fn text(&self) -> Option<&'a [u8]> {
        if let Bencode::Text(t) = self { Some(t) } else { None }
    }

    fn list(&self) -> Option<&[Self]> {
        if let Bencode::List(all) = self { Some(all) } else { None }
    }
}

fn read_torrent(mut data: &[u8], name: &str, have: u64) -> Result<List, Error> {
    let torrent = Bencode::parse(&mut data, 0).ok_or_else(unknown_list)?;
    let info = torrent.get("info").ok_or_else(unknown_list)?;
    let piece = info
        .get("piece length")
        .and_then(Bencode::int)
        .filter(|&p| p > 0 && p <= 256 << 20)
        .ok_or_else(unknown_list)?;
    let sums = info.get("pieces").and_then(Bencode::text).ok_or_else(|| {
        Error::Unsupported("This torrent is of a newer kind (version 2) that Downweave can't read yet.".into())
    })?;
    let title = info.get("name").and_then(Bencode::text).unwrap_or(b"");
    // `(name, size, offset)`: the pieces run through all files as if they were one.
    let mut files = Vec::new();
    let mut all = 0u64;
    match info.get("files").and_then(Bencode::list) {
        Some(list) => {
            for file in list {
                let len = file.get("length").and_then(Bencode::int).ok_or_else(unknown_list)?;
                let last = file.get("path").and_then(Bencode::list).and_then(|p| p.last()).and_then(Bencode::text);
                files.push((last.ok_or_else(unknown_list)?, len, all));
                all = all.checked_add(len).ok_or_else(unknown_list)?;
            }
        }
        None => {
            all = info.get("length").and_then(Bencode::int).ok_or_else(unknown_list)?;
            files.push((title, all, 0));
        }
    }
    if sums.len() as u64 != all.div_ceil(piece).saturating_mul(20) {
        return Err(unknown_list());
    }
    let &(_, size, offset) = files
        .iter()
        .find(|(n, ..)| n.eq_ignore_ascii_case(name.as_bytes()))
        .or_else(|| files.iter().find(|&&(_, size, _)| size == have))
        .or(files.first().filter(|_| files.len() == 1))
        .ok_or_else(other_file)?;
    // Only pieces that lie completely inside this file can be checked by themselves.
    let parts = sums
        .chunks(20)
        .zip(0u64..)
        .map(|(sum, i)| (i * piece, ((i + 1) * piece).min(all), sum))
        .filter(|&(start, end, _)| start >= offset && end <= offset + size)
        .map(|(start, end, sum)| Part {
            start: start - offset,
            end: end - offset,
            proof: Proof::Hash(HashAlgo::Sha1, sum.to_vec()),
        })
        .collect();
    // Web servers that have the file: the address of a folder or of the file itself.
    let seed = torrent.get("url-list").and_then(|u| u.text().or_else(|| u.list()?.first()?.text()));
    let link = seed
        .and_then(|u| std::str::from_utf8(u).ok())
        .filter(|u| (u.starts_with("http://") || u.starts_with("https://")) && files.len() == 1)
        .map(|u| if u.ends_with('/') { format!("{u}{}", String::from_utf8_lossy(title)) } else { u.to_owned() });
    Ok(List { size, parts, link })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash_hex(data: &[u8]) -> String {
        digest(HashAlgo::Sha256, data).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn metalink_lists_are_read() {
        let data = b"0123456789";
        let sums: String = data.chunks(4).map(|c| format!("<hash>{}</hash>", hash_hex(c))).collect();
        let text = format!(
            "<?xml version='1.0'?><metalink xmlns='urn:ietf:params:xml:ns:metalink'><file name='a.iso'><size>10</size><hash type='sha-256'>{}</hash><pieces length='4' type='sha-256'>{sums}</pieces><url>https://example.org/a.iso</url></file></metalink>",
            hash_hex(data)
        );
        let list = read_list(text.as_bytes(), "a.iso", 10).unwrap();
        assert_eq!((list.size, list.parts.len(), list.link.as_deref()), (10, 3, Some("https://example.org/a.iso")));
        assert_eq!((list.parts[2].start, list.parts[2].end), (8, 10));
        assert!(read_list(text.replace("length='4'", "length='5'").as_bytes(), "a.iso", 10).is_err());
        assert!(read_list(b"<html></html>", "a.iso", 10).is_err());
    }

    fn torrent(files: &str, pieces: usize, extra: &str) -> Vec<u8> {
        let mut out =
            format!("d{extra}4:infod{files}4:name4:pack12:piece lengthi4e6:pieces{}:", pieces * 20).into_bytes();
        out.extend(vec![7; pieces * 20]);
        out.extend(b"ee");
        out
    }

    #[test]
    fn torrent_lists_are_read_for_one_file_or_one_of_several() {
        let single = torrent("6:lengthi10e", 3, "");
        let list = read_list(&single, "other name", 3).unwrap();
        assert_eq!((list.size, list.parts.len()), (10, 3));
        // `b.bin` covers bytes 6..16 of 18: whole pieces inside it start at 8 and 12.
        let several = torrent(
            "5:filesld6:lengthi6e4:pathl5:a.bineed6:lengthi10e4:pathl3:sub5:b.bineed6:lengthi2e4:pathl5:c.bineee",
            5,
            "",
        );
        let list = read_list(&several, "b.bin", 10).unwrap();
        assert_eq!(list.parts.iter().map(|p| (p.start, p.end)).collect::<Vec<_>>(), [(2, 6), (6, 10)]);
        assert!(read_list(&several, "nothing", 1).is_err());
        for cut in 0..single.len() - 1 {
            assert!(read_list(&single[..cut], "x", 10).is_err());
        }
        assert!(read_list(&b"d".repeat(100_000), "x", 1).is_err(), "deep nesting is refused");
    }
}
