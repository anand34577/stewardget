//! Finding the real files behind video and audio pages.
//!
//! * **yt-dlp**: when the program is installed, it is asked what a page offers
//!   (`yt-dlp -J`) and the direct links it reports are downloaded by
//!   Downweave's own engine, with all its connections, pausing and resuming.
//!   Downweave doesn't bundle or update yt-dlp.
//! * **DASH** (`.mpd`) manifests whose streams are single files are read
//!   directly. Manifests made of many small segments aren't supported.
//!
//! Many sites offer the best quality as a separate video and audio stream. Both
//! are downloaded and joined without re-encoding by `ffmpeg`, if it's installed.
//!
//! The links yt-dlp reports expire (YouTube's after about six hours), so each
//! download remembers its page and format ([`MediaSource`]) and a fresh link
//! can be fetched for it later ([`fresh_link`]).

use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Error, filename};

/// Which stream of a merged download a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Video,
    Audio,
}

/// Marks a download as one half of a video that must be joined with its other
/// half once both have arrived.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mux {
    /// Shared by both halves.
    pub group: String,
    pub stream: Stream,
    /// File name of the joined result.
    pub output: String,
}

/// Where a download found through yt-dlp came from: enough to ask yt-dlp for
/// a fresh link to the same file once the old one has expired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaSource {
    /// The page the video is on.
    pub page: String,
    /// yt-dlp's id of the format ("137", "140-drc").
    pub format_id: String,
}

/// One file of a choice.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaPart {
    pub url: String,
    /// yt-dlp's id for this format; `None` for files read from a DASH manifest.
    pub format_id: Option<String>,
    pub headers: Vec<(String, String)>,
    pub ext: String,
    /// `None`: the file already holds picture and sound (or only sound).
    pub stream: Option<Stream>,
    pub size: Option<u64>,
}

/// Something the user can pick: one file, or a video and an audio file to join.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaOption {
    pub label: String,
    pub parts: Vec<MediaPart>,
    /// Picture height, for ordering.
    pub height: u32,
}

impl MediaOption {
    pub fn needs_merge(&self) -> bool {
        self.parts.len() > 1
    }

    pub fn size(&self) -> Option<u64> {
        self.parts.iter().map(|p| p.size).sum()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub title: String,
    /// The page or manifest that was read.
    pub page: String,
    /// What found it: `yt-dlp` or `DASH manifest`.
    pub source: &'static str,
    pub options: Vec<MediaOption>,
}

/// An executable named `name`. The path the user chose comes first (a folder
/// holding the program is fine too), then `PATH`, then the places installers
/// and package managers put programs, which a running app often doesn't see
/// in its `PATH` until it is restarted.
pub fn find_tool(configured: Option<&Path>, name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    if let Some(p) = configured {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
        if let Some(inside) = [p.join(&exe), p.join("bin").join(&exe)].into_iter().find(|c| c.is_file()) {
            return Some(inside);
        }
    }
    let on_path =
        std::env::var_os("PATH").map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>()).unwrap_or_default();
    on_path.into_iter().chain(common_dirs(name)).map(|d| d.join(&exe)).find(|p| p.is_file())
}

fn common_dirs(name: &str) -> Vec<PathBuf> {
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut dirs = Vec::new();
    if cfg!(windows) {
        if let Some(local) = var("LOCALAPPDATA") {
            dirs.push(local.join("Microsoft").join("WinGet").join("Links"));
        }
        if let Some(home) = var("USERPROFILE") {
            dirs.push(home.join("scoop").join("shims"));
        }
        if let Some(data) = var("ProgramData") {
            dirs.push(data.join("chocolatey").join("bin"));
        }
        // Unpacked by hand or by an installer: `Program Files\yt-dlp`, `Program Files\ffmpeg\bin`.
        let programs = [var("ProgramFiles"), var("LOCALAPPDATA").map(|l| l.join("Programs"))];
        for folder in programs.into_iter().flatten().map(|p| p.join(name)) {
            dirs.push(folder.join("bin"));
            dirs.push(folder);
        }
    } else {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/snap/bin"].map(PathBuf::from));
        if let Some(home) = var("HOME") {
            dirs.push(home.join(".local").join("bin"));
        }
    }
    dirs
}

/// Runs the program with its version option and checks that it really is
/// `name`; returns the version. Blocking (a few seconds at most).
pub fn tool_version(path: &Path, name: &str) -> Result<String, String> {
    let arg = if name == "ffmpeg" { "-version" } else { "--version" };
    let mut cmd = std::process::Command::new(path);
    cmd.arg(arg)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| format!("could not start it: {e}"))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            return Err("it didn't answer in time".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.by_ref().take(4096).read_to_string(&mut out);
    }
    let first = out.lines().next().unwrap_or("").trim();
    parse_version(name, first).ok_or_else(|| format!("that file doesn't look like {name}"))
}

fn parse_version(name: &str, first_line: &str) -> Option<String> {
    if name == "ffmpeg" {
        // "ffmpeg version 7.1-full_build-www.gyan.dev Copyright …"
        let rest = first_line.strip_prefix("ffmpeg version ")?;
        return rest.split_whitespace().next().map(str::to_owned);
    }
    // yt-dlp prints a date such as 2025.09.26.
    let looks_like_date = first_line.len() >= 8
        && first_line.split('.').count() >= 3
        && first_line.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    looks_like_date.then(|| first_line.to_owned())
}

/// What the browser knows about the page, passed on to yt-dlp so pages
/// behind a sign-in, an age check or a consent wall work as they do in the
/// browser. All optional; nothing of it is kept.
#[derive(Debug, Clone, Default)]
pub struct MediaContext {
    /// `Cookie` header value for the page ("a=1; b=2").
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
}

/// A Netscape cookie file for yt-dlp, deleted again when dropped.
struct CookieFile(PathBuf);

impl CookieFile {
    fn write(page: &url::Url, cookies: &str) -> Option<Self> {
        let host = page.host_str()?.to_ascii_lowercase();
        // Cookies the browser sent to this page; offered to the whole site
        // (www.example.com → .example.com) as most video sites call several hosts.
        let domain = format!(".{}", host.strip_prefix("www.").unwrap_or(&host));
        let mut text = String::from("# Netscape HTTP Cookie File\n");
        for pair in cookies.split(';') {
            let Some((name, value)) = pair.trim().split_once('=') else { continue };
            let (name, value) = (name.trim(), value.trim());
            if name.is_empty() || name.contains(['\t', '\n', '\r']) || value.contains(['\t', '\n', '\r']) {
                continue;
            }
            text.push_str(&format!("{domain}\tTRUE\t/\tFALSE\t0\t{name}\t{value}\n"));
        }
        let path = std::env::temp_dir().join(format!("downweave-cookies-{}.txt", crate::util::random_token()));
        // Session cookies: for this user's eyes only, in a file nobody else could have placed there.
        let file = Self(path);
        std::io::Write::write_all(&mut crate::fsio::create_private(&file.0).ok()?, text.as_bytes()).ok()?;
        Some(file)
    }
}

