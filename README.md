<p align="center">
  <img src="assets/icon.png" alt="DropDesk icon" width="112" height="112">
</p>

<h1 align="center">DropDesk</h1>

<p align="center"><b>A tiny native Windows app that mines Twitch drops. No browser, no bloat.</b></p>

<p align="center">
  <a href="https://github.com/1Dkjd/dropdesk/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/1Dkjd/dropdesk?color=9146FF"></a>
  <a href="https://github.com/1Dkjd/dropdesk/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/1Dkjd/dropdesk/total?color=9146FF"></a>
  <a href="https://github.com/1Dkjd/dropdesk/actions/workflows/ci.yml"><img alt="Build" src="https://github.com/1Dkjd/dropdesk/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/github/license/1Dkjd/dropdesk?color=9146FF"></a>
  <img alt="Platform: Windows, Rust" src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20Rust-9146FF">
</p>

<p align="center"><a href="https://github.com/1Dkjd/dropdesk/releases/latest"><b>Download the latest release</b></a></p>

## Screenshots

| Mining | Games |
| :---: | :---: |
| <img src="docs/screenshots/now.png" alt="Mining tab: current drop, progress and the queue"> | <img src="docs/screenshots/games.png" alt="Games tab: Never, Auto and Priority per game"> |
| **Inventory** | **History** |
| <img src="docs/screenshots/inventory.png" alt="Inventory tab: rewards grouped by game with CSV and JSON export"> | <img src="docs/screenshots/history.png" alt="History tab: drops claimed by DropDesk"> |

## Features

- **Device-code login.** Enter a short code at twitch.tv/activate; your password never touches the app.
- **Smart queue.** Priority games first, then everything else with the soonest-ending campaign first. "Mine now" and "Make #1" buttons override it when you want.
- **Never / Auto / Priority** controls on every game.
- **Inventory.** Rewards grouped by game, searchable, with CSV and JSON export.
- **Auto-updates**, verified with SHA-256 before the exe is replaced.
- **System tray and Compact Mode.** Closes to the tray and keeps mining; a small always-on-top view when you want one.
- **Light.** One native exe of about 7 MB, near-zero CPU when idle.
- **Drops only.** No channel points, no chat.

## Running

1. Download `dropdesk.exe` from the [latest release](https://github.com/1Dkjd/dropdesk/releases/latest) and run it. There is no installer.
2. Log in with the device code.

Windows may show **"Windows protected your PC"** because the exe is not code-signed (a certificate costs money). Choose **More info**, then **Run anyway**. To check the file is the one published here:

```powershell
Get-FileHash .\dropdesk.exe -Algorithm SHA256
```

The hash must match `SHA256SUMS.txt` on the release page. If you would rather not trust a binary, [build it from source](#build-from-source); the whole app is in this repo.

DropDesk checks GitHub Releases once a day. A newer `dropdesk.exe` is downloaded, checked against its SHA-256 and swapped in; it starts running the next time DropDesk restarts (Settings has a Restart now button). The daily check and the automatic install can each be switched off in Settings.

## Files & privacy

Everything lives in `%APPDATA%\DropDesk`:

| File | What it is |
| --- | --- |
| `session.json` | Your Twitch login token |
| `settings.json` | Your settings and game choices |
| `history.json` | Drops DropDesk has claimed |
| `catalog.json` | Cached campaign list |

> [!WARNING]
> `session.json` is a login for your Twitch account. It stays on your PC. Never share it, attach it to an issue or commit it.

DropDesk talks to Twitch, to GitHub (update check) and to a public campaign catalogue (`twitch-drops-api.sunkwi.com`). Nothing else, and no telemetry. Delete the folder to remove all local data.

## Troubleshooting & FAQ

**Why don't I see progress if I watch Twitch at the same time?**
Don't watch Twitch on the same account while DropDesk mines. Twitch then reports wrong progress. Use the app, or a different account, for watching.

**Why does a game need account linking?**
Some campaigns only count once your Twitch account is linked to the game's account (Steam, Riot, and so on) on the publisher's site. Those campaigns appear under **Set aside** with a **Link account** button. Link once and they join the queue.

**Why does the campaign list come from a catalogue?**
Twitch hides the campaign list from the TV client the login uses, so DropDesk merges a public catalogue with your own Inventory.

**Something looks wrong.**
Open the **Event log** tab and press **Copy diagnostics** (version, settings and log; no account name or tokens). Paste it into an [issue](https://github.com/1Dkjd/dropdesk/issues/new/choose).

## Build from source

Needs the Rust MSVC toolchain and Visual Studio Build Tools (C++ workload).

```powershell
cargo build --release   # target\release\dropdesk.exe
cargo test
```

## License

[MIT](LICENSE)
