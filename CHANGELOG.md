# Changelog

All notable changes to Downweave (StewardGet before 0.17, Velox before 0.7) are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.18.1] - 2026-12-25

### Changed
- **Downloads from private (incognito) windows go to Downweave too**, when the browser allows the extension there. They appear in the list and history like any other. A switch in the extension's popup leaves them to the browser.

### Fixed
- **The window no longer opens tiny in a corner of the screen.** Its size was also saved while it was minimised or in the tray. A size saved that way is dropped at the next start.
- **A new download is no longer held up unseen** when the New download window is minimised: the window comes back up.
- The window comes back to the main screen when the screen it was on has been unplugged.
- From this version on, the browser extension loads its new version by itself after Downweave is updated (Chrome, Edge and other Chromium browsers). Reload it once on the extensions page to get this version.
- A browser download is no longer added twice when the computer is busy.
- Links and videos sent from a private window use that window's cookies, not those of the normal one.

## [0.18.0] - 2026-12-24

### Added
- **Look inside an online ZIP** and download only the files you need.
- **Carry on elsewhere**: pack an unfinished download into one `.downweave` file and finish it on another computer. Cookies are not packed.
- **Play while it downloads**, in the browser or VLC; skipping ahead fetches that part first.
- **Send to phone** with a QR code, straight over your Wi-Fi. The link ends when the window closes.
- **Work with my other computers** (Settings > Network, off by default): connected computers fetch part of a download and send each other finished files, encrypted.
- **Check and repair a file**: fetches only damaged parts, using a ZIP's own checksums, a .torrent/.meta4/.metalink list or a copy on a connected computer.
- **Hindi.** Menus, pages, messages and settings can be shown in Hindi: Settings > Appearance > Language, or on the first start. The browser extension, the command line and phone or email messages stay in English.
- **A setup checklist** on the Overview page: folder, browser, start with the computer, first download and video helper, each with a button. It goes away when done, and Help > Setup checklist brings it back.
- **Move a download from the browser to Downweave.** The extension's popup lists what the browser is downloading, with Move and Move all. The toolbar button's right-click menu has the same. A moved download starts again from the beginning.
- **Start Downweave from the browser.** When the app is closed, the extension's popup has a button for it, and a notification says that the browser kept a download and offers to move it. This needs Downweave to be installed with its installer.
- **Download only the selected links** of a page, from the right-click menu.
- **Pause for a while**: 15 minutes to 2 hours, in the Tasks and tray menus. The downloads then continue by themselves.
- **Open when finished** for a single download, in its right-click menu. Programs and scripts are only shown in their folder.
- The Add and New download windows offer the folder used last for the same site.
- A download stopped by a full drive continues by itself once there is room again.
- **Help inside the app**: getting started, what to do when a download fails, and what the words mean. The Help menu also opens the setup guide again and shows recent messages.
- **The computer stays awake while something downloads.** The screen can still switch off. Turn it off in Settings > General.
- Notifications have **Open** and **Show in folder**, and say why a download failed.
- The tray menu can add a download, set the speed limit, choose what happens when everything is finished, and open the download folder.
- The status bar shows a lost connection, a used-up monthly limit, and what happens when all downloads are done. Its speed limit menu has a custom value.
- A panel for several selected downloads: total size, counts and actions.
- **Test proxy** in Settings > Network, ready-made file categories, and buttons that fill in the program to run after a download.
- **Save it anyway** for a file that is empty on the site.
- ffmpeg can be installed with a button from the video window, and the last video quality is remembered.

### Changed
- The queue moves in a download's menu are now in one "Queue" submenu.
- New installs start with the blue accent instead of teal, and the logo and icons are blue. Existing settings keep their colour; change it in Settings > Appearance.
- **Speed and data limits are a number and a unit.** "5" can no longer mean 5 bytes per second, and an unusually low limit shows a warning.
- **Settings save by themselves on every page.** Reset this page can be undone. Rarely needed options are folded away, and the search finds every setting and jumps to it.
- Errors are plain sentences with the likely fix as the main button, in the list, History and notifications.
- Sizes are shown as KB, MB and GB. "AI & automation" is now "Video & AI".
- Request headers are typed in two boxes, a name and a value.
- History rows show Open, Show in folder and a menu with labels.
- Pasting links works on every page. Lines that are not links are left out and counted.
- The extension sends files before images when it takes all links of a page, and says when the list was cut.

### Fixed
- **The extension misses fewer downloads.** It tries again when the app is slow or busy, and picks up downloads that the browser didn't announce the usual way.
- **The window buttons fill the corner** of the title bar, and no label covers the field below them.
- The New download window shows the end of a long folder or file name, and its messages are no longer cut off. The list of links uses the whole window.
- **A few links that don't answer no longer hold up the others.** They give their place to the next download and are tried again later. An invalid certificate fails at once.
- **Links are saved before the app says they were added**, so a crash or power cut right afterwards doesn't lose them.
- Enter on Cancel cancels. Before, it could delete the file.
- Shutting down when finished waits while a download is paused. When some failed, the message says how many and leaves two minutes to cancel, instead of claiming that all are finished.
- Duplicate files go to the Recycle Bin when that is switched on.
- The settings backup leaves out passwords and access tokens. Older backup files may still contain them.
- Restoring a file that is not a Downweave backup is refused. Before, it could reset every setting.
- A download with no connection says so. It no longer claims to run at full speed or guesses the time left.
- A click outside the Add window doesn't throw away what was typed.

## [0.17.0] - 2026-12-23

### Added
- **Notice of new versions.** Downweave asks GitHub once a day whether a new stable release is out, and shows a small card with Get it, Later and Skip this one. Switch it off in Settings > Privacy & data.
- Pasting the address of a video page offers **Find video** and goes straight to the list of qualities, instead of saving the page itself.
- Deleted files can go to the Recycle Bin.

### Changed
- **StewardGet is now Downweave.** The first start takes over downloads, settings and the browser connection from StewardGet or Velox. The terminal command is now `downweave`; environment variables with the old names still work.
- New look: flat colours without gradients, teal accent, IBM Plex Sans, redrawn icons, and one layout with tighter spacing for every dialog and window.
- **Interface size** runs from 70% to 150% in steps, and also scales the dialogs and the small windows. Ctrl + and Ctrl - change it and are remembered.
- Much less processor use with long lists: with 10,000 downloads, about a third of what it was.
- Updated egui, SQLite, tray-icon and other dependencies; chrono is replaced by jiff.

### Fixed
- Downloads the browser kept for itself: a site with a non-English character in a cookie, a file behind a form that redirects to a normal link, a slow reply from the app, and a browser port that was busy when the app started. The extension now says why it left a download in the browser, and shows when it can't reach the app.
- Files with paths longer than 260 characters on Windows can be finished, and deleted to the Recycle Bin.
- The progress window no longer cuts off its right edge.
- Very long names no longer push dialogs, notifications and lists out of shape.
- The Windows install script finds an installed copy again, so it can update it.

