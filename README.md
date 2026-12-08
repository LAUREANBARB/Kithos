<p align="center">
  <img src="assets/logo.png" alt="Kithos" width="160">
</p>

# Kithos

Private voice, video and text for a small friend group.

**Status:** pre-alpha on `nightly`. Auth, guilds, text chat with history and
search, uploads and a minimal Tauri client work. Voice, screen sharing, client
theming and profile customization do not exist yet.

## Stack

| Part | Choice |
| --- | --- |
| Client | Tauri v2, webview UI |
| Media | LiveKit Rust SDK, self-hosted SFU |
| Server | Rust, axum, SQLite |

Media never passes through the application server. The server issues a
short-lived, room-scoped LiveKit token and steps aside.

## Layout

```
crates/proto     wire types shared by server and client
crates/server    auth, chat, search, uploads, event fan-out
apps/desktop     Tauri shell, chat UI, media spikes in examples/
```

## Roadmap

- **P0** Media spike: native capture, 1080p60 published and rendered on a
  second machine. Done, see `apps/desktop/examples`.
- **P1** Server: auth, channels, history, search, uploads, WebSocket fan-out.
  Done, tests in `crates/server/tests`.
- **P2** Client: chat, theming, profiles, avatars, banners. Auth and chat only.
- **P3** Media integration: voice channels, screen share, device selection.
- **P4** Deploy: TLS, systemd units, backups, one rehearsed restore.

## Development

Rust toolchain and Node 20 or newer. On Linux, the Tauri prerequisites:
WebKitGTK 4.1, GTK3, PipeWire and `xdg-desktop-portal`.

```
cargo test -p kithos-server     # integration tests, in-memory database
cargo run -p kithos-server      # listens on 127.0.0.1:8080
cargo run -p kithos-desktop     # Tauri client
```

The server reads `KITHOS_DB` (SQLite URL), `KITHOS_ADDR` and `KITHOS_UPLOADS`.
The client's dev build reads `KITHOS_DEV_LOGIN=user:password` to sign in
automatically.

Headless containers cannot develop this project: the client needs a display,
an audio device, a GPU and a real screen to capture.

## Branching

`main` is what the group runs; `nightly` is where changes land first.

- Both branches must speak the same protocol, so a breaking wire-format change
  is `main`-blocking. A stable client against a nightly server is normal.
- Nightly builds carry a date suffix, such as `0.1.0-nightly.20261128`.
- Without CI this is a convention, not a pipeline; installers need a workflow
  running `tauri build` and uploading artifacts.

## License

Source-available under the **Kithos Personal Use License (KPUL) v1.0**, see
[`LICENSE`](LICENSE). Not an open-source license and not OSI-approved. Read,
modify and self-host for yourself or your private group; no redistribution or
commercial use. Third-party components keep their own terms, see
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

Copyright (c) 2026 DVRKXN. All rights reserved.

## Running your own instance

Nothing in the repository points at anyone's server. An instance is defined by
its environment, so two hosts running the same build are unrelated.

Copy `.env.example` to wherever your process manager keeps secrets, fill it in,
and start the server with those variables. The domain, LiveKit credentials and
invite code stay on your machine, never in git.

The client takes its server address at runtime. To ship a build that already
points at one instance, bake it in at compile time:

```
KITHOS_DEFAULT_SERVER=https://kithos.example.com cargo build -p kithos-desktop
```

A build from source without that variable defaults to localhost.
