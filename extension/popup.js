const ext = globalThis.browser ?? globalThis.chrome;
const DEFAULTS = {
  enabled: true,
  port: 7853,
  token: "",
  minSizeKb: 0,
  skipExtensions: "",
  skipSites: "",
  videoButton: true,
  videoButtonSkipSites: "",
  notifyKept: true,
  privateWindows: true,
};
const ALL_SITES = { origins: ["<all_urls>"] };
const $ = (id) => document.getElementById(id);

async function load() {
  const s = { ...DEFAULTS, ...(await ext.storage.local.get(DEFAULTS)) };
  $("enabled").checked = s.enabled;
  $("port").value = s.port;
  $("token").value = s.token;
  $("minSizeKb").value = s.minSizeKb;
  $("skipExtensions").value = s.skipExtensions;
  $("skipSites").value = s.skipSites;
  $("videoButton").checked = s.videoButton;
  $("videoButtonSkipSites").value = s.videoButtonSkipSites;
  $("notifyKept").checked = s.notifyKept;
  $("privateWindows").checked = s.privateWindows;
  $("privateHint").hidden = (await ext.extension?.isAllowedIncognitoAccess?.()) !== false;
  $("version").textContent = `v${ext.runtime.getManifest().version}`;
  await showSiteButton();
  await showMoves();
  await showMedia();
  await checkAccess();
  refreshStatus();
}

