// Downweave browser integration.
//
// Hands browser downloads to the Downweave app over its loopback-only API
// (http://127.0.0.1:<port>). Nothing is ever sent anywhere else.

const ext = globalThis.browser ?? globalThis.chrome;
const VERSION = ext.runtime.getManifest().version;
const BROWSER = detectBrowser();

const DEFAULTS = {
  enabled: true,
  port: 7853,
  token: "",
  // Smaller files stay in the browser (0 = capture everything).
  minSizeKb: 0,
  // Comma-separated extensions the browser should keep handling.
  skipExtensions: "",
  // Comma-separated sites whose downloads stay in the browser ("example.com"
  // also covers its subdomains).
  skipSites: "",
  // The "Download" button over videos (content.js), and sites where it stays away.
  videoButton: true,
  videoButtonSkipSites: "",
  // Say so when a download stays in the browser because Downweave didn't answer.
  notifyKept: true,
  // Private windows too. The browser only shows them to the extension once the
  // user has allowed it there ("Allow in Incognito"), which is the consent.
  privateWindows: true,
};

/** Links Alt+clicked in a page (see content.js), kept in the browser for a few seconds. */
const bypass = new Map();
const BYPASS_MS = 15000;

function stripHash(url) {
  return (url || "").split("#")[0];
}

function bypassed(item) {
  const now = Date.now();
  for (const [url, until] of bypass) if (until < now) bypass.delete(url);
  return [item.url, item.finalUrl].some((u) => u && bypass.has(stripHash(u)));
}

/** Host name of a URL, or "" when it has none. */
function hostOf(url) {
  try {
    return new URL(url).hostname.toLowerCase();
  } catch {
    return "";
  }
}

