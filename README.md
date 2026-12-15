<div align="center">
  <img src="assets/logo.svg" alt="MC-Supervisor logo" width="110" />
  <h1>MC-Supervisor</h1>
  <p><strong>A local-first Minecraft server control plane for Windows, written in Rust + egui.</strong></p>

  [![CI](https://github.com/Piyolo/MC-Supervisor/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/Piyolo/MC-Supervisor/actions/workflows/ci.yml)
  [![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
  [![Platform: Windows 10/11 x64](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-blue.svg)](#requirements)
  [![Rust 2021](https://img.shields.io/badge/rust-2021-orange.svg)](Cargo.toml)
</div>

MC-Supervisor runs PaperMC on your own hardware with lifecycle controls, a live
console, version switching, world backups, and a Playit.gg tunnel in one native
window — no browser, no Electron, no server queues.

![MC-Supervisor dashboard](https://raw.githubusercontent.com/Piyolo/MC-Supervisor-Website/main/assets/Server_Dashboard.png)

![MC-Supervisor projects hub](https://raw.githubusercontent.com/Piyolo/MC-Supervisor-Website/main/assets/Projects_Hub.png)

## Features

- **Lifecycle control** — start, stop, and restart a supervised server from the
  dashboard, with a live console and a moderation rail (players, whitelist,
  bans, kick/pause actions).
- **Versions & JAR cache** — browse Paper builds, download with SHA-256
  verification, and switch versions instantly from a local cache. Switching
  stages safely online and takes a world snapshot first.
- **Java runtimes** — detects installed JDKs, or downloads a portable Temurin
  runtime matched to the server's Minecraft version (Java 8–25).
- **Projects hub** — multi-server workspace with create-server flow, card
  focus, and a migration assistant that imports or links existing server
  folders without rewriting them.
- **Worlds, files, content** — world `.zip` import/export and regeneration, an
  in-app browser with a text/YAML/JSON editor, and local plugin JAR
  management.
- **Backups** — one-click zipped world snapshots, restore, and two-step
  delete.
- **Playit.gg tunnel** — guided agent setup, automatic agent lifecycle with
  the server, and a copyable Join Address badge. Direct port forwarding and
  LAN play work too.
- **Local-first & portable** — no accounts, no telemetry, works offline. One
  workspace folder holds servers, runtimes, cache, and backups;
  server-specific settings stay in `supervisor.toml` while app state lives in
  `%APPDATA%\MC-Supervisor`.
- **Safe by default** — the supervisor never edits an existing server's
  `server.properties` or `eula.txt` behind your back, and world-affecting
  operations take a backup first.

## Requirements

- Windows 10 or 11 (x64)
- Java is not required up front — the onboarding screen checks for Java 21
  and the app can download a portable JDK for you.

## Download

Grab the latest installer from
[**Releases**](https://github.com/Piyolo/MC-Supervisor/releases/latest).

The installer is not code-signed yet, so Windows SmartScreen may warn on first
run — choose **More info → Run anyway**, and verify the SHA-256 hash published
in the release notes before running it.

## Build from source

Prerequisites: a stable Rust toolchain with the MSVC linker (Visual Studio
Build Tools), and [Inno Setup 7](https://jrsoftware.org/isinfo.php) only if you
want to build the installer.

```powershell
cargo build --release        # builds mc-supervisor.exe and mc-supervisor-gui.exe
cargo test                   # offline unit + worker suite
```

The live tests in `tests/live_e2e.rs` (starts a real server) and
`tests/live_versions.rs` (fetches Paper builds over the network) are
`#[ignore]`d by default. Run them explicitly when you want them:

```powershell
cargo test --test live_versions -- --ignored
cargo test --test live_e2e -- --ignored
```

Build the Windows installer (output goes to `installer\Output\`):

```powershell
cargo build --release
iscc installer\mc-supervisor.iss
```

CI runs the offline test suite on `windows-latest`.

## Project layout

| Path | What it is |
| ---- | ---------- |
| `src/main.rs`, `src/lib.rs` | `mc-supervisor` engine binary and shared library (lifecycle, console, validation, updates, backups, workspace) |
| `src/bin/gui.rs`, `src/gui/` | `mc-supervisor-gui` desktop app (egui/eframe): hub, dashboard, versions, worlds, files, content, backups, onboarding |
| `src/java.rs`, `src/version*.rs`, `src/process.rs`, `src/tunnel.rs` | Java resolution & downloads, Paper Fill client, server/playit process control |
| `tests/` | Offline worker/integration tests plus `#[ignore]`d live tests |
| `installer/mc-supervisor.iss` | Inno Setup script for the Windows installer |
| `assets/` | App logo and icon |
| `supervisor.toml` | Sample per-server configuration |
| `ROADMAP.md` | Shipped features and planned v2.0 work |

## Roadmap

See [ROADMAP.md](ROADMAP.md) for what shipped in v1.0 and what is planned for
v2.0. The companion website lives at
[Piyolo/MC-Supervisor-Website](https://github.com/Piyolo/MC-Supervisor-Website).

## License

[MIT](LICENSE)

---

MC-Supervisor is not an official Minecraft product. It is not approved by or
associated with Mojang or Microsoft.
