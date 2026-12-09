# MC-Supervisor roadmap

MC-Supervisor is a local-first Minecraft server control plane for Windows: a
native Rust + egui desktop app that runs PaperMC servers on your own hardware.

## Shipped in v1.0

- **First-run onboarding** — Java check, create-a-server, or open an existing
  server folder.
- **Guided Playit.gg setup** — locate the agent, claim it, create a tunnel,
  and paste the public address (local/LAN-only play works without it).
- **Projects hub** — card-focused multi-server workspaces with create,
  import, and migration.
- **Dashboard** — start / stop / restart lifecycle controls, live console,
  and the moderation rail.
- **Versions** — browse Paper builds, SHA-256-verified downloads, a local JAR
  cache, and safe staged updates with a world snapshot before switching.
- **Content** — local plugin JAR management.
- **Worlds** — upload, download, regenerate, and `.zip` transfer.
- **Files** — in-app browser and text/YAML/JSON config editor.
- **Backups** — zipped world snapshots, restore, and two-step delete.
- **Settings** — RAM slider (1–4 GB), Java runtime detection and portable
  Temurin JDK download, Playit.gg tunnel configuration.
- **Windows installer** — per-user config home, a picked workspace root,
  shortcuts, and an uninstall entry.

## Planned for v2.0

- Unlimited local server profiles and simultaneous multi-server running
- Full-system RAM slider
- One-click Modrinth / Hangar plugin browser
- Scheduled backups
- Remote server management over SSH/SFTP + RCON
- Aikar/ZGC JVM tuning presets
- Encrypted cloud backup sync

## Guiding principles

- **Local-first** — no accounts, no telemetry, no cloud dependency.
- **Safe by default** — never modifies an existing server's
  `server.properties` or `eula.txt`; downloaded builds are SHA-256 verified;
  world-affecting changes take a backup first.
- **Portable workspace** — servers, runtimes, JAR cache, and backups live in
  one folder you choose.
- **Clean config separation** — server-specific settings stay in
  `supervisor.toml`; app state lives in `%APPDATA%\MC-Supervisor`.
