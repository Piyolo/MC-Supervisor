//! Integration tests for the engine worker (Task 6).
//!
//! Everything runs headless: no eframe window, just `egui::Context::default()`.
//! Every test bounds its receive with a timeout and drops the handles so the
//! worker thread exits — `cargo test` can never hang on a spawned worker.

use mc_supervisor::gui::worker::{
    spawn, EngineCmd, Lifecycle, MigrationEvent, WorkerHandles, WorkerMsg,
};
use mc_supervisor::validation::{CheckId, Report, Verdict};
use mc_supervisor::workspace::WorkspaceBook;
use mc_supervisor::{Config, ServerState};

use std::fs;
use std::path::Path;
use std::time::Duration;

/// Generous but finite: `recv_timeout` converts a hang into a panic.
const TIMEOUT: Duration = Duration::from_secs(5);

/// A folder that passes the deterministic checks: jar present, EULA accepted.
fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("temp dir");
    fs::write(tmp.path().join("server.jar"), "").expect("write server.jar");
    fs::write(tmp.path().join("eula.txt"), "eula=true\n").expect("write eula.txt");
    tmp
}

fn config_for(dir: &Path) -> Config {
    Config::with_defaults(dir.to_path_buf(), "server.jar".to_string())
}

/// Next reply, skipping the asynchronous notifications the worker emits on
/// its own (`Attached` when focus moves, hub snapshots, workspace switches).
/// They can land between a command and its answer at any time.
fn recv(h: &WorkerHandles) -> WorkerMsg {
    loop {
        let msg = h
            .msgs
            .recv_timeout(TIMEOUT)
            .unwrap_or_else(|e| panic!("no worker message within 5s: {e}"));
        match msg {
            WorkerMsg::Attached { .. } | WorkerMsg::Hub(_) | WorkerMsg::WorkspaceChanged { .. } => {
                continue
            }
            other => return other,
        }
    }
}

fn verdict(report: &Report, id: CheckId) -> Verdict {
    report
        .checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("report is missing check {id:?}"))
        .verdict
}

/// Brief Step 2: `Validate` on a valid fixture round-trips as a `Report`.
///
/// The report runs the real `java -version` probe. This machine has Temurin
/// 21 on PATH (verified: `java -version` → 21.0.13.1), so the Java rows pass
/// too and the "no blocking failures" assertion holds end-to-end. Had java
/// been absent, only JavaPresent/JavaVersion could fail — the three
/// fixture-driven rows below would still pin the worker plumbing itself.
#[test]
fn validate_returns_a_report_for_a_valid_fixture() {
    let tmp = fixture();
    let h = spawn(config_for(tmp.path()), egui::Context::default());

    h.cmds
        .send(EngineCmd::Validate {
            server_dir: tmp.path().to_path_buf(),
            java_bin: "java".to_string(),
            java_args: vec!["-Xms1G".to_string(), "-Xmx3G".to_string()],
        })
        .expect("worker alive");

    let report = match recv(&h) {
        WorkerMsg::Validation(r) => r,
        other => panic!("expected Validation, got {other:?}"),
    };
    assert_eq!(verdict(&report, CheckId::FolderExists), Verdict::Pass);
    assert_eq!(verdict(&report, CheckId::JarFound), Verdict::Pass);
    assert_eq!(verdict(&report, CheckId::EulaAccepted), Verdict::Pass);
    assert!(
        !report.has_blocking_failures(),
        "unexpected blocking failures: {report:?}"
    );

    drop(h); // drops `cmds` → the worker thread exits
}

