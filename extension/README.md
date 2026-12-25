# Downweave browser extension

Hands downloads from your browser to the Downweave app. Works in Chrome, Edge, Brave,
Opera, Vivaldi and Firefox (121+) from a single Manifest V3 codebase.
`manifest.json` is for Chromium browsers, `manifest.firefox.json` for Firefox
(Firefox runs background scripts instead of a service worker); keep the two in
step.

## What it does

- Takes over downloads started in the browser and sends them to Downweave together
  with the page's cookies, the referrer and your user agent, so downloads that
  need a login keep working.
- Adds **Download with Downweave** to the context menu of links, images, video and audio.
- **Download selected links with Downweave** sends only the links in the marked text.
- Leaves the download to the browser when Downweave isn't running, so nothing is lost.
  A notification says so and offers to move it.
- **Moves downloads the browser is already running** to Downweave: open the popup, or
  right-click the toolbar button. The browser's own downloads page can't be extended,
  so the button can't be there. A moved download starts again from the beginning.
- **Start Downweave** in the popup opens the app when it is closed. The browser asks
  first. It works when Downweave was installed with its installer.
- Takes downloads from private (incognito) windows too, once you allow the extension there
  (*Details › Allow in Incognito*). They are listed in Downweave like any other. A switch in
  the popup leaves them to the browser.
- **Alt+click** a link to keep that one download in the browser.
- Powers **Refresh link**: when Downweave is waiting for a fresh link, the next
  matching download you start is attached to the partial file and resumes.

## Install

The easiest way is from the app: **Settings › Browser** shows the steps for
your browser, the folder to choose, and turns green once the extension connects.
From a terminal, `downweave extension` prints the same steps.

Downweave keeps a copy of this extension in its data folder and updates it when the
app updates, so choose that folder (not this one) when you install:
`browser-extension` for Chromium browsers, `browser-extension-firefox` for
Firefox.

- **Chrome, Edge, Brave, Opera, Vivaldi**: open the browser's extensions page
  (`chrome://extensions`, `edge://extensions`, …), turn on *Developer mode*,
  click *Load unpacked* and select the folder.
- **Firefox**: install `downweave-firefox.xpi` from the release page when it has
  one. Otherwise open `about:debugging#/runtime/this-firefox`, click *Load
  Temporary Add-on…* and select `manifest.json` in the
  `browser-extension-firefox` folder (it lasts until Firefox restarts). Then allow access to all websites on the add-on's Permissions tab.

## What stays in the browser

- Files that answer a form and can't be asked for a second time.
- Files the page makes itself, such as an exported picture.
- Alt+click, what your filters exclude, and private windows unless the extension is allowed there.

## Settings (toolbar popup)

| Setting | Meaning |
|---|---|
| Capture browser downloads | Master switch |
| Tell me when the browser keeps a download | Notification when Downweave didn't answer |
| Also from private windows | On by default; works once the browser allows the extension there |
| Leave files smaller than | Small files stay in the browser |
| Never capture these extensions | e.g. `pdf, jpg` |
| Never capture on these sites | e.g. `mybank.com` (covers subdomains); the popup has a one-click button for the current site |
| Port / Token | Must match *Settings › Browser* in Downweave |

Changes are saved as you make them.

## Privacy

The extension talks only to `http://127.0.0.1:<port>`, the Downweave app on your own
machine. It collects nothing and sends nothing anywhere else. Cookies are read
only for the URL being downloaded, and only to pass them to Downweave. A ping once a
minute tells the app that the extension is installed; it carries the browser's
name and the extension's version, nothing else.

## Status in the popup

The popup shows whether Downweave answers, the extension and app versions, and
what happened to the last download it handled ("Sent file.zip to Downweave", or why
Downweave could not take it, in which case the browser keeps the download).
