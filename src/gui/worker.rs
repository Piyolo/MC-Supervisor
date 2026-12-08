//! Engine worker: the thread bridge between the GUI and the tokio engine.
//!
//! The GUI thread never touches tokio. It sends [`EngineCmd`]s over a
//! blocking `std::sync::mpsc` channel, reads [`WorkerMsg`]s back the same
//! way, and samples the pushed `watch`/`broadcast` receivers — no `.await`
//! is ever reachable from the UI side. A dedicated worker thread owns the
//! tokio [`Runtime`], the [`Supervisor`], and one blocking receive loop:
//! drop the command sender and the loop ends, the runtime is dropped, and
//! the thread exits — no orphan, no shutdown handshake.

use crate::config::Config;
use crate::process::{LogLine, ServerState, Supervisor, Telemetry};
use crate::server_files;
use crate::validation::{self, Report};

use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::thread;

use tokio::sync::{broadcast, watch};

// ---------------------------------------------------------------------------
// Channel payloads
// ---------------------------------------------------------------------------

/// A lifecycle action the GUI can trigger on the supervised server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    Start,
    Stop,
    Restart,
    Pause,
    Resume,
    DrainRestart,
}

/// Commands flowing GUI → worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineCmd {
    Lifecycle(Lifecycle),
    /// A raw console line, as typed by the user (leading `/` optional).
    Raw(String),
    Validate {
        server_dir: PathBuf,
        java_bin: String,
        java_args: Vec<String>,
    },
    /// Re-read whitelist/bans from disk.
    FetchLists,
    /// Re-read the current state; answered with `Info(state)`.
    RefreshState,
}

/// Results flowing worker → GUI. Not every command produces one: successful
/// lifecycle/raw commands are observable through the watch channels and the
/// log stream, so they stay silent; failures always arrive as [`Error`].
///
/// [`Error`]: WorkerMsg::Error
#[derive(Debug)]
pub enum WorkerMsg {
    Validation(Report),
    Lists {
        whitelist_on: Option<bool>,
        whitelist: Vec<String>,
        banned: Vec<String>,
    },
    Info(String),
    Error(String),
}

/// Everything the GUI side of the bridge needs. Dropping it (specifically
/// the `cmds` sender) is what shuts the worker down.
pub struct WorkerHandles {
    pub cmds: mpsc::Sender<EngineCmd>,
    pub msgs: mpsc::Receiver<WorkerMsg>,
    pub state: watch::Receiver<ServerState>,
    pub telemetry: watch::Receiver<Telemetry>,
    pub logs: broadcast::Receiver<LogLine>,
}

// ---------------------------------------------------------------------------
// Spawn
// ---------------------------------------------------------------------------

/// Start the engine worker thread and hand back the GUI's handles.
///
/// Blocks only for the (tiny) startup rendezvous — building the runtime and
/// the `Supervisor` — never during the event loop.
pub fn spawn(cfg: Config, ctx: egui::Context) -> WorkerHandles {
    let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCmd>();
    let (msg_tx, msg_rx) = mpsc::channel::<WorkerMsg>();
    // Startup rendezvous: the worker thread reports the three receivers it
    // created on the `Supervisor` back to us.
    let (ready_tx, ready_rx) = mpsc::channel::<(
        watch::Receiver<ServerState>,
        watch::Receiver<Telemetry>,
        broadcast::Receiver<LogLine>,
    )>();

    let thread_ctx = ctx.clone();
    thread::Builder::new()
        .name("mc-supervisor-worker".to_string())
        .spawn(move || run(cfg, thread_ctx, cmd_rx, msg_tx, ready_tx))
        .expect("failed to spawn the engine worker thread");

    let (state, telemetry, logs) = ready_rx
        .recv()
        .expect("engine worker died during startup");
    WorkerHandles {
        cmds: cmd_tx,
        msgs: msg_rx,
        state,
        telemetry,
        logs,
    }
}

// ---------------------------------------------------------------------------
// Worker thread
// ---------------------------------------------------------------------------