/// Brief Step 4: a lifecycle failure surfaces as `WorkerMsg::Error` fast,
/// never a hang or a panic.
///
/// The fixture has no `server.jar`, so `Config::validate` refuses the
/// start before any spawn. (A bogus `cfg.java_bin` used to be this
/// failure, but the worker now resolves a JDK itself before every start —
/// with a suitable JDK on the machine that spawn succeeds, by design.)
#[test]
fn lifecycle_error_surfaces_within_five_seconds() {
    let tmp = tempfile::tempdir().expect("temp dir");
    // Deliberately no server.jar: validate() must refuse the start.
    fs::write(tmp.path().join("eula.txt"), "eula=true\n").expect("write eula.txt");
    let h = spawn(config_for(tmp.path()), egui::Context::default());

    h.cmds
        .send(EngineCmd::Lifecycle(Lifecycle::Start))
        .expect("worker alive");

    // The state watcher may interleave Targets messages on transitions —
    // the contract is that Error arrives fast, not that it is first.
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let msg = h
            .msgs
            .recv_timeout(remaining)
            .unwrap_or_else(|e| panic!("no Error within 5s: {e}"));
        match msg {
            WorkerMsg::Error(e) => {
                assert!(!e.is_empty(), "error message must carry detail");
                break;
            }
            WorkerMsg::Versions(_) => continue,
            WorkerMsg::Attached { .. } | WorkerMsg::Hub(_) | WorkerMsg::WorkspaceChanged { .. } => {
                continue
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    drop(h);
}

/// The watch receivers handed out at spawn are live: a fresh subscriber sees
/// the supervisor's current state, and `RefreshState` answers with it.
#[test]
fn refresh_state_reports_the_current_state() {
    let tmp = fixture();
    let h = spawn(config_for(tmp.path()), egui::Context::default());

    // Fresh subscriber → current value (tokio watch guarantee).
    assert_eq!(*h.state.borrow(), ServerState::Offline);

    h.cmds.send(EngineCmd::RefreshState).expect("worker alive");
    match recv(&h) {
        WorkerMsg::Info(s) => assert_eq!(s, "OFFLINE"),
        other => panic!("expected Info, got {other:?}"),
    }

    drop(h);
}

/// Brief Step 1: `FetchLists` reads the three server files and answers once.
#[test]
fn fetch_lists_reads_player_files() {
    let tmp = fixture();
    fs::write(tmp.path().join("server.properties"), "white-list=true\n").unwrap();
    fs::write(
        tmp.path().join("whitelist.json"),
        r#"[{"name":"Steve","uuid":"aaaaaaaa-0000-0000-0000-000000000000"}]"#,
    )
    .unwrap();
    fs::write(
        tmp.path().join("banned-players.json"),
        r#"[{"name":"badkid123","reason":"grief"}]"#,
    )
    .unwrap();
    let h = spawn(config_for(tmp.path()), egui::Context::default());

    h.cmds.send(EngineCmd::FetchLists).expect("worker alive");
    match recv(&h) {
        WorkerMsg::Lists {
            whitelist_on,
            whitelist,
            banned,
            known,
        } => {
            assert_eq!(whitelist_on, Some(true));
            assert_eq!(whitelist, vec!["Steve"]);
            assert_eq!(banned, vec!["badkid123"]);
            assert!(known.iter().any(|p| p.name == "Steve"));
            assert!(known.iter().any(|p| p.name == "badkid123"));
        }
        other => panic!("expected Lists, got {other:?}"),
    }

    drop(h);
}

/// Offline moderation writes the player files without needing a running
/// server; the next `FetchLists` reports the updated lists and known players.
#[test]
fn moderate_updates_player_files_while_offline() {
    use mc_supervisor::gui::rail::ModAction;

    let tmp = fixture();
    let h = spawn(config_for(tmp.path()), egui::Context::default());

    h.cmds
        .send(EngineCmd::Moderate {
            action: ModAction::WhitelistAdd,
            name: "Steve".to_string(),
            uuid: Some("aaaaaaaa-0000-0000-0000-000000000000".to_string()),
        })
        .expect("worker alive");
    h.cmds
        .send(EngineCmd::Moderate {
            action: ModAction::Ban,
            name: "badkid123".to_string(),
            uuid: None,
        })
        .expect("worker alive");
    h.cmds
        .send(EngineCmd::SetWhitelistEnabled { on: true })
        .expect("worker alive");
    h.cmds.send(EngineCmd::FetchLists).expect("worker alive");

    match recv(&h) {
        WorkerMsg::Lists {
            whitelist_on,
            whitelist,
            banned,
            known,
        } => {
            assert_eq!(whitelist_on, Some(true));
            assert_eq!(whitelist, vec!["Steve"]);
            assert_eq!(banned, vec!["badkid123"]);
            assert!(known.iter().any(|p| p.name == "Steve"));
            assert!(known.iter().any(|p| p.name == "badkid123"));
        }
        other => panic!("expected Lists, got {other:?}"),
    }

    // Remove/pardon while offline also round-trips.
    h.cmds
        .send(EngineCmd::Moderate {
            action: ModAction::WhitelistRemove,
            name: "Steve".to_string(),
            uuid: None,
        })
        .expect("worker alive");
    h.cmds
        .send(EngineCmd::Moderate {
            action: ModAction::Pardon,
            name: "badkid123".to_string(),
            uuid: None,
        })
        .expect("worker alive");
    h.cmds.send(EngineCmd::FetchLists).expect("worker alive");
    match recv(&h) {
        WorkerMsg::Lists {
            whitelist, banned, ..
        } => {
            assert!(whitelist.is_empty());
            assert!(banned.is_empty());
        }
        other => panic!("expected Lists, got {other:?}"),
    }

    // Kick requires a running server.
    h.cmds
        .send(EngineCmd::Moderate {
            action: ModAction::Kick,
            name: "Steve".to_string(),
            uuid: None,
        })
        .expect("worker alive");
    match recv(&h) {
        WorkerMsg::Error(e) => assert!(e.contains("not running"), "{e}"),
        other => panic!("expected offline Error, got {other:?}"),
    }

    drop(h);
}

/// A cached head PNG is answered synchronously by `FetchSkin` without any
/// network access.
#[test]
fn fetch_skin_returns_cached_head_without_blocking() {
    use mc_supervisor::players;

    let tmp = fixture();
    let mut cfg = config_for(tmp.path());
    cfg.config_dir = tmp.path().to_path_buf();
    let cache_dir = players::skin_cache_dir(&cfg);
    fs::create_dir_all(&cache_dir).unwrap();
    let rgba = players::default_head_rgba("Steve");
    let key = players::skin_key("Steve", None);
    fs::write(
        cache_dir.join(format!("{key}.png")),
        mc_supervisor::png::encode_rgba_8(64, 64, &rgba),
    )
    .unwrap();
    let h = spawn(cfg, egui::Context::default());

    h.cmds
        .send(EngineCmd::FetchSkin {
            key: key.clone(),
            lookup: "Steve".to_string(),
        })
        .expect("worker alive");
    match recv(&h) {
        WorkerMsg::Skin { key: got_key, rgba } => {
            assert_eq!(got_key, key);
            assert_eq!(rgba.expect("cached head").len(), 64 * 64 * 4);
        }
        other => panic!("expected Skin, got {other:?}"),
    }

    drop(h);
}

// -- Cache sync (seed + fresh index after every refresh point) --------------

use mc_supervisor::cache;
use mc_supervisor::gui::worker::{VersionsCmd, VersionsEvent};
use mc_supervisor::versions::{write_sidecar, Channel, Sidecar, Target};

/// Next `Versions` event, skipping the startup `Targets`/`Runtimes` noise.
fn recv_versions(h: &WorkerHandles) -> VersionsEvent {
    loop {
        match recv(h) {
            WorkerMsg::Versions(ev) => return ev,
            _ => continue,
        }
    }
}

/// A config whose sidecar names the live jar as the installed target, with
/// `updates/` pinned inside the fixture (the default is CWD-relative) and
/// `config_dir` pinned too: `with_defaults` derives it from `server_dir`'s
/// parent, which for a tempdir is the shared system temp — tests would then
/// race over one cache directory.
fn seeded_config(tmp: &tempfile::TempDir) -> Config {
    let mut cfg = config_for(tmp.path());
    cfg.config_dir = tmp.path().to_path_buf();
    cfg.updates_dir = tmp.path().join("updates");
    // The worker now runs the pre-workspace server inside the default
    // workspace, whose `cache/jars` is the shared store. Point this config at
    // the same place so a build stored here is the one the scan sees.
    let book = WorkspaceBook::fresh(&cfg.config_dir);
    cfg.workspace_root = Some(book.workspaces[0].path.clone());
    fs::create_dir_all(&cfg.updates_dir).unwrap();
    let sidecar = Sidecar {
        project: "paper".into(),
        mc: "1.21.11".into(),
        build: 132,
        channel: Channel::Stable,
        sha256: String::new(),
        world_version: Some(4180),
        stamped_at_unix: 0,
    };
    write_sidecar(&cfg.updates_dir.join("installed.json"), &sidecar).unwrap();
    cfg
}

/// A cache scan seeds the live jar into an empty cache exactly once:
/// `Seeded` accompanies only the copy, `Cache` answers every scan — so the
/// startup toast fires only when something was actually copied.
#[test]
fn scan_cache_seeds_the_live_jar_exactly_once() {
    let tmp = fixture();
    let live = b"live-jar-bytes";
    fs::write(tmp.path().join("server.jar"), live).unwrap();
    let h = spawn(seeded_config(&tmp), egui::Context::default());

    // First scan: empty cache + live jar → copy, then the fresh index.
    h.cmds
        .send(EngineCmd::Versions(VersionsCmd::ScanCache))
        .expect("worker alive");
    match recv_versions(&h) {
        VersionsEvent::Seeded { mc, build } => {
            assert_eq!((mc.as_str(), build), ("1.21.11", 132));
        }
        other => panic!("expected Seeded on the first scan, got {other:?}"),
    }
    match recv_versions(&h) {
        VersionsEvent::Cache { entries, bytes } => {
            assert_eq!(entries.len(), 1, "the live jar is now cached");
            assert_eq!(bytes, live.len() as u64, "readout counts the copied bytes");
        }
        other => panic!("expected Cache after Seeded, got {other:?}"),
    }

    // Second scan: already seeded → index only, no duplicate toast.
    h.cmds
        .send(EngineCmd::Versions(VersionsCmd::ScanCache))
        .expect("worker alive");
    match recv_versions(&h) {
        VersionsEvent::Cache { entries, .. } => {
            assert_eq!(entries.len(), 1, "still exactly one entry");
        }
        other => panic!("expected Cache without a Seeded, got {other:?}"),
    }

    drop(h);
}

/// Deleting an inactive cached jar answers with a fresh `Cache` index and
/// never re-seeds: the live jar was untouched, so there is nothing new to
/// copy and no seeding toast.
#[test]
fn delete_cached_answers_with_a_fresh_index_only() {
    let tmp = fixture();
    let live = b"live-jar-bytes";
    fs::write(tmp.path().join("server.jar"), live).unwrap();
    let cfg = seeded_config(&tmp);
    // A second, inactive build sits in the cache next to the seeded one.
    let other = Target {
        project: "paper".into(),
        mc: "1.21.11".into(),
        build: 131,
        channel: Channel::Stable,
        sha256: "abcdef0123456789".into(),
    };
    let src = tmp.path().join("other.jar");
    fs::write(&src, b"inactive-jar").unwrap();
    cache::store(&cfg, &other, &src).expect("store inactive build");

    let h = spawn(cfg, egui::Context::default());

    // First scan: seeds the live jar alongside the pre-stored build.
    h.cmds
        .send(EngineCmd::Versions(VersionsCmd::ScanCache))
        .expect("worker alive");
    match recv_versions(&h) {
        VersionsEvent::Seeded { build, .. } => assert_eq!(build, 132),
        other => panic!("expected Seeded for the live jar, got {other:?}"),
    }
    match recv_versions(&h) {
        VersionsEvent::Cache { entries, .. } => assert_eq!(entries.len(), 2),
        other => panic!("expected Cache with both builds, got {other:?}"),
    }

    h.cmds
        .send(EngineCmd::Versions(VersionsCmd::DeleteCached {
            mc: "1.21.11".into(),
            build: 131,
        }))
        .expect("worker alive");
    match recv_versions(&h) {
        VersionsEvent::Deleted { mc, build } => {
            assert_eq!(mc, "1.21.11");
            assert_eq!(build, 131, "the deleted build is named for the toast");
        }
        other => panic!("expected Deleted for the removed build, got {other:?}"),
    }
    match recv_versions(&h) {
        VersionsEvent::Cache { entries, bytes } => {
            assert_eq!(entries.len(), 1, "the inactive build is gone");
            assert_eq!(entries[0].build, 132, "the live jar stays cached");
            assert_eq!(
                bytes,
                live.len() as u64,
                "readout drops to the live jar's size"
            );
        }
        other => panic!("expected a fresh Cache after delete, got {other:?}"),
    }

    drop(h);
}

// -- Create Server (Slice D) -------------------------------------------------

use mc_supervisor::gui::worker::{CreateEvent, HubSnapshot};
use mc_supervisor::versions::sha256_file;
use mc_supervisor::workspace::{CreateRequest, ImportRequest, ServerKind, WorkspaceIndex};

/// A config rooted entirely inside the fixture: the workspace book and its
/// cache must never touch the shared system temp.
fn fixture_config(dir: &Path) -> Config {
    let mut cfg = config_for(dir);
    cfg.config_dir = dir.to_path_buf();
    cfg
}

/// Next `Migration` outcome, discarding hub snapshots and attach noise.
fn recv_migration(h: &WorkerHandles) -> MigrationEvent {
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let msg = h
            .msgs
            .recv_timeout(remaining)
            .unwrap_or_else(|e| panic!("no Migration event within 5s: {e}"));
        if let WorkerMsg::Migration(ev) = msg {
            return ev;
        }
    }
}

/// Next `Hub` snapshot, discarding every other message. Commands answer
/// with several messages and the snapshot is the one the caller wants.
fn recv_hub(h: &WorkerHandles) -> HubSnapshot {
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let msg = h
            .msgs
            .recv_timeout(remaining)
            .unwrap_or_else(|e| panic!("no Hub snapshot within 5s: {e}"));
        if let WorkerMsg::Hub(snapshot) = msg {
            return snapshot;
        }
    }
}

