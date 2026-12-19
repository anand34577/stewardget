//! Focused acceptance scenarios against a bounded local HTTP fixture.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use stewardget_core::{Config, DownloadOptions, Engine, EngineOptions, NewDownload, Status};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Fixture {
    url: String,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Fixture {
    async fn start(reply: impl Fn(&str, usize) -> Vec<u8> + Send + Sync + 'static) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (seen, reply) = (Arc::clone(&requests), Arc::new(reply));
        let count = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn(async move {
            let mut clients = tokio::task::JoinSet::new();
            loop {
                let accept = tokio::select! {
                    _ = clients.join_next(), if !clients.is_empty() => continue,
                    accept = listener.accept() => accept,
                };
                let Ok((mut socket, _)) = accept else { break };
                let (seen, reply, count) = (Arc::clone(&seen), Arc::clone(&reply), Arc::clone(&count));
                clients.spawn(async move {
                    let mut bytes = Vec::new();
                    let mut buffer = [0; 2048];
                    while !bytes.windows(4).any(|w| w == b"\r\n\r\n") && bytes.len() < 65536 {
                        match tokio::time::timeout(Duration::from_secs(3), socket.read(&mut buffer)).await {
                            Ok(Ok(n)) if n > 0 => bytes.extend_from_slice(&buffer[..n]),
                            _ => return,
                        }
                    }
                    let request = String::from_utf8_lossy(&bytes).to_string();
                    seen.lock().unwrap().push(request.clone());
                    let n = count.fetch_add(1, Ordering::SeqCst);
                    let _ = socket.write_all(&reply(&request, n)).await;
                });
            }
        });
        Self { url, requests, task }
    }
}
fn response(code: u16, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes =
        format!("HTTP/1.1 {code} Test\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n", body.len())
            .into_bytes();
    bytes.extend_from_slice(body);
    bytes
}
fn engine(name: &str) -> Engine {
    let directory = std::env::temp_dir().join(format!("stewardget-exception-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    Engine::start(EngineOptions::in_memory().with_config(Config {
        download_dir: directory,
        auto_categorize: false,
        category_sort_default_applied: true,
        connections: 1,
        auto_retry: 0,
        max_retries: 1,
        read_timeout_secs: 2,
        ..Config::default()
    }))
    .unwrap()
}
async fn settle(engine: &Engine, id: u64) -> Status {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let state = engine.download(id).unwrap().status;
            if matches!(state, Status::Completed | Status::Failed) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_response_requires_confirmation_and_then_saves_zero_bytes() {
    let fixture = Fixture::start(|_, _| response(200, "", b"")).await;
    let engine = engine("empty");
    let info = engine.check_link(&fixture.url, &DownloadOptions::default()).await.unwrap();
    assert_eq!(info.size, Some(0));
    let id = engine.add(NewDownload::new(&fixture.url)).unwrap();
    assert_eq!(settle(&engine, id).await, Status::Failed);
    assert!(engine.download(id).unwrap().error.unwrap().contains("empty file"));
    engine.update_options(id, DownloadOptions { allow_empty: true, ..Default::default() }).unwrap();
    engine.resume(id).unwrap();
    assert_eq!(settle(&engine, id).await, Status::Completed);
    assert_eq!(std::fs::metadata(engine.download(id).unwrap().path).unwrap().len(), 0);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permanent_http_errors_stop_without_retry_storms() {
    for code in [403, 404] {
        let fixture = Fixture::start(move |_, _| response(code, "", b"")).await;
        let engine = engine(&format!("http-{code}"));
        let id = engine.add(NewDownload::new(&fixture.url)).unwrap();
        assert_eq!(settle(&engine, id).await, Status::Failed);
        assert!(engine.download(id).unwrap().error.unwrap().contains(&format!("HTTP {code}")));
        assert_eq!(fixture.requests.lock().unwrap().len(), 1);
        engine.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirects_strip_cookie_and_authorization_and_loops_are_bounded() {
    let target = Fixture::start(|_, _| response(200, "", b"file")).await;
    let destination = target.url.clone();
    let redirect = Fixture::start(move |_, _| response(302, &format!("Location: {destination}\r\n"), b"")).await;
    let engine = engine("redirect");
    let id = engine
        .add(NewDownload {
            url: redirect.url.clone(),
            options: DownloadOptions {
                headers: vec![
                    ("Authorization".into(), "Bearer secret".into()),
                    ("Cookie".into(), "session=secret".into()),
                ],
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
    assert_eq!(settle(&engine, id).await, Status::Completed);
    assert!(redirect.requests.lock().unwrap().iter().any(|r| r.to_lowercase().contains("authorization:")));
    assert!(target.requests.lock().unwrap().iter().all(|r| {
        let r = r.to_lowercase();
        !r.contains("authorization:") && !r.contains("cookie:")
    }));
    let looping = Fixture::start(|_, _| response(302, "Location: /file.bin\r\n", b"")).await;
    let id = engine.add(NewDownload::new(&looping.url)).unwrap();
    assert_eq!(settle(&engine, id).await, Status::Failed);
    assert!(looping.requests.lock().unwrap().len() <= 34);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impossible_size_is_rejected_before_preallocation() {
    let fixture = Fixture::start(|_, _| response(206, "Content-Range: bytes 0-0/18446744073709551615\r\n", b"x")).await;
    let engine = engine("huge");
    let id = engine.add(NewDownload::new(&fixture.url)).unwrap();
    assert_eq!(settle(&engine, id).await, Status::Failed);
    assert!(engine.download(id).unwrap().error.unwrap().contains("disk space"));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_content_range_total_cannot_complete_as_valid_data() {
    let fixture = Fixture::start(|_, n| {
        if n == 0 {
            response(206, "Content-Range: bytes 0-0/4\r\nETag: \"same\"\r\n", b"t")
        } else {
            response(206, "Content-Range: bytes 0-3/8\r\nETag: \"same\"\r\n", b"test")
        }
    })
    .await;
    let engine = engine("range-total");
    let id = engine.add(NewDownload::new(&fixture.url)).unwrap();
    assert_eq!(settle(&engine, id).await, Status::Failed);
    assert!(engine.download(id).unwrap().error.unwrap().contains("remote file changed"));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drag_reordering_preserves_order_and_rejects_unknown_ids_atomically() {
    let engine = engine("order");
    let mut ids = Vec::new();
    for name in ["a", "b", "c"] {
        ids.push(
            engine
                .add(NewDownload { url: format!("https://example.org/{name}"), paused: true, ..Default::default() })
                .unwrap(),
        );
    }
    engine.reorder_before(&ids[1..], ids[0]).unwrap();
    let order = || engine.snapshot().downloads.iter().map(|item| item.id).collect::<Vec<_>>();
    assert_eq!(order(), [ids[1], ids[2], ids[0]]);
    assert!(engine.reorder_before(&[u64::MAX], ids[0]).is_err());
    assert_eq!(order(), [ids[1], ids[2], ids[0]]);
    engine.reorder(ids[0], isize::MAX).unwrap();
    assert_eq!(order(), [ids[1], ids[2], ids[0]]);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_ranges_restart_once_without_ranges_and_record_the_reason() {
    let fixture = Fixture::start(|request, n| {
        if n == 1 {
            return response(416, "Content-Range: bytes */4\r\n", b"");
        }
        if request.to_lowercase().contains("range: bytes=0-0") {
            response(206, "Content-Range: bytes 0-0/4\r\nETag: \"stable\"\r\n", b"t")
        } else {
            response(200, "", b"test")
        }
    })
    .await;
    let engine = engine("416-restart");
    let id = engine.add(NewDownload::new(&fixture.url)).unwrap();
    assert_eq!(settle(&engine, id).await, Status::Completed);
    let download = engine.download(id).unwrap();
    assert_eq!(std::fs::read(&download.path).unwrap(), b"test");
    assert!(!download.resumable);
    assert!(download.notices.iter().any(|notice| notice.contains("HTTP 416")));
    assert!(
        engine.history().iter().any(|entry| entry.id == id && entry.notes.iter().any(|note| note.contains("HTTP 416")))
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permanent_errors_after_acknowledged_bytes_keep_partial_data() {
    for code in [403, 404] {
        let fixture = Fixture::start(move |_, n| match n {
            0 => response(206, "Content-Range: bytes 0-0/4\r\nETag: \"stable\"\r\n", b"t"),
            1 => b"HTTP/1.1 206 Test\r\nContent-Length: 4\r\nContent-Range: bytes 0-3/4\r\nETag: \"stable\"\r\nConnection: close\r\n\r\nte".to_vec(),
            _ => response(code, "", b""),
        }).await;
        let engine = engine(&format!("expired-{code}"));
        let id = engine.add(NewDownload::new(&fixture.url)).unwrap();
        assert_eq!(settle(&engine, id).await, Status::Failed);
        let download = engine.download(id).unwrap();
        let part = std::path::PathBuf::from(format!("{}.vxpart", download.path.display()));
        assert_eq!(&std::fs::read(part).unwrap()[..2], b"te");
        assert!(!download.path.exists());
        assert!(download.error.unwrap().contains(&format!("HTTP {code}")));
        assert_eq!(fixture.requests.lock().unwrap().len(), 3);
        engine.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_changes_preserve_concurrent_queue_limits() {
    let engine = engine("config-merge");
    let original = engine.config();
    let mut external = original.clone();
    external.max_concurrent = 17;
    engine.update_config(external).unwrap();
    let mut draft = original.clone();
    draft.theme = stewardget_core::Theme::Light;
    engine.update_config_changes(&original, draft).unwrap();
    assert_eq!(engine.config().max_concurrent, 17);
    assert_eq!(engine.config().theme, stewardget_core::Theme::Light);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_priority_survives_a_persistent_restart() {
    let folder = std::env::temp_dir().join(format!("stewardget-order-restart-{}", std::process::id()));
    // A portable data folder, so no credential is created on this computer.
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("portable"), b"").unwrap();
    let directory = folder.join("data");
    let options = || EngineOptions {
        data_dir: Some(directory.clone()),
        config: Some(Config { resume_on_start: false, api_enabled: false, mcp_enabled: false, ..Default::default() }),
    };
    let engine = Engine::start(options()).unwrap();
    let mut ids = Vec::new();
    for name in ["a", "b", "c"] {
        ids.push(
            engine
                .add(NewDownload { url: format!("https://example.org/{name}"), paused: true, ..Default::default() })
                .unwrap(),
        );
    }
    engine.reorder_before(&[ids[2]], ids[0]).unwrap();
    engine.shutdown().await;
    drop(engine);
    let engine = Engine::start(options()).unwrap();
    assert_eq!(
        engine.snapshot().downloads.iter().map(|download| download.id).collect::<Vec<_>>(),
        [ids[2], ids[0], ids[1]]
    );
    engine.shutdown().await;
}