/// Body of the worker thread: build the runtime + supervisor, publish the
/// receivers, then serve commands until the GUI drops the sender.
fn run(
    cfg: Config,
    ctx: egui::Context,
    cmd_rx: mpsc::Receiver<EngineCmd>,
    msg_tx: mpsc::Sender<WorkerMsg>,
    ready_tx: mpsc::Sender<(
        watch::Receiver<ServerState>,
        watch::Receiver<Telemetry>,
        broadcast::Receiver<LogLine>,
    )>,
) {
    let runtime = tokio::runtime::Runtime::new().expect("failed to build the tokio runtime");
    let sup = Supervisor::new(cfg);

    // Forwarder: wake the GUI the moment console output lands, instead of
    // waiting for the next frame tick. Two receivers (this one and the one
    // handed to the GUI) both see every line — broadcast semantics.
    runtime.spawn(forward_logs(sup.subscribe_logs(), ctx.clone()));

    let _ = ready_tx.send((sup.state_watch(), sup.telemetry_watch(), sup.subscribe_logs()));
    drop(ready_tx);

    // Blocking command loop: the channel close (GUI dropped `cmds`) ends it,
    // then `runtime` and `sup` drop and the thread exits.
    while let Ok(cmd) = cmd_rx.recv() {
        let msg = handle(&runtime, &sup, cmd);
        // The GUI may have dropped its receiver — a missing listener is not
        // a reason to die mid-command.
        if let Some(msg) = msg {
            let _ = msg_tx.send(msg);
        }
        ctx.request_repaint();
    }
}

/// Handle one command. `None` means "nothing to tell the GUI" (successful
/// lifecycle/raw commands — their effect shows up in the watch channels).
fn handle(
    runtime: &tokio::runtime::Runtime,
    sup: &Arc<Supervisor>,
    cmd: EngineCmd,
) -> Option<WorkerMsg> {
    match cmd {
        // Blocking work runs straight on this thread — it owns the runtime,
        // so it is allowed to block; the GUI is a different thread.
        EngineCmd::Validate {
            server_dir,
            java_bin,
            java_args,
        } => Some(WorkerMsg::Validation(validation::validate(
            &server_dir,
            &java_bin,
            &java_args,
        ))),
        EngineCmd::FetchLists => Some(WorkerMsg::Lists {
            whitelist_on: server_files::whitelist_enabled(&sup.config().server_dir),
            whitelist: server_files::whitelist_entries(&sup.config().server_dir),
            banned: server_files::banned_players(&sup.config().server_dir),
        }),
        EngineCmd::RefreshState => Some(WorkerMsg::Info(sup.state().to_string())),

        // Async engine calls: block this thread (never the GUI's).
        EngineCmd::Lifecycle(l) => runtime
            .block_on(lifecycle(sup, l))
            .err()
            .map(|e| WorkerMsg::Error(e.to_string())),
        EngineCmd::Raw(line) => runtime
            .block_on(sup.send_command(&line))
            .err()
            .map(|e| WorkerMsg::Error(e.to_string())),
    }
}

/// Map the GUI's lifecycle enum onto the supervisor's methods.
async fn lifecycle(sup: &Arc<Supervisor>, l: Lifecycle) -> anyhow::Result<()> {
    match l {
        Lifecycle::Start => Arc::clone(sup).start().await,
        Lifecycle::Stop => sup.stop().await,
        Lifecycle::Restart => sup.restart().await,
        Lifecycle::Pause => sup.pause().await,
        Lifecycle::Resume => sup.resume().await,
        Lifecycle::DrainRestart => Arc::clone(sup).drain_restart().await,
    }
}

/// Drain the log broadcast and poke the GUI once per batch.
///
/// Waits on `recv().await` (no busy loop), then empties the queue with
/// `try_recv`. `Lagged` means we dropped lines to overflow — skip them and
/// keep draining; `Closed` means the `Supervisor` is gone — stop.
async fn forward_logs(mut logs: broadcast::Receiver<LogLine>, ctx: egui::Context) {
    loop {
        match logs.recv().await {
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => break,
        }
        loop {
            match logs.try_recv() {
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Empty) => break,
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(broadcast::error::TryRecvError::Closed) => return,
            }
        }
        ctx.request_repaint();
    }
}