/// Next `Create` event, discarding the hub noise a create job emits on the
/// way (provisioning pushes a snapshot before the install starts).
fn recv_create(h: &WorkerHandles) -> CreateEvent {
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let msg = h
            .msgs
            .recv_timeout(remaining)
            .unwrap_or_else(|e| panic!("no Create event within 5s: {e}"));
        if let WorkerMsg::Create(ev) = msg {
            return ev;
        }
    }
}

/// A minimal Paper-shaped jar: a zip carrying only `version.json` (the world
/// gate reads it; nothing else is needed for an offline install).
fn fake_jar(dir: &Path, mc: &str, world_version: u32) -> std::path::PathBuf {
    use std::io::Write;
    let path = dir.join(format!("fixture-{mc}-{world_version}.jar"));
    let file = fs::File::create(&path).expect("create fake jar");
    let mut zip = zip::ZipWriter::new(file);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("version.json", opts).expect("zip entry");
    write!(
        zip,
        r#"{{"id":"{mc}","world_version":{world_version},"stable":true}}"#
    )
    .expect("write version.json");
    zip.finish().expect("finish zip");
    path
}

fn create_request(name: &str, target: Target) -> CreateRequest {
    CreateRequest {
        name: name.to_string(),
        icon: "diamond".to_string(),
        icon_png: None,
        target,
        port: 25570,
        gamemode: "creative".to_string(),
        difficulty: "easy".to_string(),
        max_players: 8,
        online_mode: true,
        playit: false,
        eula: true,
        seed: String::new(),
    }
}

