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
use crate::java;
use crate::process::{LogLine, ServerState, Supervisor, Telemetry};
use crate::server_files;
use crate::validation::{self, Report};
use crate::versions::{self, Build, BuildSource, PaperSource, Target, VersionGroup, WorldChange};

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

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
    /// GUI-only Java selection: which major to prefer on the next start
    /// (None = fully automatic). Clears the runtime scan cache.
    ConfigureJava {
        override_major: Option<u32>,
    },
    /// Versions operations (browse, install, stage, cancel).
    Versions(VersionsCmd),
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
    /// Versions-tab job outcomes.
    Versions(VersionsEvent),
}

/// Versions-tab jobs. Downloads are guarded by `JobGuard` (at most one at a
/// time); fetches are read-only and free to run alongside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionsCmd {
    /// Fetch the project's version list for the sidebar.
    FetchVersions,
    /// Fetch the build list for one selected Minecraft version.
    FetchBuilds { mc: String },
    /// Re-read the installed/staged targets from disk.
    RefreshTargets,
    /// Download and verify `target`, then stage it (server may be running).
    Stage {
        target: Target,
        acknowledge_world_change: bool,
    },
    /// Download, verify and swap in immediately (server must be OFFLINE).
    Install {
        target: Target,
        acknowledge_world_change: bool,
    },
    /// Drop the staged jar.
    CancelStaged,
    /// Re-read the jar cache (entries + total bytes).
    ScanCache,
    /// Remove one cached jar; answered with a fresh `Cache` event.
    DeleteCached { mc: String, build: u64 },
    /// Probe the environment for installed JDKs → `Runtimes` (inline).
    ScanJava,
    /// Download + unpack a portable Temurin JDK into runtimes/ (guarded).
    DownloadJdk { major: u32 },
}

/// Events flowing back to the Versions tab. The tab clears its busy state on
/// `Staged`/`Installed`/`Failed`.
#[derive(Debug)]
pub enum VersionsEvent {
    Versions(Vec<VersionGroup>),
    Builds {
        mc: String,
        builds: Vec<Build>,
    },
    Targets {
        installed: Option<Target>,
        staged: Option<Target>,
        /// MC version the server last *booted* with (downgrade warning base).
        last_booted: Option<String>,
    },
    /// A guarded download job has started.
    Started {
        target: Target,
    },
    Progress {
        downloaded: u64,
        total: Option<u64>,
    },
    Staged {
        target: Target,
    },
    Installed {
        target: Target,
        world_change: WorldChange,
        backup: Option<PathBuf>,
    },
    Cancelled,
    /// The current contents of the local jar cache.
    Cache {
        entries: Vec<crate::cache::CacheEntry>,
        bytes: u64,
    },
    /// One cached jar was removed successfully; the toast names it.
    Deleted {
        mc: String,
        build: u64,
    },
    /// Startup/target-load seeding copied the live jar into the cache.
    /// Fires only on an actual copy — routine no-op scans stay silent, so
    /// the GUI toasts this exactly once per newly discovered jar.
    Seeded {
        mc: String,
        build: u64,
    },
    /// Installed JDKs found by the latest scan.
    Runtimes {
        entries: Vec<java::Runtime>,
    },
    /// A JDK download job has started.
    JdkStarted {
        major: u32,
    },
    JdkProgress {
        downloaded: u64,
        total: Option<u64>,
    },
    /// Unpacked and verified; a fresh `Runtimes` was sent just before it.
    JdkReady {
        major: u32,
    },
    Failed(String),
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

    let (state, telemetry, logs) = ready_rx.recv().expect("engine worker died during startup");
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

    // State watcher: every transition re-sends Targets from disk, so the
    // header/chips never go stale (e.g. a restart applies a staged jar).
    let state_rx = sup.state_watch();
    let cfg_w = sup.config().clone();
    let msg_w = msg_tx.clone();
    runtime.spawn(async move {
        let mut state_rx = state_rx;
        while state_rx.changed().await.is_ok() {
            let _ = msg_w.send(WorkerMsg::Versions(VersionsEvent::Targets {
                installed: versions::read_installed(&cfg_w),
                staged: versions::read_staged(&cfg_w),
                last_booted: versions::read_last_boot(&cfg_w).map(|b| b.mc),
            }));
        }
    });

    let _ = ready_tx.send((
        sup.state_watch(),
        sup.telemetry_watch(),
        sup.subscribe_logs(),
    ));
    drop(ready_tx);

