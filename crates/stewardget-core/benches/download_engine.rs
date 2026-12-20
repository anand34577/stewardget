use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use stewardget_core::{Config, Engine, EngineOptions, NewDownload, Status};

const SIZE: u64 = 16 << 20;

struct Server {
    url: String,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("benchmark listener");
        let url = format!("http://{}/bench.bin", listener.local_addr().expect("address"));
        listener.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while !cancel.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut socket, _)) => workers.push(std::thread::spawn(move || -> std::io::Result<()> {
                        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                        let mut request = Vec::new();
                        let mut buffer = [0; 2048];
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 65536 {
                            let n = socket.read(&mut buffer)?;
                            if n == 0 { return Ok(()); }
                            request.extend_from_slice(&buffer[..n]);
                        }
                        let request = String::from_utf8_lossy(&request).to_lowercase();
                        let range = request.lines().find_map(|line| line.strip_prefix("range: bytes="))
                            .and_then(|value| value.trim().split_once('-'))
                            .and_then(|(start, end)| Some((start.parse::<u64>().ok()?, end.parse::<u64>().ok()?)));
                        let (start, end) = range.unwrap_or((0, SIZE - 1));
                        let end = end.min(SIZE - 1);
                        let mut remaining = end - start + 1;
                        write!(socket, "HTTP/1.1 {} OK\r\nContent-Length: {remaining}\r\nContent-Range: bytes {start}-{end}/{SIZE}\r\nETag: \"benchmark\"\r\nConnection: close\r\n\r\n", if range.is_some() {206} else {200})?;
                        let data = [42; 65536];
                        while remaining > 0 {
                            let n = remaining.min(data.len() as u64) as usize;
                            socket.write_all(&data[..n])?;
                            remaining -= n as u64;
                        }
                        Ok(())
                    })),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(1)),
                    Err(_) => break,
                }
                let mut i = 0;
                while i < workers.len() {
                    if workers[i].is_finished() {
                        let _ = workers.swap_remove(i).join();
                    } else {
                        i += 1;
                    }
                }
            }
            for worker in workers {
                let _ = worker.join();
            }
        });
        Self { url, stop, thread: Some(thread) }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().expect("benchmark server");
        }
    }
}

fn engine_benchmark(criterion: &mut Criterion) {
    let server = Server::start();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let directory = std::env::temp_dir().join(format!("stewardget-bench-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("benchmark directory");
    let mut group = criterion.benchmark_group("download_engine");
    group.sample_size(10).warm_up_time(Duration::from_secs(1)).measurement_time(Duration::from_secs(5));
    group.throughput(Throughput::Bytes(SIZE));
    group.bench_function("16MiB_8_connections", |bencher| {
        bencher.iter(|| {
            runtime.block_on(async {
                let config = Config {
                    download_dir: directory.clone(),
                    auto_categorize: false,
                    category_sort_default_applied: true,
                    connections: 8,
                    auto_tune: false,
                    api_enabled: false,
                    mcp_enabled: false,
                    ..Config::default()
                };
                let engine = Engine::start(EngineOptions::in_memory().with_config(config)).expect("engine");
                let id = engine.add(NewDownload::new(&server.url)).expect("add");
                let path = tokio::time::timeout(Duration::from_secs(30), async {
                    loop {
                        let view = engine.download(id).expect("view");
                        match view.status {
                            Status::Completed => break view.path,
                            Status::Failed => panic!("benchmark download failed: {:?}", view.error),
                            _ => tokio::time::sleep(Duration::from_millis(2)).await,
                        }
                    }
                })
                .await
                .expect("download deadline");
                engine.shutdown().await;
                assert_eq!(std::fs::metadata(&path).expect("file").len(), SIZE);
                std::fs::remove_file(path).expect("remove benchmark file");
            })
        })
    });
    group.finish();
    std::fs::remove_dir(directory).expect("remove benchmark directory");
}

criterion_group!(benches, engine_benchmark);
criterion_main!(benches);