## [0.16.0] - 2026-12-19

### Added
- **Saved passwords and tokens are encrypted.** Proxy and mail passwords, access tokens, cookies and other request headers are encrypted on disk, with the key held by Windows Credential Manager, the macOS Keychain or the Linux Secret Service. Existing settings are converted the first time they are saved. Where no credential store is available (a headless server, a container) and in portable folders, they stay as before in files only you can read. Exported backups leave them out.
- A **proxy per download**, in the Add and Properties dialogs.
- A **redirect limit** in Settings > Network. HTTPS links are never redirected to plain HTTP.
- **Drag a download** onto another to change its place in the queue.
- **Import a CSV file** of links, in the app and with `stewardget get -i`.
- **Restore section** in Settings puts one section back to its defaults.

### Changed
- Settings apply as you change them.
- A server that offers an empty file is now reported instead of saved. Allow it in the Add or Properties dialog, or with `--allow-empty`.
- Light theme accents and text have stronger contrast.
- Updated rfd, tray-icon, SQLite and other dependencies, including fixes for published advisories in lettre, serde_json and url.

### Fixed
- The Windows portable zip now really keeps its settings and download list in its own `data` folder. It used the per-user location before.
- Partial data is kept when its progress record is missing or damaged, instead of being overwritten.
- A finished download never replaces a file that appeared under the same name in the meantime.
- A damaged, locked or unreadable database is reported instead of being silently emptied, and failed saves and backups are no longer ignored.
- A download task that stops unexpectedly shows as failed instead of staying active.
- A rejected resume (HTTP 416) starts the file again instead of failing.
- A failed after-download program or action is shown on the download.
- A yt-dlp update that takes too long is stopped instead of being left running.
- Closing the app can no longer hang on a stuck transfer.
- Cookies and passwords are not sent to a different site that a video playlist points to.
- Re-adding a removed download waits for the old one to finish writing.

## [0.15.1] - 2026-11-18

### Fixed
- Downloads no longer stay on *Reconnecting* and fail after Wi-Fi reconnects with a new address while several network adapters are in use. Adapters are followed to their new address, and a download whose adapters can't reach the server carries on over the default connection.

## [0.15.0] - 2026-11-14

### Changed
- **A livelier look.** File types have their own colours again (video, music, images, documents, archives, programs, custom categories), shown as tinted tiles in the list, cards, details, overview and history. The accent gains a partner hue: primary buttons and live progress bars run as a gradient. Primary buttons have a soft glow, cards a soft lift and a line of light along the top.
- **Less motion when Windows asks for it.** With *Animation effects* off (Settings > Accessibility > Visual effects), the live dot stops pulsing, progress of unknown size stops sweeping, and fades and switches change at once.
- **Keyboard and screen readers.** Sidebar entries, Settings tabs, menu items, switches, chips, segmented controls and summary tiles show a focus ring when reached with Tab. Icon-only buttons, the window buttons, switches, tabs and tiles now have names (and selected or checked states) for screen readers.
- Statuses are tinted pills instead of a dot and plain text. Live rows and cards carry a thin accent edge.
- The selected sidebar entry (and Settings tab) has an accent wash and a short bar at its edge. Its count sits in a pill, and hover fades in.
- Summary tiles show a coloured icon. Card titles are semibold. The overview's live speed reading is semibold, with a pulsing dot while downloading.
- Toasts show an icon that matches what they report. The Undo bar counts down the seconds left.
- The header and Settings search fields highlight their icon and draw a focus ring while typing; Esc clears the Settings search.
- A folded sidebar section always shows its chevron.

### Fixed
- Sorting by Size, Speed or Added could never reach ascending order: the second click went straight back to queue order.
- Cards and the details header showed "download" for files the server gave no name; they now say "Unnamed file from …" like the list.
- In cards, status pills now line up with the right edge.
- Overview: *See all* on the Downloading card opened every download instead of the ones downloading. Clicking a running download could land on a list that hid it.
- Overview: a finished file that was moved or deleted no longer offers to open on click.
- The details header no longer ends in a stray "·" when the site is unknown.
- The empty list's text named an "Add URL" button that is called *Add download*, and its buttons were off-centre.
- Collapsed sidebar tooltips no longer say "(0)" for pages without a count.
- Settings used a smaller title and a plain search field, unlike every other page.
- The progress window's *Close when finished* box was squeezed beside the connections control and its label wrapped one letter per line. It now moves to its own line when it doesn't fit.