impl Drop for CookieFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What a page or manifest offers.
pub async fn inspect(
    client: &Client,
    ytdlp: Option<&Path>,
    url: &str,
    context: &MediaContext,
) -> Result<MediaInfo, Error> {
    let lower = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    if lower.ends_with(".mpd") {
        let text = manifest(client, url, context).await?;
        let title = filename::from_url(&url::Url::parse(url).map_err(|e| Error::InvalidUrl(e.to_string()))?)
            .map(|n| n.trim_end_matches(".mpd").to_owned())
            .unwrap_or_else(|| "video".into());
        return parse_mpd(&text, url, &title);
    }
    let Some(tool) = ytdlp else {
        return Err(Error::Unsupported(
            "this page needs yt-dlp, which isn't set up yet. Use “Set up yt-dlp” (one click) and try again".into(),
        ));
    };
    let (json, stderr) = run_ytdlp(tool, url, context).await?;
    refuse_unfit(&json)?;
    let mut info = options_from_ytdlp(&json);
    info.page = url.to_owned();
    if info.options.is_empty() {
        let warning = stderr
            .lines()
            .filter_map(|l| l.trim().strip_prefix("WARNING: "))
            .find(|l| !l.is_empty())
            .map(|w| format!(" yt-dlp said: {w}"))
            .unwrap_or_default();
        return Err(Error::Unsupported(format!(
            "the page has a video, but no format Downweave can fetch directly (only small pieces, or protected).{warning}"
        )));
    }
    Ok(info)
}

/// Fetches a DASH manifest, with the browser's sign-in when there is one.
async fn manifest(client: &Client, url: &str, context: &MediaContext) -> Result<String, Error> {
    use futures_util::StreamExt;
    const LARGEST: usize = 8 << 20;
    let mut request = client.get(url);
    for (name, value) in
        [("cookie", &context.cookies), ("user-agent", &context.user_agent), ("referer", &context.referrer)]
    {
        if let Some(value) = value.as_deref().filter(|v| !v.trim().is_empty()) {
            request = request.header(name, value);
        }
    }
    let mut body = request.send().await?.error_for_status()?.bytes_stream();
    let mut text = Vec::new();
    while let Some(chunk) = body.next().await {
        text.extend_from_slice(&chunk?);
        if text.len() > LARGEST {
            return Err(Error::Unsupported("this link is too large to be a video manifest".into()));
        }
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// A fresh link (and the headers to send with it) for one format of a page,
/// after the one a download started with has expired.
pub async fn fresh_link(ytdlp: Option<&Path>, source: &MediaSource) -> Result<(String, Vec<(String, String)>), Error> {
    let tool = ytdlp.ok_or_else(|| Error::Unsupported("yt-dlp isn't set up, so the link can't be renewed".into()))?;
    let (json, _) = run_ytdlp(tool, &source.page, &MediaContext::default()).await?;
    refuse_unfit(&json)?;
    let formats = json.get("formats").and_then(Value::as_array).cloned().unwrap_or_default();
    formats
        .iter()
        .chain(std::iter::once(&json))
        .filter(|f| text(f, "format_id").as_deref() == Some(source.format_id.as_str()))
        .find_map(format_of)
        .map(|f| (f.part.url, f.part.headers))
        .ok_or_else(|| {
            Error::Unsupported(format!(
                "the page no longer offers the format this download was started with ({}); start it again from the page",
                source.format_id
            ))
        })
}

/// A JavaScript runtime yt-dlp can use: YouTube hides most formats (and soon
/// all of them) from a yt-dlp that has none. yt-dlp only looks for deno by
/// itself, so node and bun, which people have far more often, are passed on.
fn js_runtime() -> Option<String> {
    ["deno", "node", "bun"]
        .into_iter()
        .find_map(|name| find_tool(None, name).map(|path| format!("{name}:{}", path.display())))
}

/// Runs `yt-dlp -J` on a page; its JSON and what it wrote to stderr.
async fn run_ytdlp(tool: &Path, url: &str, context: &MediaContext) -> Result<(Value, String), Error> {
    let page = url::Url::parse(url).map_err(|e| Error::InvalidUrl(e.to_string()))?;
    let cookie_file =
        context.cookies.as_deref().filter(|c| !c.trim().is_empty()).and_then(|c| CookieFile::write(&page, c));
    let runtime = js_runtime();
    let run = |with_runtime: bool| {
        let mut cmd = tokio::process::Command::new(tool);
        cmd.args(["-J", "--no-playlist", "--socket-timeout", "20", "--extractor-retries", "2"]);
        if let Some(rt) = runtime.as_deref().filter(|_| with_runtime) {
            cmd.arg("--js-runtimes").arg(rt);
        }
        if let Some(ua) = context.user_agent.as_deref().filter(|u| !u.is_empty()) {
            cmd.arg("--user-agent").arg(ua);
        }
        if let Some(r) = context.referrer.as_deref().filter(|r| r.starts_with("http")) {
            cmd.arg("--referer").arg(r);
        }
        if let Some(f) = &cookie_file {
            cmd.arg("--cookies").arg(&f.0);
        }
        cmd.arg("--").arg(url).stdin(std::process::Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        async move {
            tokio::time::timeout(Duration::from_secs(120), cmd.output())
                .await
                .map_err(|_| Error::Unsupported("yt-dlp took too long to read the page (2 minutes)".into()))?
                .map_err(|e| Error::Io(format!("could not start yt-dlp: {e}")))
        }
    };
    let mut output = run(true).await?;
    // A yt-dlp from before late 2025 doesn't know the option: ask again without it.
    if !output.status.success()
        && runtime.is_some()
        && String::from_utf8_lossy(&output.stderr).contains("no such option: --js-runtimes")
    {
        output = run(false).await?;
    }
    drop(cookie_file);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        return Err(Error::Unsupported(explain_ytdlp_error(&stderr)));
    }
    let json: Value =
        serde_json::from_slice(&output.stdout).map_err(|e| Error::Io(format!("unreadable yt-dlp answer: {e}")))?;
    Ok((single_video(json), stderr))
}

/// A page with exactly one embedded video comes as a playlist of one: the video itself.
fn single_video(mut json: Value) -> Value {
    if let Some(entries) = json.get_mut("entries").and_then(Value::as_array_mut) {
        entries.retain(|e| !e.is_null());
        if entries.len() == 1 {
            return entries.remove(0);
        }
    }
    json
}

/// Playlists and live streams, which can't become one finished file, are
/// refused with a reason instead of "no format found".
fn refuse_unfit(json: &Value) -> Result<(), Error> {
    if text(json, "_type").as_deref() == Some("playlist") || json.get("entries").is_some() {
        return Err(Error::Unsupported(
            "this link is a playlist or channel, not a single video. Open one of its videos and try again".into(),
        ));
    }
    match text(json, "live_status").as_deref() {
        Some("is_live") => Err(Error::Unsupported(
            "this is a live stream, which has no end to download to. Try again once the broadcast is over".into(),
        )),
        Some("is_upcoming") => {
            Err(Error::Unsupported("this video hasn't premiered yet. Try again once it has started".into()))
        }
        _ if json.get("is_live").and_then(Value::as_bool) == Some(true) => Err(Error::Unsupported(
            "this is a live stream, which has no end to download to. Try again once the broadcast is over".into(),
        )),
        _ => Ok(()),
    }
}

/// yt-dlp's last error line, with a hint for the common cases.
fn explain_ytdlp_error(stderr: &str) -> String {
    let last = stderr
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with("ERROR:"))
        .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("yt-dlp failed")
        .trim()
        .trim_start_matches("ERROR: ")
        .to_owned();
    let lower = last.to_ascii_lowercase();
    let hint = if lower.contains("sign in")
        || lower.contains("login")
        || lower.contains("cookies")
        || lower.contains("not a bot")
    {
        " — the site wants a signed-in browser: use the download button on the video in your browser, which brings your sign-in along"
    } else if lower.contains("unsupported url") {
        " — yt-dlp doesn't know this site; play the video in the browser and pick it from the Downweave button there"
    } else if lower.contains("drm") {
        " — the video is copy-protected (DRM) and can't be saved"
    } else if lower.contains("http error 403")
        || lower.contains("unable to extract")
        || lower.contains("nsig")
        || lower.contains("signature")
    {
        " — the site changed something; update yt-dlp (Settings › Integrations › Update) and try again"
    } else {
        ""
    };
    format!("{last}{hint}")
}

/// The standalone yt-dlp build for this computer, as named on its releases page.
pub fn ytdlp_asset() -> Option<&'static str> {
    if cfg!(windows) {
        if cfg!(target_arch = "x86_64") {
            Some("yt-dlp.exe")
        } else if cfg!(target_arch = "aarch64") {
            Some("yt-dlp_arm64.exe")
        } else {
            Some("yt-dlp_x86.exe")
        }
    } else if cfg!(target_os = "macos") {
        Some("yt-dlp_macos")
    } else if cfg!(target_os = "linux") {
        if cfg!(target_arch = "x86_64") {
            Some("yt-dlp_linux")
        } else if cfg!(target_arch = "aarch64") {
            Some("yt-dlp_linux_aarch64")
        } else {
            None
        }
    } else {
        None
    }
}