/// An invalid request is refused with every problem named at once, and the
/// workspace keeps exactly the entries it already had.
#[test]
fn create_refuses_an_invalid_request_without_registering_anything() {
    let tmp = fixture();
    let h = spawn(fixture_config(tmp.path()), egui::Context::default());
    let request = CreateRequest {
        name: "  ".to_string(),
        port: 0,
        max_players: 99,
        eula: false,
        ..create_request(
            "",
            Target {
                project: "paper".into(),
                mc: "1.21.11".into(),
                build: 0,
                channel: Channel::Stable,
                sha256: "deadbeef".into(),
            },
        )
    };
    h.cmds
        .send(EngineCmd::CreateServer { request })
        .expect("worker alive");

    let err = match recv_create(&h) {
        CreateEvent::Failed(err) => err,
        other => panic!("expected Failed, got {other:?}"),
    };
    assert!(err.contains("Server name"), "{err}");
    assert!(err.contains("EULA"), "{err}");
    assert!(
        !err.contains("Free Edition"),
        "server count is unlimited, so the auto-linked server doesn't gate creation: {err}"
    );

    h.cmds.send(EngineCmd::RefreshHub).expect("worker alive");
    let snapshot = recv_hub(&h);
    assert_eq!(
        snapshot.entries.len(),
        1,
        "a refused create registers nothing new"
    );

    drop(h);
}

