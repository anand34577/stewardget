//! Hands out files over HTTP: to a video player on this computer while the
//! file still arrives, and to a phone on the same Wi-Fi.
//!
//! Security model:
//! * Nothing here runs until the user asks for it.
//! * Playing binds to `127.0.0.1` only; no other device can reach it.
//! * Sharing binds to one address of the home network, serves only the files
//!   chosen for it, and answers only devices with a private address. The
//!   link carries a random 128-bit key (that is what the QR code is for); a
//!   device without a camera types a 6-digit code instead and is turned away
//!   for good after a few wrong ones. It ends when the window closes.

use std::fmt::Write as _;
use std::io::{Read, Seek, SeekFrom};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use crate::api::{self, Request};
use crate::control::{ControlFile, meta_path, part_path};
use crate::engine::Inner;
use crate::util::{self, LockExt};
use crate::{DownloadId, Engine, Error, Language, Status, filename};

/// Bytes read from disk at a time.
const BLOCK: usize = 256 * 1024;
/// How often a player's request looks again for bytes that aren't there yet.
const LOOK_AGAIN: Duration = Duration::from_millis(120);
/// How long a player waits for the download to begin.
const START_WAIT: Duration = Duration::from_secs(60);
const MAX_CLIENTS: usize = 32;
/// Wrong codes after which a share only answers its full link.
const MAX_GUESSES: usize = 8;
/// A share nobody uses ends by itself.
const SHARE_IDLE: Duration = Duration::from_secs(30 * 60);

/// What browsers can play in a page, by extension: the type, and whether it is sound only.
fn playable(name: &str) -> Option<(&'static str, bool)> {
    Some(match extension(name).as_str() {
        "mp4" | "m4v" => ("video/mp4", false),
        "mov" => ("video/quicktime", false),
        "webm" => ("video/webm", false),
        "mkv" => ("video/x-matroska", false),
        "ogv" => ("video/ogg", false),
        "mp3" => ("audio/mpeg", true),
        "m4a" | "aac" => ("audio/mp4", true),
        "ogg" | "oga" | "opus" => ("audio/ogg", true),
        "wav" => ("audio/wav", true),
        "flac" => ("audio/flac", true),
        _ => return None,
    })
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map_or(String::new(), |(_, ext)| ext.to_ascii_lowercase())
}

fn content_type(name: &str) -> &'static str {
    if let Some((mime, _)) = playable(name) {
        return mime;
    }
    match extension(name).as_str() {
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "ts" | "m2ts" => "video/mp2t",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "apk" => "application/vnd.android.package-archive",
        "epub" => "application/epub+zip",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Whether a file of this name is video or sound worth playing while it arrives.
pub fn is_media_file(name: &str) -> bool {
    playable(name).is_some()
        || matches!(extension(name).as_str(), "avi" | "wmv" | "ts" | "m2ts" | "flv" | "mpg" | "mpeg")
}

/// Whether web browsers usually play it (otherwise a player like VLC is needed).
pub fn plays_in_browser(name: &str) -> bool {
    playable(name).is_some()
}

/// Bytes that are there, or on their way.
enum Look {
    /// Readable from this file up to this offset.
    Ready(PathBuf, u64),
    Wait,
    /// It stopped, or was removed.
    Gone,
}

/// One request of a player for a file that still arrives. Browsers open
/// several and forget the old ones; only the newest steers the download.
struct Reader {
    inner: Weak<Inner>,
    id: DownloadId,
    number: u64,
}

impl Reader {
    fn new(inner: Weak<Inner>, id: DownloadId) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        if let Some(inner) = inner.upgrade() {
            inner.play_readers.lock_ok().push((id, number));
        }
        Self { inner, id, number }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            inner.play_readers.lock_ok().retain(|(_, n)| *n != self.number);
        }
    }
}

/// Whether the other side hung up. It has nothing more to say after its
/// request, so all that can be read is the end.
fn hung_up(stream: &TcpStream) -> bool {
    matches!(stream.try_read(&mut [0; 16]), Ok(0))
}