const YTDLP_RELEASES: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/";

/// Downloads the official standalone yt-dlp into `dir`, checks it against
/// the SHA-256 list published with the release, and returns its path. A
/// standalone copy can update itself (`yt-dlp -U`), which a packaged one
/// often can't; sites change often enough for that to matter.
pub async fn install_ytdlp(client: &Client, dir: &Path) -> Result<PathBuf, Error> {
    use sha2::Digest;
    let asset =
        ytdlp_asset().ok_or_else(|| Error::Unsupported("there is no ready-made yt-dlp for this system".into()))?;
    let get = |name: &str| client.get(format!("{YTDLP_RELEASES}{name}")).timeout(Duration::from_secs(600)).send();
    let sums = get("SHA2-256SUMS").await?.error_for_status()?.text().await?;
    let expected = sums
        .lines()
        .find_map(|l| {
            let (hash, name) = l.split_once(char::is_whitespace)?;
            (name.trim().trim_start_matches('*') == asset).then(|| hash.trim().to_ascii_lowercase())
        })
        .ok_or_else(|| Error::Unsupported(format!("the yt-dlp release lists no {asset}")))?;
    let bytes = get(asset).await?.error_for_status()?.bytes().await?;
    let actual: String = sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        return Err(Error::Io(
            "the downloaded yt-dlp didn't match its published checksum; nothing was installed".into(),
        ));
    }
    std::fs::create_dir_all(dir)?;
    let target = dir.join(if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" });
    let temp = dir.join(format!(".yt-dlp-{}.download", crate::util::random_token()));
    std::fs::write(&temp, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755))?;
    }
    if let Err(e) = crate::fsio::rename(&temp, &target) {
        let _ = std::fs::remove_file(&temp);
        return Err(e.into());
    }
    Ok(target)
}

/// Asks yt-dlp to update itself (`yt-dlp -U`) and returns what it said.
/// Blocking, up to two minutes. Copies installed by a package manager say
/// how to update them instead, which is passed on.
pub fn update_ytdlp(path: &Path) -> Result<String, String> {
    let mut cmd = std::process::Command::new(path);
    cmd.arg("-U")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = run_update(cmd, Duration::from_secs(120))?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let last = text
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with("[debug]"))
        .unwrap_or("")
        .trim_start_matches("ERROR: ")
        .to_owned();
    if out.status.success() {
        return Ok(last);
    }
    let lower = text.to_ascii_lowercase();
    let stuck = lower.contains("permission")
        || lower.contains("access is denied")
        || lower.contains("package manager")
        || lower.contains("pip")
        || lower.contains("you installed yt-dlp")
        || lower.contains("not writable");
    if stuck {
        Err(format!(
            "{last} — this copy of yt-dlp can't update itself (it sits in a protected folder or came from a package manager). Use “Install yt-dlp” to get Downweave's own copy, which can"
        ))
    } else {
        Err(last)
    }
}