/// The full create job: provision, then install from the jar cache (offline
/// and deterministic) — the entry lands in the workspace with the jar in
/// place, ready for the wizard flow.
#[test]
fn create_provisions_the_server_and_installs_the_jar_from_the_cache() {
    let tmp = fixture();
    let h = spawn(fixture_config(tmp.path()), egui::Context::default());

    // A brand-new workspace keeps the free-edition server slot open.
    h.cmds
        .send(EngineCmd::CreateWorkspace {
            name: "Fresh".to_string(),
        })
        .expect("worker alive");
    let ws_path = recv_hub(&h).workspace.path;

    // Seed the shared jar cache so the install is a local copy + hash check
    // — no network in tests.
    let jar = fake_jar(tmp.path(), "9.9.9-test", 4321);
    let sha = sha256_file(&jar).expect("hash the fake jar");
    let target = Target {
        project: "paper".into(),
        mc: "9.9.9-test".into(),
        build: 7,
        channel: Channel::Stable,
        sha256: sha.clone(),
    };
    let mut cache_cfg = config_for(tmp.path());
    cache_cfg.workspace_root = Some(ws_path.clone());
    cache::store(&cache_cfg, &target, &jar).expect("cache the build");

    h.cmds
        .send(EngineCmd::CreateServer {
            request: create_request("A Fresh Start", target),
        })
        .expect("worker alive");

    let slug = match recv_create(&h) {
        CreateEvent::Created { slug } => slug,
        other => panic!("expected Created, got {other:?}"),
    };
    assert_eq!(slug, "a-fresh-start");

    // Provision wrote the starter files; the install swapped the jar in.
    let server_dir = ws_path.join("servers").join(&slug);
    assert_eq!(
        fs::read_to_string(server_dir.join("eula.txt")).unwrap(),
        "eula=true\n"
    );
    assert!(server_dir.join("server.properties").is_file());
    assert!(server_dir.join("server-icon.png").is_file());
    let live = server_dir.join("server.jar");
    assert_eq!(
        sha256_file(&live).unwrap(),
        sha,
        "the jar came from the cache"
    );

    h.cmds.send(EngineCmd::RefreshHub).expect("worker alive");
    let snapshot = recv_hub(&h);
    let entry = snapshot
        .entries
        .iter()
        .find(|e| e.slug == slug)
        .expect("the created server is registered");
    assert_eq!(entry.name, "A Fresh Start");
    assert_eq!(entry.mc, "9.9.9-test");
    assert_eq!(entry.build, 7);
    assert_eq!(entry.port, 25570);

    drop(h);
}

