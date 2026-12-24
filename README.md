<p align="center">
  <img src="assets/logo.svg" width="72" alt="">
</p>

<h1 align="center">Downweave</h1>

<p align="center">
  An open-source download manager for Windows, macOS and Linux.<br>
  Splits files over many connections, survives crashes and expired links, and takes over from your browser.
</p>

<p align="center">
  <a href="https://github.com/anand34577/downweave/actions/workflows/ci.yml"><img src="https://github.com/anand34577/downweave/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/anand34577/downweave/releases/latest"><img src="https://img.shields.io/github/v/release/anand34577/downweave?color=1d5fd6" alt="Latest release"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-4b5563" alt="License"></a>
</p>

<p align="center">
  <a href="#install"><b>Download</b></a> ·
  <a href="#what-it-does">What it does</a> ·
  <a href="https://github.com/anand34577/downweave/wiki">Guide</a> ·
  <a href="docs/ARCHITECTURE.md">How it works</a>
</p>

<p align="center">
  <img src="docs/images/hero.png" alt="Downweave downloading several files, with the connection map and speed of the selected one">
</p>

<p align="center"><sub>Formerly StewardGet. Upgrading keeps your downloads, settings and browser extension.</sub></p>

## Why Downweave?

- **Fast to the last byte.** Up to 32 connections per file. A connection that runs out of work takes half of
  the busiest range, and everything is written straight into the final file: no "assembling" step.
- **Nothing is lost.** Progress is saved every 3 seconds. After a crash, a power cut or an expired link, the same
  file continues where it stopped.
- **Works with your browser.** Downloads started in Chrome, Edge, Brave, Opera, Vivaldi or Firefox go to
  Downweave, with the cookies they need.