/// Keep the child owned until it exits or is killed and reaped on timeout.
/// A dedicated thread permits callers already inside an async runtime.
fn run_update(cmd: std::process::Command, timeout: Duration) -> Result<std::process::Output, String> {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all().build().map_err(|e| format!("could not start update worker: {e}"))?;
        let result = runtime.block_on(async move {
            use tokio::io::AsyncReadExt;
            let mut child = tokio::process::Command::from(cmd).kill_on_drop(true)
                .spawn().map_err(|e| format!("could not start yt-dlp: {e}"))?;
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let out = tokio::spawn(async move {
                let mut bytes = Vec::new();
                if let Some(pipe) = stdout { pipe.take(4 << 20).read_to_end(&mut bytes).await?; }
                Ok::<_, std::io::Error>(bytes)
            });
            let err = tokio::spawn(async move {
                let mut bytes = Vec::new();
                if let Some(pipe) = stderr { pipe.take(4 << 20).read_to_end(&mut bytes).await?; }
                Ok::<_, std::io::Error>(bytes)
            });
            let status = match tokio::time::timeout(timeout, child.wait()).await {
                Ok(result) => result.map_err(|e| format!("could not wait for yt-dlp: {e}")),
                Err(_) => {
                    child.kill().await.map_err(|e| format!("could not stop the timed-out update: {e}"))?;
                    // A helper process can keep the pipes open: don't wait for them.
                    return Err("yt-dlp did not finish updating in time. The update was stopped. Try again or install a fresh copy.".into());
                }
            };
            let stdout = out.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
            let stderr = err.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
            Ok(std::process::Output { status: status?, stdout, stderr })
        });
        runtime.shutdown_background();
        result
    }).join().map_err(|_| "the update worker stopped unexpectedly; try again".to_owned())?
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "none").map(str::to_owned)
}

fn number(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

struct Format {
    part: MediaPart,
    height: u32,
    fps: u32,
    has_video: bool,
    has_audio: bool,
    rate: f64,
    vcodec: String,
    acodec: String,
    /// Delivered as an HLS playlist; Downweave's stream downloader fetches it.
    hls: bool,
    /// The site's own word for the quality ("HD", "high"), when it gives no picture height.
    note: String,
    /// How well a sound track suits the video: the original language before
    /// dubs, then the untouched track before a volume-compressed ("DRC") copy.
    sound: (i64, bool),
    /// yt-dlp lists formats from worst to best: the last word between equals.
    position: usize,
}

/// Files yt-dlp may list among the formats that are neither picture nor sound.
const NOT_MEDIA: &[&str] = &["mhtml", "srt", "vtt", "ass", "ssa", "ttml", "json", "jpg", "jpeg", "png", "webp"];
/// Containers that only ever hold sound.
const SOUND_ONLY: &[&str] = &["m4a", "mp3", "opus", "ogg", "oga", "aac", "flac", "wav", "weba", "mka"];

/// Whether a format has the stream described by `key`. `None` means the site
/// doesn't say, which is common and must not be read as "it has none".
fn has_stream(f: &Value, key: &str) -> Option<bool> {
    f.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(|s| s != "none")
}

/// The `Cookie` header for a format's link, from yt-dlp's `cookies` field:
/// `name=value; Domain=.site; Path=/; …; name2=value2; …`. Only cookies that
/// belong to the link's own site are used.
fn cookie_header(cookies: &str, url: &str) -> Option<String> {
    let host = url::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
    let mut found: Vec<(String, bool)> = Vec::new();
    for field in cookies.split(';').map(str::trim).filter(|f| !f.is_empty()) {
        let (name, value) = field.split_once('=').unwrap_or((field, ""));
        match name.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                if let Some(last) = found.last_mut() {
                    let domain = value.trim().trim_matches('"').trim_start_matches('.').to_ascii_lowercase();
                    last.1 = !domain.is_empty()
                        && (host == domain || host.strip_suffix(&domain).is_some_and(|h| h.ends_with('.')));
                }
            }
            "path" | "expires" | "secure" | "httponly" | "max-age" | "samesite" | "version" | "comment" => {}
            _ if field.contains('=') && !field.contains(['\r', '\n']) => found.push((field.to_owned(), false)),
            _ => {}
        }
    }
    let header: Vec<String> = found.into_iter().filter(|(_, ours)| *ours).map(|(f, _)| f).collect();
    (!header.is_empty()).then(|| header.join("; "))
}

fn format_of(f: &Value) -> Option<Format> {
    let url = text(f, "url")?;
    let protocol = text(f, "protocol").unwrap_or_default();
    // Direct files, and HLS playlists (fetched piece by piece and joined).
    // DASH segment lists and other fragment schemes have no URL that holds
    // the whole stream.
    let hls = protocol.starts_with("m3u8");
    if !hls && !matches!(protocol.as_str(), "https" | "http" | "") {
        return None;
    }
    let ext = text(f, "ext").unwrap_or_else(|| "bin".into()).to_ascii_lowercase();
    // Storyboards, subtitles, and what the site encrypts.
    if NOT_MEDIA.contains(&ext.as_str()) || f.get("has_drm").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let sound_only = SOUND_ONLY.contains(&ext.as_str()) || text(f, "resolution").as_deref() == Some("audio only");
    let has_video = has_stream(f, "vcodec").unwrap_or(!sound_only);
    let has_audio = has_stream(f, "acodec").unwrap_or(true);
    if !has_video && !has_audio {
        return None;
    }
    let mut headers: Vec<(String, String)> = f
        .get("http_headers")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned()))).collect())
        .unwrap_or_default();
    if let Some(cookies) = text(f, "cookies").and_then(|c| cookie_header(&c, &url))
        && !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie"))
    {
        headers.push(("Cookie".into(), cookies));
    }
    // yt-dlp's name for "a video, container not known": nearly always MP4.
    let real_ext = if ext == "unknown_video" { "mp4".into() } else { ext };
    let note = text(f, "format_note").unwrap_or_default();
    let id = text(f, "format_id").unwrap_or_default();
    let compressed = note.to_ascii_lowercase().contains("drc") || id.ends_with("-drc");
    Some(Format {
        part: MediaPart {
            url,
            format_id: text(f, "format_id"),
            headers,
            // A stream is named after its playlist; the engine gives the
            // result its real extension (.ts or .mp4).
            ext: if hls { "m3u8".into() } else { real_ext },
            stream: None,
            size: number(f, "filesize").or_else(|| number(f, "filesize_approx")).map(|n| n as u64),
        },
        height: number(f, "height").unwrap_or(0.0) as u32,
        fps: number(f, "fps").unwrap_or(0.0).round() as u32,
        has_video,
        has_audio,
        rate: number(f, "tbr").or_else(|| number(f, "vbr")).or_else(|| number(f, "abr")).unwrap_or(0.0),
        vcodec: text(f, "vcodec").unwrap_or_default(),
        acodec: text(f, "acodec").unwrap_or_default(),
        hls,
        sound: (number(f, "language_preference").unwrap_or(-1.0) as i64, !compressed),
        note: if note.is_empty() { id } else { note },
        position: 0,
    })
}