// -- Migration Assistant -----------------------------------------------------

/// The migration path the GUI now drives: importing an existing folder must
/// persist a `ServerEntry` into `workspace.json` and publish it in the hub
/// snapshot (the Home & Projects grid reads that list).
#[test]
fn migration_import_registers_the_folder_in_workspace_json_and_the_hub() {
    let tmp = fixture();
    let h = spawn(fixture_config(tmp.path()), egui::Context::default());

    // A brand-new workspace keeps the free-edition server slot open; the
    // auto-linked fixture server stays in the original workspace.
    h.cmds
        .send(EngineCmd::CreateWorkspace {
            name: "Import Target".to_string(),
        })
        .expect("worker alive");
    let ws_path = recv_hub(&h).workspace.path;

    // An existing server folder outside the workspace: scan_folder accepts
    // it because it carries a server.jar + server.properties.
    let src = tmp.path().join("Legacy Factions");
    fs::create_dir_all(&src).expect("legacy folder");
    fs::write(src.join("server.jar"), b"jar").expect("jar");
    fs::write(src.join("server.properties"), "server-port=25591\n").expect("properties");

    h.cmds
        .send(EngineCmd::ImportServer {
            request: ImportRequest {
                path: src.clone(),
                name: "Legacy Factions".to_string(),
                link: true,
            },
        })
        .expect("worker alive");

    match recv_migration(&h) {
        MigrationEvent::Imported { slug, name, link } => {
            assert_eq!(slug, "legacy-factions");
            assert_eq!(name, "Legacy Factions");
            assert!(link, "the request asked for a linked folder");
        }
        other => panic!("expected Imported, got {other:?}"),
    }

    // The hub snapshot (what Home & Projects renders) lists the new server.
    h.cmds.send(EngineCmd::RefreshHub).expect("worker alive");
    let snapshot = recv_hub(&h);
    let entry = snapshot
        .entries
        .iter()
        .find(|e| e.slug == "legacy-factions")
        .expect("the imported server is registered");
    assert_eq!(entry.name, "Legacy Factions");
    assert_eq!(entry.kind, ServerKind::Linked);
    assert_eq!(entry.path, src);

    // workspace.json on disk carries the same entry.
    let index = WorkspaceIndex::load(&ws_path);
    let persisted = index
        .servers
        .iter()
        .find(|e| e.slug == "legacy-factions")
        .expect("workspace.json has the imported server");
    assert_eq!(persisted.path, src);
    assert_eq!(persisted.kind, ServerKind::Linked);

    // Linking never moves the folder.
    assert!(src.join("server.jar").is_file());

    drop(h);
}