    // Blocking command loop: the channel close (GUI dropped `cmds`) ends it,
    // then `runtime` and `sup` drop and the thread exits.
    let jobs = Arc::new(JobGuard::default());
    let java_state = Arc::new(JavaState::default());
    while let Ok(cmd) = cmd_rx.recv() {
        let msg = handle(&runtime, &sup, cmd, &jobs, &java_state, &ctx, &msg_tx);
        // The GUI may have dropped its receiver — a missing listener is not
        // a reason to die mid-command.
        if let Some(msg) = msg {
            let _ = msg_tx.send(msg);
        }
        ctx.request_repaint();
    }
}

/// Handle one command. `None` means "nothing to tell the GUI" (successful
/// lifecycle/raw commands — their effect shows up in the watch channels,
/// spawned version jobs — they report through `msg_tx` as they progress).
fn handle(
    runtime: &tokio::runtime::Runtime,
    sup: &Arc<Supervisor>,
    cmd: EngineCmd,
    jobs: &Arc<JobGuard>,
    java_state: &Arc<JavaState>,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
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

        // Versions: fast local work (cancel, targets) runs inline; fetches
        // and downloads are spawned so this loop keeps serving Cancel and
        // lifecycle commands while a job runs. Every outcome is a
        // `WorkerMsg::Versions`, so these arms report nothing directly.
        EngineCmd::Versions(cmd) => {
            match cmd {
                VersionsCmd::CancelStaged => match versions::cancel_staged(sup.config()) {
                    Ok(()) => {
                        let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::Cancelled));
                    }
                    Err(e) => {
                        let _ =
                            msg_tx.send(WorkerMsg::Versions(VersionsEvent::Failed(e.to_string())));
                    }
                },
                VersionsCmd::RefreshTargets => {
                    let cfg = sup.config();
                    let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::Targets {
                        installed: versions::read_installed(cfg),
                        staged: versions::read_staged(cfg),
                        last_booted: versions::read_last_boot(cfg).map(|s| s.mc),
                    }));
                }
                VersionsCmd::ScanCache => {
                    push_cache(msg_tx, ctx, sup.config());
                }
                VersionsCmd::ScanJava => {
                    // Fresh probe, and refresh the launch-resolution cache so
                    // the worker and the GUI always see the same JDK list.
                    java_state.invalidate();
                    let entries = java_state.scan(sup.config());
                    let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::Runtimes { entries }));
                }
                VersionsCmd::DeleteCached { mc, build } => {
                    let outcome = crate::cache::delete(sup.config(), &mc, build);
                    match outcome {
                        Ok(_) => {
                            let _ = msg_tx
                                .send(WorkerMsg::Versions(VersionsEvent::Deleted { mc, build }));
                            push_cache(msg_tx, ctx, sup.config());
                        }
                        Err(e) => {
                            let _ = msg_tx
                                .send(WorkerMsg::Versions(VersionsEvent::Failed(e.to_string())));
                        }
                    }
                }
                other => start_versions_job(runtime, sup, other, jobs, java_state, ctx, msg_tx),
            }
            ctx.request_repaint();
            None
        }

        // Async engine calls: block this thread (never the GUI's).
        EngineCmd::Lifecycle(l) => {
            // Resolve the JDK for this start on the worker thread before
            // spawning: manual override first, then auto for the installed
            // MC version. None → start() keeps cfg.java_bin (CLI behavior).
            if matches!(
                l,
                Lifecycle::Start | Lifecycle::Restart | Lifecycle::DrainRestart
            ) {
                let runtimes = java_state.scan(sup.config());
                let launch =
                    java::resolve_launch(sup.config(), java_state.override_major(), &runtimes);
                sup.set_java_launch(launch);
            }
            runtime
                .block_on(lifecycle(sup, l))
                .err()
                .map(|e| WorkerMsg::Error(e.to_string()))
        }
        EngineCmd::ConfigureJava { override_major } => {
            java_state.set_override(override_major);
            java_state.invalidate();
            None
        }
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

// ---------------------------------------------------------------------------
// Versions jobs
// ---------------------------------------------------------------------------

/// Worker-local Java selection state: the manual override plus a cached
/// runtime scan (None = needs a (re)scan). Lives on the worker thread —
/// resolution never runs on the GUI.
#[derive(Default)]
struct JavaState {
    override_major: std::sync::RwLock<Option<u32>>,
    runtimes: std::sync::Mutex<Option<Vec<java::Runtime>>>,
}

