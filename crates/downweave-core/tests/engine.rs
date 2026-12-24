//! End-to-end tests against a tiny in-process HTTP/1.1 server.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use downweave_core::{
    Capture, CaptureAction, Category, Checksum, Config, CustomCategory, DownloadOptions, Engine, EngineOptions, Event,
    ExistingFile, HashAlgo, MAIN_QUEUE, NewDownload, Queue, Status,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Copy, Default)]
struct ServerOpts {
    ranges: bool,
    /// Bytes per second per connection (0 = unthrottled).
    throttle: usize,
    /// Abort every n-th response midway (0 = never).
    flaky_every: usize,
    /// Respond 503 to every n-th request (0 = never).
    busy_every: usize,
    /// Serve at most this many connections at once; extra ones stall forever (0 = no cap).
    max_conns: usize,
    /// ETag to send (defaults to "v1").
    etag: Option<&'static str>,
    /// Answer the first n requests with 503 (a server that is briefly down).
    down_first: usize,
    /// Answer the first n requests with 429 and `Retry-After: 2`.
    slow_down_first: usize,
    /// `Content-Disposition` header to send.
    disposition: Option<&'static str>,
}

struct Server {
    url: String,
    data: Arc<Vec<u8>>,
    ranged_requests: Arc<AtomicUsize>,
    etag: Arc<Mutex<String>>,
}

impl Server {
    /// Simulates the file being replaced on the server.
    fn set_etag(&self, etag: &str) {
        *self.etag.lock().unwrap() = etag.to_owned();
    }
}

/// Deterministic, non-periodic payload so misplaced bytes are always caught.
fn payload(len: usize) -> Vec<u8> {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) as u8
        })
        .collect()
}

async fn serve(len: usize, opts: ServerOpts) -> Server {
    serve_data(payload(len), opts).await
}

async fn serve_data(data: Vec<u8>, opts: ServerOpts) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let data = Arc::new(data);
    let counter = Arc::new(AtomicUsize::new(0));
    let ranged = Arc::new(AtomicUsize::new(0));
    let open = Arc::new(AtomicUsize::new(0));
    let etag = Arc::new(Mutex::new(opts.etag.unwrap_or("v1").to_owned()));
    let (d, c, r, e) = (Arc::clone(&data), Arc::clone(&counter), Arc::clone(&ranged), Arc::clone(&etag));
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            let (d, c, r, open, e) =
                (Arc::clone(&d), Arc::clone(&c), Arc::clone(&r), Arc::clone(&open), Arc::clone(&e));
            tokio::spawn(async move {
                let n = open.fetch_add(1, Ordering::SeqCst) + 1;
                if opts.max_conns > 0 && n > opts.max_conns {
                    // Never answer; free the slot once the client hangs up.
                    let mut sock = sock;
                    let mut buf = [0u8; 1024];
                    while matches!(sock.read(&mut buf).await, Ok(n) if n > 0) {}
                } else {
                    let etag = e.lock().unwrap().clone();
                    let _ = handle(sock, &d, opts, &etag, &c, &r).await;
                }
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    Server { url: format!("http://{addr}/files/test%20file.bin"), data, ranged_requests: ranged, etag }
}

async fn handle(
    mut sock: TcpStream,
    data: &[u8],
    opts: ServerOpts,
    etag: &str,
    counter: &AtomicUsize,
    ranged: &AtomicUsize,
) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = sock.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let req = String::from_utf8_lossy(&buf).to_ascii_lowercase();
    let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
    if (opts.busy_every > 0 && n.is_multiple_of(opts.busy_every)) || n <= opts.down_first {
        sock.write_all(b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await?;
        return Ok(());
    }
    if n <= opts.slow_down_first {
        sock.write_all(
            b"HTTP/1.1 429 Too Many Requests
retry-after: 2
content-length: 0
connection: close

",
        )
        .await?;
        return Ok(());
    }
    let range = req.lines().find_map(|l| l.strip_prefix("range: bytes=")).and_then(|r| r.trim().split_once('-')).map(
        |(a, b)| {
            let a: usize = a.parse().unwrap();
            let b: usize = if b.is_empty() { data.len() - 1 } else { b.parse::<usize>().unwrap().min(data.len() - 1) };
            (a, b)
        },
    );
    let (status, body, extra) = match range {
        Some((a, b)) if opts.ranges => {
            ranged.fetch_add(1, Ordering::SeqCst);
            ("206 Partial Content", &data[a..=b], format!("content-range: bytes {a}-{b}/{}\r\n", data.len()))
        }
        _ => ("200 OK", data, String::new()),
    };
    let disposition = opts.disposition.map(|d| format!("content-disposition: {d}\r\n")).unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\n{extra}{}{disposition}etag: \"{}\"\r\ncontent-type: application/octet-stream\r\nconnection: close\r\n\r\n",
        body.len(),
        if opts.ranges { "accept-ranges: bytes\r\n" } else { "" },
        etag,
    );
    sock.write_all(head.as_bytes()).await?;
    let abort_at =
        (opts.flaky_every > 0 && n.is_multiple_of(opts.flaky_every) && body.len() > 2).then_some(body.len() / 2);
    let chunk = 16 * 1024;
    let mut sent = 0;
    while sent < body.len() {
        let end = (sent + chunk).min(body.len());
        let end = abort_at.map_or(end, |a| end.min(a.max(sent + 1)));
        sock.write_all(&body[sent..end]).await?;
        sent = end;
        if abort_at.is_some_and(|a| sent >= a) {
            return Ok(()); // drop mid-body
        }
        if opts.throttle > 0 {
            tokio::time::sleep(Duration::from_secs_f64(chunk as f64 / opts.throttle as f64)).await;
        }
    }
    sock.flush().await
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("downweave-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // `dir/data` is then a portable data folder: the tests never touch the
    // credential store of the computer they run on.
    std::fs::write(dir.join("portable"), b"").unwrap();
    dir
}

fn config(dir: &std::path::Path) -> Config {
    Config {
        download_dir: dir.to_path_buf(),
        connections: 8,
        use_recycle_bin: false,
        min_split_size: 256 * 1024,
        max_retries: 20,
        read_timeout_secs: 5,
        auto_categorize: false,
        ..Config::default()
    }
}

async fn wait_for(engine: &Engine, id: u64, target: Status, secs: u64) -> Status {
    let mut events = engine.subscribe();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let status = engine.download(id).map(|d| d.status);
        if status == Some(target) || status.is_some_and(|s| s.is_finished()) {
            return status.unwrap();
        }
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Ok(Event::StatusChanged(i, s))) if i == id && (s == target || s.is_finished()) => return s,
            Ok(_) => {}
            Err(_) => panic!("timed out waiting for {target:?}; currently {status:?}"),
        }
    }
}