enum Body {
    Disk { path: PathBuf, len: u64, sent: Arc<AtomicU64> },
    Growing { inner: Weak<Inner>, id: DownloadId },
}

impl Engine {
    /// The address of a page that plays a download while it arrives, and of
    /// the bare file for other players. Only this computer can open them.
    /// A paused download is resumed.
    pub fn play(&self, id: DownloadId) -> Result<PlayLinks, Error> {
        let view = self.download(id).ok_or(Error::NotFound)?;
        if view.status.can_resume() {
            self.resume(id)?;
        }
        let mut server = self.inner.play.lock_ok();
        if server.is_none() {
            let _guard = self.inner.runtime().enter();
            let (listener, address) = listen(IpAddr::from([127, 0, 0, 1]), 0)?;
            let stop = self.inner.stop_token();
            tokio::spawn(accept(listener, stop.clone(), {
                let inner = Arc::downgrade(&self.inner);
                move |stream, _| play_request(stream, inner.clone())
            }));
            *server = Some(PlayServer { port: address.port(), keys: Vec::new() });
        }
        let Some(server) = server.as_mut() else { return Err(Error::NotFound) };
        let key = match server.keys.iter().find(|(_, of)| *of == id) {
            Some((key, _)) => key.clone(),
            None => {
                server.keys.push((util::random_token(), id));
                server.keys[server.keys.len() - 1].0.clone()
            }
        };
        let page = format!("http://127.0.0.1:{}/play/{key}/", server.port);
        let ext = extension(&view.file_name);
        let file = format!("{page}file{}{ext}", if ext.is_empty() { "" } else { "." });
        Ok(PlayLinks { page, file })
    }

    /// Where the byte `at` of a download is. The newest reader also tells the
    /// download that it is needed next, and with `jump` that it isn't on its way.
    fn look(&self, reader: &Reader, at: u64, jump: bool) -> Look {
        let id = reader.id;
        let steers = self
            .inner
            .play_readers
            .lock_ok()
            .iter()
            .rfind(|(of, _)| *of == id)
            .is_some_and(|(_, n)| *n == reader.number);
        let st = self.inner.lock();
        let Some(item) = st.items.iter().find(|i| i.rec.id == id) else { return Look::Gone };
        let rec = &item.rec;
        if rec.status == Status::Completed {
            return Look::Ready(rec.path.clone(), rec.total.unwrap_or(rec.downloaded));
        }
        if !rec.path_locked {
            return if rec.status == Status::Failed { Look::Gone } else { Look::Wait };
        }
        let until = match &item.run {
            Some(run) => {
                let until = run.shared.table.lock_ok().written_until(at);
                if steers {
                    run.shared.play_from(until, jump && until <= at);
                }
                until
            }
            // Paused: what was saved can still be watched.
            None => ControlFile::load(&meta_path(&rec.path))
                .and_then(|c| crate::segment::SegmentTable::from_persisted(&c.segments, c.total.unwrap_or(0)))
                .map_or(at, |t| t.written_until(at)),
        };
        if until > at {
            Look::Ready(part_path(&rec.path), until)
        } else if matches!(rec.status, Status::Paused | Status::Failed) {
            Look::Gone
        } else {
            Look::Wait
        }
    }
}

/// Addresses for playing a download, see [`Engine::play`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayLinks {
    pub page: String,
    pub file: String,
}

pub(crate) struct PlayServer {
    port: u16,
    keys: Vec<(String, DownloadId)>,
}

fn listen(ip: IpAddr, port: u16) -> Result<(TcpListener, SocketAddr), Error> {
    let listener = std::net::TcpListener::bind((ip, port))?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    Ok((TcpListener::from_std(listener)?, address))
}

async fn accept<F: Future<Output = ()> + Send + 'static>(
    listener: TcpListener,
    stop: CancellationToken,
    handle: impl Fn(TcpStream, SocketAddr) -> F,
) {
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CLIENTS));
    loop {
        let accepted = tokio::select! {
            () = stop.cancelled() => return,
            a = listener.accept() => a,
        };
        let Ok((stream, from)) = accepted else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else { continue };
        let _ = stream.set_nodelay(true);
        let (work, stop) = (handle(stream, from), stop.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                () = work => {}
            }
            drop(slot);
        });
    }
}