impl JavaState {
    /// Scanned runtimes, probing the environment only on first use.
    fn scan(&self, cfg: &Config) -> Vec<java::Runtime> {
        let mut cache = self.runtimes.lock().unwrap_or_else(|e| e.into_inner());
        if cache.is_none() {
            *cache = Some(java::scan(&cfg.config_dir.join("runtimes")));
        }
        cache.clone().unwrap_or_default()
    }

    fn override_major(&self) -> Option<u32> {
        *self
            .override_major
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn set_override(&self, major: Option<u32>) {
        *self
            .override_major
            .write()
            .unwrap_or_else(|e| e.into_inner()) = major;
    }

    /// Drop the scan cache (a new JDK may have been installed).
    fn invalidate(&self) {
        let mut cache = self.runtimes.lock().unwrap_or_else(|e| e.into_inner());
        *cache = None;
    }
}

/// At most one Versions job (fetch / download) runs at a time. `try_acquire`
/// hands out a ticket whose `Drop` frees the slot.
#[derive(Default)]
struct JobGuard {
    busy: Arc<AtomicBool>,
}

impl JobGuard {
    fn try_acquire(&self) -> Option<JobTicket> {
        self.busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| JobTicket {
                busy: Arc::clone(&self.busy),
            })
    }
}

struct JobTicket {
    busy: Arc<AtomicBool>,
}

impl Drop for JobTicket {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::SeqCst);
    }
}

/// Progress throttle: the final event (`downloaded == total`, some bytes
/// actually downloaded) always emits, otherwise at most one event per 250 ms
/// so the GUI isn't flooded per network chunk.
fn should_emit(last: Option<Instant>, now: Instant, downloaded: u64, total: Option<u64>) -> bool {
    if downloaded > 0 && total == Some(downloaded) {
        return true;
    }
    match last {
        None => true,
        Some(t) => now.duration_since(t) >= Duration::from_millis(250),
    }
}

/// Install-now is only ever dispatched while the server is stopped; every
/// other state must Stage instead.
fn install_refusal(state: ServerState) -> Option<&'static str> {
    match state {
        ServerState::Offline => None,
        ServerState::Starting => {
            Some("the server is starting — Stage this build instead, or wait until it is OFFLINE")
        }
        ServerState::Online | ServerState::Paused | ServerState::Draining => {
            Some("the server is running — Stage this build instead, or stop it to install now")
        }
    }
}

/// Reseed the cache from the live jar (best effort), then push a fresh
/// `Cache` index. Every refresh point routes through here — startup scan,
/// delete, install, stage — so badges and the size readout update on the
/// next frame with no restart. `Seeded` fires only when a copy actually
/// happened; a seeding error degrades to an unseeded index rather than
/// failing the command that triggered the refresh.
fn push_cache(tx: &mpsc::Sender<WorkerMsg>, ctx: &egui::Context, cfg: &Config) {
    if let Ok(Some(entry)) = crate::cache::ensure_seeded(cfg) {
        let _ = tx.send(WorkerMsg::Versions(VersionsEvent::Seeded {
            mc: entry.mc,
            build: entry.build,
        }));
    }
    let idx = crate::cache::index(cfg);
    let _ = tx.send(WorkerMsg::Versions(VersionsEvent::Cache {
        entries: idx.entries,
        bytes: idx.bytes,
    }));
    ctx.request_repaint();
}

