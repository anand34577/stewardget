//! Reads parts of a file on a server, for jobs that need some bytes of it and
//! not the whole: looking into a ZIP, repairing a damaged copy.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use futures_util::{Stream, StreamExt};
use reqwest::header::{self, HeaderMap};
use reqwest::{Client, StatusCode};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::limiter::RateLimiter;
use crate::{Error, probe, task};

/// Bytes asked for in one request.
const CHUNK: u64 = 2 << 20;
const RETRIES: u32 = 5;

/// A file on a server that supports byte ranges.
#[derive(Clone)]
pub(crate) struct Ranged {
    pub client: Client,
    pub url: Url,
    pub headers: HeaderMap,
    pub total: u64,
    pub etag: Option<String>,
    pub limiter: Arc<RateLimiter>,
    /// Bytes fetched, for the statistics and the monthly cap.
    pub moved: Arc<AtomicU64>,
    /// Requests under way at once.
    pub parallel: usize,
    pub timeout: Duration,
    /// Told about every piece as it arrives.
    pub report: Option<Arc<crate::Progress>>,
}

impl Ranged {
    /// The bytes from `start` up to `end`.
    pub async fn read(&self, start: u64, end: u64, stop: &CancellationToken) -> Result<Bytes, Error> {
        let mut parts = std::pin::pin!(self.ordered(start, end, stop));
        let mut all = BytesMut::with_capacity((end - start) as usize);
        while let Some(part) = parts.next().await {
            all.extend_from_slice(&part?);
        }
        Ok(all.freeze())
    }

    /// The same bytes in order, piece by piece, several fetched at a time.
    pub fn ordered(&self, start: u64, end: u64, stop: &CancellationToken) -> impl Stream<Item = Result<Bytes, Error>> {
        let end = end.min(self.total);
        let count = end.saturating_sub(start).div_ceil(CHUNK);
        let (this, stop) = (self.clone(), stop.clone());
        futures_util::stream::iter((0..count).map(move |i| {
            let (this, stop) = (this.clone(), stop.clone());
            let from = start + i * CHUNK;
            async move { this.chunk(from, (from + CHUNK).min(end), &stop).await }
        }))
        .buffered(self.parallel.max(1))
    }

    async fn chunk(&self, start: u64, end: u64, stop: &CancellationToken) -> Result<Bytes, Error> {
        let mut have = BytesMut::with_capacity((end - start) as usize);
        let mut attempt = 0;
        loop {
            let before = have.len();
            let tried = tokio::select! {
                biased;
                _ = stop.cancelled() => return Err(Error::Cancelled),
                r = self.fetch(start, end, &mut have) => r,
            };
            match tried {
                Ok(()) => return Ok(have.freeze()),
                Err(e) if e.is_retryable() && attempt < RETRIES => {
                    if have.len() > before {
                        attempt = 0;
                    }
                    attempt += 1;
                    task::backoff(attempt, e.retry_after(), stop).await?;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// One request for what `have` still misses.
    async fn fetch(&self, start: u64, end: u64, have: &mut BytesMut) -> Result<(), Error> {
        let from = start + have.len() as u64;
        let mut request = self
            .client
            .get(self.url.clone())
            .headers(self.headers.clone())
            .header(header::RANGE, format!("bytes={from}-{}", end - 1));
        if let Some(etag) = &self.etag {
            request = request.header(header::IF_RANGE, etag);
        }
        let response = tokio::time::timeout(self.timeout, request.send()).await.map_err(|_| Error::Timeout)??;
        check_range(&response, from, Some(self.total), self.etag.is_some())?;
        let mut body = response.bytes_stream();
        while (have.len() as u64) < end - start {
            let Some(piece) = tokio::time::timeout(self.timeout, body.next()).await.map_err(|_| Error::Timeout)? else {
                return Err(Error::Network("connection closed early".into()));
            };
            let piece = piece?;
            self.limiter.acquire(piece.len()).await;
            let missing = (end - start) as usize - have.len();
            let piece = &piece[..piece.len().min(missing)];
            self.moved.fetch_add(piece.len() as u64, Ordering::Relaxed);
            if let Some(report) = &self.report {
                report.add(piece.len() as u64);
            }
            have.extend_from_slice(piece);
        }
        Ok(())
    }
}

/// Whether the answer really is the asked-for part of the same file.
pub(crate) fn check_range(
    response: &reqwest::Response,
    from: u64,
    total: Option<u64>,
    has_etag: bool,
) -> Result<(), Error> {
    match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            let range = response.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
            if range.and_then(probe::parse_content_range_start) != Some(from) {
                return Err(Error::RangeIgnored);
            }
            if range.and_then(probe::parse_content_range_total) != total {
                return Err(Error::RemoteChanged);
            }
            Ok(())
        }
        StatusCode::OK if has_etag => Err(Error::RemoteChanged),
        StatusCode::OK => Err(Error::RangeIgnored),
        _ => Err(probe::http_error(response)),
    }
}