async fn read(stream: &mut TcpStream) -> Option<Request> {
    let request = tokio::time::timeout(Duration::from_secs(10), api::read_request(stream)).await.ok()??;
    matches!(&*request.method, "GET" | "HEAD").then_some(request)
}

async fn play_request(mut stream: TcpStream, inner: Weak<Inner>) {
    let Some(request) = read(&mut stream).await else { return };
    // A web page whose name was made to point here still sends its own name.
    if !request.header("host").is_some_and(api::is_loopback_host) {
        return status(&mut stream, "403 Forbidden").await;
    }
    let mut parts = request.path.trim_start_matches('/').splitn(3, '/');
    let (Some("play"), Some(key)) = (parts.next(), parts.next()) else {
        return status(&mut stream, "404 Not Found").await;
    };
    let Some(engine) = inner.upgrade().map(Engine::from_inner) else { return };
    let id = engine
        .inner
        .play
        .lock_ok()
        .as_ref()
        .and_then(|s| s.keys.iter().find(|(k, _)| util::secrets_equal(k, key)).map(|(_, id)| *id));
    let Some(view) = id.and_then(|id| engine.download(id)) else {
        return status(&mut stream, "404 Not Found").await;
    };
    if parts.next().is_some_and(|rest| rest.starts_with("file")) {
        let body = Body::Growing { inner, id: view.id };
        drop(engine);
        send(&mut stream, &request, &view.file_name, false, body).await;
    } else {
        let hindi = engine.config().language == Language::Hindi;
        let links = format!("file.{}", extension(&view.file_name));
        let complete = view.status == Status::Completed;
        html(&mut stream, &play_page(&view.file_name, &links, hindi, complete)).await;
    }
}