/// Validate + spawn a versions job on the runtime. Refusals are reported as
/// `Failed`; every outcome travels back through `msg_tx`.
fn start_versions_job(
    runtime: &tokio::runtime::Runtime,
    sup: &Arc<Supervisor>,
    cmd: VersionsCmd,
    jobs: &Arc<JobGuard>,
    java_state: &Arc<JavaState>,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
) {
    let send = |ev: VersionsEvent| {
        let _ = msg_tx.send(WorkerMsg::Versions(ev));
        ctx.request_repaint();
    };

    // Downloads are mutually exclusive and install-only-while-offline; plain
    // fetches are read-only and run freely alongside.
    let mut ticket: Option<JobTicket> = None;
    match &cmd {
        VersionsCmd::Stage { target, .. } => {
            let Some(t) = jobs.try_acquire() else {
                send(VersionsEvent::Failed(
                    "another install/stage job is already running — wait for it to finish".into(),
                ));
                return;
            };
            ticket = Some(t);
            send(VersionsEvent::Started {
                target: target.clone(),
            });
        }
        VersionsCmd::Install {
            target,
            acknowledge_world_change: _,
        } => {
            if let Some(reason) = install_refusal(sup.state()) {
                send(VersionsEvent::Failed(reason.into()));
                return;
            }
            let Some(t) = jobs.try_acquire() else {
                send(VersionsEvent::Failed(
                    "another install/stage job is already running — wait for it to finish".into(),
                ));
                return;
            };
            ticket = Some(t);
            send(VersionsEvent::Started {
                target: target.clone(),
            });
        }
        VersionsCmd::DownloadJdk { major } => {
            let Some(t) = jobs.try_acquire() else {
                send(VersionsEvent::Failed(
                    "a download is already running".into(),
                ));
                return;
            };
            ticket = Some(t);
            send(VersionsEvent::JdkStarted { major: *major });
        }
        _ => {}
    }

    let sup = Arc::clone(sup);
    let java_state = Arc::clone(java_state);
    let ctx = ctx.clone();
    let msg_tx = msg_tx.clone();
    runtime.spawn(async move {
        // Held for the whole task; dropping it frees the guard.
        let _ticket = ticket;
        run_versions_job(&sup, cmd, &msg_tx, &ctx, &java_state).await;
    });
}