- **Video and audio pages.** Paste the address of a page, pick a quality and save it, through
  [yt-dlp](https://github.com/yt-dlp/yt-dlp) and [ffmpeg](https://ffmpeg.org).
- **Private.** No telemetry, no ads, no account.

### Compared with Internet Download Manager

| | IDM | Downweave |
|---|---|---|
| Runs on | Windows | Windows, macOS, Linux, any terminal |
| Source and price | Closed, paid | Open source (MIT or Apache-2.0), free |
| Finishing a large file | Separate assembling step | None: written in place |
| Expired link | Refresh the address by hand | Opens the page and catches the new link |
| File changed on the server | Starts over | Stops and asks |
| Before downloading | Name and size | Real name, size, resume support, free space, duplicates |
| Checksums | — | MD5, SHA-1, SHA-256, SHA-512 |
| Automation | Limited | CLI, terminal dashboard, local API, MCP server |

## Screenshots

All screenshots show demo data.

| | |
|---|---|
| ![The download list in the dark theme](docs/images/main-dark.png) | ![Overview: live speed, totals and what is running](docs/images/overview.png) |
| **Downloads.** Size, progress, speed and time left of everything. Click one for its details. | **Overview.** Live speed, today's totals, what is running and what just finished. |
| ![Adding a download](docs/images/add-dialog.png) | ![Choosing the quality of a video](docs/images/video.png) |
| **Add.** The link is checked first: real name, size, resume support, free space. | **Video and audio.** Pick a quality, or the sound alone. |
| ![Statistics](docs/images/statistics.png) | ![History](docs/images/history.png) |
| **Statistics.** Kept on your device only. | **History.** Every finished download stays searchable. |
| ![Themes, accent colours and interface size](docs/images/appearance.png) | ![Queues](docs/images/queues.png) |
| **Appearance.** Five themes, six accents, interface size from 70% to 150%. | **Queues.** Each with its own order, limit and schedule. |
| ![Choosing single files from a ZIP on a website](docs/images/zip.png) | ![A QR code that sends a file to a phone](docs/images/phone.png) |
| **Look inside a ZIP.** Take only the files you need. | **Send to phone.** Scan the code; the file comes over your Wi-Fi. |
| ![Two computers downloading one file together](docs/images/together.png) | ![The download list in Hindi](docs/images/hindi.png) |
| **Together.** A second computer fetches part of the file. | **Hindi.** The whole app, in Settings › Appearance. |

Browser downloads open a small window, and each running download can have its own:

<p align="center">
  <img src="docs/images/capture.png" width="430" alt="New download window">
  <img src="docs/images/progress.png" width="430" alt="Progress window">
</p>

## What it does

**Downloading**
- 1–32 connections per file, tuned while the download runs; servers that limit connections are respected, and so is `Retry-After`.
- Pause, resume and restart, also after a restart of the computer. Adding a link again continues its partial data.
- Speed limits for everything, per queue and per download, and a different limit for set hours.
- Queues with their own order, limits and schedule. Times missed while the computer slept are caught up.
- Automatic retries, mirrors, proxies (HTTP, HTTPS, SOCKS5), custom headers, cookies and FTP.
- A folder per category, your own categories, and a program of your choice after each download.

**Keeping your data safe**
- If the file changed on the server or can no longer be resumed, Downweave stops and asks. It never throws partial data away by itself.
- Deleted files go to the Recycle Bin (you can turn this off), and removing a download can be undone.
- The download list is backed up; a damaged one is set aside and restored.
- Warns about programs disguised as documents (`invoice.pdf.exe`).

**Desktop app**
- A sortable list or cards, a details panel with the connection map and speed graph, and full keyboard control.
- <kbd>Ctrl</kbd>+<kbd>K</kbd> finds any page, setting, action or download.
- In English or Hindi (हिन्दी), with a short setup checklist for the first days.
- A site grabber, a link checker, a duplicate finder and a cleaner for leftovers.
- Tray icon, system notifications, and messages by Gotify, ntfy or email.
- Quit, sleep or shut down when everything is done, with a countdown you can cancel.

**Your other devices**
- Send finished files to a phone by scanning a QR code, straight over your Wi-Fi.
- Connect your computers once with a code. Each can fetch part of a download through its own internet connection, and they send each other finished files.
- Take an unfinished download on a USB drive and finish it on another computer.

**More than whole files**
- Look inside a ZIP on a website and take only the files you need.
- Watch or listen while a file still downloads. Skipping ahead fetches that part first.
- Check a damaged file and download only its broken parts, with a ZIP's own checksums, a `.torrent`, `.meta4` or `.metalink` list, or a good copy on a connected computer.

**Browser extension**
- Guided setup in the app. Right-click any link, or send all links of a page.
- Finds the video and audio a page plays, including HLS streams.
- Filters by size, type and site. <kbd>Alt</kbd>+click keeps a download in the browser.

**Terminal and automation**
- `downweave` opens a dashboard that also works over SSH; `downweave get <url>` downloads like wget.
- A local HTTP API, JSON output and shell completions.
- An optional MCP server lets an AI assistant manage downloads. It is off by default, local and token protected, and can't change settings.

## Install

| System | One-click download | Notes |
|---|---|---|
| **Windows 10/11** (x64 and ARM64) | [**Downweave-Setup.exe**](https://github.com/anand34577/downweave/releases/latest/download/Downweave-Setup.exe) | No administrator rights needed. [Portable zip](https://github.com/anand34577/downweave/releases/latest) also available. |
| **macOS 11+** (Apple silicon and Intel) | [**Downweave-macos.dmg**](https://github.com/anand34577/downweave/releases/latest/download/Downweave-macos.dmg) | Open it and drag Downweave to Applications. |
| **Debian, Ubuntu, Mint, Pop!_OS** | [x64 .deb](https://github.com/anand34577/downweave/releases/latest/download/downweave-linux-x64.deb) · [ARM64 .deb](https://github.com/anand34577/downweave/releases/latest/download/downweave-linux-arm64.deb) | `sudo apt install ./downweave-linux-x64.deb` |
| **Fedora, openSUSE, RHEL** | [x64 .rpm](https://github.com/anand34577/downweave/releases/latest/download/downweave-linux-x64.rpm) · [ARM64 .rpm](https://github.com/anand34577/downweave/releases/latest/download/downweave-linux-arm64.rpm) | `sudo dnf install ./downweave-linux-x64.rpm` |
| **Any Linux** | install script below | Installs into `~/.local`, no root needed. |

Or install from a terminal. The scripts pick the right build, verify its checksum and open Downweave:

```sh
# Linux and macOS
curl -fsSL https://github.com/anand34577/downweave/releases/latest/download/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://github.com/anand34577/downweave/releases/latest/download/install.ps1 | iex
```

On first start, Downweave asks where to save downloads, offers to start with your computer and walks you
through connecting your browser. The builds are not code-signed yet, so Windows and macOS show a
one-time warning for the downloaded installer; the
[installation guide](https://github.com/anand34577/downweave/wiki/Installation) shows what to click.
`SHA256SUMS.txt` on the release page lists every file's checksum.

Uninstall from Windows Settings › Apps, by moving Downweave to the Bin on macOS, with
`sudo apt remove downweave` / `sudo dnf remove downweave`, or with the install script's `--uninstall` option.
Your downloads and settings are kept unless you choose otherwise.

### Browser extension

Open **Settings › Browser** in Downweave. Pick your browser (Chrome, Edge, Brave, Opera, Vivaldi or Firefox)
and follow the steps shown; the status turns green as soon as the extension connects. The app
keeps the extension folder up to date when Downweave updates. From a terminal, `downweave extension` prints
the same steps. Details: [Browser extension guide](https://github.com/anand34577/downweave/wiki/Browser-Extension).

### Build from source

With a recent Rust toolchain (1.95+):

```sh
git clone https://github.com/anand34577/downweave
cd downweave
cargo build --release
```

Binaries land in `target/release/` (`downweave-gui` and `downweave`).
Linux needs the usual windowing headers, e.g. on Debian/Ubuntu:
`sudo apt install libxkbcommon-dev libwayland-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libgl1-mesa-dev`.
The scripts that build the installers and packages are in [`packaging/`](packaging).

## Using it

### Refreshing an expired link

Signed links (cloud drives, file hosts, CDNs) often expire. When a download stops with
*Link expired*, *Access denied* or *File changed*:

1. Select it and click **Refresh link** (or press <kbd>w</kbd> in the terminal UI).
2. Downweave opens the page the download came from and waits.
3. Click the download button on that page again. The extension hands the new link to Downweave,
   which recognises the same file (by size or name), swaps the link and **continues from where it stopped**.

You can also paste a new link directly (<kbd>u</kbd> in the terminal UI).

### Keyboard shortcuts (desktop)

| Keys | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>N</kbd> | Add downloads |
| <kbd>Ctrl</kbd>+<kbd>V</kbd> | Paste links to add |
| <kbd>Ctrl</kbd>+<kbd>O</kbd> | Import links from a text file |
| <kbd>Ctrl</kbd>+<kbd>K</kbd> | Find any page, setting, action or download |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Search the list |
| <kbd>Space</kbd> | Pause / resume selection |
| <kbd>F2</kbd> | Properties |
| <kbd>Delete</kbd> / <kbd>Shift</kbd>+<kbd>Delete</kbd> | Remove / remove and delete files |
| <kbd>Enter</kbd> | Open completed file |
| <kbd>Ctrl</kbd>+<kbd>A</kbd> | Select all |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Settings |
| <kbd>Ctrl</kbd>+<kbd>Q</kbd> | Quit Downweave |
| <kbd>Ctrl</kbd>+<kbd>+</kbd> / <kbd>Ctrl</kbd>+<kbd>-</kbd> | Zoom |

Press <kbd>?</kbd> in the terminal UI for its shortcuts.

### CLI

```sh
downweave get https://example.com/big.iso                        # download here
downweave get -c 16 -l 5M -d ~/Downloads URL1 URL2               # 16 connections, 5 MB/s cap
downweave get --checksum sha256:9f86d0… URL                       # verify integrity
downweave get -H "Cookie: session=abc" URL                        # custom headers
downweave get -i links.txt                                        # read URLs from a file
downweave add URL                                                 # queue in the running app
downweave add --queue Night --paused URL                          # add to a queue, to start on its schedule
downweave queues                                                  # list the queues
downweave list [--json] | downweave stats | downweave config
downweave pause all | downweave resume 4 | downweave remove 4 --delete-file
downweave limit 2M                                                # cap the running app's speed
downweave grab https://example.com/files/ -d 1 -e zip,iso --add   # find files on a page, add them
downweave mcp --config                                            # settings for an MCP client
downweave completions powershell                                  # shell completion script
downweave extension --open                                        # set up the browser extension
```

## Privacy

Downweave has **no telemetry, analytics or crash reporting**. It contacts the servers you download from, and
the services you set up yourself, such as notifications. Once a day it asks GitHub for the newest version number, to tell you about new stable releases; you can switch that off in Settings › Privacy & data. The browser API listens on `127.0.0.1` only, rejects requests from web pages
and can require a token.

Other devices can reach Downweave only when you ask for it. **Send to phone** offers the chosen files on your home
network until its window closes; that link is not encrypted. **Work with my other computers** is off by default. It
lets in only computers you connected with a code, and everything between them is encrypted.

Settings are a plain JSON file, and the download list, history and statistics a SQLite database (`state.db`), in your
data directory (`downweave config` shows where). For a portable install, put an empty file named `portable`
next to the executables (the Windows portable zip has one) or set `DOWNWEAVE_DATA_DIR`. The data then lives in the `data` folder beside them.

Saved passwords, tokens and cookies are encrypted with a key kept in your system's credential store
(Windows Credential Manager, macOS Keychain, Linux Secret Service). Without a usable store, and in
portable folders, they are stored as plain text in files only your account can read. Encrypted settings
do not move to another computer: enter the passwords again there.

## Project layout

```
crates/downweave-core   download engine (library)
crates/downweave-cli    `downweave` — CLI and terminal UI (ratatui)
crates/downweave-gui    `downweave-gui` — desktop app (egui)
extension/          browser extension (Manifest V3), bundled into the apps
packaging/          installers, Linux packages, macOS app bundle, install scripts
docs/               architecture notes
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the engine works.

## Contributing

Contributions are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

The bundled [IBM Plex Sans](https://github.com/IBM/plex) typeface is under the SIL Open Font License 1.1 and the
[Lucide](https://lucide.dev) icons under the ISC License; see `crates/downweave-gui/assets/`.