async fn status(stream: &mut TcpStream, line: &str) {
    let head = format!("HTTP/1.1 {line}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn html(stream: &mut TcpStream, page: &str) {
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\ncache-control: no-store\r\nreferrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\nconnection: close\r\n\r\n",
        page.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(page.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The one range asked for: `None` for the whole file, `Err` when it lies outside.
fn parse_range(header: Option<&str>, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else { return Ok(None) };
    let Some((from, to)) = spec.split_once('-') else { return Ok(None) };
    let (from, to) = (from.trim(), to.trim());
    let (start, end) = if from.is_empty() {
        let Ok(last) = to.parse::<u64>() else { return Ok(None) };
        (len.saturating_sub(last), len)
    } else {
        let Ok(start) = from.parse::<u64>() else { return Ok(None) };
        (start, to.parse::<u64>().map_or(len, |last| last.saturating_add(1)).min(len))
    };
    if start < end { Ok(Some((start, end))) } else { Err(()) }
}

/// The size of a download that may only just have started.
async fn known_size(inner: &Weak<Inner>, id: DownloadId) -> Option<Option<u64>> {
    let started = Instant::now();
    loop {
        let view = inner.upgrade().map(Engine::from_inner)?.download(id)?;
        match view.status {
            Status::Failed => return None,
            Status::Queued | Status::Connecting if view.total.is_none() => {}
            _ => return Some(view.total),
        }
        if started.elapsed() > START_WAIT {
            return None;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

async fn send(stream: &mut TcpStream, request: &Request, name: &str, attach: bool, body: Body) {
    let len = match &body {
        Body::Disk { len, .. } => Some(*len),
        Body::Growing { inner, id } => match known_size(inner, *id).await {
            Some(len) => len,
            None => return status(stream, "503 Service Unavailable").await,
        },
    };
    let mut head = String::new();
    let (start, end) = match (len, len.map(|len| parse_range(request.header("range"), len))) {
        (Some(len), Some(Ok(Some((start, end))))) => {
            let _ = write!(head, "HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {start}-{}/{len}\r\n", end - 1);
            (start, end)
        }
        (Some(len), Some(Err(()))) => {
            let line = format!("416 Range Not Satisfiable\r\ncontent-range: bytes */{len}");
            return status(stream, &line).await;
        }
        _ => {
            head.push_str("HTTP/1.1 200 OK\r\n");
            (0, len.unwrap_or(u64::MAX))
        }
    };
    if len.is_some() {
        let _ = write!(head, "content-length: {}\r\naccept-ranges: bytes\r\n", end - start);
    }
    if attach {
        let safe = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC);
        let _ = write!(head, "content-disposition: attachment; filename*=UTF-8''{safe}\r\n");
    }
    let _ = write!(
        head,
        "content-type: {}\r\ncache-control: no-store\r\nx-content-type-options: nosniff\r\nconnection: close\r\n\r\n",
        content_type(name)
    );
    if stream.write_all(head.as_bytes()).await.is_err() || request.method == "HEAD" {
        let _ = stream.shutdown().await;
        return;
    }
    let reader = match &body {
        Body::Growing { inner, id } => Some(Reader::new(inner.clone(), *id)),
        Body::Disk { .. } => None,
    };
    let mut open: Option<(PathBuf, Arc<Mutex<std::fs::File>>)> = None;
    let mut at = start;
    // The byte the last jump was for, and when, so waiting doesn't keep shaking the connections.
    let mut asked: Option<Instant> = None;
    while at < end {
        let (path, until) = match &body {
            Body::Disk { path, len, .. } => (path.clone(), *len),
            Body::Growing { inner, .. } => {
                let (Some(engine), Some(reader)) = (inner.upgrade().map(Engine::from_inner), &reader) else { return };
                let jump = asked.is_none_or(|t| t.elapsed() > Duration::from_secs(6));
                match engine.look(reader, at, jump) {
                    Look::Ready(path, until) => {
                        asked = None;
                        (path, until)
                    }
                    Look::Gone => break,
                    Look::Wait => {
                        drop(engine);
                        if hung_up(stream) {
                            return;
                        }
                        if jump {
                            asked = Some(Instant::now());
                        }
                        tokio::time::sleep(LOOK_AGAIN).await;
                        continue;
                    }
                }
            }
        };
        if until <= at {
            break; // complete, and shorter than first thought
        }
        // The finished file has another name than the partial one.
        if open.as_ref().is_none_or(|(of, _)| *of != path) {
            match std::fs::File::open(&path) {
                Ok(file) => open = Some((path, Arc::new(Mutex::new(file)))),
                // Renamed this very moment: the next look finds it.
                Err(_) if matches!(body, Body::Growing { .. }) && path.extension().is_some_and(|e| e == "vxpart") => {
                    tokio::time::sleep(LOOK_AGAIN).await;
                    continue;
                }
                Err(_) => break,
            }
        }
        let Some((_, file)) = &open else { break };
        let (file, want) = (Arc::clone(file), (until.min(end) - at).min(BLOCK as u64) as usize);
        let block = tokio::task::spawn_blocking(move || {
            let mut file = file.lock_ok();
            let mut block = vec![0; want];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut block)?;
            Ok::<_, std::io::Error>(block)
        });
        let Ok(Ok(block)) = block.await else { break };
        if stream.write_all(&block).await.is_err() {
            return;
        }
        at += block.len() as u64;
        if let Body::Disk { sent, .. } = &body {
            sent.fetch_max(at, Ordering::Relaxed);
        }
    }
    let _ = stream.shutdown().await;
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

const STYLE: &str = "<meta name=viewport content='width=device-width,initial-scale=1'><meta name=color-scheme content='light dark'><style>\
:root{--bg:#f6f7f9;--card:#fff;--text:#16181d;--dim:#5b6270;--line:#dfe3ea;--accent:#1d63d8}\
@media(prefers-color-scheme:dark){:root{--bg:#14161a;--card:#1d2026;--text:#eceef2;--dim:#a2a9b6;--line:#30353f;--accent:#6ea8ff}}\
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:16px/1.5 system-ui,sans-serif}\
main{max-width:960px;margin:0 auto;padding:24px 16px}h1{font-size:20px;margin:0 0 16px;overflow-wrap:anywhere}\
p{color:var(--dim);margin:12px 0}video{width:100%;max-height:72vh;background:#000;border-radius:8px}audio{width:100%}\
.file{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px;margin:0 0 12px}\
.name{font-weight:600;overflow-wrap:anywhere}.size{color:var(--dim);font-size:14px;margin-bottom:12px}\
.go{display:block;width:100%;text-align:center;background:var(--accent);color:var(--bg);text-decoration:none;border:0;\
border-radius:8px;padding:12px;font:600 16px system-ui,sans-serif}a{color:var(--accent)}\
input{width:100%;font-size:24px;letter-spacing:6px;text-align:center;padding:10px;margin:0 0 12px;border:1px solid var(--line);\
border-radius:8px;background:var(--card);color:var(--text)}</style>";

fn page(title: &str, hindi: bool, body: &str) -> String {
    let lang = if hindi { "hi" } else { "en" };
    format!(
        "<!doctype html><html lang={lang}><meta charset=utf-8><title>{}</title>{STYLE}<main>{body}</main></html>",
        escape(title)
    )
}

fn play_page(name: &str, link: &str, hindi: bool, complete: bool) -> String {
    let (note, fail) = if hindi {
        (
            "यह फ़ाइल अभी डाउनलोड हो रही है। आगे बढ़ाने पर वही हिस्सा पहले आता है, इसमें कुछ सेकंड लग सकते हैं।",
            "ब्राउज़र इस तरह की फ़ाइल नहीं चला सकता, या यह पूरी होने पर ही चलेगी। इसे VLC जैसे प्लेयर में खोलें, या डाउनलोड पूरा होने का इंतज़ार करें।",
        )
    } else {
        (
            "This file is still downloading. When you skip ahead, that part is fetched first, which can take a few seconds.",
            "Your browser can't play this kind of file, or it only plays once complete. Open it in a player such as VLC, or wait for the download to finish.",
        )
    };
    let note = if complete { "" } else { note };
    let sound = playable(name).is_some_and(|(_, sound)| sound);
    let tag = if sound { "audio" } else { "video" };
    page(
        name,
        hindi,
        &format!(
            "<h1>{}</h1><{tag} src='{}' controls autoplay></{tag}><p id=n>{note}</p>\
             <script>document.querySelector('{tag}').onerror=()=>{{document.getElementById('n').textContent=\"{fail}\"}}</script>",
            escape(name),
            escape(link)
        ),
    )
}

/// A file offered to other devices.
#[derive(Debug)]
pub struct SharedFile {
    pub name: String,
    pub size: u64,
    path: PathBuf,
    sent: Arc<AtomicU64>,
}

impl SharedFile {
    /// How far the furthest device got with it.
    pub fn sent(&self) -> u64 {
        self.sent.load(Ordering::Relaxed)
    }
}

/// Files on offer to phones and tablets on the same network. Dropping it ends the offer.
#[derive(Debug)]
pub struct PhoneShare {
    pub address: IpAddr,
    port: u16,
    offer: Arc<Offer>,
    stop: CancellationToken,
}

#[derive(Debug)]
struct Offer {
    files: Vec<SharedFile>,
    key: String,
    code: String,
    guesses: AtomicUsize,
    visits: AtomicUsize,
    used: Mutex<Instant>,
    hindi: bool,
}

impl PhoneShare {
    /// The full link, for the QR code. Whoever has it can fetch the files.
    pub fn link(&self) -> String {
        format!("http://{}:{}/{}/", self.address, self.port, self.offer.key)
    }

    /// The short address, which asks for [`Self::code`].
    pub fn short_link(&self) -> String {
        format!("http://{}:{}", self.address, self.port)
    }

    pub fn code(&self) -> &str {
        &self.offer.code
    }

    pub fn files(&self) -> &[SharedFile] {
        &self.offer.files
    }

    /// Whether a device has opened the link.
    pub fn visited(&self) -> bool {
        self.offer.visits.load(Ordering::Relaxed) > 0
    }

    /// It ended by itself, unused for half an hour.
    pub fn ended(&self) -> bool {
        self.stop.is_cancelled()
    }
}

impl Drop for PhoneShare {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// An address only devices nearby can have.
pub(crate) fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// This computer's addresses in home networks, the one it is online with first.
pub fn home_addresses() -> Vec<crate::Adapter> {
    let mut all: Vec<_> = crate::adapters().into_iter().filter(|a| is_private(a.address)).collect();
    // Connecting a UDP socket sends nothing; it only asks the system for the way out.
    let main = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").and_then(|()| s.local_addr()))
        .map(|a| a.ip());
    all.sort_by_key(|a| main.as_ref().ok() != Some(&a.address));
    all
}

/// Six random digits.
pub(crate) fn random_code() -> String {
    let number = u64::from_str_radix(&util::random_token()[..15], 16).unwrap_or(0);
    format!("{:06}", number % 1_000_000)
}

impl Engine {
    /// Offers finished files to phones on the network that `address` is in.
    pub fn share_files(&self, paths: &[PathBuf], address: IpAddr) -> Result<PhoneShare, Error> {
        if !is_private(address) {
            return Err(Error::Unsupported("Files can only be shared in a home network.".into()));
        }
        let mut files = Vec::new();
        for path in paths {
            let about = std::fs::metadata(path)?;
            if !about.is_file() {
                return Err(Error::Unsupported("Only files can be sent, not folders.".into()));
            }
            files.push(SharedFile {
                name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                size: about.len(),
                path: path.clone(),
                sent: Arc::default(),
            });
        }
        let offer = Arc::new(Offer {
            files,
            key: util::random_token(),
            code: random_code(),
            guesses: AtomicUsize::new(0),
            visits: AtomicUsize::new(0),
            used: Mutex::new(Instant::now()),
            hindi: self.config().language == Language::Hindi,
        });
        let _guard = self.inner.runtime().enter();
        let (listener, bound) = listen(address, 0)?;
        let stop = self.inner.stop_token();
        tokio::spawn(accept(listener, stop.clone(), {
            let offer = Arc::clone(&offer);
            move |stream, from| share_request(stream, from, Arc::clone(&offer))
        }));
        let (idle, watch) = (Arc::downgrade(&offer), stop.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = watch.cancelled() => return,
                    () = tokio::time::sleep(Duration::from_secs(20)) => {}
                }
                match idle.upgrade() {
                    Some(offer) if offer.used.lock_ok().elapsed() < SHARE_IDLE => {}
                    _ => return watch.cancel(),
                }
            }
        });
        Ok(PhoneShare { address, port: bound.port(), offer, stop })
    }
}

async fn share_request(mut stream: TcpStream, from: SocketAddr, offer: Arc<Offer>) {
    if !is_private(from.ip()) {
        return;
    }
    let Some(request) = read(&mut stream).await else { return };
    let mut parts = request.path.trim_start_matches('/').splitn(3, '/');
    let key = parts.next().unwrap_or("");
    if !util::secrets_equal(key, &offer.key) {
        return ask_code(&mut stream, &request, key, &offer).await;
    }
    *offer.used.lock_ok() = Instant::now();
    offer.visits.fetch_add(1, Ordering::Relaxed);
    let file = parts.next().filter(|n| !n.is_empty()).map(|n| n.parse().ok().and_then(|n: usize| offer.files.get(n)));
    match file {
        None => html(&mut stream, &share_page(&offer)).await,
        Some(None) => status(&mut stream, "404 Not Found").await,
        Some(Some(file)) => {
            let body = Body::Disk { path: file.path.clone(), len: file.size, sent: Arc::clone(&file.sent) };
            send(&mut stream, &request, &file.name, !request.flag("play"), body).await;
            *offer.used.lock_ok() = Instant::now();
        }
    }
}

async fn ask_code(stream: &mut TcpStream, request: &Request, path: &str, offer: &Offer) {
    let tried = request.query.split('&').find_map(|p| p.strip_prefix("code="));
    if !path.is_empty() || offer.guesses.load(Ordering::Relaxed) >= MAX_GUESSES {
        return status(stream, "404 Not Found").await;
    }
    let (title, label, go, wrong) = if offer.hindi {
        ("कंप्यूटर से फ़ाइल लें", "कंप्यूटर पर दिख रहा 6 अंकों का कोड लिखें।", "आगे बढ़ें", "कोड सही नहीं है। फिर से देखकर लिखें।")
    } else {
        (
            "Get files from your computer",
            "Type the 6-digit code shown on the computer.",
            "Continue",
            "That code is not right. Check it and try again.",
        )
    };
    if let Some(tried) = tried.filter(|t| !t.is_empty()) {
        if util::secrets_equal(tried, &offer.code) {
            let line = format!("303 See Other\r\nlocation: /{}/", offer.key);
            return status(stream, &line).await;
        }
        offer.guesses.fetch_add(1, Ordering::Relaxed);
    }
    let note = if tried.is_some() { wrong } else { label };
    let form = format!(
        "<h1>{title}</h1><p>{note}</p><form><input name=code inputmode=numeric maxlength=6 autocomplete=off autofocus aria-label='{label}'><button class=go>{go}</button></form>"
    );
    html(stream, &page(title, offer.hindi, &form)).await;
}

fn share_page(offer: &Offer) -> String {
    let (title, save, play, note) = if offer.hindi {
        ("कंप्यूटर से फ़ाइलें", "फ़ोन में सहेजें", "यहीं चलाएँ", "फ़ाइल सीधे आपके Wi-Fi से आती है। पूरा होने तक कंप्यूटर पर विंडो खुली रखें।")
    } else {
        (
            "Files from your computer",
            "Save to this phone",
            "Play here",
            "The file comes straight over your Wi-Fi. Keep the window on the computer open until it is done.",
        )
    };
    let mut body = format!("<h1>{title}</h1>");
    for (n, file) in offer.files.iter().enumerate() {
        let link = percent_encoding::utf8_percent_encode(&file.name, percent_encoding::NON_ALPHANUMERIC);
        let _ = write!(
            body,
            "<div class=file><div class=name>{}</div><div class=size>{}</div><a class=go href='{n}/{link}' download>{save}</a>",
            escape(&file.name),
            util::format_bytes(file.size)
        );
        if playable(&file.name).is_some() {
            let _ = write!(body, "<p><a href='{n}/{link}?play'>{play}</a></p>");
        }
        body.push_str("</div>");
    }
    let _ = write!(body, "<p>{note}</p>");
    page(title, offer.hindi, &body)
}

/// A name for a file received from another device that is free in `folder`.
pub(crate) fn free_name(folder: &Path, name: &str) -> PathBuf {
    filename::unique_path(folder, &filename::sanitize(name), |p| {
        p.symlink_metadata().is_ok() || part_path(p).symlink_metadata().is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_read_as_browsers_and_phones_send_them() {
        assert_eq!(parse_range(None, 100), Ok(None));
        assert_eq!(parse_range(Some("bytes=0-"), 100), Ok(Some((0, 100))));
        assert_eq!(parse_range(Some("bytes=10-19"), 100), Ok(Some((10, 20))));
        assert_eq!(parse_range(Some("bytes=90-500"), 100), Ok(Some((90, 100))));
        assert_eq!(parse_range(Some("bytes=-30"), 100), Ok(Some((70, 100))));
        assert_eq!(parse_range(Some("bytes=100-"), 100), Err(()));
        assert_eq!(parse_range(Some("bytes=5-2"), 100), Err(()));
        assert_eq!(parse_range(Some("lines=1-2"), 100), Ok(None));
    }

    #[test]
    fn a_name_cannot_put_code_into_a_page() {
        let page = play_page("<img src=x onerror=alert(1)>.mp4", "file.mp4", false, false);
        assert!(!page.contains("<img"));
    }

    #[test]
    fn only_addresses_nearby_are_answered() {
        for (ip, near) in
            [("192.168.1.9", true), ("10.0.0.1", true), ("8.8.8.8", false), ("fe80::1", true), ("2001:db8::1", false)]
        {
            assert_eq!(is_private(ip.parse().unwrap()), near, "{ip}");
        }
        assert_eq!(random_code().len(), 6);
    }
}
