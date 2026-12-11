//! Integration tests for the engine worker (Task 6).
//!
//! Everything runs headless: no eframe window, just `egui::Context::default()`.
//! Every test bounds its receive with a timeout and drops the handles so the
//! worker thread exits — `cargo test` can never hang on a spawned worker.

use mc_supervisor::gui::worker::{spawn, EngineCmd, Lifecycle, WorkerHandles, WorkerMsg};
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
        } => {
            assert_eq!(whitelist_on, Some(true));
            assert_eq!(whitelist, vec!["Steve"]);
            assert_eq!(banned, vec!["badkid123"]);
        }
        other => panic!("expected Lists, got {other:?}"),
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
