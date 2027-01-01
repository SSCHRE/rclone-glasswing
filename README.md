<div align="center">

<img src="src-tauri/icons/icon.png" alt="Glasswing logo" width="120" />

# Glasswing

[Features](#features) | [Screenshots](#screenshots) | [Install & run](#install--run-development) | [Roadmap](#roadmap)

**A good looking desktop app for [rclone](https://rclone.org/).**<br />
Run jobs, browse your clouds, mount them as drives and move whole clouds around without touching the terminal.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](#license)
![Built with Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)
![Tauri](https://img.shields.io/badge/Tauri_2-24C8DB?logo=tauri&logoColor=white)
[![CI](https://github.com/SSCHRE/rclone-glasswing/actions/workflows/ci.yml/badge.svg)](https://github.com/SSCHRE/rclone-glasswing/actions/workflows/ci.yml)
[![Quality Gate](https://sonarcloud.io/api/project_badges/measure?project=SSCHRE_rclone-glasswing&metric=alert_status)](https://sonarcloud.io/summary/new_code?id=SSCHRE_rclone-glasswing)
![Windows](https://img.shields.io/badge/Windows-0078D6?logo=windows&logoColor=white)
![Linux](https://img.shields.io/badge/Linux-0078D6?logo=linux&logoColor=white)

<br />

<img src="docs/screenshots/job-running.png" alt="Glasswing running a sync job" width="860" />

</div>

<br />

Glasswing wraps the `rclone` you already have installed, and if you don't have it yet it can install it for you. It doesn't store or collect any credentials, it just uses your normal rclone config.

This is the Rust/Tauri rewrite of the previous version (based on Electron). It's a lot smaller and lighter (the installer is around 1-2 MB), but not every feature from the old app is back yet, see the [roadmap](#roadmap) for what's still coming.

## Features

### Jobs
- **Copy / sync / move / bisync**: pick the operation from a simple form
- **Live progress dashboard**: percent complete, ETA, speed, transferred bytes, checks and errors
- **Activity feed**: recent file events parsed from rclone output, with a **raw log** toggle for full verbose output
- **Dry run**: preview changes without writing anything
- **Delete excluded**: optional `--delete-excluded` for sync jobs
- **Saved jobs**: give a job a name and run it again in two clicks
- **Schedules**: run saved jobs every few hours, daily or weekly, also from the tray when the window is closed
- **Run history**: every run with its speed, files, errors and the exact command, ready to load back into the form
- **Cloud migration**: move a whole cloud to another one in the background (or only at night), and check every file before anything gets deleted
- **Notifications and webhooks**: get a notification when a job is done in the background, or ping Discord, Slack or any other address
- **Speed limit**: cap how fast everything goes, all day or only between certain hours
- **Extra rclone flags**: append your own arguments (e.g. `--transfers 8 --exclude "*.tmp"`), quotes work like in a shell
- **Swap paths**: flip source and destination with one click
- **Stop job**: cancel a running transfer

Bisync needs a resync the first time you run it between two paths, just turn on **Resync** in the form.

### Browse
- **Remote browser**: go through the folders on any remote, sort by column, and open recent folders right away
- **Split screen**: two remotes side by side (`Ctrl+\`), drag files across to copy or move them
- **Previews**: images (`.jpg`, `.png`), text (`.txt`), PDF, audio and video (`.mp3`, `.mp4`) and what's inside a `.zip` or `.7z`
- **Upload and download**: with live progress, by picking files or dragging them in
- **Rename, delete, new folder, copy to, move to**: right on the remote
- **Open with default app**: opens a copy of the file in whatever app normally handles it
- **Search**: look through a folder and everything in it
- **Bookmarks**: star a folder (or `Ctrl+D`) and jump back to it later
- **Compare folders**: see what's missing or different between two folders and copy over just that
- **Folder sizes**: see what's using all that space

### Remotes
- **Remote manager**: add remotes with a form built from rclone's own provider list, view a redacted config, reconnect and delete remotes
- **Browser sign-in**: OAuth providers (Google Drive, OneDrive, Dropbox…) get an "Authorize in browser" button
- **Expired sign-in check**: a few seconds after starting, Glasswing checks in the background if your remotes still accept their sign-in, and lets you reconnect the ones that don't. You can turn it off under Appearance
- **Mount as drive**: use a remote like a normal drive on Windows (needs [WinFsp](https://winfsp.dev/rel/)) or as a folder on Linux (needs `fuse3`)
- **Share a remote**: open it up to your TV, phone or other programs over WebDAV, HTTP, FTP or SFTP
- **Private vaults**: encrypt files before they leave your computer, with a short wizard around rclone crypt
- **Tidy config**: only the settings you actually change get written to `rclone.conf`
- **Quick insert remote**: drop `remote:path` into source or destination
- **Refresh remotes**: reload your rclone config
- **rclone config wizard**: open the classic interactive `rclone config` in a terminal

### Other
- **Installs rclone for you**: if rclone isn't on your computer, Glasswing offers to get the latest version from rclone's GitHub releases and checks it before using it. You pick if only Glasswing can use it or if it's added to your `PATH` too
- **Updates**: installs new versions of Glasswing and rclone from inside the app
- **Upload from Explorer**: right-click files or folders in Windows and pick Upload with Glasswing
- **Themes**: Glass or Catppuccin (light or dark, follows your OS)
- **Text size**: scale the whole UI from 80% to 130% under Appearance (or `Ctrl +`, `Ctrl -`, `Ctrl 0`), it remembers your choice
- **Custom title bar**: frameless window with its own min/max/close buttons
- **Small and fast**: native Rust backend, uses the system WebView instead of bundling a browser

## Prerequisites

1. **[rclone](https://rclone.org/install/)**. If it isn't on your `PATH`, Glasswing offers to install it the first time you start it
2. At least one remote configured (`rclone config` or the in-app remote manager), or local paths only
3. Only if you want to mount remotes: **[WinFsp](https://winfsp.dev/rel/)** on Windows or **fuse3** on Linux (`sudo apt install fuse3`)
4. For development:
   - **[Rust](https://rustup.rs/)** (stable)
   - **[Node.js](https://nodejs.org/)** 18+ and npm (only for the Tauri CLI)
   - The [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS. On Windows that's the Microsoft C++ Build Tools and WebView2 (WebView2 already ships with Windows 10/11)

When Glasswing installs rclone you choose who gets to use it:

- **Only Glasswing**: your `PATH` stays as it is, and if you install rclone yourself later on, Glasswing uses that one instead
- **Glasswing and the terminal**: on Windows its folder is added to your user `PATH`, on Linux and macOS it's linked in `~/.local/bin`

If rclone is on your `PATH`, you can check that it works in a new terminal:

```bash
rclone version
rclone listremotes
```

## Install & run (development)

```bash
git clone <this repo>
cd rclone-glasswing
npm install
npm start
```

`npm start` runs `tauri dev`, which builds the Rust side and opens the app. The first build takes a few minutes, after that it's quick.

## Build

```bash
npm run build
```

Installers end up in `src-tauri/target/release/bundle/`, on Windows that's an NSIS setup `.exe` and an `.msi`. The plain exe is at `src-tauri/target/release/glasswing.exe` and runs fine on its own if you want a portable version.

On Linux, `npm run build:linux` makes a `.deb`, `.rpm` and AppImage. Tauri can build for macOS (`.dmg` / `.app`) too, but I haven't tried that yet.

### Icons

The app icons are generated from `src-tauri/icons/app-icon.png`. If you change it, regenerate them with:

```bash
npx tauri icon src-tauri/icons/app-icon.png
```

## Usage

1. Pick an **operation**: copy, sync, move or bisync
2. Set **From** and **To**, local paths (`C:\folder`) or remotes (`myremote:path`)
3. Optionally use **Quick insert remote** to pick a configured remote and path
4. Turn on **Dry run** to test first
5. Hit **Run job** and watch the live progress panel
6. Use **Stop** to cancel, or **Show raw log** for the full output

### Path examples

| Type | Example |
|------|---------|
| Local (Windows) | `C:\Users\you\Documents\backup` |
| Local (macOS/Linux) | `/home/you/Documents/backup` |
| Remote | `gdrive:Photos/2024` |
| Remote + path | Pick `gdrive` + `Photos/2024` via quick insert |

The **Browse** buttons next to From/To open a folder picker for local folders only.

## How it works

The Rust backend spawns `rclone` as a child process. Jobs run with:

- `--stats 1s --stats-one-line --stats-one-line-date --verbose`

Output is streamed to the UI line by line and parsed into the dashboard. The remote manager uses rclone's own commands (`config dump`, `config providers`, `config create`, `config redacted`, `authorize`…), so it can't do anything to your config that rclone itself wouldn't.

Your rclone config is read the same way the CLI does, typically:

| OS | Config location |
|----|-----------------|
| Windows | `%APPDATA%\rclone\rclone.conf` |
| macOS | `~/.config/rclone/rclone.conf` |
| Linux | `~/.config/rclone/rclone.conf` |

If Glasswing installed rclone for you, the program itself is in:

| OS | rclone location |
|----|-----------------|
| Windows | `%LOCALAPPDATA%\com.rclone.gui.glasswing\rclone\` |
| macOS | `~/Library/Application Support/com.rclone.gui.glasswing/rclone/` |
| Linux | `~/.local/share/com.rclone.gui.glasswing/rclone/` |

Never commit `rclone.conf` or copy it into this repository or any forks, it may contain OAuth tokens and storage keys.

## Project structure

```
rclone-glasswing/
├── src-tauri/
│   ├── src/
│   │   ├── lib.rs          # App setup, jobs, rclone process management
│   │   ├── rclone.rs       # Finding and installing rclone
│   │   ├── user_path.rs    # Adding rclone to the PATH
│   │   ├── remotes.rs      # Remote manager commands
│   │   ├── sign_ins.rs     # Checking for expired sign-ins
│   │   ├── browse.rs       # Listing folders, uploads, downloads
│   │   ├── schedules.rs    # Scheduled jobs and the tray
│   │   ├── migrations.rs   # Cloud migration
│   │   ├── mounts.rs       # Mounting remotes as drives
│   │   ├── serves.rs       # Sharing remotes
│   │   └── main.rs         # Entry point
│   ├── capabilities/       # Tauri permissions
│   ├── icons/              # App icons (generated from app-icon.png)
│   └── tauri.conf.json     # Window, CSP and bundle config
├── src/
│   ├── index.html          # UI layout
│   ├── styles.css          # Theme and layout
│   ├── bridge.js           # window.rcloneGui API on top of Tauri
│   ├── renderer.js         # Job form, navigation, appearance
│   ├── job-output.js       # Stats parsing and progress dashboard
│   ├── browse.js           # Browse view
│   ├── sign-ins.js         # Expired sign-in check
│   └── remote-manager.js   # Remote manager dialog
├── docs/screenshots/
└── package.json            # Tauri CLI scripts
```

## Roadmap

Rewrite from Electron to Rust/Tauri, adding the old features back one by one:

- [x] Copy / sync / move jobs with live dashboard
- [x] Bisync
- [x] Custom rclone arguments
- [x] Remote management UI
- [x] Text size setting
- [x] Linux build
- [x] Saved jobs
- [x] Browse remotes (previews, upload, split screen, bookmarks, search…)
- [x] Run/job history
- [x] Themes
- [x] Cloud migration wizard
- [x] Scheduled jobs
- [x] Vault wizard (rclone crypt)
- [x] Bandwidth limit
- [x] Notifications and webhooks
- [x] Upload from Explorer (Windows)
- [x] Rclone self update + app self update
- [x] Install rclone automatically, just for Glasswing or on the `PATH`
- [x] Mount a remote
- [x] Rclone serve
- [x] Expired sign-in check
- [ ] Storage overview
- [ ] Bootstrap, Pico and Classic themes
- [ ] macOS build

## Screenshots

<table>
  <tr>
    <td align="center"><img src="docs/screenshots/jobs.png" alt="Jobs" /><br /><sub><b>Jobs</b> form</sub></td>
    <td align="center"><img src="docs/screenshots/job-running.png" alt="Running job" /><br /><sub><b>Live dashboard</b> while a job runs</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/remotes.png" alt="Remote manager" /><br /><sub><b>Remote manager</b></sub></td>
    <td align="center"><img src="docs/screenshots/add-remote.png" alt="Add remote" /><br /><sub><b>Add remote</b> with every rclone provider</sub></td>
  </tr>
</table>

## License

MIT, do whatever you want with it.

## Acknowledgements

- [rclone](https://rclone.org/): the engine behind the transfers
- [Tauri](https://tauri.app/): desktop shell
