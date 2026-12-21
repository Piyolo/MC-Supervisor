//! Live end-to-end check through the same worker layer the GUI uses.
//!
//! Ignored by default: it starts the real supervised server (from
//! `supervisor.toml`) and takes a minute or two. Run explicitly:
//!
//! ```text
//! cargo test --test live_e2e -- --ignored --nocapture
//! ```
//!
//! It only reads the server folder and drives start/stop plus one harmless
//! console command — it never edits `server.properties`, `eula.txt`, or any
//! moderation file.

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use mc_supervisor::config::Config;
use mc_supervisor::gui::worker::{self, EngineCmd, Lifecycle, WorkerMsg};
use mc_supervisor::process::ServerState;
use tokio::sync::broadcast;

fn recv_msg(h: &worker::WorkerHandles, timeout: Duration) -> WorkerMsg {
    match h.msgs.recv_timeout(timeout) {
        Ok(msg) => msg,
        Err(RecvTimeoutError::Timeout) => panic!("no worker message within {timeout:?}"),
        Err(RecvTimeoutError::Disconnected) => panic!("worker died"),
    }
}

/// Drain the console stream until a line contains `needle`.
fn wait_for_log(h: &mut worker::WorkerHandles, needle: &str, timeout: Duration) {
    let start = Instant::now();
    loop {
        match h.logs.try_recv() {
            Ok(line) if line.text.contains(needle) => return,
            Ok(_) => continue,
            Err(broadcast::error::TryRecvError::Empty) => {
                assert!(
                    start.elapsed() < timeout,
                    "console line containing {needle:?} not seen within {timeout:?}"
                );
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(broadcast::error::TryRecvError::Closed) => panic!("log stream closed"),
        }
    }
}

/// Wait until the state watch reports `want`, surfacing any `Error` message.
fn wait_for_state(h: &worker::WorkerHandles, want: ServerState, deadline: Duration) {
    let start = Instant::now();
    loop {
        while let Ok(msg) = h.msgs.try_recv() {
            if let WorkerMsg::Error(e) = msg {
                panic!("engine error while waiting for {want:?}: {e}");
            }
        }
        let now = *h.state.borrow();
        if now == want {
            return;
        }
        assert!(
            start.elapsed() < deadline,
            "state {now:?} never reached {want:?} within {deadline:?}"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[test]
#[ignore = "starts the real server; run explicitly"]
fn live_validate_start_command_stop() {
    let cfg = Config::load(None).expect("supervisor.toml in the crate root");
    let ctx = egui::Context::default();
    let mut handles = worker::spawn(cfg.clone(), ctx);

    // 1. Onboarding validation on the real folder: nothing blocking.
    handles
        .cmds
        .send(EngineCmd::Validate {
            server_dir: cfg.server_dir.clone(),
            java_bin: cfg.java_bin.clone(),
            java_args: cfg.java_args.clone(),
        })
        .expect("worker alive");
    let report = loop {
        match recv_msg(&handles, Duration::from_secs(60)) {
            WorkerMsg::Validation(r) => break r,
            WorkerMsg::Info(_) => continue,
            WorkerMsg::Error(e) => panic!("validation error: {e}"),
            WorkerMsg::Lists { .. } => continue,
            WorkerMsg::Skin { .. } => continue,
            WorkerMsg::Versions(_) => continue,
            WorkerMsg::Attached { .. }
            | WorkerMsg::Hub(_)
            | WorkerMsg::WorkspaceChanged { .. }
            | WorkerMsg::HubVersions { .. }
            | WorkerMsg::HubBuilds { .. }
            | WorkerMsg::JdkRows { .. }
            | WorkerMsg::HubBackups { .. }
            | WorkerMsg::Create(_)
            | WorkerMsg::Migration(_)
            | WorkerMsg::Backups(_)
            | WorkerMsg::Content(_)
            | WorkerMsg::Worlds(_)
            | WorkerMsg::Files(_)
            | WorkerMsg::PlayitSetup(_) => continue,
        }
    };
    assert!(
        !report.has_blocking_failures(),
        "real server folder must pass: {:#?}",
        report
            .checks
            .iter()
            .filter(|c| matches!(c.verdict, mc_supervisor::validation::Verdict::Fail))
            .collect::<Vec<_>>()
    );
    assert_eq!(report.jar.as_deref(), Some(cfg.jar_name.as_str()));
    println!("validation: {} checks, 0 blocking", report.checks.len());

    // 2. Lists read from the real folder.
    handles
        .cmds
        .send(EngineCmd::FetchLists)
        .expect("worker alive");
    let lists = loop {
        match recv_msg(&handles, Duration::from_secs(10)) {
            WorkerMsg::Lists {
                whitelist_on,
                whitelist,
                banned,
                ..
            } => break (whitelist_on, whitelist, banned),
            WorkerMsg::Info(_) => continue,
            WorkerMsg::Error(e) => panic!("lists error: {e}"),
            WorkerMsg::Validation(_) => continue,
            WorkerMsg::Versions(_) => continue,
            WorkerMsg::Attached { .. }
            | WorkerMsg::Hub(_)
            | WorkerMsg::WorkspaceChanged { .. }
            | WorkerMsg::HubVersions { .. }
            | WorkerMsg::HubBuilds { .. }
            | WorkerMsg::JdkRows { .. }
            | WorkerMsg::HubBackups { .. }
            | WorkerMsg::Create(_)
            | WorkerMsg::Migration(_)
            | WorkerMsg::Backups(_)
            | WorkerMsg::Content(_)
            | WorkerMsg::Worlds(_)
            | WorkerMsg::Files(_)
            | WorkerMsg::PlayitSetup(_)
            | WorkerMsg::Skin { .. } => continue,
        }
    };
    println!(
        "lists: whitelist_on={:?}, {} whitelisted, {} banned",
        lists.0,
        lists.1.len(),
        lists.2.len()
    );

    // 3. Start → ONLINE.
    handles
        .cmds
        .send(EngineCmd::Lifecycle(Lifecycle::Start))
        .expect("worker alive");
    wait_for_state(&handles, ServerState::Online, Duration::from_secs(240));
    println!("state: ONLINE");

    // 3b. Tunnel agent auto-detected in the server folder and started with
    //     the server (bounded batch).
    wait_for_log(
        &mut handles,
        "[playit] agent started",
        Duration::from_secs(15),
    );
    println!("playit: agent started");

    // 3c. Double-start guard: a second Start while running must be rejected.
    handles
        .cmds
        .send(EngineCmd::Lifecycle(Lifecycle::Start))
        .expect("worker alive");
    let err = loop {
        match recv_msg(&handles, Duration::from_secs(10)) {
            WorkerMsg::Error(e) => break e,
            WorkerMsg::Info(_)
            | WorkerMsg::Lists { .. }
            | WorkerMsg::Skin { .. }
            | WorkerMsg::Validation(_)
            | WorkerMsg::Versions(_)
            | WorkerMsg::Attached { .. }
            | WorkerMsg::Hub(_)
            | WorkerMsg::WorkspaceChanged { .. }
            | WorkerMsg::HubVersions { .. }
            | WorkerMsg::HubBuilds { .. }
            | WorkerMsg::JdkRows { .. }
            | WorkerMsg::HubBackups { .. }
            | WorkerMsg::Create(_)
            | WorkerMsg::Migration(_)
            | WorkerMsg::Backups(_)
            | WorkerMsg::Content(_)
            | WorkerMsg::Worlds(_)
            | WorkerMsg::Files(_)
            | WorkerMsg::PlayitSetup(_) => continue,
        }
    };
    assert!(
        err.contains("already running"),
        "second start must be rejected, got: {err}"
    );
    println!("guard: second start rejected ({err})");

    // 4. A harmless console command through the same channel the command
    //    box uses.
    handles
        .cmds
        .send(EngineCmd::Raw("list".to_string()))
        .expect("worker alive");
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        matches!(*handles.state.borrow(), ServerState::Online),
        "server must still be ONLINE after a console command"
    );

    // 5. Stop → OFFLINE.
    handles
        .cmds
        .send(EngineCmd::Lifecycle(Lifecycle::Stop))
        .expect("worker alive");
    wait_for_state(&handles, ServerState::Offline, Duration::from_secs(120));
    println!("state: OFFLINE");

    // 5b. The tunnel agent is stopped with the server, not left orphaned.
    wait_for_log(
        &mut handles,
        "[playit] agent stopped",
        Duration::from_secs(15),
    );
    println!("playit: agent stopped");

    drop(handles);
}
