<div align="center">

<img src="src-tauri/icons/icon.png" alt="Glasswing logo" width="120" />

# Glasswing

[Features](#features) | [Screenshots](#screenshots) | [Install & run](#install--run-development) | [Roadmap](#roadmap)

**A good looking desktop app for [rclone](https://rclone.org/).**<br />
Run copy, sync, move and bisync jobs and manage your remotes without touching the terminal.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](#license)
![Built with Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)
![Tauri](https://img.shields.io/badge/Tauri_2-24C8DB?logo=tauri&logoColor=white)
[![CI](https://github.com/SSCHRE/rclone-gui-glasswing/actions/workflows/ci.yml/badge.svg)](https://github.com/SSCHRE/rclone-gui-glasswing/actions/workflows/ci.yml)
[![Quality Gate](https://sonarcloud.io/api/project_badges/measure?project=SSCHRE_rclone-glasswing&metric=alert_status)](https://sonarcloud.io/summary/new_code?id=SSCHRE_rclone-glasswing)
![Windows](https://img.shields.io/badge/Windows-0078D6?logo=windows&logoColor=white)
![Linux](https://img.shields.io/badge/Linux-0078D6?logo=linux&logoColor=white)

<br />

<img src="docs/screenshots/job-running.png" alt="Glasswing running a sync job" width="860" />

</div>

<br />

Glasswing wraps the `rclone` you already have installed. It doesn't store or collect any credentials, it just uses your normal rclone config.

This is the Rust/Tauri rewrite of the previous version (based on Electron). It's a lot smaller and lighter (the installer is around 1-2 MB), but not every feature from the old app is back yet, see the [roadmap](#roadmap) for what's still coming.

## Features

### Jobs
- **Copy / sync / move / bisync**: pick the operation from a simple form
- **Live progress dashboard**: percent complete, ETA, speed, transferred bytes, checks and errors
- **Activity feed**: recent file events parsed from rclone output, with a **raw log** toggle for full verbose output
- **Dry run**: preview changes without writing anything
- **Delete excluded**: optional `--delete-excluded` for sync jobs
- **Extra rclone flags**: append your own arguments (e.g. `--transfers 8 --exclude "*.tmp"`), quotes work like in a shell
- **Swap paths**: flip source and destination with one click
- **Stop job**: cancel a running transfer

Bisync needs `--resync` the first time you run it between two paths, just add it under extra flags.

### Remotes
- **Remote manager**: add remotes with a form built from rclone's own provider list, view a redacted config, reconnect expired sign-ins and delete remotes
- **Browser sign-in**: OAuth providers (Google Drive, OneDrive, Dropbox…) get an "Authorize in browser" button
- **Tidy config**: only the settings you actually change get written to `rclone.conf`
- **Quick insert remote**: drop `remote:path` into source or destination
- **Refresh remotes**: reload your rclone config
- **rclone config wizard**: open the classic interactive `rclone config` in a terminal

### Other
- **Text size**: scale the whole UI from 80% to 130% under Appearance (or `Ctrl +`, `Ctrl -`, `Ctrl 0`), it remembers your choice
- **Custom title bar**: frameless window with its own min/max/close buttons
- **Small and fast**: native Rust backend, uses the system WebView instead of bundling a browser

## Prerequisites

1. **[rclone](https://rclone.org/install/)** installed and available on your `PATH`
2. At least one remote configured (`rclone config` or the in-app remote manager), or local paths only
3. For development:
   - **[Rust](https://rustup.rs/)** (stable)
   - **[Node.js](https://nodejs.org/)** 18+ and npm (only for the Tauri CLI)
   - The [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS. On Windows that's the Microsoft C++ Build Tools and WebView2 (WebView2 already ships with Windows 10/11)

Verify rclone works in a terminal:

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

Only the Windows build is tested right now. Tauri can build macOS (`.dmg` / `.app`) and Linux (AppImage / `.deb`) too, but I haven't tried those yet.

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

Never commit `rclone.conf` or copy it into this repository or any forks, it may contain OAuth tokens and storage keys.

## Project structure

```
rclone-glasswing/
├── src-tauri/
│   ├── src/
│   │   ├── lib.rs          # App setup, jobs, rclone process management
│   │   ├── remotes.rs      # Remote manager commands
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
- [ ] Storage overview
- [ ] Mount a remote
- [ ] Rclone serve
- [ ] Expired sign-in check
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