/// "H.264", "VP9", "AV1"… from a codec string such as `avc1.640028`.
fn codec_name(codec: &str) -> &'static str {
    let c = codec.to_ascii_lowercase();
    if c.starts_with("avc") || c.starts_with("h264") {
        "H.264"
    } else if c.starts_with("vp09") || c.starts_with("vp9") {
        "VP9"
    } else if c.starts_with("av01") {
        "AV1"
    } else if c.starts_with("hev") || c.starts_with("hvc") || c.starts_with("h265") {
        "HEVC"
    } else if c.starts_with("mp4a") || c == "aac" {
        "AAC"
    } else if c.starts_with("opus") {
        "Opus"
    } else if c.starts_with("vorbis") {
        "Vorbis"
    } else if c.starts_with("mp3") {
        "MP3"
    } else {
        ""
    }
}

/// The container a format's file has, for labels (a stream says so).
fn container(f: &Format) -> String {
    if f.hls { "stream".into() } else { f.part.ext.to_uppercase() }
}

/// "HD", "1200 kbps": what is known of a picture whose height isn't.
fn unknown_quality(f: &Format) -> String {
    let word = f.note.to_ascii_lowercase();
    if matches!(word.as_str(), "sd" | "hd" | "fhd" | "uhd") {
        word.to_uppercase()
    } else if f.rate > 0.0 {
        format!("Video {:.0} kbps", f.rate)
    } else {
        height_label(0)
    }
}

/// How good a sound track says it is, for sites that give no bit rate.
fn sound_words(note: &str) -> i32 {
    let note = note.to_ascii_lowercase();
    if note.contains("high") {
        1
    } else if note.contains("low") {
        -1
    } else {
        0
    }
}

/// "1080p60", "720p".
fn quality(f: &Format) -> String {
    if f.height == 0 {
        return unknown_quality(f);
    }
    let mut q = height_label(f.height);
    if f.height > 0 && f.fps > 30 {
        q.push_str(&f.fps.to_string());
    }
    q
}

/// Order of preference among formats of the same picture height: direct
/// files before streams, MP4 (plays everywhere) before WebM, then bit rate.
fn preference(f: &Format) -> (bool, bool, std::cmp::Reverse<(i64, usize)>) {
    (f.hls, f.part.ext != "mp4", std::cmp::Reverse(((f.rate * 1000.0) as i64, f.position)))
}

/// Turns yt-dlp's JSON into choices: ready-made files, separate video and audio
/// to join, and sound only.
pub(crate) fn options_from_ytdlp(json: &Value) -> MediaInfo {
    let title = text(json, "title").unwrap_or_else(|| "video".into());
    let formats: Vec<Format> = json
        .get("formats")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(format_of).collect())
        .unwrap_or_default();
    // A single-file answer (no formats list) still has a top-level url.
    let mut formats = if formats.is_empty() { format_of(json).into_iter().collect() } else { formats };
    for (i, f) in formats.iter_mut().enumerate() {
        f.position = i;
    }
    let mut options = Vec::new();

    // Files with picture and sound: the preferred one per picture height.
    let mut whole: Vec<&Format> = formats.iter().filter(|f| f.has_video && f.has_audio).collect();
    whole.sort_by_key(|f| preference(f));
    let mut seen = Vec::new();
    for f in whole {
        // Pictures of unknown height are told apart by what the site calls them.
        let key = quality_key(f);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let codec = codec_name(&f.vcodec);
        options.push(MediaOption {
            label: format!(
                "{} · {}{} (picture and sound)",
                quality(f),
                container(f),
                if codec.is_empty() { String::new() } else { format!(" {codec}") }
            ),
            parts: vec![f.part.clone()],
            height: f.height,
        });
    }

    // Separate streams: usually the highest quality. Needs joining.
    let mut audio: Vec<&Format> = formats.iter().filter(|f| f.has_audio && !f.has_video).collect();
    audio.sort_by_key(|f| {
        (f.hls, std::cmp::Reverse((f.sound, (f.rate * 1000.0) as i64, sound_words(&f.note), f.position)))
    });
    let mut video: Vec<&Format> = formats.iter().filter(|f| f.has_video && !f.has_audio).collect();
    video.sort_by_key(|f| preference(f));
    let mut seen = Vec::new();
    for v in video {
        // Same height with picture and sound in one file already listed and
        // at least as good: no need to join anything.
        let key = quality_key(v);
        if seen.contains(&key) {
            continue;
        }
        // MP4 video joins best with AAC; WebM with Opus/Vorbis; otherwise take the best.
        let wants = if v.part.ext == "mp4" { "m4a" } else { "webm" };
        let Some(a) = audio.iter().find(|a| !a.hls && a.part.ext == wants).or_else(|| audio.first()) else { continue };
        seen.push(key);
        let mut vp = v.part.clone();
        let mut ap = a.part.clone();
        vp.stream = Some(Stream::Video);
        ap.stream = Some(Stream::Audio);
        let codec = codec_name(&v.vcodec);
        options.push(MediaOption {
            label: format!(
                "{} · {}{} + {} (joined with ffmpeg)",
                quality(v),
                container(v),
                if codec.is_empty() { String::new() } else { format!(" {codec}") },
                container(a)
            ),
            parts: vec![vp, ap],
            height: v.height,
        });
    }
    options.sort_by_key(|o| std::cmp::Reverse((o.height, o.needs_merge())));

    // Sound only: the best of each kind (AAC in M4A plays everywhere).
    let mut kinds = Vec::new();
    for a in audio.iter().filter(|a| !a.hls).chain(audio.iter().filter(|a| a.hls)) {
        if kinds.contains(&a.part.ext) || kinds.len() >= 3 {
            continue;
        }
        kinds.push(a.part.ext.clone());
        let kbps = if a.rate > 0.0 { format!(" {:.0} kbps", a.rate) } else { String::new() };
        let codec = codec_name(&a.acodec);
        options.push(MediaOption {
            label: format!(
                "Audio only · {}{kbps}{}",
                container(a),
                if codec.is_empty() { String::new() } else { format!(" ({codec})") }
            ),
            parts: vec![a.part.clone()],
            height: 0,
        });
    }
    options.truncate(24);
    MediaInfo { title, page: String::new(), source: "yt-dlp", options }
}

fn quality_key(f: &Format) -> (u32, String) {
    (f.height, if f.height == 0 { unknown_quality(f) } else { String::new() })
}

fn height_label(h: u32) -> String {
    if h == 0 { "Video".into() } else { format!("{h}p") }
}

