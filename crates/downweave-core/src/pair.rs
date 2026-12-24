//! Two (or more) of the user's own computers working together.
//!
//! A paired computer can fetch parts of a download through its own internet
//! connection and pass them on, take a copy of the finished file, and lend
//! good parts of its copy to repair a damaged one.
//!
//! Security model:
//! * Off until the user switches it on; then one port listens for computers
//!   with a private address.
//! * Computers are paired once, with a code of twelve characters (60 random
//!   bits) shown on one and typed on the other. It works for ten minutes, for one
//!   computer, and is thrown away after a few wrong tries.
//! * From then on both hold a random 256-bit key. Every connection proves
//!   it and is encrypted with fresh keys (AES-256-GCM), so nobody else on the
//!   network can read, change or replay anything: links and sign-ins included.
//! * A paired computer can only read files that this one downloaded, by exact name
//!   and size, and only writes new files into the download folder. It can't
//!   use this one to reach devices inside the home network.

use std::io::{Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::header;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::engine::Inner;
use crate::ftp::ByteStream;
use crate::serve::{free_name, is_private};
use crate::util::{self, LockExt};
use crate::{Config, DownloadId, Engine, Error, Progress, Status, fsio};

/// The port paired computers use, unless changed in the settings.
pub const DEFAULT_PEER_PORT: u16 = 17_855;
const HELLO: &[u8; 8] = b"DWPEER1\n";
const FIND: &[u8; 7] = b"DWFIND1";
/// Every network of this computer. The tests stay on the computer itself, so
/// that running them doesn't make the system's firewall ask.
const HERE: Ipv4Addr = if cfg!(test) { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
/// Stands for "not paired yet" where a computer's id goes.
const NOBODY: &str = "00000000000000000000000000000000";
/// The largest piece sent at once.
const PIECE: usize = 256 * 1024;
const MAX_FRAME: usize = PIECE + 64 * 1024;
const PATIENCE: Duration = Duration::from_secs(12);
/// Between two pieces; the other side may wait for a slow server.
const IDLE: Duration = Duration::from_secs(60);
const CODE_VALID: Duration = Duration::from_secs(10 * 60);
const MAX_GUESSES: usize = 10;
/// Without the characters that are easily confused (0 O, 1 I).
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// Parts of a file that are compared when repairing one.
pub(crate) const PART: u64 = 1 << 20;

/// One of the user's other computers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Peer {
    pub id: String,
    pub name: String,
    /// Where it was last reached, `address:port`.
    pub address: String,
    /// The shared key. The field name makes the settings file protect it.
    pub(crate) token: String,
}

/// Whether other computers can reach this one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PeerState {
    #[default]
    Off,
    Listening(u16),
    Failed(String),
}

