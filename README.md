# DropDesk

A small native Windows app (Rust + egui, no browser) that mines Twitch drops.

- Log in with Twitch's device-code flow (enter a short code at twitch.tv/activate).
- Shows what it's mining now, what's queued, and a history of claimed drops.
- Games on your priority list are mined first; everything else follows, soonest-ending first.
- Drops only. No channel points, no chat.

## Running

Download `dropdesk.exe` and run it. Windows may show "Windows protected your PC" because the file is not code-signed; choose More info, then Run anyway.

## Build

    cargo build --release      # target/release/dropdesk.exe, about 5 MB
    cargo test

Needs the Rust MSVC toolchain and Visual Studio Build Tools (C++ workload).

## Files

Everything lives in `%APPDATA%\DropDesk`: `session.json` (login token, keep private), `settings.json`,
`history.json`, `catalog.json`.

## Notes

- Don't watch Twitch on the same account while it mines; Twitch then reports wrong progress.
- Campaigns come from a public catalogue (twitch-drops-api.sunkwi.com) merged with your Inventory,
  because Twitch hides the campaign list from the TV client the login uses.

## Updates

DropDesk checks GitHub Releases once a day. A newer `dropdesk.exe` is downloaded, checked against its SHA-256 and swapped in; it starts running the next time DropDesk is restarted (Settings has a Restart now button). Both the daily check and the automatic install can be switched off in Settings.

## Licence

MIT, see LICENSE.