/// Reads a DASH manifest whose representations are single files (`BaseURL`).
pub(crate) fn parse_mpd(xml: &str, manifest_url: &str, title: &str) -> Result<MediaInfo, Error> {
    let doc =
        roxmltree::Document::parse(xml).map_err(|e| Error::Unsupported(format!("unreadable DASH manifest: {e}")))?;
    let base = url::Url::parse(manifest_url).map_err(|e| Error::InvalidUrl(e.to_string()))?;
    let mut videos: Vec<(u64, u32, MediaPart)> = Vec::new();
    let mut audios: Vec<(u64, MediaPart)> = Vec::new();
    let mut segmented = false;
    // `BaseURL` may sit on the manifest, period, adaptation set or representation.
    let base_url = |n: roxmltree::Node| -> Option<String> {
        n.children().find(|c| c.has_tag_name("BaseURL")).and_then(|c| c.text()).map(|t| t.trim().to_owned())
    };
    for set in doc.descendants().filter(|n| n.has_tag_name("AdaptationSet")) {
        let set_type = set.attribute("contentType").or_else(|| set.attribute("mimeType")).unwrap_or("");
        for rep in set.children().filter(|n| n.has_tag_name("Representation")) {
            let mime = rep.attribute("mimeType").unwrap_or(set_type);
            let has_template =
                rep.descendants().any(|n| n.has_tag_name("SegmentTemplate") || n.has_tag_name("SegmentList"))
                    || set.children().any(|n| n.has_tag_name("SegmentTemplate"));
            let Some(rel) = base_url(rep) else {
                segmented |= has_template;
                continue;
            };
            if has_template {
                segmented = true;
                continue;
            }
            let Ok(url) = base.join(&rel) else { continue };
            let bandwidth = rep.attribute("bandwidth").and_then(|b| b.parse().ok()).unwrap_or(0u64);
            let ext = match mime.split('/').nth(1).unwrap_or("bin") {
                "mp4" => {
                    if mime.starts_with("audio") {
                        "m4a"
                    } else {
                        "mp4"
                    }
                }
                "webm" => "webm",
                other => other,
            }
            .to_owned();
            let mut part =
                MediaPart { url: url.to_string(), format_id: None, headers: Vec::new(), ext, stream: None, size: None };
            if mime.starts_with("video") || set_type.starts_with("video") {
                let height = rep.attribute("height").and_then(|h| h.parse().ok()).unwrap_or(0);
                part.stream = Some(Stream::Video);
                videos.push((bandwidth, height, part));
            } else if mime.starts_with("audio") || set_type.starts_with("audio") {
                part.stream = Some(Stream::Audio);
                audios.push((bandwidth, part));
            }
        }
    }
    if videos.is_empty() && audios.is_empty() {
        return Err(Error::Unsupported(if segmented {
            "this DASH manifest delivers the stream in many small segments, which Downweave can't download yet. If yt-dlp is installed, give it the page address instead".into()
        } else {
            "no downloadable streams found in this manifest".into()
        }));
    }
    audios.sort_by_key(|a| std::cmp::Reverse(a.0));
    videos.sort_by_key(|v| std::cmp::Reverse((v.1, v.0)));
    let mut options = Vec::new();
    for (_, height, v) in &videos {
        let mut parts = vec![v.clone()];
        let mut label = format!("{} · {}", height_label(*height), v.ext.to_uppercase());
        if let Some((_, a)) = audios.first() {
            parts.push(a.clone());
            label.push_str(&format!(" + {} (joined with ffmpeg)", a.ext.to_uppercase()));
        }
        options.push(MediaOption { label, parts, height: *height });
    }
    if let Some((rate, a)) = audios.first() {
        options.push(MediaOption {
            label: format!("Audio only · {} {} kbps", a.ext.to_uppercase(), rate / 1000),
            parts: vec![MediaPart { stream: None, ..a.clone() }],
            height: 0,
        });
    }
    Ok(MediaInfo { title: title.to_owned(), page: manifest_url.to_owned(), source: "DASH manifest", options })
}

/// Joins a video and an audio file into `output` without re-encoding.
pub fn merge(ffmpeg: &Path, video: &Path, audio: &Path, output: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(ffmpeg);
    // The picture of the first file and the sound of the second, whatever else they hold.
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(video)
        .arg("-i")
        .arg(audio)
        .args(["-map", "0:v:0", "-map", "1:a:0", "-c", "copy"])
        .arg(output);
    run_ffmpeg(cmd, output)
}

/// Copies a stream, and its separate sound if there is one, into an MP4 file.
/// The output's name doesn't have to say so.
pub(crate) fn to_mp4(ffmpeg: &Path, video: &Path, sound: Option<&Path>, output: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"]).arg(video);
    match sound {
        Some(sound) => cmd.arg("-i").arg(sound).args(["-map", "0:v:0", "-map", "1:a:0"]),
        None => cmd.args(["-map", "0:v?", "-map", "0:a?"]),
    };
    cmd.args(["-c", "copy", "-movflags", "+faststart", "-f", "mp4"]).arg(output);
    run_ffmpeg(cmd, output)
}