### Fixed: video downloads (yt-dlp)
- **YouTube offers its full choice again.** StewardGet now hands yt-dlp a JavaScript runtime it finds on the computer (deno, node or bun). yt-dlp only looks for deno by itself, and without a runtime YouTube hides its formats with picture and sound in one file (and is phasing out the rest), so every choice needed ffmpeg.
- **Paused or failed videos can be continued after hours.** The links yt-dlp reports expire (YouTube's after about six hours), and a download started from one could only be started over. Each video download now remembers its page and format; when the old link is refused, StewardGet asks yt-dlp for a fresh one by itself and continues from the partial data. *Refresh link* on a video does the same instead of asking you to find the video in the browser again.
- **A video and its sound no longer end up in different folders.** With *Sort into category folders* on, the sound half of a video sent from the browser went to *Music* and the picture to *Video* while they downloaded.
- **A failed join is shown on the download** ("Not joined", with ffmpeg's reason). Before, it looked completed while only the picture was on disk, and the reason appeared only in History.
- **Steps after a download and the "after each download" command run once, on the joined file**, not on each half while ffmpeg may still be reading it.
- **Playlists, channels, live streams and premieres are refused with the reason** instead of "no format StewardGet can fetch".
- *Update yt-dlp* on a copy that can't update itself (installed under Program Files or by a package manager) now says so and points to *Install yt-dlp*, which sets up a copy that can.

## [0.14.0] - 2026-11-12

### Added
- **Download button on videos in the browser**, like IDM's: point at a video and a small *Download* button appears at its top-right corner. It lists every quality yt-dlp finds (video, joined video + audio, audio only, with sizes) plus the files and streams the page played; pick one and StewardGet downloads it. × hides it for that video, *Hide on this site* for the site, and the extension popup turns it off everywhere. Your browser's sign-in goes along with the request, so videos behind a login or an age check work too. It also works in full screen.
- **Change the number of connections while a download runs**, in the details pane and the progress window. More connections start at once; fewer finish what they hold and hand their range back. Nothing reconnects and no byte is fetched twice.
- **Switch network links (and mirrors) on or off per download while it runs**, in *Sources and links*. Connections move to the other links mid-transfer; a link switched back on gets connections straight away. Changing the adapters in Settings now moves running downloads onto the new set right away (resumable downloads keep their data).
- **One-click yt-dlp**: *Install yt-dlp* downloads the official standalone build into StewardGet's folder and checks its SHA-256; *Update yt-dlp* keeps it current, which is the usual fix when a site stops working.

### Changed
- yt-dlp now also offers HLS streams (many sites offer nothing else), prefers MP4/H.264 per quality for compatibility, and labels formats with frame rate and codec ("1080p60 · MP4 H.264 + M4A").
- When yt-dlp fails, the reason comes with a way forward (sign-in needed, unknown site, DRM, outdated yt-dlp).

### Fixed
- A finished download was briefly shown as "File missing" / "moved or deleted" before the file appeared: the add window had already looked for that file name and the "not there" answer was kept for a few seconds.
- Dialogs (most visibly *Add downloads*) sometimes opened far too tall, with the buttons floating in a large empty band: the button row centred itself in all the height left in the window.
- In the browser, a video button that had faded out could still catch clicks meant for the player.

## [0.13.0] - 2026-11-10

### Changed
- **A calmer, more exact look.** Surfaces are neutral with hairline borders; there are no glows, gradients or tinted cards. One accent colour marks what is live: the primary button, the selection, live progress and the speed chart. Finished progress bars turn grey so the downloads still moving stand out.
- **Overview leads with the live speed**: a large reading with a live dot, and the last minute's chart across the full width beneath it. The duplicate speed card in the sidebar is gone; the speed stays in the status bar.
- Summary tiles show just a label, the number and what it compares to, without sparklines or meters.
- Labels and column headers are in sentence case instead of spaced capitals. File-type and category icons are muted, and statuses are a coloured dot with plain text; only failed, paused and live states colour their text.
- Statistics: the 6-month calendar keeps small square cells instead of stretching across the card, and the breakdown by category and source uses one accent.
- Live progress bars no longer animate a looping highlight.
- **Overview shows the whole list at a glance**: one bar split into downloading, queued, paused, failed and completed, with a legend that opens each group.
- **The window opens larger** (1280×800), with the menus visible and the details beside the list instead of below it.
- The details pane of a finished download uses its full width instead of leaving two empty columns.

### Fixed
- Moving or renaming a download to another drive no longer freezes the app: the copy runs in the background and other downloads keep going.
- Downloads removed within the Undo window came back after closing the window with the close button.
- A download removed "with its files" at the moment it finished left the finished file behind.
- History showed "average 0 B/s" for files that downloaded in under a second.
- Summary tiles: captions fit without being cut off.

## [0.12.1] - 2026-11-04

### Changed
- **Empty pages are quieter.** With no downloads, the list no longer shows greyed Start all / Pause all buttons or column titles, and History hides its filters and buttons until something is recorded.
- **Failed downloads say why in the list.** The reason appears in red under the name and uses the free space in the row, so "HTTP 404" is no longer cut off.
- **Files without a name from the server** are shown as "Unnamed file from <site>" everywhere instead of "download".
- The sidebar's speed card appears only while something is downloading, and a list that scrolls fades out at the edge.
- Right-click menus offer only what applies: a finished download no longer lists Resume, Pause, Refresh link or queue moves.
- The command palette highlights the whole row, and every page and action has its own icon.
- *Settings > General* shows the whole download folder path, and the Schedule options appear only when the schedule is on.
- Search with no result names what you searched for. Empty category lists explain how files get there.

### Fixed
- The Overview's "Recently finished" card no longer lists failed downloads; Overview links to them instead ("1 failed - review").
- A finished download shows "7.63 MiB", not "7.63 MiB of 7.63 MiB", and no empty connection map or speed graph.
- Singular and plural: "1 segment", "1 connection", "1 download".
- A stale "already downloaded" warning in the New download window no longer lingers after the server's file name arrives.
- Long captions on Overview and Statistics tiles end in an ellipsis instead of being cut mid-word.

## [0.12.0] - 2026-11-02

### Changed
- **Downloads are sorted into category folders by default** (Video, Music, Programs, Documents, Archives, Images, Other), as IDM does. Settings saved by earlier versions are switched over once; turn it off again in *Settings > General*.
- **The download list, history and statistics are stored in SQLite** (`state.db`) so large libraries save quickly; earlier JSON lists are moved in on first start. Backups keep the JSON format.
- **Flat look:** gradients, glows, the coloured light at the top of the window, card and button shadows and the moving shine on progress bars are gone.
- **The logo is flat.** The app icon, the extension icons and the installer panel no longer use a gradient.
- The header is calmer: *Grab files from a web page* lives in the menu, and the details toggle shows only on the downloads page.
- Windows: a new data folder is limited to the current user and SYSTEM.
- MCP assistants can no longer delete files from disk unless *Let assistants delete files* is switched on.

### Added
- The status bar warns when progress cannot be saved ("Can't save progress"), when a damaged data file was restored, and while TLS checks are off.
- Icon-only buttons have names for screen readers.

### Fixed
- Poisoned locks no longer cascade into panics.
- The local API answers 413 for oversized requests and caps concurrent connections.
- Dialogs no longer extend past the edges of a small window.
- On a narrow window the download list keeps more room for file names, and the search box turns into a button instead of overlapping the menu.

## [0.11.1] - 2026-10-30

### Changed
- The README screenshots show the current look: overview, downloads with the inspector, cards, history, queues, statistics, notifications, categories, tools and the light theme.
- **Notifications have their own settings page.** *Settings > Notifications* holds the desktop notification, sound and Download complete switches and the Gotify, ntfy and email destinations; *General* keeps only general options. Which queues a destination covers is now chosen in each queue's own window.
- **The New download and progress windows follow the title bar setting.** With the system title bar off, they get StewardGet's own bar too.

### Fixed
- The progress window is compact again: the status, size, rate and time lines no longer have large gaps between them, so the window is shorter.
- "1 selected" above the list no longer wraps one letter per line when the details panel is open.
- The New download window no longer grows past its edges when "already downloaded" options don't fit; they wrap, so Browse and Download stay visible.
- A long *Send test* error no longer runs under the Remove button; it is shown in full under the buttons.

## [0.11.0] - 2026-10-30

### Added
- **Phone and email notifications.** Send messages to **Gotify**, **ntfy** (ntfy.sh or your own server) and **email over SMTP**, also while the window is closed or with `stewardget serve`. Add as many destinations as you like, one per person, device or team, under *Settings > General*. Each picks its own events (a download finished, a download failed, a queue finished, everything finished) and, if you want, only some queues; the queue window shows and changes which destinations hear about that queue. Email can go to several addresses at once. Every destination has a *Send test* button that shows the server's answer. Tokens and the mail password stay on this computer and are left out of backups.

### Changed
- **StewardGet's own title bar.** The header with the menus, search and *Add download* is now the window's title bar, with minimise, maximise and close buttons on the right (macOS keeps its traffic lights). Drag it to move the window and double-click it to maximise; the edges resize the window. The separate system title bar is gone, so pages get that space. Prefer the system one? Turn on *Settings > Appearance > System title bar* (applies after a restart).
- **The list is the default view again**, with your saved choices kept. 0.10.0 reused the *Compact rows* setting for the new card view, so upgrading switched most people to cards. Cards now have a setting of their own, off by default: the *List | Cards* switch above the downloads, or *Settings > Appearance > Card view*. *Compact rows* means what it did before: one line per download, or the name with the file type and site under it.
- In card view, the cards and summary tiles are more compact, so more downloads fit on screen. A button next to *Sort by* hides or shows the summary tiles, and the choice is remembered.
- History shows its totals in one line under the title instead of four large tiles.
- Corners are rounded consistently: buttons, fields and drop-downs one way, cards and tiles a little more, dialogs and the page canvas the most. Some cards and dialogs were noticeably rounder than everything around them.
- Sliders have a slim rail and a small round handle in the accent colour instead of a large outlined circle, everywhere: settings (including the network timeouts), the Add and Properties windows, queues and Grab.
- Long file names and paths are shortened with an ellipsis instead of being cut off mid-letter or running into the sizes and buttons next to them. Paths are shortened in the middle, so the file name stays visible, and the full text shows on hover. This covers the list, cards, sidebar, details, Tools, Statistics, the Overview and the browser download window.
- Drop-down lists match the text fields: the same fill and outline, a thin chevron instead of the filled triangle, and roomier choices with the current one highlighted in the accent colour.
- In a narrow window the header folds File, Tasks, Tools and Help into one *Menu* and gives the search box the room that is left, and the status bar keeps only the essentials, so nothing overlaps.
- Statistics, History and Tools use the same page layout, spacing and titles as the rest of the app. Tools no longer shows three filled buttons at once.

### Fixed
- The last entry of the sidebar looked faded even when the whole list fit. The fade now only appears when there is more to scroll to.
- In a short window the details pane took most of the height; it now starts at about 40% of it, and its header no longer runs under its buttons.
- On Statistics, figures such as the peak speed could break onto several lines one character at a time, and the tiles ended up with different heights. The page now shows four tiles of equal height, in one row when there is room.

## [0.10.0] - 2026-10-30

### Changed
- **A redesigned window.** The sidebar now runs the full height, menus, search and *Add download* share one header, and pages sit on a rounded canvas instead of under three stacked toolbars.
- What you can do with the selection (Resume, Pause, Restart, Refresh link, Remove) now appears in the list's own header, and only while something is selected. With nothing selected, the same spot offers *Start all* and *Pause all*.
- **Downloads as cards.** Each download is a card with a file-type tile showing its extension, its source and when it was added, a progress bar, and the figures that matter right now (speed, time left, connections; or how long it took and the average speed once finished). Pause, resume, open, show in folder and the full menu are buttons on the card. *List* switches to the dense sortable list with columns.
- Above the cards, four live tiles: speed with a one-minute graph, what is in progress with the data still to come and an estimate, what arrived today with a two-week graph, and the free disk space, which turns amber when the unfinished downloads won't fit.
- **Inspector.** In a wide window the details of the selected download open in a column on the right, with a progress ring, the live figures, its actions, the connection map, the speed graph and all its information. Narrow windows keep the pane at the bottom.
- Primary buttons, the selected sidebar entry and live progress use a gradient of the accent colour, and a soft glow of the accent lights the top of each page. The Overview uses the same tiles.
- The sidebar shows counts as badges and keeps a live card with the current speed and a small graph; click it to see what is downloading.
- A clearer type scale with letter-spaced section labels, and refined colours in every theme.

### Fixed
- Text fields and drop-down lists could keep the colours of the other theme when StewardGet's theme differed from the system's (for example, black fields in the light theme).

## [0.9.1] - 2026-10-30

### Fixed
- **Show in folder** opened Documents instead of the downloaded file when the path had spaces (Windows). It now opens the folder with the file selected; if the file is gone it opens the nearest folder that still exists, and says so when the folder can't be opened at all.
- Opening a file or folder from StewardGet no longer fails silently: if the system can't open it, a message says so.
- Linux: *Show in folder* now opens the file manager with the file selected (Nautilus, Dolphin, Nemo, Thunar and other freedesktop file managers); helper programs it starts are cleaned up instead of lingering.
- Linux and macOS: the completion sound now plays (when `canberra-gtk-play`, `paplay` or macOS `afplay` is available).
- *When all downloads finish → sleep / shut down* reports it when the system command fails (for example no systemd) instead of looking like it worked.
- Windows and macOS: two downloads whose names differ only in capitals (`Setup.exe`, `setup.exe`) no longer try to use the same file.
- The *move* step for finished files no longer leaves a second copy behind when the original is merely in use.
- The new-download window for browser downloads now notices that a file with that name is already in the folder and offers *Open existing*, *Save with another name* or *Replace it*, like the Add window.

## [0.9.0] - 2026-10-30

### Added
- **Optional update check** (Settings › Privacy & data), off by default. When on, StewardGet asks the project's public release page for the newest version number once at startup, or when you press *Check now*; it sends no identifiers and installs nothing.
- **Command palette** (Ctrl+K): jump to any page, setting, action or download from one box.
- **Settings search**: type in the box at the top of Settings to find an option in any tab.
- **Undo for Remove**: removing idle downloads no longer asks; an Undo bar stays for 8 seconds. Running downloads and deleting files still ask first.
- **Retry all** button in the Failed view for downloads that can simply be retried.
- Empty views now say why they are empty and offer the next step (Connect browser, Import links, Clear search, Show all).
- Plain-language hints for network, timeout, busy-server, disk and bad-link failures, also in the progress window.

### Changed
- Text is never smaller than 12 px. A test now checks text contrast in every theme and accent.
- The idle window redraws less often to save battery.
- The browser extension popup keeps filters and connection settings in a collapsible section.
- `stewardget add` mentions `stewardget serve` when the app isn't running.

## [0.8.0] - 2026-10-30

- Adding a link whose file is already downloaded now offers three choices: open the existing file in its folder, save with another name, or replace it (a per-download choice; the setting stays the default).
- The Add dialog is more compact, and the Statistics cards are the same height side by side.

### Added (more sources and smarter automation)
- **FTP**: `ftp://` links download in parallel, resumable segments like HTTP ones (passive mode, `REST`). Plain FTP is not encrypted; SFTP and FTPS are not supported.
- **Video and audio from a page**: File â€º Video or audio from a page asks yt-dlp (if installed) what a page offers and downloads the direct files with StewardGet's own engine. Separate picture and sound files are joined without re-encoding by ffmpeg (if installed); if joining fails, both files are kept. DASH manifests (`.mpd`) made of single files are read directly; segmented manifests are not supported.
- **Magnet links** are recognised and handed to your default torrent app. StewardGet has no BitTorrent engine of its own.
- **Steps for finished files** gained Rename and folder/name templates (`{category}`, `{year}`, `{month}`, `{day}`, `{host}`, `{name}`, `{ext}`).
- **Already downloaded?** The Add window says when the same link, or a file with the same name and size, finished earlier.
- **Quiet hours**: the Overview suggests the least-used hours and creates a scheduled queue for them.
- **MCP**: `search_history`, `history_summary`, `tag_download`, `add_downloads` and `grab_page` tools.
- **Headless mode**: `stewardget serve` runs downloads, queues, schedules, the browser API and MCP without a window.

### Added (tools)
- **Tools page**: duplicate-file finder (by content), leftover partial-file cleanup, link checker, backup and restore of settings, diagnostics report (no links or tokens).
- **Monthly data limit** for metered or hotspot connections, with a usage bar on the Overview.
- **yt-dlp and ffmpeg setup**: found automatically (also in winget, Scoop and Chocolatey folders), file picker with a real version check, one-click install through winget, and an advanced path field.

### Fixed
- The menu bar was too short.
- Settings controls are aligned to the right edge and the page uses the full width.

### Added (speed and automation)
- **Mirrors**: give a file several links; connections are spread over all of them. A mirror must answer a range request with the same size, and one that fails or serves something else is dropped without stopping the download. `stewardget get --mirror`.
- **Several networks at once**: bind connections to Wi-Fi, Ethernet or a phone's hotspot together, with a switch and a speed cap per adapter and live speed per link on the Overview. `stewardget get --bind`, `stewardget links`.
- **Connection auto-tuner**: starts with a few connections and adds more while the speed keeps improving. Off per file when you set its connection count.
- **Sources and links** card in the details pane shows each lane's speed, share and failures.
- **Steps for each finished file**: unpack (.zip, .tar, .tar.gz), scan (Defender or ClamAV), move, run a program, tag; filtered by kind, extension and site. Results show in the History.

### Added
- **History**: every finished or failed download is kept in a permanent,
  searchable log that outlives the download list. Filter by status, period
  and type; open, reveal, re-download, copy the link or forget an entry;
  export to CSV. Stored locally in `history.json`; lists from earlier
  versions seed it from their completed downloads.
- **Overview** page: live speed over its graph, what is downloading with the
  reason for its speed, recently finished files, when you download and which
  sources have been fastest.
- **"Why this speed?"** explainer for running downloads (details pane and
  Overview): names the cause â€” your own limits, the server allowing fewer
  connections or no ranges, dropping connections, sharing the line, or a
  source slower or faster than usual â€” and offers a one-click fix.
- A six-month calendar heat-map on the Statistics page.

### Changed
- A tighter, more compact interface: less padding and spacing in the sidebar,
  toolbar, tables, cards and pages, so more of each screen shows content.

## [0.7.4] - 2026-10-28

### Fixed
- Chromium browsers no longer show their own Save As dialog or download
  bubble some of the time: the extension takes the download before the
  browser asks for a file name (`downloads.onDeterminingFilename`), instead of
  racing the browser after it started.
- Downloads from the browser get the server's file name instead of an id from
  the link (`5a26b454-bf1a-â€¦`): a name that is only the link's last segment no
  longer overrides `Content-Disposition`, also when the new-download window is
  accepted before the server answered.
- Accepting the new-download window opens the progress window right away, and
  downloads that arrive together (up to three) each get one.
- Signed links that expire mid-download (GitHub release assets, S3) are
  replaced with a fresh redirect instead of failing with HTTP 403. The
  extension sends the link as clicked, with the final address as a fallback
  for one-time links.
- Pausing, restarting or refreshing a link wins over an automatic retry when
  the download fails at that moment; a download paused just before quitting
  stays paused.
- Finishing or saving progress no longer fails with "Access is denied" while
  a virus scanner or the search indexer briefly holds the file (Windows).
- Lifting a speed limit wakes connections that were waiting under the old one.
- A download of unknown size that had to start over no longer keeps bytes from
  the earlier attempt at its end.
- HLS: pieces cut from one file are correct when the server ignores `Range`;
  a stalled playlist can be paused and times out; oversized playlists are
  refused while reading; a refreshed link resumes the stream; variants with
  their sound inside are preferred over ones with a separate audio track.
- Site grabber: relative links follow redirects and `<base href>`, and the
  search stops once the file budget is reached.
- The after-download program no longer expands placeholders that appear in a
  file name.
- `stewardget get` saves into `--dir` (or the current folder), not the desktop
  app's category folders, and ignores its time-of-day speed limit.
- The parts table in the progress window uses the full width.
- The extension's video list survives the browser stopping its background
  script; "skip these extensions" accepts spaces as separators.

## [0.7.3] - 2026-10-25

### Security
- Updated `tokio` (1.54.1) and `rustls-webpki` (0.103.16), which had
  published security advisories.

### Changed
- The minimum Rust version is 1.95, which is what the interface library
  already needed.

## [0.7.2] - 2026-10-25

### Security
- Clients without a token can no longer skip the new-download question
  (`direct`) or add request headers through the local API.
- Settings, the download list and partial-download files are created readable
  by their owner only (Linux and macOS); the data folder is private too.
- HLS streams no longer send cookies or passwords to other hosts named in a
  playlist.
- `stewardget config` hides tokens and proxy credentials.

### Fixed
- A partial file that was cut short is reported instead of finishing with holes.
- A fresh browser link attaches to a waiting download only when the file name
  also matches, not on size alone.
- Batch patterns such as `[a-b][a-b]â€¦` no longer take exponential time, and
  `[A-z]` is not a range.
- `CON .txt`, `CONIN$` and `CONOUT$` are made safe on Windows.
- A file name starting with `-` is passed as `./-name` to the after-download
  program.
- Enter no longer accepts a new-download window in its first moments.
- Changing the speed limit keeps open connections; settings changes cannot
  overwrite each other.
- `%` in the program path works in the Linux login item.

### Changed
- CI checks dependencies with `cargo audit` and builds with the minimum Rust
  version.

## [0.7.1] - 2026-10-23

Downloads from the browser now feel like they do in IDM and AB Download
Manager: small windows of their own, with the main window left alone.

### Fixed
- A download from the browser no longer flashes the main window before the
  new-download window: only the small window opens, also while StewardGet is
  in the tray or minimised.
- The progress window now opens while StewardGet is in the tray or minimised.
  It used to appear only when the main window was on screen.
- A download that finishes or fails within a second still gets its window,
  instead of nothing.
- The *Download complete* window shows while StewardGet is in the tray; it
  was drawn inside the main window, so it waited there unseen.

### Changed
- The progress window is laid out like IDM's: status, file size, downloaded,
  transfer rate, time left and resume support each on their own line, the
  link, and a bar with each connection's progress. *Show details* lists the
  parts with what each one is doing; the choice is kept for the next window.
- It sets the download's own speed limit, and turns into *Download complete*
  (Open, Show in folder) when the file is done.
- Pausing a download whose server can't resume asks first, since it would
  have to start over.
- A failed download's window says what went wrong and offers *Retry*, or
  *Start over* when the server stopped supporting resume.
- Small windows open centred on the screen, a little apart when there are
  several.
- The new-download window offers *Show it* for a link that is already in your
  list.

## [0.7.0] - 2026-10-23

Velox is now **StewardGet**. Another download manager already used the name
Velox, so the app has its own name now, and a new icon to match: a download
arrow over a wave.

### Changed
- The app, its commands and its packages are called StewardGet: `stewardget`
  and `stewardget-gui`, `StewardGet-Setup.exe`, `StewardGet-macos.dmg`,
  `stewardget-linux-*.deb`/`.rpm`, the app ID `dev.stewardget.StewardGet`, and
  `$STEWARDGET_DATA_DIR` / `$STEWARDGET_MIRROR` / `$STEWARDGET_PREFIX`.
- The repository is now
  [github.com/anand34577/stewardget](https://github.com/anand34577/stewardget).
- The browser extension sends `X-StewardGet-â€¦` headers.

### Upgrading from Velox
Nothing is lost, and nothing has to be set up again:
- Settings, the download list and statistics move from Velox's data folder to
  StewardGet's the first time StewardGet starts. While a copy of Velox is still
  running, StewardGet keeps using the old folder rather than share it.
- `$VELOX_DATA_DIR` still works for portable setups.
- "Start with your computer" carries over.
- A browser extension loaded from Velox's folder keeps working, and is kept
  up to date there. Extensions from Velox are still accepted by the app.
- The Windows installer removes Velox (keeping your data) and installs
  StewardGet in its place.

## [0.6.0] - 2026-10-23

Progress windows, video and stream downloads, a cleaner download list, and
fixes from a full audit.

### Added
- **Progress window** for each download, like IDM's: status, downloaded,
  speed and time left, resume support, the parts, Pause and Close. It opens
  by itself for a download started on its own (not for each file of a batch);
  double-click or Enter opens it for any download. Settings â€º General.
- **Video and audio on a page.** The browser extension lists the media a page
  played, with a count on its icon, and sends any of them to StewardGet. HLS
  streams (`.m3u8`) are saved as one `.ts` or `.mp4` file in the best quality,
  AES-128 encrypted streams included, and resume where they stopped. Live and
  protected (DRM) streams are refused with a clear message.
- **Menu bar** (File, Tasks, Tools, Help) and a keyboard shortcuts sheet (F1).
- **Keyboard navigation** in the list: arrows, Page Up/Down, Home/End, and
  Shift to select a range.
- Right-click the list's header to choose columns or switch to compact rows.

### Changed
- Rows show the kind of file and the site under each name, and when it was
  added as "5 min ago" (the full time on hover). Downloads that haven't
  started show no empty bar or dashes.
- Sidebar sections fold away, so the categories fit on a laptop screen.
- A download whose connections are retrying says *Reconnectingâ€¦* instead of
  showing 0 B/s.
- "Finished in" counts the time spent downloading, not waiting in the queue.
- **Faster with long lists.** Only the rows on screen are copied each frame,
  the list is read at most ten times a second, and the checks for missing
  files and free space are cached.
- Darker green and amber in the light theme, so status text is easy to read.
- The browser extension now asks for the `webRequest` permission. It only
  watches requests (to find media and form downloads), never changes them.

### Fixed
- A link with spaces (`â€¦/Firefox Setup 131.0.exe`) was split into several
  links, and the pieces were added as bogus downloads.
- The window could open taller than the screen, hiding the status bar behind
  the taskbar.
- Downloads that answer a submitted form are kept in the browser instead of
  being fetched again and failing.
- File names with non-English characters sent by the server were ignored.
- In Firefox container tabs the extension sent the wrong cookies.
- A checksum entered for several links at once failed all but one of them; it
  is now refused with an explanation. A checksum added in Properties while a
  download runs is now checked.
- Renaming a file only by case (`file.zip` â†’ `File.zip`) failed on Windows and
  macOS.
- The statistics chart's last two dates overlapped, and finished downloads
  showed "peak 0 B/s".
- Docs and messages said progress is saved every second (it is every 3 s) and
  pointed to a settings page by an old name.

## [0.5.1] - 2026-10-22

A quiet start, a lighter idle, and a tighter local API.

### Fixed
- **No window at sign-in.** Starting with the computer (`--background`) no
  longer flashes or opens the window: it is created hidden and stays in the
  tray (or the taskbar when the tray is off).
- A server that accepts a connection and never answers no longer leaves a
  download on *Connecting* forever; the first request now times out.
- The `202` reply to MCP notifications used bare line feeds instead of CRLF,
  which strict HTTP clients refuse.
- Progress is recorded in the control file *before* the data is flushed, so a
  crash can no longer leave it ahead of what reached the disk.
- Cookies and passwords are no longer sent to a different host when a download
  redirects to a CDN or storage bucket.
- The sidebar's *Queued* entry said "Queued" but counted paused downloads too;
  it is now *Queued & paused*, and the status bar counts paused downloads.
  "1 items" is "1 item".
- Settings saved by an older version kept their old `StewardGet/0.2.0` user agent;
  untouched defaults now follow the version (custom ones are kept).

### Changed
- **Lighter when idle.** Hidden and idle, StewardGet wakes about once a second (every
  5 s with clipboard monitoring off) instead of twice, reads the clipboard only
  when Windows says it changed, and no longer copies the whole list every frame.
  Measured: about 60 % less CPU while hidden.
- **Less disk work while downloading.** The download list is saved off the UI
  and engine threads, statistics every 10 s instead of 2 s, and the flush to
  disk happens every 3 s on a worker thread, not on the async runtime.
- Copying a link while StewardGet is in the tray opens the small new-download window
  and leaves the main window where it is.
- **Local API.** Without an access token, only what the browser extension needs
  (ping, add a download, show StewardGet) is open. Listing, pausing, the speed limit
  and quitting need a key the command line and installer read from the settings
  file. A client can no longer choose the folder a download is saved to unless it
  holds a token. Tokens come from the system's random generator and are compared
  in constant time.
- The default user agent looks like a browser's (with `StewardGet/x.y` appended); many
  servers refuse anything else.
- The site grabber understands `*` and `$` in `robots.txt` rules.
- The program run after each download is stopped if it takes over ten minutes.

### Added
- **Completion sound**, on by default (Settings â€º General).

## [0.5.0] - 2026-10-21

Fixes for pausing, the tray and browser hand-over, an MCP server for AI
assistants, a site grabber, a fuller command line, and a new default look.

### Fixed
- **Pausing is immediate.** The size and speed stop moving the moment you
  click Pause; before, they kept rising for a few seconds while the
  connections closed. A speed limit no longer delays the pause either.
- **The tray icon now does its job.** The minimise button and *Keep running*
  hide StewardGet in the notification area (Windows) or menu bar (macOS) instead of
  leaving a taskbar button; click the icon to bring it back. Turn it off in
  **Settings â€º General â€º Minimise to the tray**.
- **Browser downloads while StewardGet was hidden.** StewardGet could close itself when
  a browser download arrived while its window was hidden, and the browser had
  already handed the file over. The new-download window now opens reliably
  from the tray, from the taskbar and while the window is minimised.
- Servers that answer *429 Too Many Requests* or *503* with a `Retry-After`
  are obeyed instead of being retried immediately.
- Progress is flushed to disk before it is recorded, so a power cut can no
  longer leave the saved progress ahead of the data.

### Added
- **MCP server** (off by default): **Settings â€º AI & automation**. An AI
  assistant can add, list, pause, resume, restart and remove downloads and
  set the speed limit. It runs on the local address only, needs a token, keeps
  new files below your download folder, and cannot change settings or run
  programs. `stewardget mcp --config` prints the settings for Claude Desktop and
  other clients; `stewardget mcp` bridges clients that start a program.
- **Site grabber**: **Grab** in the toolbar, or `stewardget grab <url>`. Finds the
  files linked from a web page, optionally following links a few levels deep,
  respecting `robots.txt`, and lists them in the new-download window.
- **About** page and the version in the sidebar; the browser extension shows
  its version and what happened to the last download it handled, and why when
  StewardGet could not take it.
- A warning for programs disguised as documents or pictures, such as
  `invoice.pdf.exe`, in the new-download window and when the download finishes.
- More command line: `stewardget pause|resume <id|all>`, `restart`, `remove`,
  `limit <rate>`, `list --json`, and `stewardget completions <shell>`.
- More of the local API for scripts: `GET /api/v1/downloads/{id}`, pause,
  resume, restart and delete, `GET /api/v1/stats`, `GET /api/v1/queues`,
  pause-all, resume-all and `POST /api/v1/speed-limit`.

### Changed
- New default colour: teal, instead of violet, so the app and its violet icon
  are easy to tell apart. Settings saved with the old default move to teal
  once; pick any accent in **Settings â€º Appearance**.
- The extension's colours follow the app. The extension is now version 0.5.0.

## [0.4.0] - 2026-10-20

Your own categories, speed limits per queue and by time of day, a tray icon,
notifications, and more control over what happens when a download finishes.

### Categories
- Add your own categories in **Settings â€º Categories**: a name and the file
  extensions that belong to it (for example *Disk images*: `iso, img`). Each
  gets a sidebar entry, a colour and its own folder, and takes priority over
  the built-in categories. Edit or delete them at any time; existing downloads
  are sorted again straight away.

### Speed
- **Speed limit per queue**, shared by the queue's downloads (edit the queue).
- **A different limit during set hours**, for example slower during work
  hours (**Settings â€º Downloads**). It can run past midnight and is set per
  weekday; the status bar shows when it is in force.
- Typing a limit such as `2M` now works; before, the field turned `2` into
  `2 B` before the `M` could be typed.

### When a download finishes
- Choose what happens when a file with the same name already exists: keep
  both (the new one gets a number) or replace it.
- **Run a program after each download**, such as a virus scanner or an
  unpacker, with `{path}`, `{dir}`, `{name}` and `{url}` filled in. On Windows
  one click sets up a Microsoft Defender scan. No shell is involved, so a file
  name can never run commands.
- **System notifications** when downloads finish or fail while StewardGet is in the
  background (turn them off in **Settings â€º General**).

### Desktop app
- **Tray icon** on Windows and a menu-bar icon on macOS: shows the current
  speed; click it to open StewardGet, or use its menu to add a link, pause or
  resume everything, or quit.
- Copying a file link is now noticed while StewardGet is minimised, too; StewardGet
  comes forward with the link ready to add.
- The window remembers its size and position.
- Back up all settings, queues and categories to a file and restore them, in
  **Settings â€º Privacy & data**.

### Browser
- **Never capture on these sites**, with a one-click button in the popup for
  the site you are on.
- Hold **Alt** while clicking a link to keep that one download in the browser.
- The popup shows the extension's version, warns when it is older than the
  app, has an **Open StewardGet** button, and no longer hangs on "checkingâ€¦".

### Fixed
- Theme previews in **Settings â€º Appearance** no longer stick out past their
  rounded corners.
- A queue's schedule that runs past midnight (say 23:00â€“07:00 on Fridays) now
  stops in the morning even when that day is not selected.
- Start and stop times that pass while the computer sleeps are caught up when
  it wakes.
- Category folders can be typed with spaces in their names.
- Browser cookies are no longer kept after a download completes.
- A very small file could end up downloaded by both the browser and StewardGet.
- Pasting a huge batch pattern such as `[1-999999]` no longer freezes the Add
  dialog.
- A queue named like a category (e.g. "Video") no longer reacts to the
  category's clicks in the sidebar.
- Hidden right-to-left characters are removed from file names, so a file can't
  disguise its real extension.
- **Sleep** after all downloads no longer hibernates on Windows PCs with
  hibernation enabled.
- Moving a download no longer leaves a second copy behind when the original
  can't be removed.

### For developers
- Building from source needs Rust 1.90 or newer.

## [0.3.0] - 2026-10-20

Queues, a new-download window for browser downloads, and "download all links".

### Queues
- Create as many download queues as you like (sidebar **+**, or **â‹¯ â€º New
  queueâ€¦**). Each has its own name, how many of its downloads run at once, and
  its own schedule (start time, pause time, weekdays).
- Move downloads between queues by dragging them onto a queue in the sidebar,
  or with right-click â€º **Move to queue**. Move to top or bottom of a queue.
- With a queue open, the toolbar's **Start queue** and **Stop queue** act on it
  alone. Right-click a queue to start, stop, edit or delete it. Deleting a
  queue moves its downloads to the main queue; nothing is deleted.
- **Settings â€º Queues & schedule** lists every queue. The schedule of StewardGet 0.2
  becomes the main queue's schedule.
- `stewardget queues` lists them; `stewardget add --queue NAME [--paused]` adds to one.

### New-download window
- Downloads from the browser now open a small window first, like IDM's: the
  real file name and size, whether it can resume, the folder (with recently
  used folders), free space and the queue. **Download**, **Later** (added
  paused to the queue) or **Cancel**; Enter and Esc work too. It stays on top
  and appears even while StewardGet is minimised. Turn it off with *Don't ask
  again* or in **Settings â€º General**.
- Several downloads at once (see below) show a list with checkboxes, filters
  by file type and a search box. Files are preselected, web pages are not, and
  links already in your list are marked.
- Downloads waiting in the window when StewardGet quits are kept, paused.

### Browser
- **Download all links with StewardGetâ€¦** in the page's right-click menu and in the
  extension's popup sends every link and media file on the page to the list
  window, to pick what you want.
- Chrome, Edge, Brave, Opera and Vivaldi no longer report
  "'background.scripts' requires manifest version of 2 or lower" when you load
  the extension. Chromium browsers and Firefox now each get a manifest they
  accept: the folder for Chromium browsers stays where it was, and Firefox
  loads its own `browser-extension-firefox` folder (Settings â€º Browser and
  `stewardget extension` show the right one). If you already loaded the extension,
  restart StewardGet, then click the reload button on the extensions page; the error
  entry can be cleared.

### Also new
- The close button can keep StewardGet running in the background (minimised), so
  downloads continue and the browser can still hand it new ones. StewardGet asks
  the first time; change it in **Settings â€º General**. **â‹¯ â€º Quit StewardGet** or
  Ctrl+Q quits.
- Recently used folders in the Add dialog and the new-download window.
- **Download later** in the Add dialog, with a queue to add to.
- Drop text files with links onto the window to add them.
- The details pane shows the download's queue.

### Fixed
- The sidebar's scroll bar no longer covers the counts and buttons.
- Installers and the one-line install scripts close StewardGet properly before an
  update (`stewardget-gui --quit`), even when its close button only minimises it.

## [0.2.0] - 2026-10-20

Easy installation on every platform, and browser setup built into the app.

### Install
- **Windows**: one `StewardGet-Setup.exe` for x64 and ARM64 PCs. It needs no
  administrator rights, adds StewardGet to the Start menu, and can add a desktop
  shortcut, start StewardGet when you sign in and put `stewardget` on the PATH. It
  updates an existing installation in place and closes a running StewardGet first.
  The uninstaller asks before deleting your settings and never touches your
  downloads. A portable zip keeps everything in its own folder.
- **macOS**: `StewardGet-macos.dmg` with a proper app for Apple silicon and Intel
  Macs.
- **Linux**: `.deb` and `.rpm` packages for x64 and ARM64, with a menu entry
  and icons, plus a tarball.
- One-line installers for every system (`install.sh` for Linux and macOS,
  `install.ps1` for Windows). They pick the right build, verify its checksum,
  install, and can uninstall again.

### First start
- A welcome dialog asks where to save downloads, offers to start StewardGet with
  your computer and leads to the browser setup.
- **Start with your computer** (Settings â€º General) opens StewardGet minimised when
  you sign in, on Windows, macOS and Linux.
- Opening StewardGet while it is already running brings the running window forward
  and hands over any links, instead of showing an error.

### Browser extension
- **Settings â€º Browser** now has a guided setup for Chrome, Edge, Brave,
  Opera, Vivaldi and Firefox, with buttons to copy the page address and the
  folder, and a live status that turns green once the extension connects.
- The extension ships inside the app and is kept up to date with it.
  `stewardget extension` prints the setup steps in a terminal.
- The status bar only says "Browser connected" when an extension really is
  connected.
- The extension's popup explains what is wrong when it can't reach StewardGet
  (not running, wrong token or port), and asks Firefox for site access when
  that is missing.
- Downloads from private windows stay in the browser.

### Fixes
- Opening files on Windows no longer flashes a console window, and file names
  containing `&` or `%` open correctly.
- "When all downloads finish" actions and finished-download notices now also
  happen while the window is minimised.

## [0.1.0] - 2026-10-20

The first public release.

### Downloading
- Splits each file across up to 32 connections. When one connection finishes,
  it takes over half of the largest remaining part, so all of them stay busy
  until the last byte.
- Writes straight into the final file. There is no separate "assembling" step.
- Pause, resume and restart. Downloads continue after a restart or a crash,
  because progress is saved every second.
- Backs off automatically when a server limits connections, retries network
  errors, and retries failed downloads again later.
- Global and per-download speed limits, a queue with a configurable number of
  simultaneous downloads, and a scheduler with start and pause times.
- Checksum verification (MD5, SHA-1, SHA-256, SHA-512), proxy support, custom
  headers, cookies, referrer and user agent.

### Your data is safe
- Partial data is never thrown away silently. If the file on the server
  changes, StewardGet stops and lets you resume anyway, refresh the link or start
  over.
- Removing a download keeps its partial data unless you choose to delete it.
  Adding the same link again continues it.
- Checks free disk space before downloading.
- Keeps backups of the download list.

### Desktop app
- Layout in the spirit of IDM: categories, a sortable list, a details pane
  with a live connection map and speed graph, and statistics.
- The Add dialog checks a link before downloading it. It shows the real file
  name, size, resume support and free space, warns about duplicates and
  expands batch patterns such as `img[001-120].jpg`.
- **Refresh link**: when a link expires, StewardGet opens the page, catches the
  new link from the browser and continues the same file.
- Properties to rename or move files on disk and to change the link, the
  connections or the limits.
- Optional "Download complete" dialog. After the queue finishes, StewardGet can
  quit, sleep or shut down, with a countdown you can cancel.
- Five themes (System, Light, Dark, Midnight, Ocean), six accent colours and
  interface zoom. Uses the Inter typeface and Lucide icons.

### Browser extension
- Takes over downloads in Chrome, Edge, Brave, Opera and Firefox, and adds
  "Download with StewardGet" to the context menu.
- Passes cookies, the referrer and the user agent, so downloads that need a
  login keep working.

### Terminal
- `stewardget`: an interactive terminal dashboard.
- `stewardget get`: one-off downloads with progress bars.
- `stewardget add`: sends links to the running app.

[0.7.4]: https://github.com/anand34577/stewardget/releases/tag/v0.7.4
[0.7.3]: https://github.com/anand34577/stewardget/releases/tag/v0.7.3
[0.7.2]: https://github.com/anand34577/stewardget/releases/tag/v0.7.2
[0.7.1]: https://github.com/anand34577/stewardget/releases/tag/v0.7.1
[0.7.0]: https://github.com/anand34577/stewardget/releases/tag/v0.7.0
[0.6.0]: https://github.com/anand34577/stewardget/releases/tag/v0.6.0
[0.5.1]: https://github.com/anand34577/stewardget/releases/tag/v0.5.1
[0.5.0]: https://github.com/anand34577/stewardget/releases/tag/v0.5.0
[0.4.0]: https://github.com/anand34577/stewardget/releases/tag/v0.4.0
[0.3.0]: https://github.com/anand34577/stewardget/releases/tag/v0.3.0
[0.2.0]: https://github.com/anand34577/stewardget/releases/tag/v0.2.0
[0.1.0]: https://github.com/anand34577/stewardget/releases/tag/v0.1.0