/// What a paired computer asks for.
#[derive(Debug, Serialize, Deserialize)]
enum Ask {
    Hello,
    Pair {
        id: String,
        name: String,
        port: u16,
    },
    /// Bytes of a file on the internet.
    Fetch {
        url: String,
        headers: Vec<(String, String)>,
        start: u64,
        end: u64,
        total: u64,
        etag: Option<String>,
    },
    /// The asking side sends a finished file.
    Take {
        name: String,
        size: u64,
        url: String,
    },
    /// Bytes of a file the other computer has.
    Read {
        name: String,
        size: u64,
        start: u64,
        end: u64,
    },
    /// SHA-256 of each [`PART`] of a file the other computer has.
    Sums {
        name: String,
        size: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
enum Answer {
    Ok,
    Paired {
        id: String,
        name: String,
        token: String,
    },
    /// `again`: the same request may work later.
    No {
        why: String,
        again: bool,
    },
}

const JSON: u8 = 0;
const DATA: u8 = 1;
const END: u8 = 2;

fn broken(_: impl std::fmt::Display) -> Error {
    Error::Network("the other computer closed the connection".into())
}

/// An encrypted connection between two computers that hold the same key.
struct Session {
    stream: TcpStream,
    seal: Aes256Gcm,
    open: Aes256Gcm,
    sent: u64,
    received: u64,
}

fn session_key(purpose: &str, key: &[u8; 32], ours: &[u8; 16], theirs: &[u8; 16]) -> Result<Aes256Gcm, Error> {
    let digest =
        Sha256::new().chain_update(purpose).chain_update(key).chain_update(ours).chain_update(theirs).finalize();
    Aes256Gcm::new_from_slice(&digest).map_err(broken)
}

fn nonce(count: u64) -> Nonce<aes_gcm::aead::consts::U12> {
    let mut bytes = [0; 12];
    bytes[..8].copy_from_slice(&count.to_le_bytes());
    Nonce::from(bytes)
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| Error::Io(format!("no random numbers: {e}")))?;
    Ok(bytes)
}

impl Session {
    async fn connect(address: SocketAddr, id: &str, key: &[u8; 32]) -> Result<Self, Error> {
        tokio::time::timeout(PATIENCE, async {
            let mut stream = TcpStream::connect(address).await.map_err(|e| Error::Network(e.to_string()))?;
            let _ = stream.set_nodelay(true);
            let mine: [u8; 16] = random()?;
            let mut hello = HELLO.to_vec();
            hello.extend_from_slice(id.as_bytes());
            hello.extend_from_slice(&mine);
            stream.write_all(&hello).await.map_err(broken)?;
            let mut theirs = [0; 16];
            stream.read_exact(&mut theirs).await.map_err(|_| {
                Error::Unsupported("The other computer doesn't know this one any more. Pair them again.".into())
            })?;
            Ok(Self {
                stream,
                seal: session_key("dw ask", key, &mine, &theirs)?,
                open: session_key("dw answer", key, &mine, &theirs)?,
                sent: 0,
                received: 0,
            })
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    /// The other end of [`Self::connect`]. `key_of` looks up the key for an id.
    async fn accept(
        mut stream: TcpStream,
        key_of: impl FnOnce(&str) -> Option<[u8; 32]>,
    ) -> Result<(Self, String), Error> {
        tokio::time::timeout(PATIENCE, async {
            let mut hello = [0; 56];
            stream.read_exact(&mut hello).await.map_err(broken)?;
            let id =
                std::str::from_utf8(&hello[8..40]).ok().filter(|_| hello.starts_with(HELLO)).ok_or(Error::NotFound)?;
            let key = key_of(id).ok_or(Error::NotFound)?;
            let mut theirs = [0; 16];
            theirs.copy_from_slice(&hello[40..]);
            let mine: [u8; 16] = random()?;
            stream.write_all(&mine).await.map_err(broken)?;
            let session = Self {
                seal: session_key("dw answer", &key, &theirs, &mine)?,
                open: session_key("dw ask", &key, &theirs, &mine)?,
                stream,
                sent: 0,
                received: 0,
            };
            Ok((session, id.to_owned()))
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    async fn write(&mut self, kind: u8, data: &[u8]) -> Result<(), Error> {
        let mut plain = Vec::with_capacity(data.len() + 17);
        plain.push(kind);
        plain.extend_from_slice(data);
        let sealed = self.seal.encrypt(&nonce(self.sent), plain.as_slice()).map_err(broken)?;
        self.sent += 1;
        let mut frame = Vec::with_capacity(sealed.len() + 4);
        frame.extend_from_slice(&(sealed.len() as u32).to_le_bytes());
        frame.extend_from_slice(&sealed);
        tokio::time::timeout(IDLE, self.stream.write_all(&frame)).await.map_err(|_| Error::Timeout)?.map_err(broken)
    }

    async fn read(&mut self) -> Result<(u8, Bytes), Error> {
        tokio::time::timeout(IDLE, async {
            let mut len = [0; 4];
            self.stream.read_exact(&mut len).await.map_err(broken)?;
            let len = u32::from_le_bytes(len) as usize;
            if !(17..=MAX_FRAME).contains(&len) {
                return Err(broken(""));
            }
            let mut sealed = vec![0; len];
            self.stream.read_exact(&mut sealed).await.map_err(broken)?;
            let plain = self.open.decrypt(&nonce(self.received), sealed.as_slice()).map_err(broken)?;
            self.received += 1;
            let plain = Bytes::from(plain);
            Ok((plain[0], plain.slice(1..)))
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    async fn say(&mut self, message: &impl Serialize) -> Result<(), Error> {
        let json = serde_json::to_vec(message).map_err(std::io::Error::other)?;
        self.write(JSON, &json).await
    }

    /// The other side's answer; its refusal is an error here.
    async fn answer(&mut self) -> Result<Answer, Error> {
        let (kind, data) = self.read().await?;
        if kind != JSON {
            return Err(broken(""));
        }
        refusal(serde_json::from_slice(&data).map_err(broken)?)
    }

    /// The next piece of data, `None` at its proper end.
    async fn piece(&mut self) -> Result<Option<Bytes>, Error> {
        match self.read().await? {
            (DATA, data) => Ok(Some(data)),
            (END, _) => Ok(None),
            (_, json) => {
                refusal(serde_json::from_slice(&json).map_err(broken)?)?;
                Err(broken(""))
            }
        }
    }
}

fn refusal(answer: Answer) -> Result<Answer, Error> {
    match answer {
        Answer::No { why, again: true } => Err(Error::Network(why)),
        Answer::No { why, again: false } => Err(Error::Unsupported(why)),
        ok => Ok(ok),
    }
}

/// The code shown on one computer while it waits for another.
pub(crate) struct Pairing {
    code: String,
    key: [u8; 32],
    until: Instant,
    guesses: AtomicUsize,
}

/// Makes guessing a recorded pairing slow, on top of the code's 60 bits.
fn key_from_code(code: &str) -> [u8; 32] {
    let mut key: [u8; 32] = Sha256::digest([b"downweave pairing ", code.as_bytes()].concat()).into();
    for _ in 0..100_000 {
        key = Sha256::digest(key).into();
    }
    key
}

/// What the user typed, without the dashes and in capitals.
fn clean_code(typed: &str) -> Option<String> {
    let code: String = typed.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    (code.len() == 12 && code.bytes().all(|b| ALPHABET.contains(&b))).then_some(code)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut key = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (i, b) in key.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

/// This computer's name, to recognise it by on the other one.
pub fn computer_name() -> String {
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default();
    clean_name(&name)
}

fn clean_name(name: &str) -> String {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    if name.is_empty() { "My computer".into() } else { name }
}

/// What the listener was started with, and how it went.
#[derive(Default)]
pub(crate) struct PeerRuntime {
    applied: Option<u16>,
    stop: Option<CancellationToken>,
    pub state: PeerState,
    pairing: Option<Arc<Pairing>>,
}

impl Inner {
    /// Starts or stops listening for paired computers, as the settings say.
    pub(crate) fn apply_peer_config(self: &Arc<Self>, config: &Config) {
        let wanted = config.peer_sharing.then_some(config.peer_port);
        let mut peers = self.peers.lock_ok();
        if peers.applied == wanted && !matches!(peers.state, PeerState::Failed(_)) {
            return;
        }
        if let Some(stop) = peers.stop.take() {
            stop.cancel();
        }
        peers.applied = wanted;
        peers.pairing = None;
        let Some(port) = wanted else {
            peers.state = PeerState::Off;
            return;
        };
        let bound = std::net::TcpListener::bind((HERE, port)).and_then(|tcp| {
            tcp.set_nonblocking(true)?;
            let _guard = self.runtime().enter();
            let tcp = TcpListener::from_std(tcp)?;
            // Finding each other is a convenience: without it an address can be typed.
            let udp = std::net::UdpSocket::bind((HERE, port))
                .and_then(|s| s.set_nonblocking(true).and_then(|()| UdpSocket::from_std(s)));
            Ok((tcp, udp.ok()))
        });
        match bound {
            Ok((tcp, udp)) => {
                let stop = self.stop_token();
                self.runtime().spawn(listen(tcp, Arc::downgrade(self), stop.clone()));
                if let Some(udp) = udp {
                    self.runtime().spawn(answer_searches(udp, Arc::downgrade(self), stop.clone()));
                }
                peers.stop = Some(stop);
                peers.state = PeerState::Listening(port);
            }
            Err(e) => peers.state = PeerState::Failed(format!("port {port}: {e}")),
        }
    }
}

async fn listen(listener: TcpListener, inner: Weak<Inner>, stop: CancellationToken) {
    let slots = Arc::new(tokio::sync::Semaphore::new(96));
    loop {
        let accepted = tokio::select! {
            () = stop.cancelled() => return,
            a = listener.accept() => a,
        };
        let Ok((stream, from)) = accepted else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if !is_private(from.ip()) {
            continue;
        }
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else { continue };
        let _ = stream.set_nodelay(true);
        let (inner, stop) = (inner.clone(), stop.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                _ = serve(stream, from, inner) => {}
            }
            drop(slot);
        });
    }
}

/// Answers "where is computer X?" on the local network, and "who is waiting
/// to be paired?" only while a code is on the screen.
async fn answer_searches(socket: UdpSocket, inner: Weak<Inner>, stop: CancellationToken) {
    let mut buf = [0; 128];
    loop {
        let got = tokio::select! {
            () = stop.cancelled() => return,
            r = socket.recv_from(&mut buf) => r,
        };
        let Ok((len, from)) = got else {
            // Windows reports an earlier answer nobody took this way.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Some(wanted) = buf[..len].strip_prefix(FIND).and_then(|id| std::str::from_utf8(id).ok()) else { continue };
        let Some(engine) = inner.upgrade().map(Engine::from_inner) else { return };
        if !is_private(from.ip()) {
            continue;
        }
        let config = engine.config();
        if wanted == config.device_id || (wanted == NOBODY && engine.pairing().is_some()) {
            let _ = socket.send_to([FIND, config.device_id.as_bytes()].concat().as_slice(), from).await;
        }
    }
}

/// Asks the local network for a computer; `None` finds one that shows a code.
async fn search(id: Option<&str>, port: u16) -> Option<SocketAddr> {
    let ask = [FIND, id.unwrap_or(NOBODY).as_bytes()].concat();
    let searches = crate::serve::home_addresses().into_iter().map(|adapter| {
        let ask = ask.clone();
        let wanted = id.map(str::to_owned);
        Box::pin(async move {
            let socket = UdpSocket::bind((adapter.address, 0)).await.ok()?;
            socket.set_broadcast(true).ok()?;
            let mut buf = [0; 128];
            for _ in 0..3 {
                let _ = socket.send_to(&ask, (Ipv4Addr::BROADCAST, port)).await;
                // Most home networks have 254 addresses; their own broadcast gets
                // through where the general one is dropped.
                if let IpAddr::V4(ip) = adapter.address {
                    let [a, b, c, _] = ip.octets();
                    let _ = socket.send_to(&ask, (Ipv4Addr::new(a, b, c, 255), port)).await;
                }
                let deadline = Instant::now() + Duration::from_millis(500);
                while let Ok(Ok((len, from))) =
                    tokio::time::timeout(deadline.saturating_duration_since(Instant::now()), socket.recv_from(&mut buf))
                        .await
                {
                    let found = buf[..len].strip_prefix(FIND).and_then(|id| std::str::from_utf8(id).ok());
                    if found.is_some_and(|f| wanted.as_deref().is_none_or(|w| w == f)) && is_private(from.ip()) {
                        return Some(SocketAddr::new(from.ip(), port));
                    }
                }
            }
            None
        })
    });
    let mut searches: futures_util::stream::FuturesUnordered<_> = searches.collect();
    while let Some(found) = searches.next().await {
        if found.is_some() {
            return found;
        }
    }
    None
}

/// `192.168.1.20`, `192.168.1.20:17855` or a computer's name.
async fn resolve(typed: &str, port: u16) -> Result<SocketAddr, Error> {
    let typed = typed.trim();
    let full = if typed.contains(':') { typed.to_owned() } else { format!("{typed}:{port}") };
    let unknown = || Error::Network(format!("“{typed}” was not found on this network"));
    let found = tokio::time::timeout(PATIENCE, tokio::net::lookup_host(full)).await.map_err(|_| unknown())?;
    found.map_err(|_| unknown())?.find(|a| a.is_ipv4() && is_private(a.ip())).ok_or_else(unknown)
}

async fn serve(stream: TcpStream, from: SocketAddr, inner: Weak<Inner>) -> Result<(), Error> {
    let engine = inner.upgrade().map(Engine::from_inner).ok_or(Error::Cancelled)?;
    let config = engine.config();
    let pairing = engine.pairing();
    let (mut session, id) = Session::accept(stream, |id| match id {
        NOBODY => pairing.as_ref().map(|p| p.key),
        id => config.peers.iter().find(|p| util::secrets_equal(&p.id, id)).and_then(|p| unhex(&p.token)),
    })
    .await?;
    let first = session.read().await;
    let ask = match first {
        Ok((JSON, json)) => serde_json::from_slice::<Ask>(&json).map_err(broken)?,
        other => {
            // Its key didn't fit: a wrong code.
            if let Some(pairing) = pairing.filter(|_| id == NOBODY && other.is_err())
                && pairing.guesses.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_GUESSES
            {
                engine.stop_pairing();
            }
            return Err(broken(""));
        }
    };
    let result = match (id == NOBODY, ask) {
        (true, Ask::Pair { id, name, port }) => {
            let token = hex(&random::<32>()?);
            let me = (config.device_id.clone(), config.device_name());
            let peer = Peer {
                id,
                name: clean_name(&name),
                address: SocketAddr::new(from.ip(), port).to_string(),
                token: token.clone(),
            };
            engine.stop_pairing(); // one code, one computer
            engine.keep_peer(peer)?;
            return session.say(&Answer::Paired { id: me.0, name: me.1, token }).await;
        }
        (true, _) | (false, Ask::Pair { .. }) => return Err(Error::NotFound),
        (false, Ask::Hello) => session.say(&Answer::Ok).await,
        (false, Ask::Fetch { url, headers, start, end, total, etag }) => {
            engine.lend_internet(&mut session, &url, &headers, (start, end, total), etag).await
        }
        (false, Ask::Take { name, size, url }) => engine.take_file(&mut session, &name, size, url).await,
        (false, Ask::Read { name, size, start, end }) => {
            engine.lend_file(&mut session, &name, size, Some((start, end))).await
        }
        (false, Ask::Sums { name, size }) => engine.lend_file(&mut session, &name, size, None).await,
    };
    if let Err(e) = &result {
        // Best effort: when the connection itself broke, nobody hears it.
        let _ = session.say(&Answer::No { why: e.to_string(), again: e.is_retryable() }).await;
    }
    result
}

impl Engine {
    pub fn peer_state(&self) -> PeerState {
        self.inner.peers.lock_ok().state.clone()
    }

    fn pairing(&self) -> Option<Arc<Pairing>> {
        self.inner.peers.lock_ok().pairing.clone().filter(|p| p.until > Instant::now())
    }

    /// Shows this computer to others for ten minutes; returns the code to
    /// type there. Sharing must be on.
    pub fn start_pairing(&self) -> Result<String, Error> {
        match self.peer_state() {
            PeerState::Listening(_) => {}
            PeerState::Off => return Err(Error::Unsupported("Sharing between computers is switched off.".into())),
            PeerState::Failed(why) => return Err(Error::Io(why)),
        }
        let code: String = random::<12>()?.iter().map(|b| char::from(ALPHABET[usize::from(b % 32)])).collect();
        let pairing = Pairing {
            key: key_from_code(&code),
            until: Instant::now() + CODE_VALID,
            guesses: AtomicUsize::new(0),
            code,
        };
        let shown = pairing.code.as_bytes().chunks(4).map(String::from_utf8_lossy).collect::<Vec<_>>().join("-");
        self.inner.peers.lock_ok().pairing = Some(Arc::new(pairing));
        Ok(shown)
    }

    /// Whether the code from [`Self::start_pairing`] still works.
    pub fn is_pairing(&self) -> bool {
        self.pairing().is_some()
    }

    pub fn stop_pairing(&self) {
        self.inner.peers.lock_ok().pairing = None;
    }

    /// Connects to the computer that shows `code`. It is looked for on the
    /// network unless its address was typed. Returns its name.
    pub async fn pair_with(&self, code: &str, address: Option<&str>) -> Result<String, Error> {
        let code = clean_code(code)
            .ok_or_else(|| Error::Unsupported("The code has 12 letters and digits, like ABCD-EFGH-JKLM.".into()))?;
        let config = self.config();
        let address = match address.map(str::trim).filter(|a| !a.is_empty()) {
            Some(typed) => resolve(typed, config.peer_port).await?,
            None => search(None, config.peer_port).await.ok_or_else(|| {
                Error::Network(
                    "No computer that shows a code was found on this network. Type its address instead, which is shown under the code."
                        .into(),
                )
            })?,
        };
        let key = tokio::task::spawn_blocking(move || key_from_code(&code)).await.map_err(std::io::Error::other)?;
        let mut session = Session::connect(address, NOBODY, &key).await.map_err(|e| match e {
            Error::Unsupported(_) => {
                Error::Unsupported("The other computer shows no code any more. Make a new one there.".into())
            }
            e => e,
        })?;
        let ask = Ask::Pair { id: config.device_id.clone(), name: config.device_name(), port: config.peer_port };
        session.say(&ask).await?;
        let wrong = |_| Error::Unsupported("The code doesn't match. Check it and try again.".into());
        let Answer::Paired { id, name, token } = session.answer().await.map_err(wrong)? else {
            return Err(broken(""));
        };
        let name = clean_name(&name);
        self.keep_peer(Peer { id, name: name.clone(), address: address.to_string(), token })?;
        Ok(name)
    }

    /// Adds a paired computer, or replaces what is known about it.
    fn keep_peer(&self, peer: Peer) -> Result<(), Error> {
        if peer.id.len() != 32
            || !peer.id.bytes().all(|b| b.is_ascii_hexdigit())
            || peer.id == NOBODY
            || unhex(&peer.token).is_none()
        {
            return Err(broken(""));
        }
        let before = self.config();
        if peer.id == before.device_id {
            return Err(Error::Unsupported("That is this computer. Type the code on the other one.".into()));
        }
        let mut after = before.clone();
        after.peers.retain(|p| p.id != peer.id);
        after.peers.push(peer);
        self.update_config_changes(&before, after)
    }

    /// Forgets a paired computer; it can't connect any more.
    pub fn forget_peer(&self, id: &str) -> Result<(), Error> {
        let before = self.config();
        let mut after = before.clone();
        after.peers.retain(|p| p.id != id);
        self.update_config_changes(&before, after)
    }

    /// Finds out whether a paired computer answers right now.
    pub async fn reach_peer(&self, id: &str) -> Result<(), Error> {
        PeerLink::find(self, id).await.map(|_| ())
    }

    /// Sends a finished file to a paired computer's download folder.
    pub async fn send_to_peer(&self, peer: &str, path: &Path, url: &str, progress: Arc<Progress>) -> Result<(), Error> {
        let link = PeerLink::find(self, peer).await?;
        let mut file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        progress.start(size);
        progress.set_note(&name);
        let mut session = link.ask(&Ask::Take { name, size, url: url.to_owned() }).await?;
        let mut left = size;
        while left > 0 {
            progress.check()?;
            let want = left.min(PIECE as u64) as usize;
            let (back, block) = read_block(file, want).await?;
            file = back;
            if let Err(e) = session.write(DATA, &block).await {
                // It may have said why (a full drive) before it hung up.
                return Err(session.answer().await.err().unwrap_or(e));
            }
            progress.add(want as u64);
            left -= want as u64;
        }
        session.write(END, &[]).await?;
        session.answer().await.map(|_| ())
    }

    /// Sends a copy of a download that just finished, as its options say, and
    /// notes on the download how that went.
    pub(crate) async fn send_copy(self, id: DownloadId) {
        // Rules may still be renaming or moving it.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Some(view) = self.download(id) else { return };
        let Some(peer) = view.options.helper.clone() else { return };
        let name = self.config().peers.iter().find(|p| p.id == peer).map_or_else(String::new, |p| p.name.clone());
        let note = match self.send_to_peer(&peer, &view.path, &view.url, Arc::default()).await {
            Ok(()) => format!("A copy was sent to {name}."),
            Err(e) => format!("The copy for {name} could not be sent: {e}"),
        };
        self.inner.note(id, &note);
    }

    /// Fetches bytes from the internet for a paired computer.
    async fn lend_internet(
        &self,
        session: &mut Session,
        url: &str,
        headers: &[(String, String)],
        (start, end, total): (u64, u64, u64),
        etag: Option<String>,
    ) -> Result<(), Error> {
        let url = Url::parse(url).map_err(|e| Error::InvalidUrl(e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") || start >= end || end > total {
            return Err(Error::Unsupported("Only web links can be fetched for another computer.".into()));
        }
        if self.inner.cap_reached() {
            return Err(Error::Unsupported("The monthly data cap of the other computer is used up.".into()));
        }
        if !cfg!(test) && leads_home(&url).await {
            return Err(Error::Unsupported("The link leads into the home network, not to the internet.".into()));
        }
        let client = self.inner.http_client();
        let headers = crate::task::build_headers(headers);
        let mut request = client.get(url).headers(headers).header(header::RANGE, format!("bytes={start}-{}", end - 1));
        if let Some(etag) = &etag {
            request = request.header(header::IF_RANGE, etag);
        }
        let patience = Duration::from_secs(self.config().read_timeout_secs);
        let response = tokio::time::timeout(patience, request.send()).await.map_err(|_| Error::Timeout)??;
        crate::ranged::check_range(&response, start, Some(total), etag.is_some())?;
        session.say(&Answer::Ok).await?;
        let mut body = response.bytes_stream();
        let mut left = end - start;
        while left > 0 {
            let piece = tokio::time::timeout(patience, body.next()).await.map_err(|_| Error::Timeout)?;
            let piece = piece.ok_or_else(|| Error::Network("connection closed early".into()))??;
            for piece in piece.chunks(PIECE) {
                let piece = &piece[..piece.len().min(left as usize)];
                self.inner.account(piece.len()).await;
                session.write(DATA, piece).await?;
                left -= piece.len() as u64;
            }
        }
        session.write(END, &[]).await
    }

    /// Receives a file into the download folder.
    async fn take_file(&self, session: &mut Session, name: &str, size: u64, url: String) -> Result<(), Error> {
        let config = self.config();
        let folder = self.folder_for(name);
        std::fs::create_dir_all(&folder)?;
        if let Some(free) = util::free_space(&folder)
            && free < size.saturating_add(8 << 20)
        {
            return Err(Error::DiskFull { needed: util::format_bytes(size), available: util::format_bytes(free) });
        }
        let path = free_name(&folder, name);
        let part = crate::control::part_path(&path);
        let file = Arc::new(fsio::open_partial(&part, true)?);
        let result: Result<(), Error> = async {
            session.say(&Answer::Ok).await?;
            let mut at = 0;
            while let Some(piece) = session.piece().await? {
                let len = piece.len() as u64;
                if at + len > size {
                    return Err(broken(""));
                }
                fsio::write_at(&file, at, piece.to_vec()).await?;
                at += len;
            }
            if at != size {
                return Err(broken(""));
            }
            let flushed = Arc::clone(&file);
            tokio::task::spawn_blocking(move || flushed.sync_all()).await.map_err(std::io::Error::other)??;
            Ok(())
        }
        .await;
        drop(file);
        if let Err(e) = result.and_then(|()| Ok(fsio::rename_noreplace(&part, &path)?)) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        if config.mark_from_internet {
            fsio::mark_from_internet(&path);
        }
        self.inner.add_finished(path, url, size);
        session.say(&Answer::Ok).await
    }

    /// Reads a downloaded file for a paired computer: its bytes, or with no
    /// `range` the checksums of its parts.
    async fn lend_file(
        &self,
        session: &mut Session,
        name: &str,
        size: u64,
        range: Option<(u64, u64)>,
    ) -> Result<(), Error> {
        let path = self
            .downloaded_file(name, size)
            .ok_or_else(|| Error::Unsupported("The other computer doesn't have this file.".into()))?;
        let mut file = std::fs::File::open(path)?;
        let (mut at, end) = range.unwrap_or((0, size));
        if at > end || end > size {
            return Err(Error::Unsupported("That part of the file doesn't exist.".into()));
        }
        session.say(&Answer::Ok).await?;
        file.seek(SeekFrom::Start(at))?;
        let step = if range.is_some() { PIECE as u64 } else { PART };
        while at < end {
            let want = (end - at).min(step) as usize;
            let (back, block) = read_block(file, want).await?;
            file = back;
            match range {
                Some(_) => session.write(DATA, &block).await?,
                None => session.write(DATA, &Sha256::digest(&block)).await?,
            }
            at += want as u64;
        }
        session.write(END, &[]).await
    }

    /// A finished download of exactly this name and size that is still there.
    fn downloaded_file(&self, name: &str, size: u64) -> Option<PathBuf> {
        let listed = self
            .inner
            .lock()
            .items
            .iter()
            .filter(|i| i.rec.status == Status::Completed)
            .map(|i| i.rec.path.clone())
            .collect::<Vec<_>>();
        let logged = self.history().into_iter().filter(|h| h.status == Status::Completed).map(|h| h.path);
        listed
            .into_iter()
            .chain(logged)
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
            .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == size))
    }
}

async fn read_block(mut file: std::fs::File, len: usize) -> Result<(std::fs::File, Vec<u8>), Error> {
    tokio::task::spawn_blocking(move || {
        let mut block = vec![0; len];
        file.read_exact(&mut block)?;
        Ok((file, block))
    })
    .await
    .map_err(std::io::Error::other)?
}

/// Whether a link points at this computer or another device at home. A name
/// that can't be looked up here may still work through a proxy.
async fn leads_home(url: &Url) -> bool {
    let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else { return true };
    let host = host.trim_start_matches('[').trim_end_matches(']').to_owned();
    match tokio::net::lookup_host((host, port)).await {
        Ok(mut found) => found.any(|a| is_private(a.ip()) || a.ip().is_unspecified()),
        Err(_) => false,
    }
}

/// A paired computer that answered, ready to be asked.
#[derive(Clone)]
pub(crate) struct PeerLink {
    pub name: String,
    id: String,
    key: [u8; 32],
    address: SocketAddr,
}

impl PeerLink {
    /// Looks where it was last, then asks the network.
    pub async fn find(engine: &Engine, id: &str) -> Result<Self, Error> {
        let config = engine.config();
        if !config.peer_sharing {
            return Err(Error::Unsupported("Sharing between computers is switched off.".into()));
        }
        let peer = config
            .peers
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| Error::Unsupported("That computer is not paired any more.".into()))?;
        let key = unhex(&peer.token).ok_or_else(|| Error::Unsupported("Pair the computers again.".into()))?;
        let mut link = Self {
            name: peer.name.clone(),
            id: config.device_id.clone(),
            key,
            address: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        };
        if let Ok(address) = peer.address.parse() {
            link.address = address;
            if let Ok(Ok(())) = tokio::time::timeout(Duration::from_secs(3), link.hello()).await {
                return Ok(link);
            }
        }
        let port = peer.address.parse::<SocketAddr>().map_or(config.peer_port, |a| a.port());
        let away = || {
            Error::Network(format!(
                "“{}” doesn't answer. Check that it is on, in the same network, and that Downweave runs there with sharing switched on.",
                peer.name
            ))
        };
        link.address = search(Some(id), port).await.ok_or_else(away)?;
        link.hello().await?;
        // Where it is now, for next time.
        let mut after = config.clone();
        if let Some(p) = after.peers.iter_mut().find(|p| p.id == id) {
            p.address = link.address.to_string();
        }
        engine.update_config_changes(&config, after)?;
        Ok(link)
    }

    async fn hello(&self) -> Result<(), Error> {
        self.ask(&Ask::Hello).await.map(|_| ())
    }

    async fn ask(&self, ask: &Ask) -> Result<Session, Error> {
        let mut session = Session::connect(self.address, &self.id, &self.key).await?;
        session.say(ask).await?;
        session.answer().await?;
        Ok(session)
    }

    async fn stream(&self, ask: &Ask) -> Result<ByteStream, Error> {
        let session = self.ask(ask).await?;
        Ok(Box::pin(futures_util::stream::try_unfold(session, |mut session| async move {
            Ok(session.piece().await?.map(|piece| (piece, session)))
        })))
    }

    /// Bytes from the internet, fetched by the other computer.
    pub async fn fetch(
        &self,
        url: &Url,
        headers: &header::HeaderMap,
        (start, end, total): (u64, u64, u64),
        etag: Option<String>,
    ) -> Result<ByteStream, Error> {
        let headers = headers
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        self.stream(&Ask::Fetch { url: url.to_string(), headers, start, end, total, etag }).await
    }

    /// Bytes of the other computer's copy of a file.
    pub async fn read(&self, name: &str, size: u64, start: u64, end: u64) -> Result<Bytes, Error> {
        let mut stream = self.stream(&Ask::Read { name: name.to_owned(), size, start, end }).await?;
        let mut all = bytes::BytesMut::with_capacity((end - start) as usize);
        while let Some(piece) = stream.next().await {
            all.extend_from_slice(&piece?);
        }
        if all.len() as u64 == end - start { Ok(all.freeze()) } else { Err(broken("")) }
    }

    /// The checksum of every [`PART`] of the other computer's copy.
    pub async fn sums(&self, name: &str, size: u64) -> Result<ByteStream, Error> {
        self.stream(&Ask::Sums { name: name.to_owned(), size }).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::*;
    use crate::{Checksum, DownloadOptions, EngineOptions, NewDownload};

    fn data(len: usize) -> Vec<u8> {
        let mut x = 88_172_645_463_325_252u64;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// A web server that sends each connection `speed` bytes a second and
    /// counts what it sent to requests with the user agent `helper`.
    async fn website(data: Arc<Vec<u8>>, speed: usize, helped: Arc<AtomicU64>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let (data, helped) = (Arc::clone(&data), Arc::clone(&helped));
                tokio::spawn(async move {
                    let request = crate::api::read_request(&mut sock).await?;
                    let range = request.header("range")?.strip_prefix("bytes=")?.split_once('-')?;
                    let start: usize = range.0.parse().ok()?;
                    let end: usize = range.1.parse::<usize>().ok()? + 1;
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {start}-{}/{}\r\ncontent-length: {}\r\netag: \"one\"\r\nconnection: close\r\n\r\n",
                        end - 1,
                        data.len(),
                        end - start
                    );
                    sock.write_all(head.as_bytes()).await.ok()?;
                    let helper = request.header("user-agent") == Some("helper");
                    for piece in data[start..end].chunks((speed / 20).max(1)) {
                        sock.write_all(piece).await.ok()?;
                        if helper {
                            helped.fetch_add(piece.len() as u64, Ordering::Relaxed);
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    Some(())
                });
            }
        });
        format!("http://{address}/files/film.bin")
    }

    fn computer(name: &str) -> (Engine, PathBuf, u16) {
        let dir = std::env::temp_dir().join(format!("downweave-pair-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let config = Config {
            download_dir: dir.clone(),
            auto_categorize: false,
            peer_sharing: true,
            peer_port: port,
            user_agent: name.into(),
            connections: 4,
            ..Config::default()
        };
        let engine = Engine::start(EngineOptions::in_memory().with_config(config)).unwrap();
        engine.inner.apply_peer_config(&engine.config());
        assert_eq!(engine.peer_state(), PeerState::Listening(port));
        (engine, dir, port)
    }

    async fn paired(a: &str, b: &str) -> (Engine, PathBuf, Engine, PathBuf) {
        let (one, one_dir, _) = computer(a);
        let (two, two_dir, port) = computer(b);
        let code = two.start_pairing().unwrap();
        one.pair_with(&code.to_lowercase(), Some(&format!("127.0.0.1:{port}"))).await.unwrap();
        (one, one_dir, two, two_dir)
    }

    async fn finished(engine: &Engine, id: DownloadId) {
        for _ in 0..600 {
            let view = engine.download(id).unwrap();
            match view.status {
                Status::Completed => return,
                Status::Failed => panic!("{:?}", view.error),
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
        panic!("it took too long");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_other_computer_fetches_part_of_it_and_gets_a_copy() {
        let (one, one_dir, two, two_dir) = paired("asker", "helper").await;
        let file = Arc::new(data(12 << 20));
        let helped = Arc::new(AtomicU64::new(0));
        let url = website(Arc::clone(&file), 1 << 20, Arc::clone(&helped)).await;
        let options =
            DownloadOptions { helper: Some(one.config().peers[0].id.clone()), helper_copy: true, ..Default::default() };
        let id = one.add(NewDownload { url, options, ..Default::default() }).unwrap();
        finished(&one, id).await;
        assert!(std::fs::read(one_dir.join("film.bin")).unwrap() == *file);
        assert!(helped.load(Ordering::Relaxed) > 2 << 20, "the helper took a real share: {helped:?}");
        let copy = two_dir.join("film.bin");
        for _ in 0..200 {
            if copy.exists() && !one.download(id).unwrap().notices.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(std::fs::read(&copy).unwrap() == *file);
        assert_eq!(two.snapshot().downloads.len(), 1, "it shows in the list there");
        assert!(one.download(id).unwrap().notices.iter().any(|n| n.contains("copy was sent")));

        // Its copy can be read, by exact name and size, in parts.
        let link = PeerLink::find(&one, &one.config().peers[0].id).await.unwrap();
        assert!(link.read("film.bin", file.len() as u64, 100, 5000).await.unwrap()[..] == file[100..5000]);
        assert!(link.read("film.bin", 5, 0, 5).await.is_err());
        assert!(link.read("../film.bin", file.len() as u64, 0, 5).await.is_err());
        let mut sums = link.sums("film.bin", file.len() as u64).await.unwrap();
        assert!(sums.next().await.unwrap().unwrap()[..] == Sha256::digest(&file[..PART as usize])[..]);
        for dir in [one_dir, two_dir] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_helper_that_is_away_or_leaves_does_not_stop_the_download() {
        let (one, one_dir, two, two_dir) = paired("asker2", "leaver").await;
        let file = Arc::new(data(8 << 20));
        let url = website(Arc::clone(&file), 1 << 20, Arc::default()).await;
        let hex: String = Sha256::digest(&*file).iter().map(|b| format!("{b:02x}")).collect();
        let options = DownloadOptions {
            helper: Some(one.config().peers[0].id.clone()),
            checksum: Some(format!("sha256:{hex}").parse::<Checksum>().unwrap()),
            ..Default::default()
        };
        let id = one.add(NewDownload { url: url.clone(), options: options.clone(), ..Default::default() }).unwrap();
        while one.download(id).unwrap().downloaded < 1 << 20 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        two.shutdown().await;
        finished(&one, id).await;
        // Not there from the start.
        let again = DownloadOptions { file_name: Some("again.bin".into()), ..options };
        let id = one.add(NewDownload { url, options: again, ..Default::default() }).unwrap();
        finished(&one, id).await;
        assert!(one.download(id).unwrap().notices.iter().any(|n| n.contains("without")));
        for dir in [one_dir, two_dir] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn strangers_wrong_codes_and_forgotten_computers_are_refused() {
        let (one, one_dir, _) = computer("stranger");
        let (two, two_dir, port) = computer("owner");
        let address = format!("127.0.0.1:{port}");
        assert!(one.pair_with("ABCD-EFGH-JKLM", Some(&address)).await.is_err(), "no code is shown");
        let code = two.start_pairing().unwrap();
        assert!(one.pair_with("ABCD-EFGH-JKLM", Some(&address)).await.unwrap_err().to_string().contains("match"));
        assert!(one.pair_with("too short", Some(&address)).await.is_err());
        assert!(two.config().peers.is_empty());
        for _ in 1..MAX_GUESSES {
            let _ = one.pair_with("ABCD-EFGH-JKLM", Some(&address)).await;
        }
        for _ in 0..40 {
            if !two.is_pairing() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(one.pair_with(&code, Some(&address)).await.is_err(), "too many tries end the code");
        let code = two.start_pairing().unwrap();
        one.pair_with(&code, Some(&address)).await.unwrap();
        assert!(!two.is_pairing(), "a code works once");
        let id = one.config().peers[0].id.clone();
        one.reach_peer(&id).await.unwrap();
        // The key is never part of what is shared, and a wrong one is no use.
        assert!(!crate::shareable_settings(&one.config()).unwrap().contains(&one.config().peers[0].token));
        let mut forged = one.config();
        forged.peers[0].token = "ab".repeat(32);
        one.update_config(forged).unwrap();
        assert!(one.reach_peer(&id).await.is_err());
        two.forget_peer(&one.config().device_id).unwrap();
        assert!(two.config().peers.is_empty());
        assert!(one.reach_peer(&id).await.is_err());
        for dir in [one_dir, two_dir] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[tokio::test]
    async fn links_into_the_home_network_are_noticed() {
        for (url, home) in [
            ("http://127.0.0.1/x", true),
            ("http://localhost:8080/x", true),
            ("http://192.168.1.1/admin", true),
            ("http://[::1]/x", true),
            ("http://93.184.216.34/x", false),
        ] {
            assert_eq!(leads_home(&Url::parse(url).unwrap()).await, home, "{url}");
        }
    }

    #[test]
    fn codes_are_read_the_way_people_type_them() {
        assert_eq!(clean_code(" abcd efgh-jklm "), Some("ABCDEFGHJKLM".into()));
        assert_eq!(clean_code("ABCD-EFGH-JKL"), None);
        assert_eq!(clean_code("ABCD-EFGH-JKL0"), None);
    }
}