function sizeText(bytes) {
  if (!bytes) return "";
  const units = ["B", "KB", "MB", "GB"];
  let i = 0;
  let v = bytes;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 || i === 0 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

/** What the browser itself is downloading, each with a button that moves it to Downweave. */
async function showMoves() {
  const r = await ext.runtime.sendMessage({ type: "browser-downloads" }).catch(() => null);
  const list = r?.list ?? [];
  $("moves").hidden = list.length === 0;
  $("moveAll").hidden = list.filter((d) => d.movable).length < 2;
  $("moveList").replaceChildren(
    ...list.map((d) => {
      const li = document.createElement("li");
      const info = document.createElement("div");
      info.className = "info";
      const name = document.createElement("div");
      name.className = "name";
      name.textContent = d.name;
      name.title = d.name;
      const meta = document.createElement("div");
      meta.className = "meta";
      const done = d.total ? `${sizeText(d.received) || "0 B"} of ${sizeText(d.total)}` : sizeText(d.received);
      meta.textContent = [d.stopped ? "Stopped" : "", done, d.host].filter(Boolean).join(" · ");
      info.append(name, meta);
      if (d.reason) {
        const why = document.createElement("div");
        why.className = "meta why";
        why.textContent = d.reason;
        info.append(why);
      }
      li.append(info);
      if (d.movable) {
        const button = document.createElement("button");
        button.textContent = "Move";
        button.setAttribute("aria-label", `Move ${d.name} to Downweave`);
        button.addEventListener("click", async () => {
          button.disabled = true;
          const res = await ext.runtime.sendMessage({ type: "move", id: d.id }).catch(() => null);
          button.textContent = res?.ok ? "Moved ✓" : "Move";
          button.disabled = Boolean(res?.ok);
          $("moveResult").textContent = res?.ok
            ? `${d.name} is in Downweave now.`
            : `Not moved: ${res?.error || "the extension didn't answer"}.`;
          refreshStatus();
        });
        li.append(button);
      }
      return li;
    }),
  );
}

/** Videos, audio and streams the current tab loaded, each with a Download button. */
async function showMedia() {
  const r = await ext.runtime.sendMessage({ type: "media" }).catch(() => null);
  const list = r?.media ?? [];
  $("media").hidden = list.length === 0;
  const ul = $("mediaList");
  ul.replaceChildren();
  for (const m of list) {
    const li = document.createElement("li");
    const info = document.createElement("div");
    info.className = "info";
    const name = document.createElement("div");
    name.className = "name";
    name.textContent = m.name;
    name.title = m.url;
    const meta = document.createElement("div");
    meta.className = "meta";
    meta.textContent = m.kind === "hls" ? "Stream" : [m.type, sizeText(m.size)].filter(Boolean).join(" · ");
    info.append(name, meta);
    const button = document.createElement("button");
    button.textContent = "Download";
    button.addEventListener("click", async () => {
      button.disabled = true;
      const res = await ext.runtime.sendMessage({ type: "grab-media", url: m.url }).catch(() => null);
      button.textContent = res?.ok ? "Sent ✓" : "Failed";
      if (!res?.ok) button.disabled = false;
      showLast();
    });
    li.append(info, button);
    ul.append(li);
  }
}

/** Firefox asks the user to allow site access separately; without it nothing reaches Downweave. */
async function checkAccess() {
  let granted = true;
  try {
    granted = await ext.permissions.contains(ALL_SITES);
  } catch {
    /* not supported: access was granted at install */
  }
  $("access").hidden = granted;
}

async function refreshStatus() {
  let r = null;
  try {
    r = await ext.runtime.sendMessage({ type: "ping" });
  } catch {
    /* the background script isn't running; treated like "not running" */
  }
  const mine = ext.runtime.getManifest().version;
  let text = "Downweave is not running";
  let hint = "Start Downweave on this computer. Until then, downloads stay in the browser.";
  if (r?.ok) {
    text = r.version ? `Connected to Downweave ${r.version}` : "Connected";
    hint =
      r.version && r.version !== mine
        ? `This extension is version ${mine}. Reload it on the browser's extensions page to update it.`
        : "";
  } else if (r?.status === 401) {
    text = "Wrong token";
    hint = "The token must match Downweave's Settings › Browser › More browser options.";
  } else if (r?.status) {
    text = "Downweave refused the connection";
    hint = `Check the port in Downweave's Settings › Browser › More browser options (answer: ${r.status}).`;
  }
  $("open").hidden = !r?.ok;
  $("start").hidden = Boolean(r?.ok || r?.status);
  $("dot").className = `dot ${r?.ok ? "on" : "off"}`;
  $("state").textContent = r?.ok ? "connected" : "not connected";
  $("message").textContent = text;
  $("hint").textContent = hint;
  $("hint").hidden = !hint;
  await showLast();
}

/** What happened to the latest download the extension handled. */
async function showLast() {
  const { lastCapture } = await ext.storage.local.get("lastCapture");
  const el = $("last");
  el.hidden = !lastCapture;
  if (!lastCapture) return;
  const mins = Math.max(0, Math.round((Date.now() - lastCapture.at) / 60000));
  const when = mins < 1 ? "just now" : mins < 60 ? `${mins} min ago` : `${Math.round(mins / 60)} h ago`;
  el.textContent = `Last: ${lastCapture.text} (${when})`;
  el.style.color = lastCapture.ok ? "" : "var(--red)";
}

async function save() {
  await ext.storage.local.set({
    enabled: $("enabled").checked,
    port: Math.min(65535, Math.max(1024, Number($("port").value) || DEFAULTS.port)),
    token: $("token").value.trim(),
    minSizeKb: Math.max(0, Number($("minSizeKb").value) || 0),
    skipExtensions: $("skipExtensions").value,
    skipSites: $("skipSites").value,
    videoButton: $("videoButton").checked,
    videoButtonSkipSites: $("videoButtonSkipSites").value,
    notifyKept: $("notifyKept").checked,
    privateWindows: $("privateWindows").checked,
  });
  $("saved").textContent = "Saved ✓";
  setTimeout(() => ($("saved").textContent = "Changes are saved as you make them."), 1200);
  refreshStatus();
}

/** Host of the active tab, when it is a web page. */
async function currentSite() {
  try {
    const [tab] = await ext.tabs.query({ active: true, currentWindow: true });
    const url = new URL(tab?.url ?? "");
    return url.protocol.startsWith("http") ? url.hostname.replace(/^www\./, "") : "";
  } catch {
    return "";
  }
}

function sites() {
  return $("skipSites")
    .value.split(/[\s,;]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

/** "Don't capture on <site>" / "Capture on <site> again", for the active tab. */
async function showSiteButton() {
  const site = await currentSite();
  const button = $("site");
  button.hidden = !site;
  if (!site) return;
  const listed = sites().some((s) => s.toLowerCase() === site.toLowerCase());
  button.textContent = listed ? `Send downloads from ${site} to Downweave again` : `Leave downloads from ${site} to the browser`;
  button.onclick = async () => {
    const rest = sites().filter((s) => s.toLowerCase() !== site.toLowerCase());
    $("skipSites").value = (listed ? rest : [...rest, site]).join(", ");
    await save();
    await showSiteButton();
  };
}

for (const id of ["port", "token", "minSizeKb", "skipExtensions", "skipSites", "videoButtonSkipSites"]) {
  $(id).addEventListener("change", async () => {
    await save();
    if (id === "skipSites") await showSiteButton();
  });
}
$("open").addEventListener("click", async () => {
  const r = await ext.runtime.sendMessage({ type: "show" }).catch(() => null);
  if (r?.shown) window.close();
});
$("start").addEventListener("click", async () => {
  $("start").disabled = true;
  $("start").textContent = "Starting…";
  const r = await ext.runtime.sendMessage({ type: "start" }).catch(() => null);
  $("start").disabled = false;
  $("start").textContent = "Start Downweave";
  await refreshStatus();
  if (!r?.ok) $("hint").textContent = "It didn't start from here. Open Downweave from your computer's menu of programs.";
});
$("all").addEventListener("click", async () => {
  $("all").disabled = true;
  const r = await ext.runtime.sendMessage({ type: "all-links" }).catch(() => null);
  const out = $("allResult");
  out.hidden = false;
  if (r?.sent) {
    out.textContent =
      r.total > r.sent
        ? `Sent the first ${r.sent} of ${r.total} links, files first. Pick the ones you want in Downweave.`
        : `Sent ${r.sent} links. Pick the ones you want in Downweave.`;
  } else if (r?.sent === 0) {
    out.textContent = "This page has no links.";
  } else {
    out.textContent = "Couldn't read this page or reach Downweave. Browser pages and the web store can't be read.";
  }
  $("all").disabled = false;
});
$("enabled").addEventListener("change", save);
$("videoButton").addEventListener("change", save);
$("notifyKept").addEventListener("change", save);
$("privateWindows").addEventListener("change", save);
$("moveAll").addEventListener("click", async () => {
  $("moveAll").disabled = true;
  const r = await ext.runtime.sendMessage({ type: "move" }).catch(() => null);
  await showMoves();
  $("moveAll").disabled = false;
  const moved = r?.moved ? `Moved ${r.moved} to Downweave. ` : "";
  $("moveResult").textContent = moved + (r?.failed || !r ? `Not moved: ${r?.error || "the extension didn't answer"}.` : "");
  $("moves").hidden = false;
  refreshStatus();
});
$("grant").addEventListener("click", async () => {
  try {
    await ext.permissions.request(ALL_SITES);
  } catch {
    /* the user closed the prompt */
  }
  await checkAccess();
  refreshStatus();
});
load();