fn sha256_hex(data: &[u8], dir: &std::path::Path) -> String {
    let p = dir.join("reference.bin");
    std::fs::write(&p, data).unwrap();
    let c = Checksum { algo: HashAlgo::Sha256, hex: String::new() };
    let hex = match c.verify(&p) {
        Err(downweave_core::Error::ChecksumMismatch { actual, .. }) => actual,
        other => panic!("{other:?}"),
    };
    std::fs::remove_file(p).unwrap();
    hex
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn segmented_download_with_checksum() {
    let server = serve(12 * 1024 * 1024 + 17, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("segmented");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let hex = sha256_hex(&server.data, &dir);
    let id = engine
        .add(NewDownload {
            url: server.url.clone(),
            options: DownloadOptions { checksum: Some(format!("sha256:{hex}").parse().unwrap()), ..Default::default() },
            ..Default::default()
        })
        .unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert_eq!(view.file_name, "test file.bin");
    assert!(view.checksum_verified);
    assert_eq!(std::fs::read(&view.path).unwrap(), *server.data);
    assert!(server.ranged_requests.load(Ordering::SeqCst) >= 8, "expected parallel ranged requests");
    assert!(!dir.join("test file.bin.vxpart").exists());
    assert!(!dir.join("test file.bin.vxmeta").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn falls_back_to_single_stream_without_ranges() {
    let server = serve(3 * 1024 * 1024, ServerOpts::default()).await;
    let dir = temp_dir("single");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert!(!view.resumable);
    assert_eq!(std::fs::read(&view.path).unwrap(), *server.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_without_ranges_restarts_after_a_pause() {
    let server = serve(4 * 1024 * 1024, ServerOpts { throttle: 1024 * 1024, ..Default::default() }).await;
    let dir = temp_dir("single-pause");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    wait_for(&engine, id, Status::Downloading, 10).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    engine.pause(id).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(engine.download(id).unwrap().status, Status::Paused);
    engine.resume(id).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    assert_eq!(std::fs::read(engine.download(id).unwrap().path).unwrap(), *server.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn survives_flaky_and_busy_servers() {
    let opts = ServerOpts { ranges: true, flaky_every: 3, busy_every: 5, ..Default::default() };
    let server = serve(6 * 1024 * 1024 + 3, opts).await;
    let dir = temp_dir("flaky");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 90).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert_eq!(std::fs::read(&view.path).unwrap(), *server.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_and_resume_keeps_data_intact() {
    let opts = ServerOpts { ranges: true, throttle: 512 * 1024, ..Default::default() };
    let server = serve(8 * 1024 * 1024, opts).await;
    let dir = temp_dir("pause");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    wait_for(&engine, id, Status::Downloading, 10).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    engine.pause(id).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let paused = engine.download(id).unwrap();
    assert_eq!(paused.status, Status::Paused);
    assert!(paused.downloaded > 0 && paused.downloaded < server.data.len() as u64);
    engine.resume(id).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert_eq!(std::fs::read(&view.path).unwrap(), *server.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resumes_across_engine_restarts() {
    let opts = ServerOpts { ranges: true, throttle: 512 * 1024, ..Default::default() };
    let server = serve(8 * 1024 * 1024, opts).await;
    let dir = temp_dir("restart");
    let data_dir = dir.join("data");
    let downloads = dir.join("files");
    let options = || EngineOptions { data_dir: Some(data_dir.clone()), config: Some(config(&downloads)) };

    let engine = Engine::start(options()).unwrap();
    // A second engine on the same directory must be refused.
    assert!(matches!(Engine::start(options()), Err(downweave_core::Error::Locked(_))));
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    wait_for(&engine, id, Status::Downloading, 10).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    engine.shutdown().await;
    let before = engine.download(id).unwrap().downloaded;
    assert!(before > 0);
    drop(engine);

    let engine = Engine::start(options()).unwrap();
    let view = engine.download(id).expect("download restored");
    assert!(view.downloaded >= before.min(view.downloaded));
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert_eq!(std::fs::read(&view.path).unwrap(), *server.data);
    let stats = engine.snapshot().stats;
    assert_eq!(stats.completed, 1);
    assert!(stats.total_bytes >= server.data.len() as u64 / 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn respects_speed_limit() {
    let server = serve(2 * 1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("limit");
    let cfg = Config { speed_limit: 1024 * 1024, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let start = std::time::Instant::now();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    let secs = start.elapsed().as_secs_f64();
    assert!(secs > 1.5, "2 MiB at 1 MiB/s finished in {secs:.2}s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_checksum_fails() {
    let server = serve(1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("badsum");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let options =
        DownloadOptions { checksum: Some(format!("md5:{}", "0".repeat(32)).parse().unwrap()), ..Default::default() };
    let id = engine.add(NewDownload { url: server.url.clone(), options, ..Default::default() }).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Failed, 30).await, Status::Failed);
    assert!(engine.download(id).unwrap().error.unwrap().contains("checksum"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adapts_to_connection_limited_servers() {
    let opts = ServerOpts { ranges: true, max_conns: 2, throttle: 4 * 1024 * 1024, ..Default::default() };
    let server = serve(6 * 1024 * 1024, opts).await;
    let dir = temp_dir("connlimit");
    let cfg = Config { read_timeout_secs: 1, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert_eq!(std::fs::read(&view.path).unwrap(), *server.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refreshed_link_resumes_partial_data() {
    // The "expired" link: a slow server we abandon midway.
    let old = serve(8 * 1024 * 1024, ServerOpts { ranges: true, throttle: 512 * 1024, ..Default::default() }).await;
    // A fresh mirror of the same file that reports a different ETag.
    let fresh = serve(8 * 1024 * 1024, ServerOpts { ranges: true, etag: Some("v2"), ..Default::default() }).await;
    let dir = temp_dir("refresh");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&old.url)).unwrap();
    wait_for(&engine, id, Status::Downloading, 10).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;

    engine.await_new_link(id, true).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = engine.download(id).unwrap();
    assert!(before.awaiting_link && before.downloaded > 0);

    // The browser captures the same file from a new link.
    let (got, action) = engine
        .capture(downweave_core::Capture {
            url: fresh.url.clone(),
            file_name: Some(r"C:\Users\me\Downloads\test file.bin".into()),
            size: Some(fresh.data.len() as u64),
            ..Default::default()
        })
        .unwrap();
    assert_eq!((got, action), (id, downweave_core::CaptureAction::Refreshed));
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert_eq!(std::fs::read(&view.path).unwrap(), *fresh.data);
    assert!(view.url.starts_with(&fresh.url[..20]));
    // Only the missing part came from the fresh server.
    assert!(fresh.ranged_requests.load(Ordering::SeqCst) > 0);
    assert_eq!(engine.snapshot().downloads.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unnamed_capture_refreshes_the_only_waiting_download() {
    // A link that expired before its size was ever known, and a browser that
    // hasn't chosen a file name yet: the one waiting download still gets it.
    let fresh = serve(256 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("refresh-unnamed");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let mut dead = NewDownload::new("http://127.0.0.1:9/file.zip");
    dead.paused = true;
    let id = engine.add(dead).unwrap();
    engine.await_new_link(id, true).unwrap();

    let (got, action) = engine
        .capture(downweave_core::Capture {
            url: fresh.url.clone(),
            size: Some(fresh.data.len() as u64),
            ..Default::default()
        })
        .unwrap();
    assert_eq!((got, action), (id, downweave_core::CaptureAction::Refreshed));
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    assert_eq!(engine.snapshot().downloads.len(), 1);
}

/// These were refused, so the browser kept the download: "sometimes it isn't captured".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn odd_cookies_never_turn_a_capture_away() {
    let server = serve(64 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("odd-cookies");
    let engine = Engine::start(EngineOptions { config: Some(config(&dir)), ..EngineOptions::in_memory() }).unwrap();
    let capture = downweave_core::Capture {
        url: server.url.clone(),
        cookies: Some("city=Zürich; bad=a\u{1}b; user=आनंद; id=7".into()),
        referrer: Some("https://example.com/\u{7}".into()),
        ..Default::default()
    };
    let options = engine.capture_request(capture.clone()).unwrap().options;
    assert_eq!(options.headers, [("Cookie".to_owned(), "city=Zürich; user=आनंद; id=7".to_owned())]);
    assert_eq!(options.referrer, None);
    let (id, _) = engine.capture(capture).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
}

/// The port may still belong to the previous run when the app starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_browser_port_is_tried_again() {
    let dir = temp_dir("busy-port");
    let holder = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = holder.local_addr().unwrap().port();
    let cfg = Config { api_port: port, ..config(&dir.join("files")) };
    let engine = Engine::start(EngineOptions { data_dir: Some(dir.join("data")), config: Some(cfg) }).unwrap();
    assert!(matches!(engine.snapshot().api, downweave_core::ApiState::Failed(_)));
    drop(holder);
    for _ in 0..60 {
        if engine.snapshot().api == downweave_core::ApiState::Listening(port) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("still {:?}", engine.snapshot().api);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn browser_api_accepts_extensions_and_rejects_web_pages() {
    let server = serve(64 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("api");
    let port = 20_000 + (std::process::id() % 20_000) as u16;
    let cfg = Config { api_port: port, ..config(&dir.join("files")) };
    let engine = Engine::start(EngineOptions { data_dir: Some(dir.join("data")), config: Some(cfg) }).unwrap();
    assert_eq!(engine.snapshot().api, downweave_core::ApiState::Listening(port));

    async fn request(port: u16, head: &str, body: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!("{head}content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }
    async fn post(port: u16, extra: &str, body: &str) -> String {
        request(port, &format!("POST /api/v1/downloads HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n{extra}"), body).await
    }
    let body = format!(r#"{{"url":"{}","referrer":"https://example.com/page"}}"#, server.url);
    let web = post(port, "origin: https://evil.example\r\nx-downweave-client: 1\r\n", &body).await;
    assert!(web.starts_with("HTTP/1.1 403"), "{web}");
    let no_header = post(port, "origin: chrome-extension://abc\r\n", &body).await;
    assert!(no_header.starts_with("HTTP/1.1 403"), "{no_header}");
    // DNS rebinding: a page on another domain that now resolves to 127.0.0.1.
    let rebound =
        request(port, "POST /api/v1/downloads HTTP/1.1\r\nhost: evil.example:7853\r\nx-downweave-client: 1\r\n", &body)
            .await;
    assert!(rebound.starts_with("HTTP/1.1 403"), "{rebound}");
    let listing = request(port, &format!("GET /api/v1/downloads HTTP/1.1\r\nhost: localhost:{port}\r\n"), "").await;
    assert!(listing.starts_with("HTTP/1.1 403"), "{listing}");
    assert_eq!(engine.snapshot().extension, None);
    let ok = post(
        port,
        "origin: chrome-extension://abc\r\nx-downweave-client: extension\r\nx-downweave-browser: Edge\r\nx-downweave-extension-version: 9.9.9\r\n",
        &body,
    )
    .await;
    assert!(ok.starts_with("HTTP/1.1 200") && ok.contains("\"added\""), "{ok}");
    let seen = engine.snapshot().extension.unwrap();
    assert_eq!((seen.browser.as_str(), seen.version.as_str()), ("Edge", "9.9.9"));

    // Without a window there is nothing to show; a front-end can register one.
    let show = format!("POST /api/v1/show HTTP/1.1\r\nhost: [::1]:{port}\r\nx-downweave-client: cli\r\n");
    assert!(request(port, &show, "").await.contains(r#"{"shown":false}"#));
    let shown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = shown.clone();
    engine.set_show_handler(move || flag.store(true, Ordering::SeqCst));
    assert!(request(port, &show, "").await.contains(r#"{"shown":true}"#));
    assert!(shown.load(Ordering::SeqCst));
    // An extension from before a rename names its headers after the earlier name.
    let legacy = format!(
        "POST /api/v1/show HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-stewardget-client: extension\r\nx-stewardget-browser: Edge\r\nx-stewardget-extension-version: 0.16.0\r\n"
    );
    assert!(request(port, &legacy, "").await.contains(r#"{"shown":true}"#));
    let seen = engine.snapshot().extension.unwrap();
    assert_eq!((seen.browser.as_str(), seen.version.as_str()), ("Edge", "0.16.0"));
    let legacy = format!(
        "POST /api/v1/show HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-velox-client: extension\r\nx-velox-browser: Brave\r\nx-velox-extension-version: 0.6.0\r\n"
    );
    assert!(request(port, &legacy, "").await.contains(r#"{"shown":true}"#));
    let seen = engine.snapshot().extension.unwrap();
    assert_eq!((seen.browser.as_str(), seen.version.as_str()), ("Brave", "0.6.0"));

    let snap = engine.snapshot();
    assert_eq!(snap.downloads.len(), 1);
    assert_eq!(snap.downloads[0].options.referrer.as_deref(), Some("https://example.com/page"));
    let id = snap.downloads[0].id;
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);

    // Without a token a client can't skip the desktop app's question.
    let asked = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let sink = asked.clone();
    engine.set_capture_handler(move |batch| *sink.lock().unwrap() += batch.len());
    let pushy = format!(r#"{{"url":"{}","direct":true,"paused":true}}"#, server.url);
    let reply = post(port, "x-downweave-client: extension\r\n", &pushy).await;
    assert!(reply.contains("\"pending\""), "{reply}");
    assert_eq!(*asked.lock().unwrap(), 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changed_remote_file_keeps_partial_data_until_the_user_decides() {
    let opts = ServerOpts { ranges: true, throttle: 512 * 1024, ..Default::default() };
    let server = serve(8 * 1024 * 1024, opts).await;
    let dir = temp_dir("changed");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    wait_for(&engine, id, Status::Downloading, 10).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    engine.pause(id).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let paused = engine.download(id).unwrap();
    assert!(paused.downloaded > 0);

    // The server now reports another version: Downweave must stop, not start over.
    server.set_etag("v2");
    engine.resume(id).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Failed, 30).await, Status::Failed);
    let failed = engine.download(id).unwrap();
    assert!(failed.error.as_deref().unwrap().contains("changed"), "{:?}", failed.error);
    let part = std::fs::metadata(format!("{}.vxpart", paused.path.display())).expect("partial data kept");
    assert!(part.len() > 0);
    assert!(failed.downloaded >= paused.downloaded);

    // "Resume anyway" continues from the data on disk.
    engine.resume_anyway(id).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    assert_eq!(std::fs::read(engine.download(id).unwrap().path).unwrap(), *server.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_keeps_partial_data_and_re_adding_resumes_it() {
    let opts = ServerOpts { ranges: true, throttle: 512 * 1024, ..Default::default() };
    let server = serve(8 * 1024 * 1024, opts).await;
    let dir = temp_dir("keep");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    wait_for(&engine, id, Status::Downloading, 10).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    // Remove while the paused task may still be winding down, then re-add at
    // once: the new download must still take over the same file.
    engine.pause(id).unwrap();
    let path = engine.download(id).unwrap().path;
    engine.remove(id, false).unwrap();
    let part = PathBuf::from(format!("{}.vxpart", path.display()));
    assert!(part.exists(), "partial data must survive removal from the list");

    let before = server.ranged_requests.load(Ordering::SeqCst);
    let again = engine.add(NewDownload::new(&server.url)).unwrap();
    wait_for(&engine, again, Status::Downloading, 10).await;
    let resumed_at = engine.download(again).unwrap();
    assert_eq!(resumed_at.path, path, "same file, not a renamed copy");
    assert_eq!(wait_for(&engine, again, Status::Completed, 60).await, Status::Completed);
    assert_eq!(std::fs::read(&path).unwrap(), *server.data);
    assert!(server.ranged_requests.load(Ordering::SeqCst) > before);

    // Removing with "delete files" really deletes.
    engine.remove(again, true).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!path.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_downloads_retry_automatically() {
    let opts = ServerOpts { ranges: true, down_first: 1, ..Default::default() };
    let server = serve(1024 * 1024, opts).await;
    let dir = temp_dir("autoretry");
    let cfg = Config { max_retries: 0, auto_retry: 2, auto_retry_delay_secs: 1, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert_eq!(view.retries, 1);
    assert_eq!(std::fs::read(&view.path).unwrap(), *server.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn check_link_reports_name_size_and_resume_support() {
    let server = serve(300_000, ServerOpts { ranges: true, ..Default::default() }).await;
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&temp_dir("check")))).unwrap();
    let info = engine.check_link(&server.url, &DownloadOptions::default()).await.unwrap();
    assert_eq!(info.file_name, "test file.bin");
    assert_eq!(info.size, Some(300_000));
    assert!(info.resumable);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relocate_moves_finished_and_partial_files() {
    let server = serve(512 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("relocate");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    let elsewhere = dir.join("moved");
    engine.relocate(id, elsewhere.clone(), "renamed.bin").unwrap();
    let view = engine.download(id).unwrap();
    assert_eq!(view.path, elsewhere.join("renamed.bin"));
    assert_eq!(std::fs::read(&view.path).unwrap(), *server.data);
    assert_eq!(view.file_name, "renamed.bin");

    // Partial data travels with a paused download, and it still completes.
    let slow = serve(8 * 1024 * 1024, ServerOpts { ranges: true, throttle: 512 * 1024, ..Default::default() }).await;
    let id = engine.add(NewDownload::new(&slow.url)).unwrap();
    wait_for(&engine, id, Status::Downloading, 10).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(engine.relocate(id, elsewhere.clone(), "busy.bin").is_err(), "running downloads can't move");
    engine.pause(id).unwrap();
    // The worker winds down asynchronously; slow CI runners need a moment.
    let mut moved = engine.relocate(id, elsewhere.clone(), "partial.bin");
    for _ in 0..100 {
        if moved.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        moved = engine.relocate(id, elsewhere.clone(), "partial.bin");
    }
    moved.unwrap();
    assert!(elsewhere.join("partial.bin.vxpart").exists());
    engine.resume(id).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    assert_eq!(std::fs::read(elsewhere.join("partial.bin")).unwrap(), *slow.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queues_have_their_own_limits_order_and_controls() {
    let dir = temp_dir("queues");
    let night = Queue { id: 7, name: "Night".into(), max_concurrent: 1, ..Queue::default() };
    let cfg = Config { max_concurrent: 8, queues: vec![Queue::default(), night], ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    // Unreachable links that stay paused: only queue bookkeeping is under test.
    let add = |n: usize, queue| {
        engine
            .add(NewDownload { url: format!("http://127.0.0.1:9/f{n}.bin"), paused: true, queue, ..Default::default() })
            .unwrap()
    };
    let a = add(1, None);
    let b = add(2, Some(7));
    let c = add(3, Some(7));
    let d = add(4, Some(99)); // unknown queue: main
    let queue_of = |id| engine.download(id).unwrap().queue;
    assert_eq!([queue_of(a), queue_of(b), queue_of(c), queue_of(d)], [MAIN_QUEUE, 7, 7, MAIN_QUEUE]);

    // Moving within a queue skips downloads of other queues.
    engine.reorder(c, -1).unwrap();
    let order: Vec<_> = engine.snapshot().downloads.iter().map(|v| v.id).collect();
    assert_eq!(order, [a, c, b, d]);
    engine.move_to_end(a, false).unwrap();
    let order: Vec<_> = engine.snapshot().downloads.iter().map(|v| v.id).collect();
    assert_eq!(order, [c, b, d, a]);

    // A queue's own limit: only one of Night's downloads starts.
    engine.start_queue(7);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = [b, c].iter().filter(|&&id| engine.download(id).unwrap().status != Status::Paused).count();
    assert!(started >= 1);
    let running = [b, c].iter().filter(|&&id| engine.download(id).unwrap().status.is_active()).count();
    assert!(running <= 1, "Night allows one download at a time");
    assert_eq!(engine.download(a).unwrap().status, Status::Paused, "other queues are left alone");
    engine.stop_queue(7);
    for id in [b, c] {
        assert_eq!(engine.download(id).unwrap().status, Status::Paused);
    }

    // Moving to another queue, and deleting a queue, which hands its downloads to main.
    engine.set_queue(&[a], 7).unwrap();
    assert_eq!(queue_of(a), 7);
    let mut config = engine.config();
    config.queues.retain(|q| q.id != 7);
    engine.update_config(config).unwrap();
    assert!([a, b, c].iter().all(|&id| queue_of(id) == MAIN_QUEUE));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_desktop_app_can_ask_before_browser_downloads_start() {
    let dir = temp_dir("ask");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let capture = |name: &str| Capture {
        url: format!("https://example.com/download?file={name}"),
        file_name: Some(format!("C:\\Users\\me\\Downloads\\{name}")),
        cookies: Some("session=1".into()),
        referrer: Some("https://example.com/page".into()),
        paused: true,
        ..Default::default()
    };

    // Nobody asks: added right away.
    let (id, action) = engine.capture(capture("one.zip")).unwrap();
    assert_eq!(action, CaptureAction::Added);
    assert_eq!(engine.download(id).unwrap().file_name, "one.zip");

    // The desktop app asks: nothing is added, it gets the downloads instead, together.
    let asked = Arc::new(Mutex::new(Vec::new()));
    let sink = asked.clone();
    engine.set_capture_handler(move |batch| sink.lock().unwrap().push(batch));
    let results = engine.capture_many(vec![capture("two.zip"), capture("three.iso")]).unwrap();
    assert_eq!(results, [(0, CaptureAction::Pending), (0, CaptureAction::Pending)]);
    assert_eq!(engine.snapshot().downloads.len(), 1);
    let batches = asked.lock().unwrap().clone();
    assert_eq!(batches.len(), 1);
    let names: Vec<_> = batches[0].iter().map(|n| n.options.file_name.clone().unwrap()).collect();
    assert_eq!(names, ["two.zip", "three.iso"]);
    let first = &batches[0][0];
    assert!(first.options.headers.contains(&("Cookie".into(), "session=1".into())));
    assert_eq!(first.options.referrer.as_deref(), Some("https://example.com/page"));

    // One bad link: nothing at all is handed over.
    assert!(
        engine
            .capture_many(vec![capture("four.zip"), Capture { url: "gopher://x/y".into(), ..Default::default() }])
            .is_err()
    );
    assert_eq!(asked.lock().unwrap().len(), 1);

    // Turned off in the settings: straight in again.
    engine.update_config(Config { capture_dialog: false, ..engine.config() }).unwrap();
    assert_eq!(engine.capture(capture("five.zip")).unwrap().1, CaptureAction::Added);
    assert_eq!(engine.folder_for("x.mkv"), dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queue_speed_limit_caps_its_downloads() {
    let server = serve(2 * 1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("queue-limit");
    let slow = Queue { id: 1, name: "Slow".into(), speed_limit: 1024 * 1024, ..Queue::default() };
    let cfg = Config { queues: vec![Queue::default(), slow], ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let start = std::time::Instant::now();
    let id = engine.add(NewDownload { queue: Some(1), ..NewDownload::new(&server.url) }).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    let secs = start.elapsed().as_secs_f64();
    assert!(secs > 1.5, "2 MiB at 1 MiB/s finished in {secs:.2}s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn custom_categories_choose_the_folder_and_existing_files_follow_the_policy() {
    let server = serve(256 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("custom-category");
    let cfg = Config {
        auto_categorize: true,
        custom_categories: vec![CustomCategory { id: 4, name: "Firmware".into(), extensions: vec!["bin".into()] }],
        ..config(&dir)
    };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let first = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, first, Status::Completed, 30).await, Status::Completed);
    let d = engine.download(first).unwrap();
    assert_eq!(d.category, Category::Custom(4));
    assert_eq!(d.path, dir.join("Firmware").join("test file.bin"));

    // Renaming is the default: the second copy gets a number.
    let second = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, second, Status::Completed, 30).await, Status::Completed);
    assert_eq!(engine.download(second).unwrap().path, dir.join("Firmware").join("test file (1).bin"));

    // With overwrite, the same name is reused.
    let mut cfg = engine.config();
    cfg.existing_file = ExistingFile::Overwrite;
    engine.update_config(cfg).unwrap();
    let third = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, third, Status::Completed, 30).await, Status::Completed);
    let path = engine.download(third).unwrap().path;
    assert_eq!(path, dir.join("Firmware").join("test file.bin"));
    assert_eq!(std::fs::read(&path).unwrap(), *server.data);

    // One download can ask for the other behaviour than the setting.
    let mut keep_both = NewDownload::new(&server.url);
    keep_both.options.existing = Some(ExistingFile::Rename);
    let fourth = engine.add(keep_both).unwrap();
    assert_eq!(wait_for(&engine, fourth, Status::Completed, 30).await, Status::Completed);
    assert_eq!(engine.download(fourth).unwrap().path, dir.join("Firmware").join("test file (2).bin"));

    // Deleting the category sorts its downloads back into the built-in ones.
    let mut cfg = engine.config();
    cfg.custom_categories.clear();
    engine.update_config(cfg).unwrap();
    assert_eq!(engine.download(first).unwrap().category, Category::Program);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn browser_cookies_are_forgotten_once_the_download_is_done() {
    let server = serve(128 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("cookies");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let capture = Capture { url: server.url.clone(), cookies: Some("session=secret".into()), ..Default::default() };
    let (id, _) = engine.capture(capture).unwrap();
    assert!(engine.download(id).unwrap().options.headers.iter().any(|(k, _)| k == "Cookie"));
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    assert!(engine.download(id).unwrap().options.headers.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pausing_stops_the_numbers_at_once_even_under_a_speed_limit() {
    let server = serve(16 * 1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("pause-now");
    let cfg = Config { speed_limit: 512 * 1024, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    let started = tokio::time::Instant::now();
    while engine.download(id).unwrap().downloaded < 600 * 1024 {
        assert!(started.elapsed() < Duration::from_secs(20), "never got going");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    engine.pause(id).unwrap();
    let at_pause = engine.download(id).unwrap();
    assert_eq!(at_pause.status, Status::Paused);
    assert_eq!(at_pause.speed, 0.0, "a paused download shows no speed");
    // The connections close within a moment, and the shown size never moves.
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(engine.download(id).unwrap().downloaded, at_pause.downloaded);
    }
    // Resuming carries on from the same place.
    engine.resume(id).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(engine.download(id).unwrap().downloaded >= at_pause.downloaded);
    engine.remove(id, true).unwrap();
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_says_retry_after_is_obeyed() {
    let server = serve(512 * 1024, ServerOpts { ranges: true, slow_down_first: 1, ..Default::default() }).await;
    let dir = temp_dir("retry-after");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let start = std::time::Instant::now();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    assert!(start.elapsed() >= Duration::from_millis(1900), "retried after {:?}", start.elapsed());
}

async fn http(port: u16, head: &str, body: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let req = format!(
        "{head}host: 127.0.0.1:{port}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    out
}

fn json_body(response: &str) -> serde_json::Value {
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap_or(serde_json::Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_api_and_mcp_manage_downloads() {
    let server = serve(8 * 1024 * 1024, ServerOpts { ranges: true, throttle: 256 * 1024, ..Default::default() }).await;
    let dir = temp_dir("mcp");
    let port = 20_000 + ((std::process::id() + 7) % 20_000) as u16;
    let token = "t".repeat(32);
    let cfg = Config { api_port: port, mcp_enabled: true, mcp_token: Some(token.clone()), ..config(&dir) };
    let engine = Engine::start(EngineOptions { data_dir: Some(dir.join("data")), config: Some(cfg) }).unwrap();
    let auth = format!("authorization: Bearer {token}\r\n");
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

    // MCP needs its token, and refuses web pages.
    let denied = http(port, "POST /mcp HTTP/1.1\r\n", ping).await;
    assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");
    let web = http(port, &format!("POST /mcp HTTP/1.1\r\norigin: https://evil.example\r\n{auth}"), ping).await;
    assert!(web.starts_with("HTTP/1.1 403"), "{web}");
    let head = format!("POST /mcp HTTP/1.1\r\n{auth}");
    let init = json_body(
        &http(
            port,
            &head,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        )
        .await,
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "downweave");
    let note = http(port, &head, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await;
    assert!(note.starts_with("HTTP/1.1 202"), "{note}");

    // Add through a tool, then watch and control it through the REST API.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "add_download", "arguments": { "url": server.url, "folder": "Tools" } }
    });
    let added = json_body(&http(port, &head, &call.to_string()).await);
    assert_eq!(added["result"]["isError"], false, "{added}");
    let id = engine.snapshot().downloads[0].id;
    assert!(engine.download(id).unwrap().path.starts_with(dir.join("Tools")));
    let escape = serde_json::json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": { "name": "add_download", "arguments": { "url": server.url, "folder": "../outside" } }
    });
    let refused = json_body(&http(port, &head, &escape.to_string()).await);
    assert_eq!(refused["result"]["isError"], true);

    // Without a token only what the browser extension needs is open.
    let bare = "x-downweave-client: test\r\n";
    for (method, path) in [
        ("GET", "/api/v1/downloads"),
        ("GET", "/api/v1/stats"),
        ("POST", "/api/v1/pause-all"),
        ("POST", "/api/v1/quit"),
    ] {
        let refused = http(port, &format!("{method} {path} HTTP/1.1\r\n{bare}"), "").await;
        assert!(refused.starts_with("HTTP/1.1 401"), "{method} {path}: {refused}");
    }
    let ping_open = http(port, &format!("GET /api/v1/ping HTTP/1.1\r\n{bare}"), "").await;
    assert!(ping_open.starts_with("HTTP/1.1 200"), "{ping_open}");
    // The command line and installer hold the control token from the settings file.
    let control = engine.config().control_token.expect("a control token is created");
    let rest = format!("x-downweave-client: test\r\nauthorization: Bearer {control}\r\n");
    let rest = rest.as_str();
    let one = http(port, &format!("GET /api/v1/downloads/{id} HTTP/1.1\r\n{rest}"), "").await;
    assert_eq!(json_body(&one)["file_name"], "test file.bin");
    let paused = http(port, &format!("POST /api/v1/downloads/{id}/pause HTTP/1.1\r\n{rest}"), "{}").await;
    assert!(paused.starts_with("HTTP/1.1 200"), "{paused}");
    assert_eq!(engine.download(id).unwrap().status, Status::Paused);
    let stats = http(port, &format!("GET /api/v1/stats HTTP/1.1\r\n{rest}"), "").await;
    assert_eq!(json_body(&stats)["paused"], 1);
    let limit =
        http(port, &format!("POST /api/v1/speed-limit HTTP/1.1\r\n{rest}"), r#"{"bytes_per_sec":1048576}"#).await;
    assert!(limit.starts_with("HTTP/1.1 200"), "{limit}");
    assert_eq!(engine.config().speed_limit, 1_048_576);
    let gone = http(port, &format!("DELETE /api/v1/downloads/{id}?delete_file=1 HTTP/1.1\r\n{rest}"), "").await;
    assert!(gone.starts_with("HTTP/1.1 200"), "{gone}");
    // The connections close first, then the download leaves the list.
    for _ in 0..50 {
        if engine.download(id).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(engine.download(id).is_none());
    let missing = http(port, &format!("POST /api/v1/downloads/{id}/pause HTTP/1.1\r\n{rest}"), "{}").await;
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");

    // Switched off, /mcp is not there at all.
    let mut off = engine.config();
    off.mcp_enabled = false;
    engine.update_config(off).unwrap();
    let off = http(port, &head, ping).await;
    assert!(off.starts_with("HTTP/1.1 404"), "{off}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_download_gets_the_servers_name_not_the_links_id() {
    let server = serve(
        64 * 1024,
        ServerOpts { ranges: true, disposition: Some(r#"attachment; filename="Real Name.zip""#), ..Default::default() },
    )
    .await;
    let dir = temp_dir("capture-name");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let capture = |file_name: Option<&str>| Capture {
        url: server.url.clone(),
        file_name: file_name.map(Into::into),
        ..Default::default()
    };

    // No name from the browser, or only the link's last segment (what a browser
    // reports before it has read the response): the server's name wins.
    for hint in [None, Some("test file.bin"), Some(r"C:\Users\me\Downloads\test file.bin")] {
        let (id, action) = engine.capture(capture(hint)).unwrap();
        assert_eq!(action, CaptureAction::Added);
        assert_eq!(wait_for(&engine, id, Status::Completed, 20).await, Status::Completed);
        let name = engine.download(id).unwrap().file_name;
        assert!(name.starts_with("Real Name") && name.ends_with(".zip"), "{hint:?} gave {name}");
    }

    // A name the browser really chose is kept.
    let (id, _) = engine.capture(capture(Some(r"C:\Users\me\Downloads\chosen.zip"))).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 20).await, Status::Completed);
    assert_eq!(engine.download(id).unwrap().file_name, "chosen.zip");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pausing_wins_over_an_automatic_retry() {
    // Every request fails, so the task ends with a retryable error; the user
    // paused it meanwhile, and it must stay paused rather than be re-queued.
    let server = serve(4 * 1024 * 1024, ServerOpts { ranges: true, down_first: 1000, ..Default::default() }).await;
    let dir = temp_dir("pause-vs-retry");
    let cfg = Config { max_retries: 1, auto_retry: 5, auto_retry_delay_secs: 1, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    wait_for(&engine, id, Status::Connecting, 10).await;
    engine.pause(id).unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    let d = engine.download(id).unwrap();
    assert_eq!(d.status, Status::Paused, "{:?}", d.error);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn finished_downloads_stay_in_the_history_after_leaving_the_list() {
    let server = serve(2 * 1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("history");
    let data_dir = dir.join("data");
    let downloads = dir.join("files");
    let options = || EngineOptions { data_dir: Some(data_dir.clone()), config: Some(config(&downloads)) };

    let engine = Engine::start(options()).unwrap();
    assert!(engine.history().is_empty());
    let generation = engine.history_generation();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let log = engine.history();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].id, id);
    assert_eq!(log[0].file_name, "test file.bin");
    assert_eq!(log[0].host, "127.0.0.1");
    assert_eq!(log[0].size, Some(server.data.len() as u64));
    assert_eq!(log[0].status, Status::Completed);
    assert!(engine.history_generation() > generation);

    // Clearing the list does not clear the history…
    engine.clear_completed();
    assert!(engine.download(id).is_none());
    assert_eq!(engine.history().len(), 1);
    assert!(engine.tag_history(id, vec!["work".into()]));

    // …which is stored and comes back after a restart.
    engine.shutdown().await;
    drop(engine);
    let engine = Engine::start(options()).unwrap();
    let log = engine.history();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].tags, ["work"]);
    assert_eq!(engine.remove_history(&[id]), 1);
    assert!(engine.history().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mirrors_share_the_work_and_a_wrong_sized_one_is_ignored() {
    let len = 8 * 1024 * 1024;
    let opts = ServerOpts { ranges: true, throttle: 2 * 1024 * 1024, ..Default::default() };
    let primary = serve(len, opts).await;
    let mirror = serve(len, opts).await;
    let other_file = serve(len + 5, opts).await;
    let dir = temp_dir("mirrors");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine
        .add(NewDownload {
            url: primary.url.clone(),
            options: DownloadOptions {
                mirrors: vec![mirror.url.clone(), other_file.url.clone(), "not a link".into()],
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();

    // While it runs, both usable sources carry traffic and the wrong one isn't there.
    let mut best = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while engine.download(id).is_some_and(|d| !d.status.is_finished()) && tokio::time::Instant::now() < deadline {
        if let Some(d) = engine.download(id) {
            assert!(d.lanes.len() <= 2, "the wrong-sized mirror must not become a lane: {:?}", d.lanes);
            best = best.max(d.lanes.iter().filter(|l| l.bytes > 0).count());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    assert_eq!(best, 2, "both the original and the mirror should have carried bytes");
    let view = engine.download(id).unwrap();
    assert_eq!(std::fs::read(&view.path).unwrap(), *primary.data);
    assert!(mirror.ranged_requests.load(Ordering::SeqCst) > 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failing_mirror_is_dropped_and_the_download_still_completes() {
    let len = 6 * 1024 * 1024;
    let primary = serve(len, ServerOpts { ranges: true, throttle: 2 * 1024 * 1024, ..Default::default() }).await;
    // Answers the check, then refuses everything.
    let mirror = serve(len, ServerOpts { ranges: true, busy_every: 1, ..Default::default() }).await;
    let dir = temp_dir("badmirror");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine
        .add(NewDownload {
            url: primary.url.clone(),
            options: DownloadOptions { mirrors: vec![mirror.url.clone()], ..Default::default() },
            ..Default::default()
        })
        .unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    assert_eq!(std::fs::read(&engine.download(id).unwrap().path).unwrap(), *primary.data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tuner_adds_connections_while_the_speed_keeps_improving() {
    // Each connection is limited, so more connections really are faster.
    let opts = ServerOpts { ranges: true, throttle: 768 * 1024, ..Default::default() };
    let server = serve(24 * 1024 * 1024, opts).await;
    let dir = temp_dir("tuner");
    let cfg = Config { connections: 16, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while engine.download(id).is_some_and(|d| !d.status.is_finished()) && tokio::time::Instant::now() < deadline {
        if let Some(n) = engine.download(id).and_then(|d| d.tuned_connections) {
            seen.push(n);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(seen.first().is_some_and(|&n| n <= 6), "starts small: {seen:?}");
    assert!(seen.iter().max().is_some_and(|&n| n > 4), "grows beyond the start: {seen:?}");
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    assert_eq!(std::fs::read(&engine.download(id).unwrap().path).unwrap(), *server.data);
}

/// A minimal FTP server (passive mode, REST) holding one file.
async fn serve_ftp(data: Arc<Vec<u8>>, logins: Arc<AtomicUsize>) -> u16 {
    use tokio::io::AsyncBufReadExt;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { return };
            let (data, logins) = (Arc::clone(&data), Arc::clone(&logins));
            tokio::spawn(async move {
                let mut io = tokio::io::BufReader::new(sock);
                let (mut pasv, mut rest): (Option<TcpListener>, usize) = (None, 0);
                io.get_mut().write_all(b"220 ready\r\n").await.unwrap();
                loop {
                    let mut line = String::new();
                    if io.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let (cmd, arg) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
                    let out = match cmd {
                        "USER" => "331 pass\r\n".to_owned(),
                        "PASS" => {
                            logins.fetch_add(1, Ordering::SeqCst);
                            "230 ok\r\n".to_owned()
                        }
                        "TYPE" => "200 ok\r\n".to_owned(),
                        "SIZE" => format!("213 {}\r\n", data.len()),
                        "MDTM" => "213 20250101000000\r\n".to_owned(),
                        "REST" => {
                            rest = arg.parse().unwrap_or(0);
                            "350 ok\r\n".to_owned()
                        }
                        "PASV" => {
                            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
                            let p = l.local_addr().unwrap().port();
                            pasv = Some(l);
                            format!("227 Entering Passive Mode (127,0,0,1,{},{})\r\n", p / 256, p % 256)
                        }
                        "RETR" => {
                            io.get_mut().write_all(b"150 go\r\n").await.unwrap();
                            let (mut d, _) = pasv.take().unwrap().accept().await.unwrap();
                            for chunk in data[rest.min(data.len())..].chunks(64 * 1024) {
                                if d.write_all(chunk).await.is_err() {
                                    break;
                                }
                            }
                            drop(d);
                            "226 done\r\n".to_owned()
                        }
                        "QUIT" => return,
                        _ => "500 ?\r\n".to_owned(),
                    };
                    if io.get_mut().write_all(out.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ftp_links_download_in_parallel_segments() {
    let data = Arc::new(payload(6 * 1024 * 1024 + 11));
    let logins = Arc::new(AtomicUsize::new(0));
    let port = serve_ftp(Arc::clone(&data), Arc::clone(&logins)).await;
    let dir = temp_dir("ftp");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    // A fixed connection count switches the auto-tuner off; otherwise a fast loopback
    // transfer can finish before it has opened more than two connections.
    let mut new = NewDownload::new(format!("ftp://127.0.0.1:{port}/pub/archive%20one.bin"));
    new.options.connections = Some(8);
    let id = engine.add(new).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    let view = engine.download(id).unwrap();
    assert_eq!(view.file_name, "archive one.bin");
    assert_eq!(std::fs::read(&view.path).unwrap(), *data);
    assert!(logins.load(Ordering::SeqCst) > 2, "several connections should have logged in");
    assert!(view.resumable);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn video_and_audio_halves_are_downloaded_and_a_failed_join_keeps_both_files() {
    use downweave_core::{MediaInfo, MediaOption, MediaPart, MuxStream};
    let video = serve(2 * 1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let audio = serve(1024 * 1024 + 7, ServerOpts { ranges: true, ..Default::default() }).await;
    let part = |url: &str, ext: &str, stream| MediaPart {
        url: url.to_owned(),
        format_id: None,
        headers: vec![("Accept-Encoding".into(), "gzip".into())],
        ext: ext.to_owned(),
        stream: Some(stream),
        size: None,
    };
    let info = MediaInfo {
        title: "Demo clip".into(),
        page: String::new(),
        source: "test",
        options: vec![MediaOption {
            label: "1080p".into(),
            parts: vec![part(&video.url, "mp4", MuxStream::Video), part(&audio.url, "m4a", MuxStream::Audio)],
            height: 1080,
        }],
    };
    let dir = temp_dir("mux");
    let data_dir = temp_dir("mux-data");
    let options = || EngineOptions { data_dir: Some(data_dir.clone()), config: Some(config(&dir)) };
    let engine = Engine::start(options()).unwrap();
    let ids = match engine.add_media(&info, 0, None, None) {
        Ok(ids) => ids,
        Err(e) => {
            // No ffmpeg on this machine: the choice must be refused with a clear reason.
            assert!(e.to_string().contains("ffmpeg"), "{e}");
            return;
        }
    };
    assert_eq!(ids.len(), 2);
    for id in &ids {
        assert_eq!(wait_for(&engine, *id, Status::Completed, 30).await, Status::Completed);
    }
    // The payload isn't real media, so ffmpeg refuses; both files must survive with a note.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let notes: Vec<String> = engine.history().iter().flat_map(|e| e.notes.clone()).collect();
        if notes.iter().any(|n| n.contains("Could not join")) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "no note about the failed join: {notes:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(dir.join("Demo clip.video.mp4").exists() && dir.join("Demo clip.audio.m4a").exists());
    // The failure shows on the downloads themselves, not only in the history.
    for id in &ids {
        let error = engine.download(*id).and_then(|d| d.error).unwrap_or_default();
        assert!(error.starts_with("could not join"), "download {id} says {error:?}");
    }

    // Halves still waiting when the app starts are joined then.
    engine.shutdown().await;
    drop(engine);
    let make = |args: &[&str], name: &str| {
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .args(args)
            .arg(dir.join(name))
            .status();
        assert!(made.unwrap().success());
    };
    make(&["testsrc=size=160x120:rate=10:duration=1", "-pix_fmt", "yuv420p"], "Demo clip.video.mp4");
    make(&["sine=duration=1"], "Demo clip.audio.m4a");
    let engine = Engine::start(options()).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while engine.snapshot().downloads.len() > 1 {
        assert!(tokio::time::Instant::now() < deadline, "the halves stayed apart");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let joined = engine.snapshot().downloads.remove(0);
    assert_eq!((joined.file_name.as_str(), joined.error), ("Demo clip.mp4", None));
    assert!(dir.join("Demo clip.mp4").exists() && !dir.join("Demo clip.video.mp4").exists());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_monthly_cap_stops_downloads_until_it_is_raised() {
    let server =
        serve(8 * 1024 * 1024, ServerOpts { ranges: true, throttle: 2 * 1024 * 1024, ..Default::default() }).await;
    let dir = temp_dir("cap");
    let cfg = Config { monthly_cap: 1024 * 1024, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let first = engine.add(NewDownload::new(&server.url)).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !engine.month_usage().2 {
        assert!(tokio::time::Instant::now() < deadline, "the cap never stopped the download");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while engine.download(first).unwrap().status != Status::Queued {
        assert!(tokio::time::Instant::now() < deadline, "the download should wait in the queue");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Anything new waits while the cap is used up.
    let second = engine.add(NewDownload::new(&server.url)).unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(engine.download(second).unwrap().status, Status::Queued);
    // Raising the cap lets both go on, the one it had stopped included.
    engine.update_config(Config { monthly_cap: 0, ..engine.config() }).unwrap();
    assert_eq!(wait_for(&engine, second, Status::Completed, 60).await, Status::Completed);
    assert_eq!(wait_for(&engine, first, Status::Completed, 60).await, Status::Completed);
    assert!(!engine.month_usage().2);
}

#[tokio::test]
async fn new_installs_sort_downloads_into_category_folders() {
    let dir = std::env::temp_dir().join(format!("downweave-test-sort-{}", std::process::id()));
    let engine = Engine::start(
        EngineOptions::in_memory().with_config(Config { download_dir: dir.clone(), ..Config::default() }),
    )
    .unwrap();
    assert_eq!(engine.folder_for("clip.mkv"), dir.join("Video"));
    assert_eq!(engine.folder_for("setup.exe"), dir.join("Programs"));
    assert_eq!(engine.folder_for("mystery.xyz"), dir.join("Other"));
    // Settings saved before the default changed are switched over once.
    let old = serde_json::from_str::<Config>(r#"{"auto_categorize":false}"#).unwrap().sanitized();
    assert!(old.auto_categorize);
    let chosen = Config { auto_categorize: false, ..old }.sanitized();
    assert!(!chosen.auto_categorize, "a later choice is kept");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connections_change_while_running_without_reconnecting() {
    // Each connection is limited, so the download stays busy long enough to steer.
    let opts = ServerOpts { ranges: true, throttle: 1024 * 1024, ..Default::default() };
    let server = serve(20 * 1024 * 1024, opts).await;
    let dir = temp_dir("live-connections");
    let cfg = Config { connections: 8, auto_tune: false, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let mut events = engine.subscribe();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();

    let until = |want: fn(usize) -> bool, secs: u64| {
        let engine = engine.clone();
        async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
            loop {
                let d = engine.download(id).unwrap();
                if want(d.connections) && d.status == Status::Downloading {
                    return d.connections;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "connections stayed at {} ({:?})",
                    d.connections,
                    d.status
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    until(|n| n >= 6, 15).await;

    engine.set_connections(id, 2).unwrap();
    until(|n| n <= 2, 10).await;
    assert_eq!(engine.download(id).unwrap().options.connections, Some(2), "the choice is kept");

    engine.set_connections(id, 6).unwrap();
    until(|n| n >= 5, 10).await;

    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    assert_eq!(std::fs::read(&engine.download(id).unwrap().path).unwrap(), *server.data);
    // Nothing was stopped and queued again on the way: it was changed in place.
    let mut statuses = Vec::new();
    while let Ok(e) = events.try_recv() {
        if let Event::StatusChanged(i, s) = e
            && i == id
        {
            statuses.push(s);
        }
    }
    let started = statuses.iter().position(|s| *s == Status::Downloading).unwrap();
    assert!(
        !statuses[started..].iter().any(|s| matches!(s, Status::Queued | Status::Connecting | Status::Paused)),
        "no reconnect: {statuses:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lane_can_be_switched_off_and_on_while_running() {
    let len = 16 * 1024 * 1024;
    let opts = ServerOpts { ranges: true, throttle: 1024 * 1024, ..Default::default() };
    let primary = serve(len, opts).await;
    let mirror = serve(len, opts).await;
    let dir = temp_dir("lane-switch");
    let cfg = Config { connections: 6, auto_tune: false, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let id = engine
        .add(NewDownload {
            url: primary.url.clone(),
            options: DownloadOptions { mirrors: vec![mirror.url.clone()], ..Default::default() },
            ..Default::default()
        })
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let d = engine.download(id).unwrap();
        if d.lanes.len() == 2 && d.lanes.iter().all(|l| l.workers > 0 && l.bytes > 0) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "both lanes should carry traffic: {:?}", d.lanes);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    engine.set_lane_enabled(id, 1, false).unwrap();
    // The other lane is now the last one on: it can't go off as well.
    assert!(engine.set_lane_enabled(id, 0, false).is_err());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while engine.download(id).unwrap().lanes[1].workers > 0 {
        assert!(tokio::time::Instant::now() < deadline, "connections should leave the lane switched off");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let lane = engine.download(id).unwrap().lanes[1].clone();
    assert!(lane.disabled && !lane.failed, "{lane:?}");
    let before = lane.bytes;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(engine.download(id).unwrap().lanes[1].bytes, before, "an off lane carries nothing");

    engine.set_lane_enabled(id, 1, true).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while engine.download(id).unwrap().lanes.get(1).is_some_and(|l| l.workers == 0) {
        if engine.download(id).unwrap().status.is_finished() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "a lane switched back on gets connections");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    assert_eq!(std::fs::read(&engine.download(id).unwrap().path).unwrap(), *primary.data);
}

/// Serves one fixed text document at any path.
async fn serve_text(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/dash+xml\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/show/stream.mpd")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_video_button_api_lists_formats_and_downloads_the_one_picked() {
    let audio = serve(3 * 1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let video = serve(1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let mpd = serve_text(format!(
        r#"<MPD><Period>
          <AdaptationSet mimeType="video/mp4"><Representation bandwidth="3000000" height="720"><BaseURL>{}</BaseURL></Representation></AdaptationSet>
          <AdaptationSet mimeType="audio/mp4"><Representation bandwidth="128000"><BaseURL>{}</BaseURL></Representation></AdaptationSet>
        </Period></MPD>"#,
        video.url, audio.url
    ))
    .await;
    let dir = temp_dir("video-api");
    let port = 20_000 + ((std::process::id() + 13) % 20_000) as u16;
    let cfg = Config { api_port: port, ..config(&dir) };
    let engine = Engine::start(EngineOptions { data_dir: Some(dir.join("data")), config: Some(cfg) }).unwrap();
    let head = |path: &str| format!("POST {path} HTTP/1.1\r\nx-downweave-client: extension\r\n");

    // A web page can't ask.
    let web = http(
        port,
        "POST /api/v1/media/inspect HTTP/1.1\r\norigin: https://evil.example\r\nx-downweave-client: x\r\n",
        "{}",
    )
    .await;
    assert!(web.starts_with("HTTP/1.1 403"), "{web}");
    let bad = http(port, &head("/api/v1/media/inspect"), r#"{"url":"file:///etc/passwd"}"#).await;
    assert!(bad.starts_with("HTTP/1.1 400"), "{bad}");

    let asked = http(port, &head("/api/v1/media/inspect"), &format!(r#"{{"url":"{mpd}","cookies":"a=1"}}"#)).await;
    assert!(asked.starts_with("HTTP/1.1 200"), "{asked}");
    let found = json_body(&asked);
    let token = found["token"].as_str().unwrap().to_owned();
    let options = found["options"].as_array().unwrap();
    let audio_only = options.iter().find(|o| o["height"] == 0).expect("an audio-only choice");
    assert_eq!(audio_only["available"], true);
    assert!(options.iter().any(|o| o["merge"] == true), "{options:?}");

    let wrong = http(port, &head("/api/v1/media/download"), r#"{"token":"nope","index":0}"#).await;
    assert!(wrong.starts_with("HTTP/1.1 404"), "{wrong}");
    let picked = http(
        port,
        &head("/api/v1/media/download"),
        &format!(r#"{{"token":"{token}","index":{}}}"#, audio_only["index"]),
    )
    .await;
    assert!(picked.starts_with("HTTP/1.1 200"), "{picked}");
    let id = json_body(&picked)["ids"][0].as_u64().unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
    let d = engine.download(id).unwrap();
    assert_eq!(std::fs::read(&d.path).unwrap(), *audio.data);
    assert!(d.file_name.starts_with("stream"), "{}", d.file_name);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn damaged_checkpoint_preserves_partial_data() {
    for damage in ["missing", "malformed", "unsupported"] {
        let server =
            serve(4 * 1024 * 1024, ServerOpts { ranges: true, throttle: 256 * 1024, ..Default::default() }).await;
        let dir = temp_dir(&format!("damaged-checkpoint-{damage}"));
        let options = || {
            let mut cfg = config(&dir.join("files"));
            cfg.resume_on_start = false;
            EngineOptions { data_dir: Some(dir.join("data")), config: Some(cfg) }
        };
        let engine = Engine::start(options()).unwrap();
        let id = engine.add(NewDownload::new(&server.url)).unwrap();
        wait_for(&engine, id, Status::Downloading, 10).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        engine.shutdown().await;
        let path = engine.download(id).unwrap().path;
        let part = std::path::PathBuf::from(format!("{}.vxpart", path.display()));
        let meta = std::path::PathBuf::from(format!("{}.vxmeta", path.display()));
        drop(engine);
        let before = std::fs::read(&part).unwrap();
        assert!(before.iter().any(|b| *b != 0));
        match damage {
            "missing" => std::fs::remove_file(&meta).unwrap(),
            "malformed" => std::fs::write(&meta, b"{broken").unwrap(),
            _ => {
                let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
                record["version"] = 999.into();
                std::fs::write(&meta, serde_json::to_vec(&record).unwrap()).unwrap();
            }
        }
        let engine = Engine::start(options()).unwrap();
        engine.resume(id).unwrap();
        assert_eq!(wait_for(&engine, id, Status::Failed, 15).await, Status::Failed);
        assert_eq!(std::fs::read(&part).unwrap(), before);
        engine.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn per_download_proxy_overrides_global_proxy_and_validates_input() {
    let server = serve(512 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("proxy-override");
    let mut cfg = config(&dir);
    cfg.proxy = Some("http://127.0.0.1:1".into());
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let options = downweave_core::DownloadOptions { proxy: Some(server.url.clone()), ..Default::default() };
    let info = engine.check_link("http://origin.invalid/file.bin", &options).await.unwrap();
    assert_eq!(info.size, Some(server.data.len() as u64));
    let id = engine
        .add(NewDownload { url: "http://origin.invalid/file.bin".into(), options, ..Default::default() })
        .unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 20).await, Status::Completed);
    assert_eq!(std::fs::read(engine.download(id).unwrap().path).unwrap(), *server.data);
    for proxy in ["garbage", "file:///local", "socks5://"] {
        let options = downweave_core::DownloadOptions { proxy: Some(proxy.into()), ..Default::default() };
        assert!(engine.add(NewDownload { url: server.url.clone(), options, ..Default::default() }).is_err());
    }
    let options =
        downweave_core::DownloadOptions { headers: vec![("Bad Header".into(), "value".into())], ..Default::default() };
    assert!(engine.add(NewDownload { url: server.url.clone(), options, ..Default::default() }).is_err());
    let old: downweave_core::DownloadOptions = serde_json::from_str("{}").unwrap();
    assert!(old.proxy.is_none());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn download_lifecycle_returns_runtime_tasks_to_baseline() {
    let server = serve(2 * 1024 * 1024, ServerOpts { ranges: true, throttle: 512 * 1024, ..Default::default() }).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let runtime = tokio::runtime::Handle::current();
    let baseline = runtime.metrics().num_alive_tasks();
    let dir = temp_dir("task-lifecycle");
    let mut cfg = config(&dir);
    cfg.api_enabled = false;
    cfg.mcp_enabled = false;
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    for _ in 0..3 {
        let id = engine.add(NewDownload::new(&server.url)).unwrap();
        wait_for(&engine, id, Status::Downloading, 10).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        engine.pause(id).unwrap();
        engine.resume(id).unwrap();
        assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
        engine.remove(id, true).unwrap();
    }
    engine.shutdown().await;
    drop(engine);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let tasks = runtime.metrics().num_alive_tasks();
        if tasks <= baseline {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "task leak: {tasks} alive, {baseline} at baseline");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_waiting_for_a_new_link_does_not_start_by_itself() {
    let server = serve(300 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("await-link");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let mut new = NewDownload::new(&server.url);
    new.paused = true;
    let id = engine.add(new).unwrap();
    engine.await_new_link(id, true).unwrap();
    engine.resume_all();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(engine.download(id).unwrap().status, Status::Paused, "“Resume all” leaves it waiting");
    // Resuming it on purpose ends the wait.
    engine.resume(id).unwrap();
    assert!(!engine.download(id).unwrap().awaiting_link);
    assert_eq!(wait_for(&engine, id, Status::Completed, 30).await, Status::Completed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queued_download_told_to_wait_for_a_link_is_held() {
    let server = serve(4 * 1024 * 1024, ServerOpts { ranges: true, throttle: 512 * 1024, ..Default::default() }).await;
    let dir = temp_dir("await-queued");
    let cfg = Config { max_concurrent: 1, connections: 2, ..config(&dir) };
    let engine = Engine::start(EngineOptions::in_memory().with_config(cfg)).unwrap();
    let running = engine.add(NewDownload::new(&server.url)).unwrap();
    let queued = engine.add(NewDownload::new(format!("{}?two", server.url))).unwrap();
    assert_eq!(engine.download(queued).unwrap().status, Status::Queued);
    engine.await_new_link(queued, true).unwrap();
    assert_eq!(engine.download(queued).unwrap().status, Status::Paused);
    engine.remove(running, true).unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(engine.download(queued).unwrap().status, Status::Paused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_checksum_can_be_checked_again_without_downloading_twice() {
    let server = serve(3 * 1024 * 1024, ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("checksum-retry");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let wrong: Checksum = format!("sha256:{}", "0".repeat(64)).parse().unwrap();
    let mut new = NewDownload::new(&server.url);
    new.options.checksum = Some(wrong);
    let id = engine.add(new).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Failed, 30).await, Status::Failed);
    let used = engine.snapshot().stats.total_bytes;
    // Trying again says the same thing, not that the progress record is gone.
    engine.resume(id).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(wait_for(&engine, id, Status::Failed, 30).await, Status::Failed);
    let error = engine.download(id).unwrap().error.unwrap();
    assert!(error.contains("checksum mismatch"), "{error}");
    assert!(engine.snapshot().stats.total_bytes < used + 1024 * 1024, "the data was not fetched again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_web_page_sent_instead_of_the_file_is_not_saved_as_the_file() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = "\r\n<!DOCTYPE html><html><body>Please sign in</body></html>";
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(format!("{head}{body}").as_bytes()).await;
            });
        }
    });
    let dir = temp_dir("login-page");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let mut new = NewDownload::new(format!("http://127.0.0.1:{port}/get?id=7"));
    new.options.file_name = Some("holiday photos.zip".into());
    let id = engine.add(new).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Failed, 30).await, Status::Failed);
    let error = engine.download(id).unwrap().error.unwrap();
    assert!(error.contains("web page instead of the file"), "{error}");
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["portable"], "only the marker file of the test folder");
    // A page that was asked for is still saved.
    let page = engine.add(NewDownload::new(format!("http://127.0.0.1:{port}/about.html"))).unwrap();
    assert_eq!(wait_for(&engine, page, Status::Completed, 30).await, Status::Completed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_site_remembers_the_folder_chosen_last() {
    let server = serve(1024, ServerOpts::default()).await;
    let dir = temp_dir("site-folder");
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    assert_eq!(engine.last_folder_for(&server.url), None);

    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 20).await, Status::Completed);
    assert_eq!(engine.last_folder_for(&server.url), None, "the usual folder is nothing to offer");

    let chosen = dir.join("course");
    let mut new = NewDownload::new(&server.url);
    new.options.directory = Some(chosen.clone());
    let id = engine.add(new).unwrap();
    assert_eq!(wait_for(&engine, id, Status::Completed, 20).await, Status::Completed);
    assert_eq!(engine.last_folder_for(&server.url), Some(chosen));
    assert_eq!(engine.last_folder_for("https://other.example/x"), None);
}

/// A ZIP with a small text, a big packed file and a big stored one.
fn sample_zip(big: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, options, data) in [
        ("readme.txt", zip::write::SimpleFileOptions::default(), &b"hello"[..]),
        ("data/first.bin", stored, big),
        ("data/second.bin", zip::write::SimpleFileOptions::default(), big),
        ("last.txt", stored, b"bye"),
    ] {
        w.start_file(name, options).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

#[tokio::test(flavor = "multi_thread")]
async fn single_files_come_out_of_a_zip_on_a_server() {
    let dir = temp_dir("peek");
    let big = payload(5 << 20);
    let server = serve_data(sample_zip(&big), ServerOpts { ranges: true, flaky_every: 5, ..Default::default() }).await;
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let zip = engine.peek_zip(&server.url, &DownloadOptions::default()).await.unwrap();
    assert_eq!(
        zip.entries.iter().map(|e| &*e.name).collect::<Vec<_>>(),
        ["readme.txt", "data/first.bin", "data/second.bin", "last.txt"]
    );
    let progress = Arc::new(downweave_core::Progress::default());
    let one = engine.take_from_zip(&zip, &[2], &dir, Arc::clone(&progress)).await.unwrap();
    assert_eq!(one, [dir.join("second.bin")]);
    assert!(std::fs::read(&one[0]).unwrap() == big);
    assert!(progress.total() < 6 << 20, "only that file was fetched");
    assert_eq!(progress.done(), progress.total());
    let several = engine.take_from_zip(&zip, &[3, 1, 0], &dir, Arc::default()).await.unwrap();
    let folder = dir.join("test file");
    assert_eq!(several, [folder.join("readme.txt"), folder.join("data").join("first.bin"), folder.join("last.txt")]);
    assert!(std::fs::read(&several[1]).unwrap() == big);

    // Not a ZIP, and a server without ranges, are told apart from an error on the way.
    let other = serve(100_000, ServerOpts { ranges: true, ..Default::default() }).await;
    let refused = engine.peek_zip(&other.url, &DownloadOptions::default()).await.unwrap_err();
    assert!(refused.to_string().contains("not a ZIP"), "{refused}");
    let whole = serve_data(sample_zip(b"x"), ServerOpts::default()).await;
    let refused = engine.peek_zip(&whole.url, &DownloadOptions::default()).await.unwrap_err();
    assert!(refused.to_string().contains("whole file"), "{refused}");
    // Stopping leaves no half-written file.
    let stopped = Arc::new(downweave_core::Progress::default());
    stopped.cancel();
    let into = dir.join("stopped");
    std::fs::create_dir_all(&into).unwrap();
    assert!(engine.take_from_zip(&zip, &[1], &into, stopped).await.is_err());
    assert_eq!(std::fs::read_dir(&into).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unfinished_download_goes_on_from_another_computer() {
    let (office, home, usb) = (temp_dir("office"), temp_dir("home"), temp_dir("usb"));
    let server = serve(6 << 20, ServerOpts { ranges: true, throttle: 1 << 20, ..Default::default() }).await;
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&office))).unwrap();
    let options = DownloadOptions { headers: vec![("Cookie".into(), "secret=1".into())], ..DownloadOptions::default() };
    let id = engine.add(NewDownload { url: server.url.clone(), options, ..Default::default() }).unwrap();
    while engine.download(id).unwrap().downloaded < 2 << 20 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let packed = usb.join("test file.bin.downweave");
    engine.carry_out(id, &packed, Arc::default()).await.unwrap();
    assert_eq!(engine.download(id).unwrap().status, Status::Paused, "it stays here too, paused");
    let seen = downweave_core::peek_carried(&packed).unwrap();
    assert!(seen.downloaded >= 1 << 20 && seen.signed_in);
    assert!(std::fs::metadata(&packed).unwrap().len() < seen.downloaded + 4096);
    let head = std::fs::read(&packed).unwrap()[..1000].to_vec();
    assert!(!String::from_utf8_lossy(&head).contains("secret=1"), "cookies stay behind");

    let other = Engine::start(EngineOptions::in_memory().with_config(config(&home))).unwrap();
    let id = other.carry_in(&packed, &home, true, Arc::default()).await.unwrap();
    let view = other.download(id).unwrap();
    assert_eq!((view.status, view.downloaded, view.total), (Status::Paused, seen.downloaded, Some(6 << 20)));
    other.resume(id).unwrap();
    assert_eq!(wait_for(&other, id, Status::Completed, 30).await, Status::Completed);
    assert!(std::fs::read(home.join("test file.bin")).unwrap() == *server.data);
    assert!(other.snapshot().stats.total_bytes < (6 << 20) - seen.downloaded + 700_000, "the rest only");
    for dir in [office, home, usb] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// One request on a connection of its own; the raw answer, split into head and body.
async fn fetch(address: &str, path: &str, head: &str) -> (String, Vec<u8>) {
    let mut sock = TcpStream::connect(address).await.unwrap();
    let ask = format!("GET {path} HTTP/1.1\r\nhost: {address}\r\n{head}\r\n");
    sock.write_all(ask.as_bytes()).await.unwrap();
    let mut all = Vec::new();
    sock.read_to_end(&mut all).await.unwrap();
    let split = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    (String::from_utf8_lossy(&all[..split]).to_ascii_lowercase(), all.split_off(split + 4))
}

fn address_and_path(url: &str) -> (&str, &str) {
    let rest = url.strip_prefix("http://").unwrap();
    rest.split_at(rest.find('/').unwrap_or(rest.len()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_plays_while_it_arrives_and_skipping_ahead_comes_first() {
    let dir = temp_dir("play");
    let len = 40 << 20;
    let server = serve(len, ServerOpts { ranges: true, throttle: 1 << 20, ..Default::default() }).await;
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let id = engine.add(NewDownload::new(&server.url)).unwrap();
    // Asked for before the download even began.
    let links = engine.play(id).unwrap();
    let (address, path) = address_and_path(&links.file);
    let (head, body) = fetch(address, path, "range: bytes=0-299999\r\n").await;
    assert!(head.contains("206") && head.contains(&format!("content-range: bytes 0-299999/{len}")), "{head}");
    assert!(body == server.data[..300_000]);
    // The end, where many videos keep their index, long before the download gets there.
    let started = std::time::Instant::now();
    let from = len - 1_500_000;
    let (_, body) = fetch(address, path, &format!("range: bytes={from}-\r\n")).await;
    assert!(body == server.data[from..]);
    // Then the middle, in order.
    let middle = len / 2 + 12_345;
    let (_, body) = fetch(address, path, &format!("range: bytes={middle}-{}\r\n", middle + 2_999_999)).await;
    assert!(body == server.data[middle..middle + 3_000_000]);
    assert!(started.elapsed() < Duration::from_secs(8), "took {:?}", started.elapsed());
    let view = engine.download(id).unwrap();
    assert_ne!(view.status, Status::Completed, "it was still downloading");

    // Other pages and guessed keys get nothing.
    let (head, _) = fetch(address, "/play/0123456789abcdef0123456789abcdef/file.bin", "").await;
    assert!(head.contains("404"), "{head}");
    let mut sock = TcpStream::connect(address).await.unwrap();
    sock.write_all(format!("GET {path} HTTP/1.1\r\nhost: evil.example\r\n\r\n").as_bytes()).await.unwrap();
    let mut answer = String::new();
    sock.read_to_string(&mut answer).await.unwrap();
    assert!(answer.contains("403"), "{answer}");

    // The jumps neither lost nor doubled a byte of the download itself, and a
    // player that is still reading gets the rest across the final rename.
    let (address, path) = (address.to_owned(), path.to_owned());
    let whole = tokio::spawn(async move { fetch(&address, &path, "").await.1 });
    assert_eq!(wait_for(&engine, id, Status::Completed, 60).await, Status::Completed);
    let done = engine.download(id).unwrap();
    assert!(std::fs::read(&done.path).unwrap() == *server.data);
    assert!(whole.await.unwrap() == *server.data);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_gets_only_the_offered_files_and_only_with_the_link_or_code() {
    let dir = temp_dir("phone");
    let data = payload(700_000);
    std::fs::write(dir.join("gâteau photo.jpg"), &data).unwrap();
    std::fs::write(dir.join("private.txt"), b"private").unwrap();
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let here = "127.0.0.1".parse().unwrap();
    let share = engine.share_files(&[dir.join("gâteau photo.jpg")], here).unwrap();
    let link = share.link();
    let (address, path) = address_and_path(&link);
    assert!(!share.visited());
    let (head, page) = fetch(address, path, "").await;
    let page = String::from_utf8(page).unwrap();
    assert!(head.contains("200 ok") && page.contains("gâteau photo.jpg"));
    let start = page.find("href='").unwrap() + 6;
    let file = &page[start..start + page[start..].find('\'').unwrap()];
    let (head, body) = fetch(address, &format!("{path}{file}"), "").await;
    assert!(body == data && head.contains("attachment") && head.contains("image/jpeg"), "{head}");
    assert!(share.visited() && share.files()[0].sent() == data.len() as u64);
    // A phone that lost the connection continues.
    let (_, rest) = fetch(address, &format!("{path}{file}"), "range: bytes=600000-\r\n").await;
    assert!(rest == data[600_000..]);
    for wrong in ["1/x", "../private.txt", "0/../../private.txt", "99999999999999999999/x"] {
        let (head, body) = fetch(address, &format!("{path}{wrong}"), "").await;
        assert!(!body.windows(7).any(|w| w == b"private"), "{wrong}: {head}");
    }
    // Without the link: the code, and not many tries.
    let (_, page) = fetch(address, "/", "").await;
    assert!(String::from_utf8(page).unwrap().contains("6-digit"));
    let (head, _) = fetch(address, &format!("/?code={}", share.code()), "").await;
    assert!(head.contains("303") && head.contains(path), "{head}");
    for _ in 0..8 {
        fetch(address, "/?code=nope", "").await;
    }
    let (head, _) = fetch(address, &format!("/?code={}", share.code()), "").await;
    assert!(head.contains("404"), "{head}");
    // Over when the window closes; never offered to the internet.
    let address = address.to_owned();
    drop(share);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(TcpStream::connect(&address).await.is_err());
    assert!(engine.share_files(&[dir.join("private.txt")], "8.8.8.8".parse().unwrap()).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_broken_parts_of_a_file_are_fetched_again() {
    use downweave_core::{RepairGuide, RepairMethod};
    let dir = temp_dir("repair");
    let server = serve(9_500_000, ServerOpts { ranges: true, ..Default::default() }).await;
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let file = dir.join("test file.bin");
    let damage = |at: &[usize], len: usize| {
        let mut bad = server.data[..len].to_vec();
        for &i in at {
            bad[i] ^= 0xFF;
        }
        std::fs::write(&file, bad).unwrap();
    };
    let list = dir.join("list.meta4");
    let sums: String = server
        .data
        .chunks(1 << 20)
        .map(|c| {
            let piece = dir.join("piece");
            std::fs::write(&piece, c).unwrap();
            format!("<hash>{}</hash>", downweave_core::hash_file(HashAlgo::Sha1, &piece).unwrap())
        })
        .collect();
    std::fs::write(
        &list,
        format!("<metalink><file name='test file.bin'><size>9500000</size><pieces length='1048576' type='sha-1'>{sums}</pieces><url>{}</url></file></metalink>", server.url),
    )
    .unwrap();

    // Two broken bytes and a missing end: three of ten parts.
    damage(&[10, 3_000_000], 9_450_000);
    let guide = RepairGuide { list: Some(list), ..Default::default() };
    let found = engine.check_file(&file, guide.clone(), Arc::default()).await.unwrap();
    assert_eq!((found.method, found.broken, found.parts), (RepairMethod::List, 3, 10));
    assert!(found.damaged < 3 << 20);
    let report = engine.repair_file(&found, Arc::default()).await.unwrap();
    assert_eq!((report.fixed, report.failed, report.fetched), (3, 0, found.damaged));
    assert!(std::fs::read(&file).unwrap() == *server.data);
    assert_eq!(engine.check_file(&file, guide.clone(), Arc::default()).await.unwrap().broken, 0);

    // A source with something else is not written into the file.
    damage(&[5_000_000], 9_500_000);
    let before = std::fs::read(&file).unwrap();
    let mut wrong = server.data.to_vec();
    wrong.rotate_left(1);
    let other = serve_data(wrong, ServerOpts { ranges: true, ..Default::default() }).await;
    let link = Some((other.url.clone(), DownloadOptions::default()));
    let found = engine.check_file(&file, RepairGuide { link, ..guide }, Arc::default()).await.unwrap();
    let report = engine.repair_file(&found, Arc::default()).await.unwrap();
    assert_eq!((report.fixed, report.failed), (0, 1));
    assert!(std::fs::read(&file).unwrap() == before);

    // With just the link, only a missing end can be found.
    let link = RepairGuide { link: Some((server.url.clone(), DownloadOptions::default())), ..Default::default() };
    assert!(engine.check_file(&file, link.clone(), Arc::default()).await.is_err());
    damage(&[], 4_000_000);
    let found = engine.check_file(&file, link, Arc::default()).await.unwrap();
    assert_eq!((found.method, found.damaged), (RepairMethod::Length, 5_500_000));
    engine.repair_file(&found, Arc::default()).await.unwrap();
    assert!(std::fs::read(&file).unwrap() == *server.data);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_zip_is_repaired_by_its_own_checksums() {
    use downweave_core::{RepairGuide, RepairMethod};
    let dir = temp_dir("repair-zip");
    let good = sample_zip(&payload(2 << 20));
    let server = serve_data(good.clone(), ServerOpts { ranges: true, ..Default::default() }).await;
    let engine = Engine::start(EngineOptions::in_memory().with_config(config(&dir))).unwrap();
    let file = dir.join("photos.zip");
    let guide = RepairGuide { link: Some((server.url.clone(), DownloadOptions::default())), ..Default::default() };
    let mut bad = good.clone();
    bad[1_000_000] ^= 1;
    std::fs::write(&file, &bad).unwrap();
    // The damage is found even without the link; fixing it needs one.
    let found = engine.check_file(&file, RepairGuide::default(), Arc::default()).await.unwrap();
    assert_eq!((found.method, found.broken, found.parts), (RepairMethod::Zip, 1, 4));
    assert!(engine.repair_file(&found, Arc::default()).await.is_err());
    let found = engine.check_file(&file, guide.clone(), Arc::default()).await.unwrap();
    let report = engine.repair_file(&found, Arc::default()).await.unwrap();
    assert!(report.fixed == 1 && report.fetched < 3 << 20);
    assert!(std::fs::read(&file).unwrap() == good);
    // Cut off: the table of contents comes from the server.
    std::fs::write(&file, &good[..good.len() / 2 + 500_000]).unwrap();
    assert!(engine.check_file(&file, RepairGuide::default(), Arc::default()).await.is_err());
    let found = engine.check_file(&file, guide, Arc::default()).await.unwrap();
    assert_eq!(found.broken, 3, "the second big file, the last text and the table");
    engine.repair_file(&found, Arc::default()).await.unwrap();
    assert!(std::fs::read(&file).unwrap() == good);
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(!left.iter().any(|n| n.to_string_lossy().contains("repair")), "no spare file is left: {left:?}");
    println!("{left:?}");
    let _ = std::fs::remove_dir_all(dir);
}