/** Parses "example.com, *.bank.com" into bare host names. */
function siteList(text) {
  return (text || "")
    .split(/[\s,;]+/)
    .map((s) => s.trim().toLowerCase().replace(/^\*\./, "").replace(/^https?:\/\//, "").replace(/\/.*$/, ""))
    .filter(Boolean);
}

/** `host` is `site` or one of its subdomains. */
function onSite(host, site) {
  return host === site || host.endsWith(`.${site}`);
}

/** Best-effort browser name, shown in Downweave's settings ("Connected to Edge"). */
function detectBrowser() {
  const ua = navigator.userAgent;
  if (/Firefox\//.test(ua)) return "Firefox";
  if (/Edg\//.test(ua)) return "Edge";
  if (/OPR\//.test(ua)) return "Opera";
  if (/Vivaldi\//.test(ua)) return "Vivaldi";
  const brands = (navigator.userAgentData?.brands ?? []).map((b) => b.brand);
  if (navigator.brave || brands.includes("Brave")) return "Brave";
  if (brands.includes("Google Chrome")) return "Chrome";
  return "Chromium";
}

async function settings() {
  return { ...DEFAULTS, ...(await ext.storage.local.get(DEFAULTS)) };
}

function apiUrl(s, path) {
  return `http://127.0.0.1:${s.port}/api/v1/${path}`;
}

function headers(s) {
  const h = {
    "Content-Type": "application/json",
    "X-Downweave-Client": "extension",
    "X-Downweave-Browser": BROWSER,
    "X-Downweave-Extension-Version": VERSION,
  };
  if (s.token) h.Authorization = `Bearer ${s.token}`;
  return h;
}

/** Resolves to `{ ok, version, status }`: whether Downweave answered, and how. */
async function ping() {
  const s = await settings();
  try {
    const r = await fetch(apiUrl(s, "ping"), { headers: headers(s), signal: AbortSignal.timeout(1500) });
    showReachable(true);
    if (!r.ok) return { ok: false, status: r.status };
    const body = await r.json().catch(() => ({}));
    updateSelf(body.version).catch(() => {});
    return { ok: true, version: body.version ?? "" };
  } catch {
    showReachable(false);
    return { ok: false, status: 0 };
  }
}

/**
 * The app rewrites the extension's folder when it is updated, but a browser
 * goes on running the old version, sometimes even after a restart. Loads the
 * new one, once per app version: a copy kept elsewhere can't change that way.
 */
async function updateSelf(appVersion) {
  if (!appVersion || appVersion === VERSION || busy) return;
  const { reloadedFor } = await ext.storage.local.get("reloadedFor");
  if (reloadedFor === appVersion) return;
  const self = await ext.management?.getSelf?.();
  if (self?.installType !== "development") return;
  await ext.storage.local.set({ reloadedFor: appVersion });
  if (!busy) ext.runtime.reload();
}
/** Downloads being handed over right now: no moment to reload. */
let busy = 0;

/**
 * The cookie jar a tab or download belongs to. Firefox names it; Chromium
 * doesn't, and would quietly answer with the normal window's cookies for a
 * private one, whose jar is always "1" there.
 */
function storeOf(source) {
  if (source?.cookieStoreId) return source.cookieStoreId;
  if (!source?.incognito) return undefined;
  return BROWSER === "Firefox" ? "firefox-private" : "1";
}

/** Cookies for `url`; `storeId` picks a Firefox container (or private) cookie jar. */
async function cookieHeader(url, storeId) {
  try {
    const cookies = await ext.cookies.getAll(storeId ? { url, storeId } : { url });
    return cookies.map((c) => `${c.name}=${c.value}`).join("; ") || null;
  } catch {
    return null;
  }
}

/** Most links "Download all links" sends at once. */
const MAX_LINKS = 1500;
/** Endings that are pages, not files. */
const PAGE_EXTENSIONS = new Set(["html", "htm", "xhtml", "php", "asp", "aspx", "jsp", "cgi"]);

/** Why the last request to Downweave failed, in words for the popup. */
let lastFailure = "Downweave did not answer";

/** Remembers what happened to the latest download, for the popup. */
function note(ok, text) {
  ext.storage.local.set({ lastCapture: { at: Date.now(), ok, text } }).catch(() => {});
}

function describeFailure(status) {
  if (status === 401) return "Downweave refused the token; it must match Settings > Browser in Downweave";
  if (status === 403) return "Downweave refused the request";
  if (status) return `Downweave answered with an error (${status})`;
  return "Downweave is not running or the port is wrong";
}

function shortName(item) {
  const name = (item.filename || "").split(/[\\/]/).pop();
  if (name) return name;
  try {
    return decodeURIComponent(new URL(item.finalUrl || item.url).pathname.split("/").pop()) || "a download";
  } catch {
    return "a download";
  }
}

/** The name to show or note down. What a private window downloads is not written into the browser's storage. */
function label(item) {
  return item.incognito ? "a private download" : shortName(item);
}

/** Sends one download to Downweave. Resolves to the API result, or null if Downweave is unreachable. */
async function sendToDownweave({ url, fallbackUrl, fileName, size, referrer, storeId }) {
  const s = await settings();
  const body = {
    url,
    fallback_url: fallbackUrl && fallbackUrl !== url ? fallbackUrl : null,
    file_name: fileName || null,
    size: size > 0 ? size : null,
    referrer: referrer || null,
    user_agent: navigator.userAgent,
    cookies: await cookieHeader(url, storeId),
  };
  const send = () =>
    fetch(apiUrl(s, "downloads"), {
      method: "POST",
      headers: headers(s),
      body: JSON.stringify(body),
      // The browser holds the download meanwhile. Giving up on an app that is
      // only busy would leave it with both.
      signal: AbortSignal.timeout(12000),
    });
  // No connection at all: the app may be restarting or busy with a burst of
  // downloads, so ask again. Once is enough when it wasn't there before either.
  const pauses = reachable ? [300, 900, 1800] : [500];
  const persistent = async () => {
    for (const pause of pauses) {
      try {
        return await send();
      } catch (e) {
        if (e?.name === "TimeoutError") throw e;
        await new Promise((done) => setTimeout(done, pause));
      }
    }
    return send();
  };
  try {
    const r = await persistent();
    showReachable(true);
    if (!r.ok) {
      lastFailure = describeFailure(r.status);
      return null;
    }
    const [result] = await r.json();
    return result ?? null;
  } catch {
    lastFailure = describeFailure(0);
    showReachable(false);
    return null;
  }
}

/** Marks the toolbar button while the app can't be reached: downloads stay in the browser until then. */
function showReachable(yes) {
  ext.action.setTitle({ title: yes ? "Downweave" : "Downweave isn't running: downloads stay in the browser" });
  ext.action.setBadgeBackgroundColor({ color: yes ? "#2f6bdb" : "#b45309" });
  reachable = yes;
  ext.action.setBadgeText({ text: yes ? "" : "off" });
}
let reachable = true;

/**
 * Asks Downweave (yt-dlp) which formats a video page offers. The page's
 * cookies go along, so videos behind a sign-in or an age check work as they
 * do in the browser. Resolves to the app's answer plus `sniffed`, the media
 * this tab played, or `{ offline: true }` when Downweave can't be reached.
 */
async function videoFormats(pageUrl, tab) {
  const s = await settings();
  const sniffed = [...((await mediaOf(tab?.id))?.values() ?? [])]
    .map((m) => ({ ...m, name: mediaName(m, tab) }))
    .sort((a, b) => (a.kind === b.kind ? (b.size || 0) - (a.size || 0) : a.kind === "hls" ? -1 : 1));
  const body = {
    url: pageUrl,
    cookies: await cookieHeader(pageUrl, storeOf(tab)),
    user_agent: navigator.userAgent,
    referrer: tab?.url && tab.url !== pageUrl ? tab.url : null,
  };
  try {
    const r = await fetch(apiUrl(s, "media/inspect"), {
      method: "POST",
      headers: headers(s),
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(130000),
    });
    const data = await r.json().catch(() => ({}));
    if (r.status === 404 && !data.error) {
      return { sniffed, error: "This Downweave is too old for the video button; update it." };
    }
    if (!r.ok) return { sniffed, error: data.error || describeFailure(r.status), ytdlp: data.ytdlp };
    return { ...data, sniffed };
  } catch (e) {
    if (e?.name === "TimeoutError") return { sniffed, error: "Downweave took too long to read the page." };
    return { sniffed, offline: true };
  }
}

/** Downloads one format from a `videoFormats` answer. */
async function videoDownload(token, index, tab) {
  const s = await settings();
  try {
    const r = await fetch(apiUrl(s, "media/download"), {
      method: "POST",
      headers: headers(s),
      body: JSON.stringify({ token, index }),
      signal: AbortSignal.timeout(8000),
    });
    const data = await r.json().catch(() => ({}));
    if (!r.ok) return { ok: false, error: data.error || describeFailure(r.status) };
    note(true, `Sent ${tab?.incognito ? "a private download" : data.title || "a video"} to Downweave`);
    return { ok: true };
  } catch {
    return { ok: false, error: describeFailure(0) };
  }
}

/**
 * Sends every link of a tab to Downweave, which shows them in a list to pick from.
 * Resolves to `{ sent, total }` (at most MAX_LINKS are sent), or null when
 * the page can't be read (browser pages, the web store) or Downweave is unreachable.
 * With `selection`, only the links in the selected part of that frame are sent.
 */
async function sendAllLinks(tab, selection = null) {
  if (!tab?.id) return null;
  let links;
  try {
    const [frame] = await ext.scripting.executeScript({
      target: selection ? { tabId: tab.id, frameIds: [selection.frameId] } : { tabId: tab.id },
      func: collectLinks,
      args: [Boolean(selection)],
    });
    links = frame?.result ?? [];
  } catch {
    return null;
  }
  const total = links.length;
  // Files before pages, so that a long page loses only links that are rarely wanted.
  const isFile = (url) => {
    const ext = extensionOf(new URL(url).pathname);
    return ext !== "" && !PAGE_EXTENSIONS.has(ext);
  };
  const files = links.filter(isFile);
  links = [...files, ...links.filter((url) => !isFile(url))].slice(0, MAX_LINKS);
  if (!links.length) return { sent: 0, total: 0 };
  const s = await settings();
  // One cookie lookup per site, not per link.
  const cookies = new Map();
  const items = [];
  for (const url of links) {
    let origin = "";
    try {
      origin = new URL(url).origin;
    } catch {
      continue;
    }
    if (!cookies.has(origin)) cookies.set(origin, await cookieHeader(url, storeOf(tab)));
    items.push({ url, referrer: tab.url || null, user_agent: navigator.userAgent, cookies: cookies.get(origin) });
  }
  try {
    const r = await fetch(apiUrl(s, "downloads"), {
      method: "POST",
      headers: headers(s),
      body: JSON.stringify({ items }),
      signal: AbortSignal.timeout(15000),
    });
    return r.ok ? { sent: items.length, total } : null;
  } catch {
    return null;
  }
}

/** Runs in the page: its http(s) links and media sources, without duplicates. */
function collectLinks(selected) {
  const page = location.href.split("#")[0];
  const seen = new Set();
  const out = [];
  const add = (raw) => {
    if (!raw) return;
    let url;
    try {
      url = new URL(raw, document.baseURI);
    } catch {
      return;
    }
    if (url.protocol !== "http:" && url.protocol !== "https:") return;
    url.hash = "";
    const href = url.href;
    if (href === page || seen.has(href)) return;
    seen.add(href);
    out.push(href);
  };
  if (selected) {
    const selection = getSelection();
    for (const a of document.querySelectorAll("a[href]")) if (selection.containsNode(a, true)) add(a.getAttribute("href"));
    // Addresses written as plain text, without the punctuation around them.
    const text = selection.toString();
    for (const m of text.match(/https?:\/\/[^\s<>"']+/gi) ?? []) add(m.replace(/[),.;:!?\]]+$/, ""));
    return out;
  }
  document.querySelectorAll("a[href], area[href]").forEach((a) => add(a.getAttribute("href")));
  document.querySelectorAll("img[src], video[src], audio[src], source[src]").forEach((m) => add(m.getAttribute("src")));
  return out;
}

function extensionOf(name) {
  const base = (name || "").split(/[\\/]/).pop().toLowerCase();
  const i = base.lastIndexOf(".");
  return i > 0 ? base.slice(i + 1) : "";
}

/** Why this download stays in the browser, in words for the popup, or "" when it doesn't. */
function keepReason(item, s) {
  if (!s.enabled) return "capturing is switched off";
  if (item.incognito && !s.privateWindows) return "you keep private windows' downloads in the browser";
  const url = item.finalUrl || item.url;
  if (!/^https?:/i.test(url)) return "the page made the file itself, so there is no link to it"; // blob:, data:
  if (s.minSizeKb > 0 && item.totalBytes > 0 && item.totalBytes < s.minSizeKb * 1024) return "it is below your size limit";
  const skip = s.skipExtensions
    .split(/[\s,;]+/)
    .map((e) => e.trim().replace(/^\./, "").toLowerCase())
    .filter(Boolean);
  let path = "";
  try {
    path = new URL(url).pathname;
  } catch {
    return "its address can't be read";
  }
  const ext_ = extensionOf(item.filename) || extensionOf(path);
  if (ext_ && skip.includes(ext_)) return `you keep .${ext_} files in the browser`;
  // Sites the user excluded: the file's own host or the page it came from.
  const sites = siteList(s.skipSites);
  const hosts = [hostOf(url), hostOf(item.referrer)].filter(Boolean);
  if (sites.some((site) => hosts.some((h) => onSite(h, site)))) return "you keep this site's downloads in the browser";
  return bypassed(item) ? "you held Alt" : "";
}

// ---- Downloads that answer a form (POST) ---------------------------------------
//
// Downweave can only repeat a plain GET. A file returned for a submitted form
// (search exports, invoices, "generate report") would come back wrong or as an
// error, so those downloads stay in the browser. Most such buttons only redirect
// to the file, though, and that address is a plain GET: it is taken over.

/** Page and frame URLs recently requested with POST → when that stops mattering. */
const posted = new Map();
const POST_MS = 60000;

ext.webRequest.onBeforeRequest.addListener(
  (d) => {
    // Fires for every step of a redirect, with the method of that step.
    if (d.method !== "POST") {
      posted.delete(stripHash(d.url));
      return;
    }
    const now = Date.now();
    for (const [url, until] of posted) if (until < now) posted.delete(url);
    posted.set(stripHash(d.url), now + POST_MS);
  },
  { urls: ["http://*/*", "https://*/*"], types: ["main_frame", "sub_frame"] },
);

/** `url` was last requested by submitting a form. */
function wasPosted(url) {
  return Boolean(url) && (posted.get(stripHash(url)) ?? 0) > Date.now();
}

// ---- Media on the page (video and audio files, HLS streams) ---------------------

/** Most media entries kept per tab. */
const MAX_MEDIA = 40;
/** tabId → Map(url → { url, kind: "file" | "hls", type, size, at }) */
const media = new Map();

const MEDIA_EXT = ["mp4", "m4v", "webm", "mkv", "mov", "mp3", "m4a", "ogg", "oga", "opus", "flac", "wav", "aac"];
/** Pieces of a stream: never worth listing on their own. */
const SEGMENT_EXT = ["ts", "m4s", "cmfv", "cmfa", "fmp4"];

function headerValue(headers, name) {
  return headers?.find((h) => h.name.toLowerCase() === name)?.value ?? "";
}

/** What a response is, as far as the media list is concerned, or null. */
function classify(url, headers) {
  const type = headerValue(headers, "content-type").split(";")[0].trim().toLowerCase();
  let path = "";
  try {
    path = new URL(url).pathname.toLowerCase();
  } catch {
    return null;
  }
  const ext_ = extensionOf(path);
  if (type.includes("mpegurl") || ext_ === "m3u8") return { kind: "hls", type: "HLS stream" };
  if (SEGMENT_EXT.includes(ext_) || type === "video/mp2t" || type === "video/iso.segment") return null;
  const range = headerValue(headers, "content-range");
  const total = Number(range.split("/")[1]) || Number(headerValue(headers, "content-length")) || 0;
  const isMedia = type.startsWith("video/") || type.startsWith("audio/") || MEDIA_EXT.includes(ext_);
  // Tiny responses are previews, sounds and probes, not something to save.
  if (!isMedia || (total > 0 && total < 300 * 1024)) return null;
  return { kind: "file", type: type || ext_, size: total };
}

// The service worker is stopped when idle, which emptied the list (and the
// badge) after half a minute; it is kept in session storage as well.
const session = ext.storage.session;
const saveTimers = new Map();

/** The media entries of a tab, reloaded after the service worker restarted. */
async function mediaOf(tabId) {
  if (!media.has(tabId) && session) {
    const key = `media:${tabId}`;
    const saved = (await session.get(key).catch(() => ({})))[key];
    if (Array.isArray(saved) && !media.has(tabId)) media.set(tabId, new Map(saved.map((m) => [m.url, m])));
  }
  return media.get(tabId);
}

function saveMedia(tabId) {
  if (!session) return;
  clearTimeout(saveTimers.get(tabId));
  saveTimers.set(
    tabId,
    setTimeout(() => {
      saveTimers.delete(tabId);
      const key = `media:${tabId}`;
      const list = [...(media.get(tabId)?.values() ?? [])];
      (list.length ? session.set({ [key]: list }) : session.remove(key)).catch(() => {});
    }, 300),
  );
}

ext.webRequest.onHeadersReceived.addListener(
  async (d) => {
    if (d.tabId < 0 || d.statusCode >= 400) return;
    const found = classify(d.url, d.responseHeaders);
    if (!found) return;
    const url = stripHash(d.url);
    const list = (await mediaOf(d.tabId)) ?? new Map();
    const known = list.get(url);
    // Players fetch the same file in many ranges; keep one entry with the real size.
    list.set(url, { url, ...found, size: Math.max(found.size ?? 0, known?.size ?? 0), at: known?.at ?? Date.now() });
    while (list.size > MAX_MEDIA) list.delete(list.keys().next().value);
    media.set(d.tabId, list);
    saveMedia(d.tabId);
    showMediaCount(d.tabId);
  },
  { urls: ["http://*/*", "https://*/*"], types: ["media", "xmlhttprequest", "object", "other"] },
  ["responseHeaders"],
);

function showMediaCount(tabId) {
  const n = media.get(tabId)?.size ?? 0;
  ext.action.setBadgeBackgroundColor({ color: "#2f6bdb", tabId }).catch?.(() => {});
  ext.action.setBadgeText({ text: n ? String(n) : "", tabId }).catch?.(() => {});
}

// A new page starts with an empty list.
ext.tabs.onUpdated.addListener((tabId, change) => {
  if (change.status === "loading" && change.url) {
    media.set(tabId, new Map());
    saveMedia(tabId);
    showMediaCount(tabId);
  }
});
ext.tabs.onRemoved.addListener((tabId) => {
  media.set(tabId, new Map());
  saveMedia(tabId);
  media.delete(tabId);
});

/** A file name for a media entry: the URL's own name when it has one, else the page title. */
function mediaName(entry, tab) {
  let base = "";
  try {
    base = decodeURIComponent(new URL(entry.url).pathname.split("/").pop() || "");
  } catch {
    /* keep empty */
  }
  const generic = /^(index|master|playlist|manifest|videoplayback|video|media|stream|chunklist.*)\.\w+$/i;
  const title = (tab?.title || "video").replace(/[\\/:*?"<>|]+/g, " ").replace(/\s+/g, " ").trim().slice(0, 120);
  if (entry.kind === "hls") return `${title}.m3u8`; // Downweave picks .ts or .mp4 for the result
  if (base && extensionOf(base) && !generic.test(base)) return base;
  const ext_ = MEDIA_EXT.find((e) => entry.type.includes(e)) || (entry.type.startsWith("audio/") ? "mp3" : "mp4");
  return `${title}.${ext_}`;
}

/** Downloads already handled, so one is never sent twice. */
const handled = new Set();

/** Sends a browser download to Downweave. Resolves to whether Downweave took it. */
async function handOver(item) {
  busy++;
  try {
    return await sendItem(item);
  } finally {
    // Time to drop or resume the browser's copy.
    setTimeout(() => busy--, 3000);
  }
}

async function sendItem(item) {
  // The link as clicked, not where it redirected to: signed redirects
  // (GitHub releases, S3, CDNs) expire within minutes, which would break a
  // long or resumed download. Downweave falls back to the final address when
  // the link was a one-time one.
  // A link that was a submitted form only led to the file; asking it again would not.
  const usable = /^https?:/i.test(item.url || "") && !wasPosted(item.url);
  const original = usable ? item.url : item.finalUrl;
  const result = await sendToDownweave({
    url: original,
    fallbackUrl: item.finalUrl,
    fileName: item.filename,
    size: item.totalBytes > 0 ? item.totalBytes : item.fileSize,
    referrer: item.referrer,
    storeId: storeOf(item),
  });
  if (result) {
    setBadge(result.action === "refreshed" ? "↻" : "✓");
    note(true, `Sent ${label(item)} to Downweave`);
  } else {
    setBadge("!");
    note(false, `${lastFailure}; the browser kept ${label(item)}`);
    remember(item.id, lastFailure);
  }
  return Boolean(result);
}

async function dropBrowserCopy(id) {
  try {
    await ext.downloads.cancel(id);
  } catch {
    /* already gone */
  }
  try {
    await ext.downloads.erase({ id });
  } catch {
    /* ignore */
  }
}

// ---- Downloads that stayed in the browser ---------------------------------------

/** Most downloads whose reason is kept. */
const MAX_KEPT = 50;
/** Changes to the list, one after another: several downloads often start together. */
let keptQueue = Promise.resolve();

/** Notes why a download stayed in the browser, for the popup. `final`: it can't be moved either. */
function remember(id, reason, final = false) {
  if (!session) return;
  keptQueue = keptQueue
    .then(async () => {
      const { kept = {} } = await session.get("kept");
      kept[id] = { reason, final };
      const ids = Object.keys(kept).sort((a, b) => a - b);
      for (const old of ids.slice(0, -MAX_KEPT)) delete kept[old];
      await session.set({ kept });
    })
    .catch(() => {});
}

/** Unfinished downloads of the browser, newest first, for the popup. */
async function browserDownloads() {
  const items = await ext.downloads.search({ orderBy: ["-startTime"], limit: 60 });
  const { privateWindows } = await settings();
  await keptQueue;
  const kept = session ? ((await session.get("kept").catch(() => ({}))).kept ?? {}) : {};
  return items
    .filter((d) => d.state !== "complete" && d.error !== "USER_CANCELED" && (privateWindows || !d.incognito))
    .slice(0, 12)
    .map((d) => {
      const url = d.finalUrl || d.url;
      const why = kept[d.id];
      const linkless = !/^https?:/i.test(url);
      return {
        id: d.id,
        name: shortName(d),
        host: hostOf(url),
        received: d.bytesReceived,
        total: d.totalBytes > 0 ? d.totalBytes : 0,
        stopped: d.state === "interrupted",
        reason: linkless ? "The page made this file itself, so there is no link to move" : (why?.reason ?? ""),
        movable: !linkless && !why?.final,
      };
    });
}

/**
 * Moves a download the browser already started to Downweave. The browser's
 * copy waits meanwhile and goes on when Downweave can't take it.
 * Resolves to `{ ok, error }`.
 */
async function transfer(id) {
  const [item] = await ext.downloads.search({ id });
  if (!item) return { ok: false, error: "The browser no longer has this download" };
  if (item.state === "complete") return { ok: false, error: "The browser has already finished it" };
  if (!/^https?:/i.test(item.finalUrl || item.url)) return { ok: false, error: "This file has no link to move" };
  handled.add(id);
  const running = item.state === "in_progress" && !item.paused;
  if (running) await ext.downloads.pause(id).catch(() => {});
  if (await handOver(item)) {
    await dropBrowserCopy(id);
    return { ok: true };
  }
  if (running) await ext.downloads.resume(id).catch(() => {});
  return { ok: false, error: lastFailure };
}

/** Moves every download that can be moved. Resolves to `{ moved, failed, error }`. */
async function transferAll() {
  const out = { moved: 0, failed: 0, error: "" };
  for (const d of (await browserDownloads()).filter((d) => d.movable)) {
    const r = await transfer(d.id).catch(() => ({ ok: false, error: "The browser didn't allow it" }));
    if (r.ok) out.moved++;
    else {
      out.failed++;
      out.error = r.error;
      if (!reachable) break; // the others would only wait for nothing
    }
  }
  return out;
}

/**
 * Starts the app with its `downweave:` address, which the installers register.
 * The browser asks the user first. Resolves to whether Downweave answers.
 */
async function startDownweave() {
  if ((await ping()).ok) return true;
  const tab = await ext.tabs.create({ url: "downweave:start" }).catch(() => null);
  if (!tab) return false;
  let ok = false;
  for (let i = 0; i < 25 && !ok; i++) {
    await new Promise((done) => setTimeout(done, 1000));
    ok = (await ping()).ok;
  }
  // Only the empty tab opened above; not one the user has gone on with.
  const now = await ext.tabs.get(tab.id).catch(() => null);
  if (now && !/^https?:/i.test(now.url || "")) await ext.tabs.remove(tab.id).catch(() => {});
  return ok;
}

const KEPT_NOTE = "downweave-kept-";

/** Tells the user that the browser is downloading, with a way to change that. */
async function notifyKept(item) {
  if (!ext.notifications || !(await settings()).notifyKept) return;
  const [now] = await ext.downloads.search({ id: item.id }).catch(() => []);
  if (now?.state !== "in_progress") return; // finished already: nothing to move
  const options = {
    type: "basic",
    iconUrl: ext.runtime.getURL("icons/icon128.png"),
    title: "The browser is downloading this file",
    message: `${label(now)}\n${lastFailure}.`,
  };
  // Firefox has no buttons on notifications; a click on it does the same.
  if (BROWSER !== "Firefox") options.buttons = [{ title: "Move to Downweave" }];
  await ext.notifications.create(KEPT_NOTE + item.id, options);
}

async function moveFromNotification(noteId) {
  if (!noteId.startsWith(KEPT_NOTE)) return;
  ext.notifications.clear(noteId);
  await startDownweave();
  const r = await transfer(Number(noteId.slice(KEPT_NOTE.length)));
  if (r.ok) return;
  await ext.notifications.create({
    type: "basic",
    iconUrl: ext.runtime.getURL("icons/icon128.png"),
    title: "Couldn't move the download",
    message: `${r.error}. Open Downweave, then use its button in the toolbar to move the download.`,
  });
}
ext.notifications?.onClicked.addListener(moveFromNotification);
ext.notifications?.onButtonClicked?.addListener(moveFromNotification);

/** Whether this download should go to Downweave at all. */
async function wanted(item) {
  if (handled.has(item.id)) return false;
  // Claimed before the first wait: on a busy computer both listeners get here at once.
  handled.add(item.id);
  const s = await settings();
  if (item.state !== "in_progress") return false;
  const form = wasPosted(item.finalUrl || item.url);
  const why = keepReason(item, s) || (form && "it answers a form, which can't be repeated");
  if (why) {
    remember(item.id, why[0].toUpperCase() + why.slice(1), form);
    note(true, `Kept ${label(item)} in the browser: ${why}`);
    return false;
  }
  return true;
}

/** Holds a running download while Downweave is asked, and drops the browser's copy when it says yes. */
async function holdAndHandOver(item) {
  if (!(await wanted(item))) return;
  await ext.downloads.pause(item.id).catch(() => {}); // already finished or not pausable
  // A tiny file can finish before the pause lands; then the browser already has it.
  const [now] = await ext.downloads.search({ id: item.id }).catch(() => []);
  if (now && now.state !== "in_progress") return;
  if (await handOver(now ?? item)) {
    await dropBrowserCopy(item.id);
  } else {
    await ext.downloads.resume(item.id).catch(() => {});
    notifyKept(item).catch(() => {});
  }
}

if (ext.downloads.onDeterminingFilename) {
  // Chromium: the browser waits for this listener before it shows a Save As
  // dialog or its download bubble, however long the service worker took to
  // wake up. (Reacting in `onCreated` raced with both, so the browser's own
  // dialog appeared some of the time.) The item also carries the name the
  // browser settled on, from `Content-Disposition`, instead of an empty one.
  const announced = new Set();
  ext.downloads.onDeterminingFilename.addListener((item, suggest) => {
    announced.add(item.id);
    const proceed = () => {
      try {
        suggest();
      } catch {
        /* the download is gone */
      }
    };
    (async () => {
      if (!(await wanted(item))) return proceed();
      if (await handOver(item)) {
        // Cancelled before any name was confirmed: no dialog, no bubble.
        await dropBrowserCopy(item.id);
      } else {
        proceed(); // Downweave could not take it: the browser carries on, nothing is lost.
        notifyKept(item).catch(() => {});
      }
    })().catch(proceed);
    return true; // answering asynchronously
  });

  // The browser doesn't ask about every download: not when the name is already
  // fixed, and some Chromium browsers leave it out now and then. Those are
  // taken over a moment later. "Save page as" also counts as a download, and
  // what another extension saves is its own business: both stay.
  const NET_MS = 300;
  const PAGE_TYPES = ["text/html", "application/xhtml+xml", "multipart/related", "message/rfc822"];
  ext.downloads.onCreated.addListener((item) => {
    if (item.state !== "in_progress" || item.byExtensionId) return;
    setTimeout(async () => {
      if (announced.has(item.id) || handled.has(item.id)) return;
      const [now] = await ext.downloads.search({ id: item.id }).catch(() => []);
      if (now?.state === "in_progress" && !PAGE_TYPES.includes(now.mime)) await holdAndHandOver(now);
    }, NET_MS);
  });
} else {
  // Firefox has no such event: hold the download while Downweave is asked.
  ext.downloads.onCreated.addListener(holdAndHandOver);
}

function setBadge(text) {
  ext.action.setBadgeBackgroundColor({ color: "#2f6bdb" });
  ext.action.setBadgeText({ text });
  setTimeout(() => showReachable(reachable), 2500);
}

function setup() {
  ext.contextMenus.removeAll(() => {
    ext.contextMenus.create({
      id: "downweave-link",
      title: "Download with Downweave",
      contexts: ["link", "image", "video", "audio"],
    });
    ext.contextMenus.create({
      id: "downweave-all",
      title: "Download all links with Downweave…",
      contexts: ["page"],
    });
    ext.contextMenus.create({
      id: "downweave-selection",
      title: "Download selected links with Downweave…",
      contexts: ["selection"],
    });
    // On the toolbar button.
    ext.contextMenus.create({
      id: "downweave-move",
      title: "Move browser downloads to Downweave",
      contexts: ["action"],
    });
  });
  // A ping every minute lets Downweave show "Connected" in its settings.
  ext.alarms.create("downweave-ping", { periodInMinutes: 1 });
  ping();
}
ext.runtime.onInstalled.addListener(setup);
ext.runtime.onStartup?.addListener(setup);
ext.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "downweave-ping") ping();
});

ext.contextMenus.onClicked.addListener(async (info, tab) => {
  if (info.menuItemId === "downweave-move") {
    const r = await transferAll();
    setBadge(r.failed ? "!" : String(r.moved));
    return;
  }
  if (info.menuItemId === "downweave-all" || info.menuItemId === "downweave-selection") {
    const selection = info.menuItemId === "downweave-selection";
    const sent = await sendAllLinks(tab, selection ? { frameId: info.frameId ?? 0 } : null);
    setBadge(sent?.sent ? "✓" : sent ? "0" : "!");
    return;
  }
  const url = info.linkUrl || info.srcUrl;
  if (!url) return;
  const result = await sendToDownweave({ url, referrer: info.pageUrl || tab?.url, storeId: storeOf(tab) });
  setBadge(result ? "✓" : "!");
  const name = tab?.incognito ? "a private download" : url.split("/").pop() || "a link";
  note(Boolean(result), result ? `Sent ${name} to Downweave` : lastFailure);
});

/** Asks Downweave to bring its window forward. Resolves to whether it did. */
async function showDownweave() {
  const s = await settings();
  try {
    const r = await fetch(apiUrl(s, "show"), {
      method: "POST",
      headers: headers(s),
      body: "{}",
      signal: AbortSignal.timeout(2000),
    });
    return r.ok && (await r.json()).shown === true;
  } catch {
    return false;
  }
}

// Messages from the popup and from content.js.
ext.runtime.onMessage.addListener((msg, sender, reply) => {
  if (msg?.type === "video-formats" && typeof msg.pageUrl === "string" && /^https?:/i.test(msg.pageUrl)) {
    videoFormats(msg.pageUrl, sender.tab).then(reply);
    return true;
  }
  if (msg?.type === "video-download" && typeof msg.token === "string" && Number.isInteger(msg.index)) {
    videoDownload(msg.token, msg.index, sender.tab).then(reply);
    return true;
  }
  if (msg?.type === "bypass" && typeof msg.url === "string") {
    bypass.set(stripHash(msg.url), Date.now() + BYPASS_MS);
    return false;
  }
  if (msg?.type === "show") {
    showDownweave().then((shown) => reply({ shown }));
    return true;
  }
  if (msg?.type === "ping") {
    ping().then(reply);
    return true;
  }
  if (msg?.type === "media") {
    ext.tabs.query({ active: true, currentWindow: true }).then(async ([tab]) => {
      const list = [...((await mediaOf(tab?.id))?.values() ?? [])].map((m) => ({ ...m, name: mediaName(m, tab) }));
      // Streams first (usually what you want), then the largest files.
      list.sort((a, b) => (a.kind === b.kind ? (b.size || 0) - (a.size || 0) : a.kind === "hls" ? -1 : 1));
      reply({ media: list });
    });
    return true;
  }
  if (msg?.type === "grab-media" && typeof msg.url === "string") {
    // From a page (the video button) the sender's own tab; from the popup the active one.
    const which = sender.tab ? Promise.resolve([sender.tab]) : ext.tabs.query({ active: true, currentWindow: true });
    which.then(async ([tab]) => {
      const entry = (await mediaOf(tab?.id))?.get(msg.url) ?? { url: msg.url, kind: "file", type: "" };
      const result = await sendToDownweave({
        url: msg.url,
        fileName: mediaName(entry, tab),
        referrer: tab?.url,
        storeId: storeOf(tab),
      });
      const name = tab?.incognito ? "a private download" : mediaName(entry, tab);
      note(Boolean(result), result ? `Sent ${name} to Downweave` : lastFailure);
      reply({ ok: Boolean(result), error: result ? undefined : lastFailure });
    });
    return true;
  }
  // Only the extension's own popup may see or move the browser's downloads.
  const own = sender.url?.startsWith(ext.runtime.getURL(""));
  if (msg?.type === "browser-downloads" && own) {
    browserDownloads().then(
      (list) => reply({ list }),
      () => reply({ list: [] }),
    );
    return true;
  }
  if (msg?.type === "start" && own) {
    startDownweave().then((ok) => reply({ ok }));
    return true;
  }
  if (msg?.type === "move" && own) {
    const work = Number.isInteger(msg.id) ? transfer(msg.id) : transferAll();
    work.then(reply, () => reply({ ok: false, error: "The browser didn't allow it" }));
    return true;
  }
  if (msg?.type === "all-links") {
    ext.tabs
      .query({ active: true, currentWindow: true })
      .then(([tab]) => sendAllLinks(tab))
      .then((r) => reply(r ?? {}));
    return true;
  }
  return false;
});