fn run_ffmpeg(mut cmd: std::process::Command, output: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.stdin(std::process::Stdio::null());
    let result = cmd.output()?;
    if result.status.success() && output.is_file() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&result.stderr);
        // Not a finished video: a broken half-file must not look like one.
        let _ = std::fs::remove_file(output);
        Err(std::io::Error::other(msg.lines().last().unwrap_or("ffmpeg failed").to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fmt(id: &str, ext: &str, v: &str, a: &str, height: u32, tbr: f64) -> Value {
        json!({ "format_id": id, "url": format!("https://cdn.test/{id}.{ext}"), "ext": ext, "protocol": "https",
                "vcodec": v, "acodec": a, "height": height, "tbr": tbr, "filesize": 1000 * tbr as u64,
                "http_headers": { "User-Agent": "yt" } })
    }

    #[test]
    fn ytdlp_formats_become_choices() {
        let mut hls = fmt("hls", "mp4", "avc1", "mp4a", 2160, 9000.0);
        hls["protocol"] = json!("m3u8_native");
        let info = options_from_ytdlp(&json!({
            "title": "Demo",
            "formats": [
                fmt("18", "mp4", "avc1", "mp4a", 360, 500.0),
                fmt("137", "mp4", "avc1", "none", 1080, 4000.0),
                fmt("136", "mp4", "avc1", "none", 720, 2000.0),
                fmt("140", "m4a", "none", "mp4a", 0, 128.0),
                fmt("251", "webm", "none", "opus", 0, 160.0),
                hls,
            ]
        }));
        assert_eq!(info.title, "Demo");
        let labels: Vec<_> = info.options.iter().map(|o| o.label.as_str()).collect();
        assert!(labels[0].starts_with("2160p"), "highest first: {labels:?}");
        assert!(labels[1].starts_with("1080p") && labels[1].contains("joined"), "{labels:?}");
        assert!(labels.iter().any(|l| l.starts_with("360p") && l.contains("picture and sound")));
        assert!(labels.iter().any(|l| l.starts_with("Audio only")));
        // An HLS stream is offered (fetched piece by piece by the stream downloader).
        let uhd = info.options.iter().find(|o| o.height == 2160).expect("HLS formats are offered");
        assert!(uhd.label.contains("stream"), "{}", uhd.label);
        assert_eq!(uhd.parts[0].ext, "m3u8");
        let merged = &info.options[1];
        assert_eq!(merged.parts[0].stream, Some(Stream::Video));
        assert_eq!(merged.parts[1].ext, "m4a", "mp4 video pairs with m4a audio");
        assert_eq!(merged.parts[0].headers, vec![("User-Agent".to_owned(), "yt".to_owned())]);
    }

    #[test]
    fn formats_without_codec_details_are_offered() {
        // archive.org, Facebook, media.ccc.de: yt-dlp leaves both codecs out when the site doesn't say.
        let bare = |id: &str, ext: &str, height: Option<u32>| {
            let mut f = json!({ "format_id": id, "url": format!("https://cdn.test/{id}.{ext}"), "ext": ext, "protocol": "https" });
            if let Some(h) = height {
                f["height"] = json!(h);
            }
            f
        };
        let info = options_from_ytdlp(&json!({ "title": "Bare", "formats": [
            bare("a", "ogv", Some(300)), bare("b", "mp4", Some(360)), bare("eng", "srt", None),
        ]}));
        let labels: Vec<_> = info.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["360p · MP4 (picture and sound)", "300p · OGV (picture and sound)"], "no subtitles");

        // Facebook gives neither codec nor size: both qualities stay, the better one first.
        let info = options_from_ytdlp(
            &json!({ "title": "Fb", "formats": [bare("sd", "mp4", None), bare("hd", "mp4", None)] }),
        );
        let labels: Vec<_> = info.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["HD · MP4 (picture and sound)", "SD · MP4 (picture and sound)"]);
    }

    #[test]
    fn sound_streams_without_a_codec_join_with_the_picture() {
        // TED: silent HLS picture, and HLS sound whose codec isn't named.
        let mut video = fmt("hls-2886", "mp4", "avc1.640029", "none", 1080, 2886.0);
        video["protocol"] = json!("m3u8_native");
        let sound = |id: &str, note: &str| {
            json!({ "format_id": id, "url": format!("https://cdn.test/{id}.m3u8"), "ext": "mp4",
                    "protocol": "m3u8_native", "vcodec": "none", "format_note": note })
        };
        let info = options_from_ytdlp(&json!({ "title": "Ted", "formats": [
            sound("audio-high", "high"), sound("audio-low", "low"), sound("audio-medium", "medium"), video,
        ]}));
        let joined = info.options.iter().find(|o| o.needs_merge()).expect("picture and sound are joined");
        assert_eq!(joined.height, 1080);
        assert_eq!(joined.parts[1].format_id.as_deref(), Some("audio-high"));
    }

    #[test]
    fn the_original_sound_wins_over_dubs_and_compressed_copies() {
        let sound = |id: &str, note: &str, lang: i32, tbr: f64| {
            let mut f = fmt(id, "m4a", "none", "mp4a.40.2", 0, tbr);
            f["format_note"] = json!(note);
            f["language_preference"] = json!(lang);
            f
        };
        let info = options_from_ytdlp(&json!({ "title": "Yt", "formats": [
            sound("140-1", "German dubbed", -1, 131.0), sound("140-drc", "medium, DRC", 10, 129.0),
            sound("140", "medium", 10, 129.0), fmt("137", "mp4", "avc1", "none", 1080, 4000.0),
        ]}));
        let joined = info.options.iter().find(|o| o.needs_merge()).unwrap();
        assert_eq!(joined.parts[1].format_id.as_deref(), Some("140"));
    }

    #[test]
    fn protected_formats_are_left_out() {
        let mut f = fmt("1", "mp4", "avc1", "mp4a", 720, 900.0);
        f["has_drm"] = json!(true);
        assert!(options_from_ytdlp(&json!({ "title": "Drm", "formats": [f] })).options.is_empty());
    }

    #[test]
    fn cookies_a_format_needs_are_sent_only_to_their_site() {
        let mut f = fmt("1", "mp4", "avc1", "mp4a", 720, 900.0);
        f["cookies"] = json!(
            "session=abc; Domain=.cdn.test; Path=/; Secure; Expires=2662000149; q=\"x y\"; Domain=cdn.test; Path=/; other=no; Domain=.elsewhere.test; Path=/"
        );
        let info = options_from_ytdlp(&json!({ "title": "C", "formats": [f] }));
        let headers = &info.options[0].parts[0].headers;
        assert_eq!(
            headers.iter().find(|(k, _)| k == "Cookie").map(|(_, v)| v.as_str()),
            Some("session=abc; q=\"x y\"")
        );
    }

    #[test]
    fn a_page_with_one_embedded_video_is_not_a_playlist() {
        let one = json!({ "_type": "playlist", "entries": [null, { "title": "Only", "formats": [fmt("1", "mp4", "avc1", "mp4a", 720, 900.0)] }] });
        let video = single_video(one);
        assert!(refuse_unfit(&video).is_ok());
        assert_eq!(options_from_ytdlp(&video).title, "Only");
        let two = json!({ "_type": "playlist", "entries": [{ "title": "a" }, { "title": "b" }] });
        assert!(refuse_unfit(&single_video(two)).is_err());
    }

    #[test]
    fn direct_files_win_over_streams_and_mp4_over_webm() {
        let mut hls = fmt("hls720", "mp4", "avc1", "mp4a", 720, 9000.0);
        hls["protocol"] = json!("m3u8_native");
        let mut webm = fmt("247", "webm", "vp09.00.40.08", "none", 720, 3000.0);
        webm["fps"] = json!(60);
        let info = options_from_ytdlp(&json!({
            "title": "Pick",
            "formats": [
                hls,
                fmt("22", "mp4", "avc1.64001F", "mp4a.40.2", 720, 1500.0),
                webm,
                fmt("136", "mp4", "avc1.4d401f", "none", 720, 1200.0),
                fmt("140", "m4a", "none", "mp4a.40.2", 0, 128.0),
                fmt("sb0", "mhtml", "none", "none", 0, 0.0),
            ]
        }));
        let whole = info.options.iter().find(|o| !o.needs_merge() && o.height == 720).unwrap();
        assert!(whole.label.contains("MP4") && whole.label.contains("H.264"), "{}", whole.label);
        let joined = info.options.iter().find(|o| o.needs_merge()).unwrap();
        assert!(joined.label.contains("MP4") && !joined.label.contains("60"), "MP4 preferred: {}", joined.label);
        assert!(!info.options.iter().any(|o| o.label.contains("MHTML")), "storyboards are not videos");
    }

    #[test]
    fn playlists_and_live_streams_are_refused_with_a_reason() {
        let e = refuse_unfit(&json!({ "_type": "playlist", "entries": [] })).unwrap_err();
        assert!(e.to_string().contains("playlist"), "{e}");
        let e = refuse_unfit(&json!({ "live_status": "is_live", "formats": [] })).unwrap_err();
        assert!(e.to_string().contains("live stream"), "{e}");
        assert!(refuse_unfit(&json!({ "live_status": "was_live", "formats": [] })).is_ok());
        assert!(refuse_unfit(&json!({ "title": "x", "formats": [] })).is_ok());
    }

    #[test]
    fn formats_keep_their_id_for_renewing_the_link() {
        let info =
            options_from_ytdlp(&json!({ "title": "Id", "formats": [fmt("18", "mp4", "avc1", "mp4a", 360, 500.0)] }));
        assert_eq!(info.options[0].parts[0].format_id.as_deref(), Some("18"));
    }

    #[test]
    fn ytdlp_errors_come_with_a_way_forward() {
        let e = explain_ytdlp_error(
            "[youtube] abc: Downloading webpage\nERROR: [youtube] abc: Sign in to confirm you’re not a bot",
        );
        assert!(e.starts_with("[youtube] abc: Sign in") && e.contains("signed-in browser"), "{e}");
        assert!(explain_ytdlp_error("ERROR: Unsupported URL: https://x.test/").contains("doesn't know this site"));
    }

    #[test]
    fn cookie_files_are_written_for_the_whole_site_and_removed() {
        let page = url::Url::parse("https://www.example.com/watch?v=1").unwrap();
        let path = {
            let f = CookieFile::write(&page, "a=1; b=two=2; bad").unwrap();
            let text = std::fs::read_to_string(&f.0).unwrap();
            assert!(text.contains(".example.com\tTRUE\t/\tFALSE\t0\ta\t1\n"), "{text}");
            assert!(text.contains("\tb\ttwo=2\n"), "{text}");
            f.0.clone()
        };
        assert!(!path.exists(), "removed once dropped");
    }

    #[test]
    fn dash_manifests_with_single_files_are_read() {
        let xml = r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011"><Period>
            <AdaptationSet mimeType="video/mp4">
              <Representation bandwidth="3000000" height="1080"><BaseURL>v1080.mp4</BaseURL></Representation>
              <Representation bandwidth="900000" height="480"><BaseURL>v480.mp4</BaseURL></Representation>
            </AdaptationSet>
            <AdaptationSet mimeType="audio/mp4">
              <Representation bandwidth="128000"><BaseURL>a.m4a</BaseURL></Representation>
            </AdaptationSet></Period></MPD>"#;
        let info = parse_mpd(xml, "https://x.test/dir/stream.mpd", "stream").unwrap();
        assert_eq!(info.options.len(), 3);
        assert_eq!(info.options[0].parts[0].url, "https://x.test/dir/v1080.mp4");
        assert_eq!(info.options[0].parts[1].url, "https://x.test/dir/a.m4a");
        assert!(info.options[2].label.starts_with("Audio only"));
    }

    #[test]
    fn versions_are_recognised_and_other_programs_are_not() {
        assert_eq!(
            parse_version("ffmpeg", "ffmpeg version 7.1-full_build Copyright (c)").as_deref(),
            Some("7.1-full_build")
        );
        assert_eq!(parse_version("yt-dlp", "2025.09.26").as_deref(), Some("2025.09.26"));
        assert!(parse_version("yt-dlp", "Python 3.12.1").is_none());
        assert!(parse_version("ffmpeg", "usage: something").is_none());
    }

    #[test]
    fn a_folder_holding_the_program_counts() {
        let dir = std::env::temp_dir().join(format!("downweave-tool-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let exe = dir.join("bin").join(if cfg!(windows) { "faketool.exe" } else { "faketool" });
        std::fs::write(&exe, b"x").unwrap();
        assert_eq!(find_tool(Some(&dir), "faketool"), Some(exe.clone()));
        assert_eq!(find_tool(Some(&exe), "faketool"), Some(exe));
        assert!(find_tool(Some(&dir.join("nope")), "definitely-not-installed-xyz").is_none());
    }

    #[test]
    fn segmented_manifests_are_refused_with_a_reason() {
        let xml = r#"<MPD><Period><AdaptationSet mimeType="video/mp4">
            <SegmentTemplate media="s$Number$.m4s" duration="4"/>
            <Representation bandwidth="1" height="480"/></AdaptationSet></Period></MPD>"#;
        let e = parse_mpd(xml, "https://x.test/a.mpd", "a").unwrap_err();
        assert!(e.to_string().contains("small segments"), "{e}");
    }

    #[test]
    fn ffmpeg_joins_two_files_when_installed() {
        let Some(ffmpeg) = find_tool(None, "ffmpeg") else { return };
        let dir = std::env::temp_dir().join(format!("downweave-mux-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (v, a, out) = (dir.join("v.mp4"), dir.join("a.m4a"), dir.join("out.mp4"));
        let run = |args: &[&str]| {
            std::process::Command::new(&ffmpeg)
                .args(["-y", "-loglevel", "error"])
                .args(args)
                .status()
                .unwrap()
                .success()
        };
        assert!(run(&["-f", "lavfi", "-i", "testsrc=duration=1:size=64x64:rate=5", v.to_str().unwrap()]));
        assert!(run(&["-f", "lavfi", "-i", "sine=duration=1", "-c:a", "aac", a.to_str().unwrap()]));
        merge(&ffmpeg, &v, &a, &out).unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() > 0);
        assert!(merge(&ffmpeg, &v, &dir.join("missing.m4a"), &dir.join("x.mp4")).is_err());
    }
}

#[cfg(all(test, windows))]
mod update_process_tests {
    use super::*;

    #[test]
    fn update_timeout_stops_the_child_and_captures_success_output() {
        let mut command = std::process::Command::new("powershell.exe");
        command
            .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let started = std::time::Instant::now();
        let error = run_update(command, Duration::from_millis(200)).unwrap_err();
        assert!(error.contains("did not finish"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let mut command = std::process::Command::new("powershell.exe");
        command
            .args(["-NoProfile", "-Command", "[Console]::Out.Write('updated')"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let out = run_update(command, Duration::from_secs(15)).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"updated");
    }
}
