//! Integration tests for the engine worker (Task 6).
//!
//! Everything runs headless: no eframe window, just `egui::Context::default()`.
//! Every test bounds its receive with a timeout and drops the handles so the
//! worker thread exits — `cargo test` can never hang on a spawned worker.

use mc_supervisor::gui::worker::{spawn, EngineCmd, Lifecycle, WorkerHandles, WorkerMsg};
use mc_supervisor::validation::{CheckId, Report, Verdict};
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

fn recv(h: &WorkerHandles) -> WorkerMsg {
    h.msgs
        .recv_timeout(TIMEOUT)
        .unwrap_or_else(|e| panic!("no worker message within 5s: {e}"))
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