/// Body of a versions job: API fetch or verified download + stage/install.
async fn run_versions_job(
    sup: &Arc<Supervisor>,
    cmd: VersionsCmd,
    tx: &mpsc::Sender<WorkerMsg>,
    ctx: &egui::Context,
    java_state: &Arc<JavaState>,
) {
    let send = |ev: VersionsEvent| {
        let _ = tx.send(WorkerMsg::Versions(ev));
        ctx.request_repaint();
    };
    let cfg = sup.config().clone();

    match cmd {
        VersionsCmd::FetchVersions => {
            let source = match PaperSource::new(cfg.paper_project.clone()) {
                Ok(s) => s,
                Err(e) => {
                    send(VersionsEvent::Failed(e.to_string()));
                    return;
                }
            };
            match BuildSource::versions(&source).await {
                Ok(groups) => send(VersionsEvent::Versions(groups)),
                Err(e) => send(VersionsEvent::Failed(e.to_string())),
            }
        }

        VersionsCmd::FetchBuilds { mc } => {
            let source = match PaperSource::new(cfg.paper_project.clone()) {
                Ok(s) => s,
                Err(e) => {
                    send(VersionsEvent::Failed(e.to_string()));
                    return;
                }
            };
            match BuildSource::builds(&source, &mc).await {
                Ok(builds) => send(VersionsEvent::Builds { mc, builds }),
                Err(e) => send(VersionsEvent::Failed(e.to_string())),
            }
        }

        VersionsCmd::Stage {
            target,
            acknowledge_world_change,
        } => {
            let source = match PaperSource::new(target.project.clone()) {
                Ok(s) => s,
                Err(e) => {
                    send(VersionsEvent::Failed(e.to_string()));
                    return;
                }
            };
            let mut last: Option<Instant> = None;
            let tx_p = tx.clone();
            let ctx_p = ctx.clone();
            let mut progress = move |downloaded: u64, total: Option<u64>| {
                if should_emit(last, Instant::now(), downloaded, total) {
                    last = Some(Instant::now());
                    let _ = tx_p.send(WorkerMsg::Versions(VersionsEvent::Progress {
                        downloaded,
                        total,
                    }));
                    ctx_p.request_repaint();
                }
            };
            match versions::stage(
                &cfg,
                &source,
                &target,
                acknowledge_world_change,
                &mut progress,
            )
            .await
            {
                Ok(_) => {
                    send(VersionsEvent::Staged { target });
                    // Stage may have added an entry; the readout and badges
                    // must reflect it on the next frame.
                    push_cache(tx, ctx, &cfg);
                }
                Err(e) => send(VersionsEvent::Failed(e.to_string())),
            }
        }

        VersionsCmd::Install {
            target,
            acknowledge_world_change,
        } => {
            // Re-verify: the state may have changed since the click.
            if let Some(reason) = install_refusal(sup.state()) {
                send(VersionsEvent::Failed(reason.into()));
                return;
            }
            let source = match PaperSource::new(target.project.clone()) {
                Ok(s) => s,
                Err(e) => {
                    send(VersionsEvent::Failed(e.to_string()));
                    return;
                }
            };
            let mut last: Option<Instant> = None;
            let tx_p = tx.clone();
            let ctx_p = ctx.clone();
            let mut progress = move |downloaded: u64, total: Option<u64>| {
                if should_emit(last, Instant::now(), downloaded, total) {
                    last = Some(Instant::now());
                    let _ = tx_p.send(WorkerMsg::Versions(VersionsEvent::Progress {
                        downloaded,
                        total,
                    }));
                    ctx_p.request_repaint();
                }
            };
            match versions::install_now(
                &cfg,
                &source,
                &target,
                acknowledge_world_change,
                &mut progress,
            )
            .await
            {
                Ok(installed) => {
                    send(VersionsEvent::Installed {
                        target,
                        world_change: installed.world_change,
                        backup: installed.backup,
                    });
                    // The freshly installed build must show as CURRENT/CACHED
                    // immediately — no restart, no manual refresh.
                    push_cache(tx, ctx, &cfg);
                }
                Err(e) => send(VersionsEvent::Failed(e.to_string())),
            }
        }

        // Handled inline in `handle` — they never reach the spawned job.
        VersionsCmd::RefreshTargets
        | VersionsCmd::CancelStaged
        | VersionsCmd::ScanCache
        | VersionsCmd::ScanJava
        | VersionsCmd::DeleteCached { .. } => {}

        VersionsCmd::DownloadJdk { major } => {
            // Zip lives beside the runtimes it feeds (updates/ is reserved
            // for apply_updates' staged files — never drop our temp there).
            let runtimes_dir = cfg.config_dir.join("runtimes");
            let dest_zip = runtimes_dir.join(format!(".tmp-jdk-{major}.zip"));
            let _ = std::fs::create_dir_all(&runtimes_dir);

            // Throttled progress: `Fn` via Cell (see download_jdk's bound).
            // `move` is required — a borrowed `&Cell` is !Send and would
            // poison the spawned future.
            let last = std::cell::Cell::new(None::<Instant>);
            let tx_p = tx.clone();
            let ctx_p = ctx.clone();
            let progress = move |downloaded: u64, total: Option<u64>| {
                if should_emit(last.get(), Instant::now(), downloaded, total) {
                    last.set(Some(Instant::now()));
                    let _ = tx_p.send(WorkerMsg::Versions(VersionsEvent::JdkProgress {
                        downloaded,
                        total,
                    }));
                    ctx_p.request_repaint();
                }
            };

            // download_jdk verifies SHA-256 against the API checksum as it
            // streams (jar-downloader pattern), so a bad zip never reaches
            // extract_jdk.
            let outcome = async {
                java::download_jdk(major, &dest_zip, progress).await?;
                java::extract_jdk(&dest_zip, &runtimes_dir, major, java::probe_major)?;
                Ok::<_, anyhow::Error>(())
            }
            .await;
            let _ = std::fs::remove_file(&dest_zip);

            match outcome {
                Ok(()) => {
                    // New JDK on disk → drop the cached scan, publish the
                    // fresh list, then announce readiness (order matters:
                    // JdkReady's consumers read Runtimes first).
                    java_state.invalidate();
                    let entries = java_state.scan(&cfg);
                    send(VersionsEvent::Runtimes { entries });
                    send(VersionsEvent::JdkReady { major });
                }
                Err(e) => send(VersionsEvent::Failed(e.to_string())),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn only_one_version_job_runs_at_a_time() {
        let jobs = JobGuard::default();
        let first = jobs.try_acquire().expect("first job");
        assert!(jobs.try_acquire().is_none(), "second job must be refused");
        drop(first);
        assert!(jobs.try_acquire().is_some(), "ticket drop frees the slot");
    }

    #[test]
    fn progress_is_throttled_but_the_final_event_always_emits() {
        let t0 = Instant::now();
        assert!(should_emit(None, t0, 0, Some(100)));
        assert!(!should_emit(
            Some(t0),
            t0 + Duration::from_millis(100),
            10,
            Some(100)
        ));
        assert!(should_emit(
            Some(t0),
            t0 + Duration::from_millis(300),
            30,
            Some(100)
        ));
        assert!(should_emit(
            Some(t0),
            t0 + Duration::from_millis(10),
            100,
            Some(100)
        ));
    }

    #[test]
    fn install_is_only_dispatched_while_offline() {
        assert!(install_refusal(ServerState::Offline).is_none());
        for state in [
            ServerState::Starting,
            ServerState::Online,
            ServerState::Paused,
            ServerState::Draining,
        ] {
            assert!(install_refusal(state).is_some(), "{state:?}");
        }
    }
}
