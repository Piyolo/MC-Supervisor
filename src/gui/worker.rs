//! Engine worker: the thread bridge between the GUI and the tokio engine.
//!
//! The GUI thread never touches tokio. It sends [`EngineCmd`]s over a
//! blocking `std::sync::mpsc` channel, reads [`WorkerMsg`]s back the same
//! way, and samples the pushed `watch`/`broadcast` receivers — no `.await`
//! is ever reachable from the UI side. A dedicated worker thread owns the
//! tokio [`Runtime`], one [`Supervisor`] per registered server, and one
//! blocking receive loop: drop the command sender and the loop ends, the
//! runtime is dropped, and the thread exits — no orphan, no shutdown
//! handshake.
//!
//! Servers live in a [`Registry`] keyed by workspace slug. Navigating back to
//! the hub only changes the *focus*: the child process, its log stream and
//! its tunnel keep running. Hub-level commands (`HubStart`, `HubStop`,
//! `StopAll`) address a slug explicitly; everything else acts on the focused
//! server, which is the one the dashboard is showing.

use crate::backups;
use crate::config::Config;
use crate::engines::EngineSource;
use crate::java;
use crate::players::{self, PlayerEntry};
use crate::plugins::{self, ContentKind};
use crate::process::{LogLine, ServerState, Supervisor, Telemetry};
use crate::server_files;
use crate::tunnel::PlayitInfo;
use crate::validation::{self, Report};
use crate::versions::{self, Build, BuildSource, Target, VersionGroup, WorldChange};
use crate::workspace::{
    self, ServerEntry, ServerKind, Workspace, WorkspaceBook, WorkspaceIndex, WorkspaceUsage,
};
use crate::worlds;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tokio::io::AsyncBufReadExt;
use tokio::sync::{broadcast, watch};

use super::rail::ModAction;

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
    /// Re-read whitelist/bans/known players from disk.
    FetchLists,
    /// Apply a moderation action: updates the player files offline, and also
    /// sends the matching server command when the server is running.
    Moderate {
        action: ModAction,
        name: String,
        uuid: Option<String>,
    },
    /// Toggle the whitelist in `server.properties` (plus live command when
    /// running).
    SetWhitelistEnabled {
        on: bool,
    },
    /// Fetch/cache one player's head avatar on the worker thread; answered
    /// with [`WorkerMsg::Skin`].
    FetchSkin {
        key: String,
        lookup: String,
    },
    /// Re-read the current state; answered with `Info(state)`.
    RefreshState,
    /// GUI-only Java selection: which major to prefer on the next start
    /// (None = fully automatic). Clears the runtime scan cache.
    ConfigureJava {
        override_major: Option<u32>,
    },
    /// Versions operations (browse, install, stage, cancel).
    Versions(VersionsCmd),
    /// Backups-tab operations (list, snapshot, restore, delete).
    Backups(BackupsCmd),
    /// Content-tab plugin operations (list, toggle, add, delete).
    Content(ContentCmd),
    /// Worlds-tab operations (list, export, import, reset).
    Worlds(WorldsCmd),
    /// Files-tab operations (properties form, raw config text).
    Files(FilesCmd),

    // -- Hub-level commands (explicit slug, never the focus) ----------------
    /// Attach the dashboard to `slug`; answered with [`WorkerMsg::Attached`].
    /// Servers that are not focused keep running.
    Focus {
        slug: String,
    },
    /// Start one server from a hub card without leaving the hub.
    HubStart {
        slug: String,
    },
    /// Stop one server from a hub card.
    HubStop {
        slug: String,
    },
    /// Run a lifecycle action on one server from a hub card without leaving
    /// the hub (restart, pause, resume, drain-restart).
    HubLifecycle {
        slug: String,
        action: Lifecycle,
    },
    /// Stop every running server (close dialog "Stop all & exit").
    StopAll,
    /// Ask for a [`WorkerMsg::Hub`] snapshot right now.
    RefreshHub,
    /// Enable/disable the 500 ms hub snapshot ticker.
    HubMode {
        on: bool,
    },
    /// Make another workspace active. Refused while servers are running.
    SwitchWorkspace {
        name: String,
    },
    /// Drop a server from the workspace. `purge` also removes a *managed*
    /// server's folder; linked external folders are never touched, so
    /// `purge` degrades to an unlink for them.
    DeleteServer {
        slug: String,
        purge: bool,
    },
    /// Register a new workspace under the workspace root. Switches into it
    /// when nothing is running; otherwise the entry simply appears in the
    /// switcher and the active workspace stays put.
    CreateWorkspace {
        name: String,
    },
    /// Fetch the engine's version list for the create panel (no focused server
    /// needed); answered with [`WorkerMsg::HubVersions`].
    HubVersions {
        engine: String,
    },
    /// Fetch the build list for one Minecraft version (create panel);
    /// answered with [`WorkerMsg::HubBuilds`].
    HubBuilds {
        engine: String,
        mc: String,
    },
    /// Recompute the Runtimes pane's catalog rows — a recursive directory
    /// walk that must never run on the UI thread; answered with
    /// [`WorkerMsg::JdkRows`].
    HubJdkRows,
    /// Re-walk every server's snapshot folders for the Workspace Backups
    /// pane (another recursive walk + sidecar reads); answered with
    /// [`WorkerMsg::HubBackups`].
    HubBackups {
        /// (slug, display name) pairs, as the hub's cards render them.
        servers: Vec<(String, String)>,
    },
    /// Provision a fresh managed server and install its jar; answered with
    /// [`WorkerMsg::Create`] progress/outcome events.
    CreateServer {
        request: workspace::CreateRequest,
    },

    // -- Migration Assistant (hub level) -----------------------------------
    /// Fingerprint an existing server folder; answered with
    /// [`WorkerMsg::Migration`].
    ScanFolder {
        path: PathBuf,
    },
    /// Bring a scanned folder into the workspace (copy or link); answered
    /// with [`WorkerMsg::Migration`].
    ImportServer {
        request: workspace::ImportRequest,
    },
    /// Toggle one server's tunnel agent on its next start.
    SetPlayit {
        slug: String,
        on: bool,
    },
    /// Set (or clear, with `None`) the focused server's custom Join Address
    /// hostname; persisted in `workspace.json` and pushed into the live
    /// supervisor so the console announcement follows it.
    SetPlayitDomain {
        domain: Option<String>,
    },
    /// Guided Playit setup: land the agent in `<workspace>/tools/` — `src`
    /// is a picked file, `None` scans the user's Downloads folder for
    /// `playit*.exe`. Answered with [`WorkerMsg::PlayitSetup`].
    PlayitImport {
        src: Option<PathBuf>,
    },
    /// Guided Playit setup: run the agent once (hidden console) until it
    /// prints its account-claim URL and reports the link; answered with
    /// [`WorkerMsg::PlayitSetup`].
    PlayitClaim,
    /// Set the focused server's heap (MB) for its next start; clamped to the
    /// plan window and persisted in `workspace.json`.
    SetRam {
        mb: u64,
    },
    /// Switch the focused server's software engine (offline only). Persisted
    /// in `workspace.json`; the dashboard re-attaches with the new engine.
    SetEngine {
        engine: String,
    },
    /// Set or clear the focused server's Java runtime override.
    SetJavaOverride {
        major: Option<u32>,
    },
    /// Re-point the active workspace at another folder on disk. Refused
    /// while servers are running.
    RelocateWorkspace {
        path: String,
    },
    /// Drop the active workspace from the workspace list. With
    /// `delete_files`, permanently delete the confirmed workspace root
    /// folder (and every server inside it) from disk first. Refused while
    /// any server is running and guarded by strict path boundaries.
    RemoveWorkspace {
        path: PathBuf,
        delete_files: bool,
    },
}

/// One server's live summary, as the hub's cards render it. Metadata the hub
/// reads from `workspace.json` (path, icon, version) is deliberately absent —
/// the worker owns only what the engine knows.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerStatus {
    pub slug: String,
    pub name: String,
    pub kind: ServerKind,
    pub state: ServerState,
    /// Online players (0 while offline).
    pub players: usize,
    /// Tunnel-agent state, folded from the `[playit]` console lines.
    pub playit: PlayitInfo,
}

/// The hub's header pill: `N Servers • X Online • Y Managed • Z Linked`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HubCounts {
    pub servers: usize,
    pub online: usize,
    pub managed: usize,
    pub linked: usize,
}

impl HubCounts {
    pub fn of(statuses: &[ServerStatus]) -> HubCounts {
        let mut counts = HubCounts {
            servers: statuses.len(),
            ..HubCounts::default()
        };
        for s in statuses {
            if s.state != ServerState::Offline {
                counts.online += 1;
            }
            match s.kind {
                ServerKind::Managed => counts.managed += 1,
                ServerKind::Linked => counts.linked += 1,
            }
        }
        counts
    }
}

/// Everything one hub frame needs, published as a unit so the cards can
/// never show a workspace from one snapshot and statuses from another.
///
/// `usage` is *cached* in the [`Registry`] and only recomputed when the
/// structure changes (refresh, workspace switch, delete) — the 500 ms ticker
/// re-reads live state, never the disk.
#[derive(Debug, Clone, PartialEq)]
pub struct HubSnapshot {
    pub workspace: Workspace,
    pub workspaces: Vec<Workspace>,
    /// Index entries in registration order (icon, version, port, paths…).
    pub entries: Vec<ServerEntry>,
    /// Live state for the same servers, in the same order.
    pub statuses: Vec<ServerStatus>,
    pub usage: WorkspaceUsage,
    /// Slug the dashboard is attached to (the highlighted card).
    pub focused: Option<String>,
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
        known: Vec<PlayerEntry>,
    },
    Skin {
        key: String,
        rgba: Option<Vec<u8>>,
    },
    Info(String),
    Error(String),
    /// Versions-tab job outcomes.
    Versions(VersionsEvent),
    /// Focus changed: the GUI swaps its live receivers to this server.
    Attached {
        slug: String,
        /// `ServerEntry.name` from `workspace.json` — the hero card's title.
        name: String,
        /// `ServerEntry.icon` preset key (`grass`, `diamond`, … or `custom`)
        /// for the hero card's 64×64 tile.
        icon: String,
        /// The server's persisted heap pick (MB) for the Settings slider.
        ram_mb: u64,
        /// The server's persisted custom Join Address hostname, if any.
        playit_domain: Option<String>,
        /// The server's tunnel-agent status (availability, lifecycle and
        /// any endpoint it has published) — the dashboard's JOIN ADDRESS
        /// badge and PLAYIT chip read it instead of the base config's.
        playit: PlayitInfo,
        /// Active software engine key for the attached server.
        engine: String,
        /// Installed Java override major, if any.
        java_override: Option<u32>,
        /// Server folder for the attached server (content, backups and world
        /// views resolve against this instead of a stale base config).
        server_dir: PathBuf,
        /// Installed Minecraft version for the attached server; empty when
        /// the workspace entry does not know it yet.
        mc: String,
        state: watch::Receiver<ServerState>,
        telemetry: watch::Receiver<Telemetry>,
        logs: broadcast::Receiver<LogLine>,
    },
    /// The hub's full frame: workspace list, entries, live statuses, usage.
    Hub(HubSnapshot),
    /// The active workspace changed; `name` is the new one.
    WorkspaceChanged {
        name: String,
    },
    /// Create-panel version browsing, independent of the Versions tab.
    HubVersions {
        project: String,
        groups: Vec<VersionGroup>,
    },
    HubBuilds {
        project: String,
        mc: String,
        builds: Vec<Build>,
    },
    /// Runtimes pane catalog rows: the recursive size walk ran on the
    /// worker, so opening the pane never blocks the UI thread.
    JdkRows {
        rows: Vec<crate::workspace::JdkRow>,
    },
    /// Workspace Backups pane rows: every snapshot folder walked (and each
    /// `snapshot.json` read) on the worker, never on the UI thread.
    HubBackups {
        rows: Vec<crate::workspace::BackupRow>,
    },
    /// Create Server job progress and outcome.
    Create(CreateEvent),
    /// Migration Assistant: scan results and import outcomes.
    Migration(MigrationEvent),
    /// Guided Playit setup (Tunnels pane): import and account-link outcomes.
    PlayitSetup(PlayitEvent),
    /// Backups-tab snapshot index and job outcomes.
    Backups(BackupsEvent),
    /// Content-tab plugin index and operation outcomes.
    Content(ContentEvent),
    /// Worlds-tab world index and operation outcomes.
    Worlds(WorldsEvent),
    /// Files-tab properties/config outcomes.
    Files(FilesEvent),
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
    /// Rescan for Eclipse Temurin + system JDKs and refresh the managed
    /// catalog rows → `TemurinScanned`.
    ScanTemurin,
    /// Probe a user-picked `java.exe` / JDK folder and remember it so it
    /// survives later scans. Answered with `Runtimes` + `JdkRows`, or
    /// `JavaImportFailed`.
    ImportJava { path: PathBuf },
    /// Download + unpack a portable Temurin JDK into runtimes/ (guarded).
    DownloadJdk { major: u32 },
    /// Abort the in-flight JDK download (if any); the partial zip is removed.
    CancelJdk,
    /// Remove the workspace-managed `runtimes/jdk-<major>/` folder.
    RemoveJdk { major: u32 },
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
    /// Headless installer progress for Quilt/NeoForge/Forge/Modrinth.
    Phase {
        phase: crate::installer::InstallPhase,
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
    /// The Temurin scan finished: fresh detected runtimes plus the workspace
    /// catalog rows, so the pane clears both loading states at once.
    TemurinScanned {
        entries: Vec<java::Runtime>,
        rows: Vec<crate::workspace::JdkRow>,
    },
    /// A manual Browse/Import did not name a working `java.exe`.
    JavaImportFailed(String),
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
    /// The in-flight JDK download was cancelled; partial files are gone.
    JdkCancelled,
    /// A managed `runtimes/jdk-<major>/` folder was removed; a fresh
    /// `Runtimes` was sent just before it.
    JdkRemoved {
        major: u32,
    },
    Failed(String),
}

/// Create Server panel jobs: version browsing plus the provision + install
/// run. The panel clears its busy/fetching state on `Created`/`Failed`.
#[derive(Debug)]
pub enum CreateEvent {
    /// The jar download is in flight.
    Progress { downloaded: u64, total: Option<u64> },
    /// Headless installer progress for Quilt/NeoForge/Forge/Modrinth.
    Phase {
        phase: crate::installer::InstallPhase,
        downloaded: u64,
        total: Option<u64>,
    },
    /// Provisioning and the install both finished; `slug` is the new entry.
    Created { slug: String },
    /// A create-panel fetch or job failed. A provisioned entry stays
    /// registered so the Versions tab can retry the install.
    Failed(String),
}

/// Migration Assistant outcomes: the folder fingerprint and the import run.
#[derive(Debug)]
pub enum MigrationEvent {
    /// Result of `ScanFolder`. Boxed: `ScanReport` dwarfs the other
    /// variants and the enum travels through an mpsc channel.
    Scan(Box<workspace::ScanReport>),
    /// The folder is registered in the workspace under `slug` with `name`
    /// (the scanned folder's name, shown in the confirmation toast).
    Imported {
        slug: String,
        name: String,
        link: bool,
    },
    /// A scan or import failed; the workspace is unchanged.
    Failed(String),
}

/// Guided Playit setup outcomes for the Tunnels pane's setup card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayitEvent {
    /// The agent landed in `tools/` at `path`.
    Imported { path: PathBuf },
    /// Import failed (nothing in Downloads, copy error…); nothing changed.
    ImportFailed { reason: String },
    /// The agent printed its account-claim URL — open it in a browser.
    ClaimUrl { url: String },
    /// The agent reported the account linked: the claim is complete.
    ClaimLinked,
    /// The claim run failed (spawn error, agent exited before linking…).
    ClaimFailed { reason: String },
}

/// Backups-tab jobs. Snapshot/restore copy whole world folders and are
/// guarded by `JobGuard` (at most one mutating job at a time) and gated on
/// the server being OFFLINE; list and delete are fast local work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupsCmd {
    /// Re-scan the backups root; answered with [`BackupsEvent::Rows`].
    List,
    /// Copy every live world folder into a fresh `worlds-<millis>/` snapshot.
    Snapshot,
    /// Replace the live worlds with snapshot `id` (a `PreRestore` safety
    /// snapshot is taken first when live worlds exist).
    Restore(String),
    /// Remove snapshot `id` (worlds dir or legacy jar) — always allowed.
    Delete(String),
}

/// Backups-tab outcomes. Every mutation re-emits a fresh `Rows` first so the
/// list and the toast agree on the next frame.
#[derive(Debug)]
pub enum BackupsEvent {
    /// The current snapshot index, newest first.
    Rows(Vec<backups::Snapshot>),
    /// A snapshot/restore/delete finished; the toast names it.
    Done(String),
    /// An operation failed; the snapshot index is unchanged.
    Failed(String),
}

/// Content-tab plugin jobs. Everything is fast local file work run inline;
/// toggle and delete are gated on the server being OFFLINE (a loaded jar is
/// locked on Windows, and plugins hot-swap badly anyway).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentCmd {
    /// Re-scan one content folder; answered with [`ContentEvent::Rows`].
    List { kind: ContentKind },
    /// Rename `<file_name>` ↔ `<file_name>.disabled` (offline only).
    Toggle {
        kind: ContentKind,
        file_name: String,
        enable: bool,
    },
    /// Copy a picked file into the kind's folder (allowed any time).
    Add { kind: ContentKind, path: PathBuf },
    /// Remove a content file (enabled or disabled variant; offline only).
    Delete {
        kind: ContentKind,
        file_name: String,
    },
}

/// Content-tab outcomes. Every mutation re-emits a fresh `Rows` first so the
/// list and the toast agree on the next frame.
#[derive(Debug)]
pub enum ContentEvent {
    /// The current index for one kind, sorted by name.
    Rows {
        kind: ContentKind,
        rows: Vec<plugins::Plugin>,
    },
    /// A toggle/add/delete finished; the toast names it.
    Done(String),
    /// An operation failed; the index is unchanged.
    Failed(String),
}

/// Worlds-tab jobs. Export/import and the snapshot copy behind Reset can be
/// slow, so they run as guarded jobs; the list is inline. Reset is gated on
/// the server being OFFLINE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldsCmd {
    /// Re-scan the server folder; answered with [`WorldsEvent::Rows`].
    List,
    /// Zip live world `name` to `dest` (any time).
    Export { name: String, dest: PathBuf },
    /// Extract a world `.zip` (path-traversal safe) as a new live world.
    Import(PathBuf),
    /// Snapshot the live worlds, then remove world `name` (offline only) so
    /// the server regenerates it on the next start.
    Reset(String),
}

/// Worlds-tab outcomes. Every mutation re-emits a fresh `Rows` first.
#[derive(Debug)]
pub enum WorldsEvent {
    /// The current world index, sorted by name.
    Rows(Vec<worlds::WorldInfo>),
    /// An export/import/reset finished; the toast names it.
    Done(String),
    /// An operation failed; the world index is unchanged.
    Failed(String),
}

/// Files-tab jobs: the `server.properties` form and the raw config editors.
/// Everything is fast local file work run inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesCmd {
    /// Re-read the form slice; answered with [`FilesEvent::Props`].
    LoadProps,
    /// Write the form slice (unmanaged keys preserved).
    SaveProps(server_files::ServerProperties),
    /// Read one whitelisted config file; answered with [`FilesEvent::Text`].
    LoadText(String),
    /// Overwrite one whitelisted config file.
    SaveText { name: String, text: String },
}

/// Files-tab outcomes.
#[derive(Debug)]
pub enum FilesEvent {
    /// The form slice as it now is on disk.
    Props(server_files::ServerProperties),
    /// One config file's text (empty when it does not exist yet).
    Text { name: String, text: String },
    /// A save finished; the toast names it.
    Done(String),
    /// An operation failed; the editor keeps its draft.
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
    /// Slug the dashboard is attached to (`None` before the first focus).
    pub focus: watch::Receiver<Option<String>>,
}

/// Startup rendezvous payload: the receivers bound to the initially focused
/// server, plus the focus channel the GUI samples to label the dashboard.
type Ready = (
    watch::Receiver<ServerState>,
    watch::Receiver<Telemetry>,
    broadcast::Receiver<LogLine>,
    watch::Receiver<Option<String>>,
);

// ---------------------------------------------------------------------------
// Spawn
// ---------------------------------------------------------------------------

/// Start the engine worker thread and hand back the GUI's handles.
///
/// Blocks only for the (tiny) startup rendezvous — building the runtime and
/// the initial server's `Supervisor` — never during the event loop.
pub fn spawn(cfg: Config, ctx: egui::Context) -> WorkerHandles {
    let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCmd>();
    let (msg_tx, msg_rx) = mpsc::channel::<WorkerMsg>();
    let (ready_tx, ready_rx) = mpsc::channel::<Ready>();

    let thread_ctx = ctx.clone();
    thread::Builder::new()
        .name("mc-supervisor-worker".to_string())
        .spawn(move || run(cfg, thread_ctx, cmd_rx, msg_tx, ready_tx))
        .expect("failed to spawn the engine worker thread");

    let (state, telemetry, logs, focus) =
        ready_rx.recv().expect("engine worker died during startup");
    WorkerHandles {
        cmds: cmd_tx,
        msgs: msg_rx,
        state,
        telemetry,
        logs,
        focus,
    }
}

// ---------------------------------------------------------------------------
// Worker thread
// ---------------------------------------------------------------------------

/// How often the hub-mode ticker refreshes every card's state.
const HUB_TICK: Duration = Duration::from_millis(500);

/// Minimum gap between console repaints while a log flood streams in (boot
/// diagnostics, worldgen). One repaint per line pegs the CPU on full-frame
/// redraws nobody can read; 10 fps still reads as instant.
const LOG_REPAINT_GAP: Duration = Duration::from_millis(100);

/// Body of the worker thread: open the workspace registry, publish the
/// focused server's receivers, then serve commands until the GUI drops the
/// sender. The 500 ms receive timeout doubles as the hub ticker — snapshots
/// are only emitted while the hub screen asked for them.
fn run(
    cfg: Config,
    ctx: egui::Context,
    cmd_rx: mpsc::Receiver<EngineCmd>,
    msg_tx: mpsc::Sender<WorkerMsg>,
    ready_tx: mpsc::Sender<Ready>,
) {
    let runtime = tokio::runtime::Runtime::new().expect("failed to build the tokio runtime");
    let (focus_tx, focus_rx) = watch::channel::<Option<String>>(None);
    let mut reg = Registry::open(&cfg, &runtime, &ctx, &msg_tx, focus_tx);
    let (state, telemetry, logs) = reg.focused_receivers();
    let _ = ready_tx.send((state, telemetry, logs, focus_rx));
    drop(ready_tx);

    // Blocking command loop: the channel close (GUI dropped `cmds`) ends it,
    // then `runtime` and the registry drop and the thread exits. Dropping the
    // runtime aborts every watcher and, with the supervisors, their children.
    loop {
        // Fold any endpoint the tunnel agent resolved since the last pass
        // into `workspace.json` (first write wins) before the next snapshot
        // or focus carries it to the GUI.
        reg.persist_resolved_playit();
        match cmd_rx.recv_timeout(HUB_TICK) {
            Ok(cmd) => {
                if let Some(msg) = handle(&runtime, &mut reg, cmd, &ctx, &msg_tx) {
                    // The GUI may have dropped its receiver — a missing
                    // listener is not a reason to die mid-command.
                    let _ = msg_tx.send(msg);
                }
                ctx.request_repaint();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if reg.hub_mode {
                    push_hub(&msg_tx, &ctx, &reg);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Send every registered server's live summary and wake the GUI.
fn push_hub(tx: &mpsc::Sender<WorkerMsg>, ctx: &egui::Context, reg: &Registry) {
    let _ = tx.send(WorkerMsg::Hub(reg.snapshot()));
    ctx.request_repaint();
}

/// Handle one command. `None` means "nothing to tell the GUI" (successful
/// lifecycle/raw commands — their effect shows up in the watch channels,
/// spawned version jobs — they report through `msg_tx` as they progress).
fn handle(
    runtime: &tokio::runtime::Runtime,
    reg: &mut Registry,
    cmd: EngineCmd,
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
        } => {
            // Validate against the JDK the server will actually launch with:
            // workspace runtimes + scanned system Java, not just `java` on PATH.
            let entry = find_by_dir(&reg.index, &reg.ws, &server_dir).cloned();
            let mut cfg = match &entry {
                Some(e) => reg.runtime_config(e),
                None => {
                    let mut c = reg.base_cfg.clone();
                    c.server_dir = server_dir.clone();
                    if c.updates_dir.is_relative() {
                        c.updates_dir = c.config_dir.join(&c.updates_dir);
                    }
                    c
                }
            };
            cfg.workspace_root = Some(reg.ws.path.clone());
            let required = java::required_for_server(&cfg);
            let override_major = entry
                .as_ref()
                .and_then(|e| e.java_override)
                .or_else(|| reg.java.override_major());
            reg.java.invalidate();
            let runtimes = reg.java.scan(&cfg);
            let probe = match java::resolve_launch(&cfg, override_major, &runtimes) {
                Some(exe) => match runtimes.iter().find(|r| r.java_exe == exe) {
                    Some(rt) => validation::JavaProbe::Version(rt.major),
                    None => validation::probe_java(&exe.to_string_lossy()),
                },
                // No exact required Java: a newer install is not a match.
                None if runtimes.is_empty() => validation::probe_java(&java_bin),
                None => validation::JavaProbe::Missing,
            };
            Some(WorkerMsg::Validation(validation::validate_with_required(
                &server_dir,
                &java_args,
                required,
                || probe,
            )))
        }
        EngineCmd::ConfigureJava { override_major } => {
            reg.java.set_override(override_major);
            reg.java.invalidate();
            None
        }

        // -- Hub-level commands ---------------------------------------------
        EngineCmd::Focus { slug } => match reg.focus(&slug, runtime, ctx, msg_tx) {
            Ok(()) => None,
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        EngineCmd::RefreshHub => {
            // Pick up workspace.json edits made outside the app too.
            let (index, pruned) = load_workspace_index(&reg.ws, &reg.book.workspaces);
            if pruned {
                let _ = index.save(&reg.ws.path);
            }
            reg.index = index;
            reg.refresh_usage();
            push_hub(msg_tx, ctx, reg);
            None
        }
        EngineCmd::HubMode { on } => {
            reg.hub_mode = on;
            if on {
                // Re-entering the hub: re-walk once so the pinned storage bar
                // reflects whatever changed while the ticker was off.
                reg.refresh_usage();
                push_hub(msg_tx, ctx, reg);
            }
            None
        }
        EngineCmd::HubStart { slug } => hub_start(runtime, reg, &slug, ctx, msg_tx)
            .err()
            .map(|e| WorkerMsg::Error(e.to_string())),
        EngineCmd::HubStop { slug } => hub_stop(runtime, reg, &slug)
            .err()
            .map(|e| WorkerMsg::Error(e.to_string())),
        EngineCmd::HubLifecycle { slug, action } => {
            hub_lifecycle(runtime, reg, &slug, action, ctx, msg_tx)
                .err()
                .map(|e| WorkerMsg::Error(e.to_string()))
        }
        EngineCmd::StopAll => stop_all(runtime, reg),
        EngineCmd::SwitchWorkspace { name } => match reg.switch_workspace(&name) {
            Ok(name) => {
                let _ = msg_tx.send(WorkerMsg::WorkspaceChanged { name });
                Some(WorkerMsg::Hub(reg.snapshot()))
            }
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        EngineCmd::DeleteServer { slug, purge } => match reg.delete_server(&slug, purge) {
            Ok(note) => {
                let _ = msg_tx.send(WorkerMsg::Info(note));
                Some(WorkerMsg::Hub(reg.snapshot()))
            }
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        EngineCmd::CreateWorkspace { name } => match reg.create_workspace(&name) {
            Ok((note, switched)) => {
                let _ = msg_tx.send(WorkerMsg::Info(note));
                if switched {
                    let _ = msg_tx.send(WorkerMsg::WorkspaceChanged {
                        name: reg.ws.name.clone(),
                    });
                }
                Some(WorkerMsg::Hub(reg.snapshot()))
            }
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },

        // -- Create Server panel (hub level, no focused server) -------------
        EngineCmd::HubVersions { engine } => {
            let project = crate::engines::normalize(&engine);
            let tx = msg_tx.clone();
            let ctx = ctx.clone();
            runtime.spawn(async move {
                let result = match EngineSource::new(&project) {
                    Ok(source) => BuildSource::versions(&source).await,
                    Err(e) => Err(e),
                };
                let msg = match result {
                    Ok(groups) => WorkerMsg::HubVersions { project, groups },
                    Err(e) => WorkerMsg::Create(CreateEvent::Failed(format!(
                        "could not fetch the Minecraft version list: {e}"
                    ))),
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
            });
            None
        }
        EngineCmd::HubBuilds { engine, mc } => {
            let project = crate::engines::normalize(&engine);
            let tx = msg_tx.clone();
            let ctx = ctx.clone();
            runtime.spawn(async move {
                let result = match EngineSource::new(&project) {
                    Ok(source) => BuildSource::builds(&source, &mc).await,
                    Err(e) => Err(e),
                };
                let msg = match result {
                    Ok(builds) => WorkerMsg::HubBuilds {
                        project,
                        mc,
                        builds,
                    },
                    Err(e) => WorkerMsg::Create(CreateEvent::Failed(format!(
                        "could not fetch the build list for {mc}: {e}"
                    ))),
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
            });
            None
        }
        EngineCmd::CreateServer { request } => {
            start_create_job(runtime, reg, request, ctx, msg_tx);
            None
        }
        // Disk walks for the hub panes: `jdk_rows` sizes every runtime
        // tree and `backup_rows` walks every snapshot folder — seconds of
        // stat calls that belong here, never on the UI thread.
        EngineCmd::HubJdkRows => Some(WorkerMsg::JdkRows {
            rows: reg.ws.jdk_rows(),
        }),
        EngineCmd::HubBackups { servers } => Some(WorkerMsg::HubBackups {
            rows: workspace::backup_rows(&reg.ws, &servers),
        }),

        // -- Migration Assistant (hub level, no focused server) -------------
        EngineCmd::ScanFolder { path } => match workspace::scan_folder(&path) {
            Ok(report) => Some(WorkerMsg::Migration(MigrationEvent::Scan(Box::new(report)))),
            Err(e) => Some(WorkerMsg::Migration(MigrationEvent::Failed(e))),
        },
        EngineCmd::ImportServer { request } => {
            match workspace::import_server(
                &reg.ws,
                &mut reg.index,
                &request,
                &workspace::PlanLimits::free(),
            ) {
                Ok(entry) => {
                    let link = entry.kind == workspace::ServerKind::Linked;
                    let slug = entry.slug.clone();
                    let name = entry.name.clone();
                    reg.refresh_usage();
                    push_hub(msg_tx, ctx, reg);
                    Some(WorkerMsg::Migration(MigrationEvent::Imported {
                        slug,
                        name,
                        link,
                    }))
                }
                Err(e) => Some(WorkerMsg::Migration(MigrationEvent::Failed(e))),
            }
        }
        EngineCmd::SetPlayit { slug, on } => match reg.set_playit(&slug, on) {
            Ok(note) => {
                let _ = msg_tx.send(WorkerMsg::Info(note));
                Some(WorkerMsg::Hub(reg.snapshot()))
            }
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        // Same shape as `SetRam`: a workspace.json write, so it belongs here
        // where the registry is mutable.
        EngineCmd::SetPlayitDomain { domain } => match reg.set_playit_domain(domain) {
            Ok(note) => Some(WorkerMsg::Info(note)),
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        // Guided Playit setup (Tunnels pane): land the agent in tools/, then
        // run it once hidden for the account-claim URL.
        EngineCmd::PlayitImport { src } => match reg.ws.import_playit(src.as_deref()) {
            Ok(path) => {
                reg.refresh_usage();
                push_hub(msg_tx, ctx, reg);
                Some(WorkerMsg::PlayitSetup(PlayitEvent::Imported { path }))
            }
            Err(reason) => Some(WorkerMsg::PlayitSetup(PlayitEvent::ImportFailed { reason })),
        },
        EngineCmd::PlayitClaim => match reg.ws.shared_playit() {
            Some(exe) => {
                // One claim helper at a time: a repeat click replaces the run.
                if let Some(prev) = reg.playit_claim.take() {
                    prev.abort();
                }
                let tx = msg_tx.clone();
                let ctx = ctx.clone();
                reg.playit_claim = Some(runtime.spawn(async move {
                    playit_claim_run(exe, &tx, &ctx).await;
                }));
                None
            }
            None => Some(WorkerMsg::PlayitSetup(PlayitEvent::ClaimFailed {
                reason: "playit.exe is not installed yet".to_string(),
            })),
        },
        EngineCmd::RelocateWorkspace { path } => match reg.relocate_workspace(&path) {
            Ok(note) => {
                let _ = msg_tx.send(WorkerMsg::WorkspaceChanged {
                    name: reg.ws.name.clone(),
                });
                let _ = msg_tx.send(WorkerMsg::Info(note));
                Some(WorkerMsg::Hub(reg.snapshot()))
            }
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        EngineCmd::RemoveWorkspace { path, delete_files } => {
            match reg.remove_workspace(&path, delete_files) {
                Ok(note) => {
                    let _ = msg_tx.send(WorkerMsg::WorkspaceChanged {
                        name: reg.ws.name.clone(),
                    });
                    let _ = msg_tx.send(WorkerMsg::Info(note));
                    Some(WorkerMsg::Hub(reg.snapshot()))
                }
                Err(e) => Some(WorkerMsg::Error(e.to_string())),
            }
        }
        // The Settings slider edits the *focused* server's heap, but the
        // write touches `workspace.json`, so it runs here where the registry
        // is mutable (not in `handle_focused`).
        EngineCmd::SetRam { mb } => match reg.set_ram(mb) {
            Ok(note) => Some(WorkerMsg::Info(note)),
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        EngineCmd::SetEngine { engine } => match reg.set_engine(&engine) {
            Ok((slug, _engine, note)) => {
                let focused = reg.focused.clone();
                if focused.as_deref() == Some(slug.as_str()) {
                    reg.runtimes.remove(&slug);
                    if let Err(e) = reg.focus(&slug, runtime, ctx, msg_tx) {
                        let _ = msg_tx.send(WorkerMsg::Error(e.to_string()));
                    }
                }
                let _ = msg_tx.send(WorkerMsg::Info(note));
                ctx.request_repaint();
                Some(WorkerMsg::Hub(reg.snapshot()))
            }
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        EngineCmd::SetJavaOverride { major } => match reg.set_java_override(major) {
            Ok(note) => Some(WorkerMsg::Info(note)),
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },
        // The JDK scan probes the shared runtimes dir — hub level, so the
        // create panel can badge Java without a focused server.
        EngineCmd::Versions(VersionsCmd::ScanJava) => {
            reg.java.invalidate();
            let mut cfg = reg.base_cfg.clone();
            cfg.workspace_root = Some(reg.ws.path.clone());
            let entries = reg.java.scan(&cfg);
            let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::Runtimes { entries }));
            ctx.request_repaint();
            None
        }
        EngineCmd::Versions(VersionsCmd::ScanTemurin) => {
            reg.java.invalidate();
            let mut cfg = reg.base_cfg.clone();
            cfg.workspace_root = Some(reg.ws.path.clone());
            let entries = reg.java.scan(&cfg);
            let rows = reg.ws.jdk_rows();
            let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::TemurinScanned {
                entries,
                rows,
            }));
            ctx.request_repaint();
            None
        }
        EngineCmd::Versions(VersionsCmd::ImportJava { path }) => {
            let mut cfg = reg.base_cfg.clone();
            cfg.workspace_root = Some(reg.ws.path.clone());
            match java::import_runtime(&cfg.runtimes_root(), &path) {
                Ok(rt) => {
                    reg.java.invalidate();
                    let entries = reg.java.scan(&cfg);
                    let rows = reg.ws.jdk_rows();
                    let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::Runtimes { entries }));
                    let _ = msg_tx.send(WorkerMsg::JdkRows { rows });
                    let _ = msg_tx.send(WorkerMsg::Info(format!(
                        "Added Java {} from {}",
                        rt.major,
                        rt.java_exe.display()
                    )));
                }
                Err(e) => {
                    let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::JavaImportFailed(e)));
                }
            }
            ctx.request_repaint();
            None
        }
        // JDK install/remove are workspace-global too: the runtimes pane
        // must work in a workspace with no server focused at all.
        EngineCmd::Versions(VersionsCmd::DownloadJdk { major }) => {
            start_jdk_download(runtime, reg, major, ctx, msg_tx);
            None
        }
        // Flag-flip only: the download task observes it at the next chunk
        // and answers with `JdkCancelled` (partial zip removed).
        EngineCmd::Versions(VersionsCmd::CancelJdk) => {
            reg.jobs.jdk_cancel();
            None
        }
        EngineCmd::Versions(VersionsCmd::RemoveJdk { major }) => match remove_jdk(reg, major) {
            Ok((note, entries)) => {
                let _ = msg_tx.send(WorkerMsg::Info(note));
                let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::Runtimes { entries }));
                let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::JdkRemoved { major }));
                ctx.request_repaint();
                None
            }
            Err(e) => Some(WorkerMsg::Error(e.to_string())),
        },

        // -- Commands acting on the focused server ---------------------------
        other => {
            let Some(sup) = reg.focused_sup() else {
                return Some(WorkerMsg::Error(
                    "no server is focused — open a project from Home & Projects".to_string(),
                ));
            };
            handle_focused(runtime, reg, other, &sup, ctx, msg_tx)
        }
    }
}

/// Serve one command against the dashboard's server.
fn handle_focused(
    runtime: &tokio::runtime::Runtime,
    reg: &Registry,
    cmd: EngineCmd,
    sup: &Arc<Supervisor>,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
) -> Option<WorkerMsg> {
    match cmd {
        EngineCmd::FetchLists => {
            let dir = &sup.config().server_dir;
            let live = sup.telemetry().players;
            Some(WorkerMsg::Lists {
                whitelist_on: server_files::whitelist_enabled(dir),
                whitelist: server_files::whitelist_entries(dir),
                banned: server_files::banned_players(dir),
                known: players::known_players(dir, &live),
            })
        }
        EngineCmd::Moderate { action, name, uuid } => {
            let name = name.trim().to_string();
            if !players::is_valid_username(&name) {
                return Some(WorkerMsg::Error(format!(
                    "'{name}' is not a valid Minecraft username"
                )));
            }
            let dir = &sup.config().server_dir;
            let file_result = match action {
                ModAction::WhitelistAdd => {
                    server_files::whitelist_add(dir, &name, uuid.as_deref())
                }
                ModAction::WhitelistRemove => server_files::whitelist_remove(dir, &name),
                ModAction::Ban => server_files::ban_add(dir, &name, uuid.as_deref()),
                ModAction::Pardon => server_files::ban_remove(dir, &name),
                ModAction::Kick | ModAction::Op | ModAction::Deop => Ok(()),
            };
            if let Err(e) = file_result {
                return Some(WorkerMsg::Error(e.to_string()));
            }
            let needs_online = matches!(
                action,
                ModAction::Kick | ModAction::Op | ModAction::Deop
            );
            if sup.state() == ServerState::Offline {
                if needs_online {
                    return Some(WorkerMsg::Error(
                        "server is not running — start it first".to_string(),
                    ));
                }
                return None;
            }
            runtime
                .block_on(sup.send_command(&action.command(&name)))
                .err()
                .map(|e| WorkerMsg::Error(e.to_string()))
        }
        EngineCmd::SetWhitelistEnabled { on } => {
            let dir = &sup.config().server_dir;
            if let Err(e) = server_files::set_whitelist_enabled(dir, on) {
                return Some(WorkerMsg::Error(e.to_string()));
            }
            if sup.state() == ServerState::Offline {
                return None;
            }
            let command = if on { "whitelist on" } else { "whitelist off" };
            runtime
                .block_on(sup.send_command(command))
                .err()
                .map(|e| WorkerMsg::Error(e.to_string()))
        }
        EngineCmd::FetchSkin { key, lookup } => {
            let cache_dir = players::skin_cache_dir(sup.config());
            if let Some(rgba) = players::cached_head_rgba(&cache_dir, &key) {
                let _ = msg_tx.send(WorkerMsg::Skin {
                    key,
                    rgba: Some(rgba),
                });
                ctx.request_repaint();
                return None;
            }
            let tx = msg_tx.clone();
            let ctx = ctx.clone();
            runtime.spawn(async move {
                let rgba = players::fetch_head_rgba(&lookup, &cache_dir, &key).await;
                let _ = tx.send(WorkerMsg::Skin { key, rgba });
                ctx.request_repaint();
            });
            None
        }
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
                    reg.java.invalidate();
                    let entries = reg.java.scan(sup.config());
                    let _ = msg_tx.send(WorkerMsg::Versions(VersionsEvent::Runtimes { entries }));
                }
                VersionsCmd::DeleteCached { mc, build } => {
                    let project = sup.config().paper_project.clone();
                    let outcome = crate::cache::delete(sup.config(), &project, &mc, build);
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
                other => start_versions_job(runtime, reg, sup, other, ctx, msg_tx),
            }
            ctx.request_repaint();
            None
        }

        // Backups: list/delete are fast local work run inline; snapshot and
        // restore copy whole world folders, so they are offline-gated and
        // spawned like the versions jobs. Every outcome is a
        // `WorkerMsg::Backups`, so these arms report nothing directly.
        EngineCmd::Backups(cmd) => {
            let send = |ev: BackupsEvent| {
                let _ = msg_tx.send(WorkerMsg::Backups(ev));
            };
            match cmd {
                BackupsCmd::List => send(BackupsEvent::Rows(backups::list(sup.config()))),
                BackupsCmd::Snapshot | BackupsCmd::Restore(_) => {
                    if sup.state() != ServerState::Offline {
                        send(BackupsEvent::Failed(
                            "stop the server before snapshotting or restoring worlds".into(),
                        ));
                    } else {
                        start_backups_job(runtime, sup, cmd, &reg.jobs, ctx, msg_tx);
                    }
                }
                BackupsCmd::Delete(id) => match backups::delete(sup.config(), &id) {
                    Ok(()) => {
                        send(BackupsEvent::Rows(backups::list(sup.config())));
                        send(BackupsEvent::Done(format!("Deleted snapshot {id}")));
                    }
                    Err(e) => send(BackupsEvent::Failed(e.to_string())),
                },
            }
            ctx.request_repaint();
            None
        }

        // Content: every operation is fast local file work, run inline.
        // Toggle/delete are offline-gated (a loaded jar is locked on
        // Windows); Add copies a fresh jar in and is safe any time.
        EngineCmd::Content(cmd) => {
            let send = |ev: ContentEvent| {
                let _ = msg_tx.send(WorkerMsg::Content(ev));
            };
            let cfg = sup.config();
            let offline = sup.state() == ServerState::Offline;
            let outcome = match cmd {
                ContentCmd::List { kind } => {
                    send(ContentEvent::Rows {
                        kind,
                        rows: plugins::list_kind(cfg, kind),
                    });
                    None
                }
                ContentCmd::Add { kind, path } => Some(
                    plugins::add_kind(cfg, kind, &path)
                        .map(|p| format!("Added {} to {}/", p.file_name, kind.key())),
                ),
                ContentCmd::Toggle {
                    kind,
                    file_name,
                    enable,
                } => {
                    if !offline {
                        send(ContentEvent::Failed(format!(
                            "stop the server before changing {}",
                            kind.key()
                        )));
                        None
                    } else {
                        Some(plugins::set_enabled_kind(cfg, kind, &file_name, enable).map(|()| {
                            if enable {
                                format!("Enabled {file_name}")
                            } else {
                                format!("Disabled {file_name}")
                            }
                        }))
                    }
                }
                ContentCmd::Delete { kind, file_name } => {
                    if !offline {
                        send(ContentEvent::Failed(format!(
                            "stop the server before changing {}",
                            kind.key()
                        )));
                        None
                    } else {
                        Some(
                            plugins::delete_kind(cfg, kind, &file_name)
                                .map(|()| format!("Deleted {file_name}")),
                        )
                    }
                }
            };
            if let Some(outcome) = outcome {
                match outcome {
                    Ok(note) => {
                        for kind in ContentKind::ALL {
                            send(ContentEvent::Rows {
                                kind,
                                rows: plugins::list_kind(cfg, kind),
                            });
                        }
                        send(ContentEvent::Done(note));
                    }
                    Err(e) => send(ContentEvent::Failed(e.to_string())),
                }
            }
            ctx.request_repaint();
            None
        }

        // Worlds: list inline; export/import and the reset's snapshot copy
        // run as guarded jobs so the loop keeps serving lifecycle commands.
        EngineCmd::Worlds(cmd) => {
            let send = |ev: WorldsEvent| {
                let _ = msg_tx.send(WorkerMsg::Worlds(ev));
            };
            match cmd {
                WorldsCmd::List => send(WorldsEvent::Rows(worlds::world_info(
                    &sup.config().server_dir,
                ))),
                WorldsCmd::Reset(_) if sup.state() != ServerState::Offline => {
                    send(WorldsEvent::Failed(
                        "stop the server before resetting a world".into(),
                    ));
                }
                WorldsCmd::Export { .. } | WorldsCmd::Import(_) | WorldsCmd::Reset(_) => {
                    start_worlds_job(runtime, sup, cmd, &reg.jobs, ctx, msg_tx);
                }
            }
            ctx.request_repaint();
            None
        }

        // Files: everything is fast local file work, run inline.
        EngineCmd::Files(cmd) => {
            let send = |ev: FilesEvent| {
                let _ = msg_tx.send(WorkerMsg::Files(ev));
            };
            let dir = &sup.config().server_dir;
            match cmd {
                FilesCmd::LoadProps => send(FilesEvent::Props(server_files::load_properties(dir))),
                FilesCmd::SaveProps(props) => match server_files::save_properties(dir, &props) {
                    Ok(()) => {
                        send(FilesEvent::Props(server_files::load_properties(dir)));
                        send(FilesEvent::Done("Saved server.properties".into()));
                    }
                    Err(e) => send(FilesEvent::Failed(e.to_string())),
                },
                FilesCmd::LoadText(name) => match server_files::load_text(dir, &name) {
                    Ok(text) => send(FilesEvent::Text { name, text }),
                    Err(e) => send(FilesEvent::Failed(e.to_string())),
                },
                FilesCmd::SaveText { name, text } => {
                    match server_files::save_text(dir, &name, &text) {
                        Ok(()) => send(FilesEvent::Done(format!("Saved {name}"))),
                        Err(e) => send(FilesEvent::Failed(e.to_string())),
                    }
                }
            }
            ctx.request_repaint();
            None
        }

        // Async engine calls: block this thread (never the GUI's).
        EngineCmd::Lifecycle(l) => {
            if matches!(
                l,
                Lifecycle::Start | Lifecycle::Restart | Lifecycle::DrainRestart
            ) {
                if sup.state() == ServerState::Offline {
                    let slug = reg.focused.clone().unwrap_or_default();
                    if let Some(msg) = start_conflict(reg, &slug) {
                        return Some(WorkerMsg::Error(msg));
                    }
                }
                if let Err(e) = resolve_java(reg, sup) {
                    return Some(WorkerMsg::Error(e.to_string()));
                }
            }
            runtime
                .block_on(lifecycle(sup, l))
                .err()
                .map(|e| WorkerMsg::Error(e.to_string()))
        }
        EngineCmd::Raw(line) => runtime
            .block_on(sup.send_command(&line))
            .err()
            .map(|e| WorkerMsg::Error(e.to_string())),

        // Hub-only commands never reach here.
        _ => None,
    }
}

/// Pick the JDK for the next start: the per-server override first, then the
/// app-wide setting, then the exact required major for the installed version.
fn resolve_java(reg: &Registry, sup: &Arc<Supervisor>) -> anyhow::Result<()> {
    let override_major = reg
        .focused_runtime()
        .and_then(|r| r.java_override)
        .or_else(|| reg.java.override_major());
    let runtimes = reg.java.scan(sup.config());
    let required = java::required_for_server(sup.config());
    let Some(launch) = java::resolve_launch(sup.config(), override_major, &runtimes) else {
        anyhow::bail!(
            "Java {required} is not installed — download Eclipse Temurin {required} \
             in Java Runtimes first"
        );
    };
    sup.set_java_launch(Some(launch));
    Ok(())
}

/// Pick the Java binary for a headless installer: the manual override first,
/// then the exact major the engine + Minecraft version require. Returns the
/// user-facing missing-Java message when no exact runtime is installed.
fn pick_installer_java(
    override_major: Option<u32>,
    runtimes: &[java::Runtime],
    engine: &str,
    mc: &str,
) -> anyhow::Result<PathBuf> {
    let required = crate::engines::required_java(engine, mc);
    let picked = override_major
        .and_then(|m| {
            runtimes
                .iter()
                .find(|r| r.major == m)
                .map(|r| r.java_exe.clone())
        })
        .or_else(|| java::pick(required, runtimes));
    picked.ok_or_else(|| {
        anyhow::anyhow!(
            "Java {required} is not installed — download Eclipse Temurin {required} \
             in Java Runtimes first"
        )
    })
}

fn resolve_installer_java(
    reg: &Registry,
    sup: &Arc<Supervisor>,
    engine: &str,
    mc: &str,
) -> anyhow::Result<PathBuf> {
    let override_major = reg
        .focused_runtime()
        .and_then(|r| r.java_override)
        .or_else(|| reg.java.override_major());
    let runtimes = reg.java.scan(sup.config());
    pick_installer_java(override_major, &runtimes, engine, mc)
}

/// Free-edition concurrency rule: at most one server may be online at a
/// time. Returns the user-facing refusal when another server is already up.
fn start_conflict(reg: &Registry, slug: &str) -> Option<String> {
    let limits = workspace::PlanLimits::free();
    let running: Vec<(&str, &str)> = reg
        .runtimes
        .iter()
        .filter(|(s, r)| s.as_str() != slug && r.sup.state() != ServerState::Offline)
        .map(|(s, _r)| {
            let name = reg
                .index
                .entry(s)
                .map(|e| e.name.as_str())
                .unwrap_or(s.as_str());
            (s.as_str(), name)
        })
        .collect();
    if !limits.running_at_cap(running.len()) {
        return None;
    }
    running.first().map(|(_, name)| {
        format!(
            "Free Edition allows 1 running server at a time — stop '{name}' before starting another."
        )
    })
}

/// Start one server from a hub card; the focus does not move.
fn hub_start(
    runtime: &tokio::runtime::Runtime,
    reg: &mut Registry,
    slug: &str,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
) -> anyhow::Result<()> {
    let already_running = reg
        .runtimes
        .get(slug)
        .is_some_and(|r| r.sup.state() != ServerState::Offline);
    if !already_running {
        if let Some(msg) = start_conflict(reg, slug) {
            anyhow::bail!(msg);
        }
    }
    reg.ensure_runtime(slug, runtime, ctx, msg_tx)?;
    let (sup, override_major) = {
        let r = reg
            .runtimes
            .get(slug)
            .expect("ensure_runtime just created it");
        (
            Arc::clone(&r.sup),
            r.java_override.or_else(|| reg.java.override_major()),
        )
    };
    let runtimes = reg.java.scan(sup.config());
    let required = java::required_for_server(sup.config());
    let Some(launch) = java::resolve_launch(sup.config(), override_major, &runtimes) else {
        anyhow::bail!(
            "Java {required} is not installed — download Eclipse Temurin {required} \
             in Java Runtimes first"
        );
    };
    sup.set_java_launch(Some(launch));
    runtime.block_on(Arc::clone(&sup).start())
}

/// Resolve and attach the Java launch command for `sup`'s next start.
fn resolve_hub_launch(reg: &Registry, slug: &str, sup: &Arc<Supervisor>) -> anyhow::Result<()> {
    let override_major = reg
        .runtimes
        .get(slug)
        .and_then(|r| r.java_override)
        .or_else(|| reg.java.override_major());
    let runtimes = reg.java.scan(sup.config());
    let required = java::required_for_server(sup.config());
    let Some(launch) = java::resolve_launch(sup.config(), override_major, &runtimes) else {
        anyhow::bail!(
            "Java {required} is not installed — download Eclipse Temurin {required} \
             in Java Runtimes first"
        );
    };
    sup.set_java_launch(Some(launch));
    Ok(())
}

/// Run a lifecycle action (restart/pause/resume/…) on one hub-card server.
fn hub_lifecycle(
    runtime: &tokio::runtime::Runtime,
    reg: &mut Registry,
    slug: &str,
    action: Lifecycle,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
) -> anyhow::Result<()> {
    if action == Lifecycle::Stop {
        return hub_stop(runtime, reg, slug);
    }
    reg.ensure_runtime(slug, runtime, ctx, msg_tx)?;
    let sup = {
        let r = reg
            .runtimes
            .get(slug)
            .expect("ensure_runtime just created it");
        Arc::clone(&r.sup)
    };
    if matches!(
        action,
        Lifecycle::Start | Lifecycle::Restart | Lifecycle::DrainRestart
    ) {
        if sup.state() == ServerState::Offline {
            if let Some(msg) = start_conflict(reg, slug) {
                anyhow::bail!(msg);
            }
        }
        resolve_hub_launch(reg, slug, &sup)?;
    }
    runtime.block_on(lifecycle(&sup, action))
}

/// Stop one server from a hub card. An offline server is a no-op.
fn hub_stop(runtime: &tokio::runtime::Runtime, reg: &Registry, slug: &str) -> anyhow::Result<()> {
    let Some(r) = reg.runtimes.get(slug) else {
        return Ok(());
    };
    if r.sup.state() == ServerState::Offline {
        return Ok(());
    }
    runtime.block_on(r.sup.stop())
}

/// Stop every running server, reporting the first failures together.
fn stop_all(runtime: &tokio::runtime::Runtime, reg: &Registry) -> Option<WorkerMsg> {
    let mut errors = Vec::new();
    for (slug, r) in &reg.runtimes {
        if r.sup.state() == ServerState::Offline {
            continue;
        }
        if let Err(e) = runtime.block_on(r.sup.stop()) {
            errors.push(format!("{slug}: {e}"));
        }
    }
    if errors.is_empty() {
        None
    } else {
        Some(WorkerMsg::Error(format!(
            "could not stop every server: {}",
            errors.join("; ")
        )))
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

/// Drain the log broadcast and poke the GUI, coalescing floods.
///
/// Waits on `recv().await` (no busy loop), then empties the queue with
/// `try_recv`. `Lagged` means we dropped lines to overflow — skip them and
/// keep draining; `Closed` means the `Supervisor` is gone — stop. Repaints
/// are spaced [`LOG_REPAINT_GAP`] apart while lines keep arriving.
async fn forward_logs(mut logs: broadcast::Receiver<LogLine>, ctx: egui::Context) {
    let mut next_repaint = Instant::now();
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
        let now = Instant::now();
        if now >= next_repaint {
            next_repaint = now + LOG_REPAINT_GAP;
            ctx.request_repaint();
        } else {
            // The tail of the flood must still land on screen.
            ctx.request_repaint_after(next_repaint - now);
        }
    }
}

// ---------------------------------------------------------------------------
// Runtime registry
// ---------------------------------------------------------------------------

/// One live server: its supervisor, the config it was built with, and the
/// tunnel status folded from its console.
struct Runtime {
    sup: Arc<Supervisor>,
    playit: Arc<Mutex<PlayitInfo>>,
    /// Per-server Java override (`workspace.json`), ahead of the app-wide one.
    java_override: Option<u32>,
}

/// Single-flight/retry guard for Playit API lookups on one runtime.
#[derive(Default)]
struct PlayitLookup {
    state: Mutex<PlayitLookupState>,
}

#[derive(Default)]
struct PlayitLookupState {
    inflight: bool,
    last_attempt: Option<Instant>,
}

const PLAYIT_LOOKUP_GAP: Duration = Duration::from_secs(2);

/// Every server in the active workspace plus the dashboard's focus.
///
/// The map is the single source of truth for "is this server running": a
/// runtime is only dropped when its entry leaves the workspace, so returning
/// to the hub (which only moves `focused`) never stops a child process.
struct Registry {
    config_dir: PathBuf,
    book: WorkspaceBook,
    ws: Workspace,
    index: WorkspaceIndex,
    runtimes: HashMap<String, Runtime>,
    focused: Option<String>,
    focus_tx: watch::Sender<Option<String>>,
    hub_mode: bool,
    /// The GUI's own config, used as the base for its server so hand-written
    /// JVM flags and messages survive the move into a workspace.
    base_cfg: Config,
    base_slug: String,
    jobs: Arc<JobGuard>,
    java: Arc<JavaState>,
    /// The guided-setup claim helper, if one is running. Held only to abort
    /// it when a new claim run replaces it.
    playit_claim: Option<tokio::task::JoinHandle<()>>,
    /// Cached workspace usage. Recomputed only when the workspace structure
    /// changes, so the 500 ms hub ticker never walks the tree.
    usage: WorkspaceUsage,
}

impl Registry {
    /// Load `workspaces.toml` + `workspace.json`, link the pre-workspace
    /// server once, and focus the server the GUI started with.
    fn open(
        cfg: &Config,
        runtime: &tokio::runtime::Runtime,
        ctx: &egui::Context,
        tx: &mpsc::Sender<WorkerMsg>,
        focus_tx: watch::Sender<Option<String>>,
    ) -> Registry {
        let config_dir = cfg.config_dir.clone();
        let mut cfg = cfg.clone();
        if cfg.updates_dir.is_relative() {
            cfg.updates_dir = config_dir.join(&cfg.updates_dir);
        }
        let cfg = &cfg;
        let mut book = WorkspaceBook::load(&config_dir);
        let ws = book
            .active_workspace()
            .cloned()
            .unwrap_or_else(|| WorkspaceBook::fresh(&config_dir).workspaces[0].clone());
        let _ = ws.ensure_layout();
        let (mut index, mut dirty) = load_workspace_index(&ws, &book.workspaces);
        if dirty {
            let _ = index.save(&ws.path);
        }

        if workspace::auto_link_once(&config_dir, &mut book, &mut index) {
            dirty = true;
        }
        // Drop `api.playit.gg` join addresses an older parser auto-saved —
        // the API host is not a player endpoint (see `tunnel::is_api_playit_host`).
        if index.purge_api_playit_domains() {
            dirty = true;
        }

        // The GUI's own config always has an entry, so a respawn or a first
        // run without `workspaces.toml` still has something to focus. An
        // unconfigured `server_dir` (fresh install, no server picked yet) is
        // the "no server selected yet" placeholder — never invent a phantom
        // card for it; the Projects Hub (Create Server / Import Existing
        // Folder) is the entry point there.
        let base_slug = if cfg.is_unconfigured() {
            String::new()
        } else {
            match find_by_dir(&index, &ws, &cfg.server_dir) {
                Some(entry) => entry.slug.clone(),
                // Only adopt the pre-workspace folder when it actually exists:
                // a deleted server must never be resurrected as a ghost card,
                // and a folder owned by another workspace must stay there.
                None if cfg.server_dir.is_dir()
                    && !workspace::belongs_to_other_workspace(
                        &cfg.server_dir,
                        &ws,
                        &book.workspaces,
                    ) =>
                {
                    let entry = legacy_entry(&index, cfg);
                    let slug = entry.slug.clone();
                    index.upsert(entry);
                    dirty = true;
                    slug
                }
                None => String::new(),
            }
        };
        // Sidecars from the pre-workspace layout (`<config_dir>/updates`)
        // move into the workspace state dir so Versions stays truthful.
        if !base_slug.is_empty() {
            let _ = workspace::adopt_state(&cfg.updates_dir, &ws, &base_slug);
        }
        if dirty {
            let _ = index.save(&ws.path);
        }
        let _ = book.save(&config_dir);

        let mut reg = Registry {
            usage: workspace::usage(&ws, &index),
            config_dir,
            book,
            ws,
            index,
            runtimes: HashMap::new(),
            focused: None,
            focus_tx,
            hub_mode: false,
            base_cfg: cfg.clone(),
            base_slug,
            jobs: Arc::new(JobGuard::default()),
            java: Arc::new(JavaState::default()),
            playit_claim: None,
        };
        // Unreachable in practice (the entry above always exists); surface a
        // failure instead of starting with no server attached. A fresh install
        // with no server selected has no entry to focus — the Hub is home.
        if !reg.base_slug.is_empty() {
            if let Err(e) = reg.focus(&reg.base_slug.clone(), runtime, ctx, tx) {
                let _ = tx.send(WorkerMsg::Error(e.to_string()));
            }
        }
        reg
    }

    fn focused_runtime(&self) -> Option<&Runtime> {
        self.focused.as_ref().and_then(|s| self.runtimes.get(s))
    }

    fn focused_sup(&self) -> Option<Arc<Supervisor>> {
        self.focused_runtime().map(|r| Arc::clone(&r.sup))
    }

    /// Live receivers for the startup rendezvous. `watch` keeps its last
    /// value after the sender drops and the GUI handles a closed broadcast,
    /// so the inert fallback is safe rather than a panic.
    fn focused_receivers(
        &self,
    ) -> (
        watch::Receiver<ServerState>,
        watch::Receiver<Telemetry>,
        broadcast::Receiver<LogLine>,
    ) {
        match self.focused_runtime() {
            Some(r) => (
                r.sup.state_watch(),
                r.sup.telemetry_watch(),
                r.sup.subscribe_logs(),
            ),
            None => {
                let (_state_tx, state) = watch::channel(ServerState::Offline);
                let (_telemetry_tx, telemetry) = watch::channel(Telemetry::default());
                let (_logs_tx, logs) = broadcast::channel(1);
                (state, telemetry, logs)
            }
        }
    }

    /// Attach the dashboard to `slug`, creating its runtime on first visit.
    /// The previously focused server is untouched and keeps running.
    fn focus(
        &mut self,
        slug: &str,
        runtime: &tokio::runtime::Runtime,
        ctx: &egui::Context,
        tx: &mpsc::Sender<WorkerMsg>,
    ) -> anyhow::Result<()> {
        if self.index.entry(slug).is_none() {
            anyhow::bail!("unknown server '{slug}' in workspace '{}'", self.ws.name);
        }
        self.ensure_runtime(slug, runtime, ctx, tx)?;
        let previous = self.focused.replace(slug.to_string());
        let _ = self.focus_tx.send(Some(slug.to_string()));
        self.touch_last_active(slug);
        let (
            sup,
            name,
            icon,
            ram_mb,
            playit_domain,
            playit,
            state,
            telemetry,
            logs,
            engine,
            java_override,
            server_dir,
            mc,
        ) = {
            let r = self.runtimes.get(slug).expect("runtime just ensured");
            // The agent's availability follows the entry's PLAYIT flag and
            // the shared `tools/playit.exe`, both of which can change after
            // the runtime was built — re-resolve it on every visit so the
            // dashboard chip never reports a stale "not configured".
            let mut playit = r.playit.lock().unwrap_or_else(|e| e.into_inner()).clone();
            playit.configured = self
                .index
                .entry(slug)
                .is_some_and(|e| self.runtime_config(e).resolved_playit_command().is_some());
            let entry = self.index.entry(slug);
            (
                Arc::clone(&r.sup),
                entry.map(|e| e.name.clone()).unwrap_or_default(),
                entry.map(|e| e.icon.clone()).unwrap_or_default(),
                entry.map(|e| e.ram_mb).unwrap_or(2048),
                entry.and_then(|e| e.playit_domain.clone()),
                playit,
                r.sup.state_watch(),
                r.sup.telemetry_watch(),
                r.sup.subscribe_logs(),
                entry
                    .map(|e| crate::engines::normalize(&e.engine))
                    .unwrap_or_else(|| "paper".to_string()),
                entry.and_then(|e| e.java_override),
                r.sup.config().server_dir.clone(),
                entry.map(|e| e.mc.clone()).unwrap_or_default(),
            )
        };
        let _ = tx.send(WorkerMsg::Attached {
            slug: slug.to_string(),
            name,
            icon,
            ram_mb,
            playit_domain,
            playit,
            state,
            telemetry,
            logs,
            engine,
            java_override,
            server_dir,
            mc,
        });
        // A *switch* means the Versions tab was already open for another
        // server; it needs the new server's targets. The startup focus (no
        // previous server) stays silent — the tab asks when it first opens.
        if previous.as_deref().is_some_and(|p| p != slug) {
            push_targets(tx, ctx, sup.config());
        }
        ctx.request_repaint();
        Ok(())
    }

    /// Build the runtime for `slug` if it does not exist yet: supervisor,
    /// log forwarder, tunnel fold, and the focused-only targets watcher.
    fn ensure_runtime(
        &mut self,
        slug: &str,
        runtime: &tokio::runtime::Runtime,
        ctx: &egui::Context,
        tx: &mpsc::Sender<WorkerMsg>,
    ) -> anyhow::Result<()> {
        if self.runtimes.contains_key(slug) {
            return Ok(());
        }
        let entry = self.index.entry(slug).cloned().ok_or_else(|| {
            anyhow::anyhow!("unknown server '{slug}' in workspace '{}'", self.ws.name)
        })?;
        let cfg = self.runtime_config(&entry);
        let sup = Supervisor::new(cfg.clone());
        // The entry's persisted heap pick governs every GUI start.
        sup.set_ram_mb(Some(entry.ram_mb));
        // …and so does its custom Join Address hostname.
        sup.set_join_domain(entry.playit_domain.clone());
        let playit = Arc::new(Mutex::new(PlayitInfo {
            configured: cfg.resolved_playit_command().is_some(),
            ..PlayitInfo::default()
        }));
        let lookup = Arc::new(PlayitLookup::default());
        let target_port = server_files::port(&cfg.server_dir).unwrap_or(entry.port);

        // Wake the GUI the moment console output lands, instead of waiting
        // for the next frame tick (broadcast semantics: each receiver sees
        // every line, so the GUI's own receiver is unaffected).
        runtime.spawn(forward_logs(sup.subscribe_logs(), ctx.clone()));
        runtime.spawn(watch_playit(
            sup.subscribe_logs(),
            Arc::clone(&sup),
            Arc::clone(&playit),
            Arc::clone(&lookup),
            target_port,
            ctx.clone(),
        ));
        if cfg.resolved_playit_command().is_some() {
            runtime.spawn(resolve_playit_address(
                Arc::clone(&sup),
                Arc::clone(&playit),
                Arc::clone(&lookup),
                target_port,
                ctx.clone(),
            ));
        }
        // Targets are re-read on every transition of the *focused* server, so
        // the header/chips never go stale (e.g. a restart applies a staged jar)
        // without spamming the GUI with every background server's state.
        runtime.spawn(watch_state(
            Arc::clone(&sup),
            cfg.clone(),
            slug.to_string(),
            self.focus_tx.subscribe(),
            tx.clone(),
            ctx.clone(),
        ));
        self.runtimes.insert(
            slug.to_string(),
            Runtime {
                sup,
                playit,
                java_override: entry.java_override,
            },
        );
        Ok(())
    }

    /// Engine config for one entry. The GUI's own server keeps its loaded
    /// `supervisor.toml` (JVM flags, messages, playit command); every other
    /// entry is built from `workspace.json` defaults.
    fn runtime_config(&self, entry: &ServerEntry) -> Config {
        if entry.slug != self.base_slug {
            return self.ws.server_config(entry);
        }
        let mut cfg = self.base_cfg.clone();
        cfg.server_dir = self.ws.server_path(entry);
        cfg.server_name = entry.name.clone();
        cfg.jar_name = entry.jar_name.clone();
        cfg.config_dir = self.ws.path.clone();
        cfg.workspace_root = Some(self.ws.path.clone());
        cfg.workspace_slug = Some(entry.slug.clone());
        cfg.playit_enabled = entry.playit;
        cfg.updates_dir = self.ws.state_dir(&entry.slug);
        cfg.paper_project = crate::engines::normalize(&entry.engine);
        if !entry.mc.is_empty() {
            cfg.minecraft_version = entry.mc.clone();
        }
        cfg
    }

    /// Every registered server, in index order, with live state where a
    /// runtime exists and OFFLINE otherwise.
    fn statuses(&self) -> Vec<ServerStatus> {
        self.index
            .servers
            .iter()
            .map(|e| {
                let rt = self.runtimes.get(&e.slug);
                ServerStatus {
                    slug: e.slug.clone(),
                    name: e.name.clone(),
                    kind: e.kind,
                    state: rt.map(|r| r.sup.state()).unwrap_or(ServerState::Offline),
                    players: rt.map(|r| r.sup.telemetry().players.len()).unwrap_or(0),
                    playit: match rt {
                        Some(r) => r.playit.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                        None => PlayitInfo {
                            configured: e.playit,
                            ..PlayitInfo::default()
                        },
                    },
                }
            })
            .collect()
    }

    /// One hub frame: workspace list, index entries, live statuses, and the
    /// *cached* usage (walked only by [`Registry::refresh_usage`]).
    fn snapshot(&self) -> HubSnapshot {
        HubSnapshot {
            workspace: self.ws.clone(),
            workspaces: self.book.workspaces.clone(),
            entries: self.index.servers.clone(),
            statuses: self.statuses(),
            usage: self.usage,
            focused: self.focused.clone(),
        }
    }

    /// Re-walk the workspace and replace the cached usage. Called only when
    /// the structure changes — never from the 500 ms ticker.
    fn refresh_usage(&mut self) {
        self.usage = workspace::usage(&self.ws, &self.index);
    }

    /// Drop a server from the workspace. A running server is refused in both
    /// modes (its files are still in use); `purge` additionally removes a
    /// managed server's folder, never following symlinks out of it.
    fn delete_server(&mut self, slug: &str, purge: bool) -> anyhow::Result<String> {
        let Some(entry) = self.index.entry(slug).cloned() else {
            anyhow::bail!("unknown server '{slug}' in workspace '{}'", self.ws.name);
        };
        if self
            .runtimes
            .get(slug)
            .is_some_and(|r| r.sup.state() != ServerState::Offline)
        {
            anyhow::bail!("stop '{}' before removing it", entry.name);
        }

        // Release the runtime first: an open jar handle would block the
        // folder delete on Windows.
        self.runtimes.remove(slug);
        if self.focused.as_deref() == Some(slug) {
            self.focused = None;
            let _ = self.focus_tx.send(None);
        }

        let removed = self.index.remove(slug).expect("entry checked above");
        if let Err(e) = self.index.save(&self.ws.path) {
            self.index.upsert(removed.clone());
            self.refresh_usage();
            anyhow::bail!("could not update workspace.json: {e}");
        }

        // Forget the remembered GUI server_dir when it pointed at the removed
        // folder — otherwise the next launch would re-adopt it as a legacy
        // entry and resurrect a deleted server as an empty card.
        let removed_dir = self.ws.server_path(&removed);
        if same_dir(&removed_dir, &self.base_cfg.server_dir) {
            self.base_cfg.server_dir = PathBuf::new();
            if self.base_slug == removed.slug {
                self.base_slug.clear();
            }
            let file = crate::config::settings_path(&self.config_dir);
            let mut s =
                crate::config::load_settings(&file).unwrap_or_else(|| crate::config::AppSettings {
                    server_dir: PathBuf::new(),
                    jar_name: self.base_cfg.jar_name.clone(),
                    validated_at: String::new(),
                    java_override: None,
                    versions_rail_width: None,
                    sidebar_width: None,
                });
            s.server_dir = PathBuf::new();
            let _ = crate::config::save_settings(&file, &s);
        }

        let purged = purge && removed.kind == ServerKind::Managed;
        // Containment check: the only folder a purge may touch is the managed
        // one this slug owns under `<workspace>/servers/`.
        let dir = self.ws.server_dir(&removed.slug);
        if purged && dir.starts_with(self.ws.servers_dir()) {
            // A symlink is never followed (deleting through one would take
            // files that do not belong to this slug); a missing folder is
            // already the desired end state.
            match std::fs::symlink_metadata(&dir) {
                Ok(meta) if meta.file_type().is_symlink() => {}
                Ok(_) => {
                    if let Err(e) = std::fs::remove_dir_all(&dir) {
                        // The entry is already gone; report the leftover
                        // folder rather than resurrecting it.
                        anyhow::bail!(
                            "'{}' was unlinked but its folder could not be removed: {e}",
                            removed.name
                        );
                    }
                }
                Err(_) => {}
            }
        }

        self.refresh_usage();
        Ok(format!(
            "{} {}",
            if purged { "Deleted" } else { "Unlinked" },
            removed.name
        ))
    }

    /// Record a dashboard visit (unix seconds) and persist the index.
    fn touch_last_active(&mut self, slug: &str) {
        let now = now_unix();
        if let Some(entry) = self.index.entry_mut(slug) {
            entry.last_active = now;
        }
        let _ = self.index.save(&self.ws.path);
    }

    fn any_running(&self) -> bool {
        self.runtimes
            .values()
            .any(|r| r.sup.state() != ServerState::Offline)
    }

    /// Make another workspace active. Refused while any server is running:
    /// runtime keys are workspace-local slugs, so swapping workspaces under
    /// live children would detach them.
    fn switch_workspace(&mut self, name: &str) -> anyhow::Result<String> {
        if self.any_running() {
            anyhow::bail!("stop every server before switching workspaces");
        }
        let Some(ws) = self.book.find(name).cloned() else {
            anyhow::bail!("unknown workspace '{name}'");
        };
        self.book.active = ws.name.clone();
        self.book.save(&self.config_dir)?;
        let _ = ws.ensure_layout();
        self.ws = ws;
        let (index, pruned) = load_workspace_index(&self.ws, &self.book.workspaces);
        if pruned {
            let _ = index.save(&self.ws.path);
        }
        self.index = index;
        // The GUI's remembered legacy server belongs to one workspace only;
        // forget the association when switching away so its config never
        // carries into another workspace's servers.
        self.base_slug = find_by_dir(&self.index, &self.ws, &self.base_cfg.server_dir)
            .map(|entry| entry.slug.clone())
            .unwrap_or_default();
        self.refresh_usage();
        self.runtimes.clear();
        self.focused = None;
        let _ = self.focus_tx.send(None);
        self.java.invalidate();
        Ok(self.ws.name.clone())
    }

    /// Add a workspace under the workspace root and switch into it when no
    /// server is running — runtime keys are workspace-local, so a live child
    /// would be detached by the swap. With something running the workspace is
    /// still created (and listed); only the switch waits.
    fn create_workspace(&mut self, name: &str) -> anyhow::Result<(String, bool)> {
        let root = workspace::default_root(&self.config_dir);
        let path = root.join(workspace::slugify(name));
        let ws = self.book.add(name, &path).map_err(anyhow::Error::msg)?;
        ws.ensure_layout()?;
        self.book.save(&self.config_dir)?;

        if self.any_running() {
            return Ok((
                format!(
                    "Created workspace '{}' — stop its servers to switch into it",
                    ws.name
                ),
                false,
            ));
        }
        let note = self.switch_workspace(&ws.name)?;
        Ok((format!("Switched to workspace {note}"), true))
    }

    /// Flip one server's tunnel-agent flag; the agent starts or stays out
    /// of the way with the server's next boot.
    fn set_playit(&mut self, slug: &str, on: bool) -> anyhow::Result<String> {
        let Some(entry) = self.index.entry_mut(slug) else {
            anyhow::bail!("unknown server '{slug}' in workspace '{}'", self.ws.name);
        };
        entry.playit = on;
        let name = entry.name.clone();
        let _ = self.index.save(&self.ws.path);
        Ok(format!(
            "Playit tunnel {} for {}",
            if on { "enabled" } else { "disabled" },
            name
        ))
    }

    /// Set the focused server's heap (MB) for its next start: clamped to the
    /// plan window, persisted in `workspace.json`, and pushed into the live
    /// supervisor so the very next boot spawns with it.
    fn set_ram(&mut self, mb: u64) -> anyhow::Result<String> {
        let mb = workspace::PlanLimits::free().clamp_ram_mb(mb);
        let Some(slug) = self.focused.clone() else {
            anyhow::bail!("no server is focused — open a project from Home & Projects");
        };
        let Some(entry) = self.index.entry_mut(&slug) else {
            anyhow::bail!("unknown server '{slug}' in workspace '{}'", self.ws.name);
        };
        entry.ram_mb = mb;
        let name = entry.name.clone();
        let _ = self.index.save(&self.ws.path);
        if let Some(rt) = self.runtimes.get(&slug) {
            rt.sup.set_ram_mb(Some(mb));
        }
        Ok(format!(
            "Server memory for {name} set to {:.1} GB — applies on the next start",
            mb as f64 / 1024.0
        ))
    }

    /// Switch the focused server's software engine. Offline only, because
    /// the live runtime was built from the old engine config.
    fn set_engine(&mut self, engine: &str) -> anyhow::Result<(String, String, String)> {
        if !crate::engines::is_known(engine) {
            anyhow::bail!("unknown server software '{engine}'");
        }
        let normalized = crate::engines::normalize(engine);
        let Some(slug) = self.focused.clone() else {
            anyhow::bail!("no server is focused — open a project from Home & Projects");
        };
        if let Some(rt) = self.runtimes.get(&slug) {
            if rt.sup.state() != ServerState::Offline {
                let name = self
                    .index
                    .entry(&slug)
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| slug.clone());
                anyhow::bail!("stop '{name}' before changing its server software");
            }
        }
        let Some(entry) = self.index.entry_mut(&slug) else {
            anyhow::bail!("unknown server '{slug}' in workspace '{}'", self.ws.name);
        };
        entry.engine = normalized.clone();
        let _ = self.index.save(&self.ws.path);
        Ok((
            slug,
            normalized.clone(),
            format!(
                "Server software set to {} — pick a matching build in Versions",
                crate::engines::label(&normalized)
            ),
        ))
    }

    /// Persist and apply the focused server's Java runtime override.
    fn set_java_override(&mut self, major: Option<u32>) -> anyhow::Result<String> {
        let Some(slug) = self.focused.clone() else {
            anyhow::bail!("no server is focused — open a project from Home & Projects");
        };
        let Some(entry) = self.index.entry_mut(&slug) else {
            anyhow::bail!("unknown server '{slug}' in workspace '{}'", self.ws.name);
        };
        entry.java_override = major;
        let name = entry.name.clone();
        let _ = self.index.save(&self.ws.path);
        if let Some(rt) = self.runtimes.get_mut(&slug) {
            rt.java_override = major;
        }
        Ok(match major {
            Some(major) => format!("Java {major} override set for {name} — applies on the next start"),
            None => format!("Java runtime for {name} set to Automatic"),
        })
    }

    /// Set (or clear, with `None`) the focused server's custom Join Address
    /// hostname. Persisted in `workspace.json` and pushed into the live
    /// supervisor so a server that is already up re-announces with it.
    fn set_playit_domain(&mut self, domain: Option<String>) -> anyhow::Result<String> {
        let Some(slug) = self.focused.clone() else {
            anyhow::bail!("no server is focused — open a project from Home & Projects");
        };
        let Some(entry) = self.index.entry_mut(&slug) else {
            anyhow::bail!("unknown server '{slug}' in workspace '{}'", self.ws.name);
        };
        entry.playit_domain = domain.clone();
        let name = entry.name.clone();
        let _ = self.index.save(&self.ws.path);
        if let Some(rt) = self.runtimes.get(&slug) {
            rt.sup.set_join_domain(domain.clone());
        }
        Ok(match &domain {
            Some(d) => format!("Join address for {name} set to {d}"),
            None => format!("Custom join address cleared for {name}"),
        })
    }

    /// Persist whatever public endpoint a live tunnel agent has resolved —
    /// a `*.joinmc.link` / `*.ply.gg` hostname or the raw `ip:port`
    /// connect endpoint — into `workspace.json`. A hostname wins over a
    /// legacy raw-IP fallback, and once a hostname is stored it is kept
    /// (an operator's domain is never overwritten). Called from the worker's
    /// tick loop, never mid-command.
    fn persist_resolved_playit(&mut self) {
        let resolved: Vec<(String, String)> = self
            .runtimes
            .iter()
            .filter_map(|(slug, rt)| {
                let info = rt.playit.lock().unwrap_or_else(|e| e.into_inner());
                info.best_address()
                    .map(|address| (slug.clone(), address.to_string()))
            })
            .collect();
        for (slug, address) in resolved {
            let previous = self
                .index
                .entry(&slug)
                .and_then(|e| e.playit_domain.clone());
            if self.index.remember_playit_domain(&slug, &address) {
                let _ = self.index.save(&self.ws.path);
                // A stale auto-saved raw IP must not keep outranking the real
                // tunnel hostname inside the live supervisor either.
                if previous
                    .as_deref()
                    .is_some_and(crate::tunnel::is_raw_ip_address)
                {
                    if let Some(rt) = self.runtimes.get(&slug) {
                        rt.sup.set_join_domain(Some(address));
                    }
                }
            }
        }
    }

    /// Re-point the active workspace at `path`. Refused while any server
    /// runs: every runtime resolves its folders through the workspace root,
    /// so a swap under live children would detach them (same rule as a
    /// workspace switch).
    fn relocate_workspace(&mut self, path: &str) -> anyhow::Result<String> {
        if self.any_running() {
            anyhow::bail!("stop every server before moving the workspace root");
        }
        let root = PathBuf::from(path.trim());
        if !root.is_dir() {
            anyhow::bail!("{} is not a folder", root.display());
        }
        let name = self.ws.name.clone();
        let updated = {
            let Some(ws) = self.book.workspaces.iter_mut().find(|w| w.name == name) else {
                anyhow::bail!("unknown workspace '{name}'");
            };
            ws.path = root;
            ws.clone()
        };
        self.book.save(&self.config_dir)?;
        updated.ensure_layout()?;
        self.ws = updated;
        let (index, pruned) = load_workspace_index(&self.ws, &self.book.workspaces);
        if pruned {
            let _ = index.save(&self.ws.path);
        }
        self.index = index;
        self.base_slug = find_by_dir(&self.index, &self.ws, &self.base_cfg.server_dir)
            .map(|entry| entry.slug.clone())
            .unwrap_or_default();
        self.refresh_usage();
        self.runtimes.clear();
        self.focused = None;
        let _ = self.focus_tx.send(None);
        self.java.invalidate();
        Ok(format!(
            "Workspace root moved to {}",
            self.ws.path.display()
        ))
    }

    /// Remove the active workspace from the registry. When `delete_files` is
    /// true the confirmed workspace root is deleted from disk first (after
    /// validating that it is a safe, concrete folder). Refused while any
    /// server is running. A fresh default workspace is created when the
    /// removed one was the last entry; otherwise the first remaining
    /// workspace becomes active.
    fn remove_workspace(
        &mut self,
        expected_path: &Path,
        delete_files: bool,
    ) -> anyhow::Result<String> {
        if self.any_running() {
            anyhow::bail!("stop every running server before removing this workspace");
        }
        if !same_dir(expected_path, &self.ws.path) {
            anyhow::bail!("the active workspace changed — reopen App Settings and try again");
        }

        let removed = self.ws.clone();
        let server_count = self.index.servers.len();

        let mut next_book = self.book.clone();
        if next_book.remove(&removed.name).is_none() {
            anyhow::bail!(
                "workspace '{}' is no longer in the workspace list",
                removed.name
            );
        }

        if delete_files {
            workspace::validate_workspace_root_for_delete(&removed.path, &self.config_dir)
                .map_err(anyhow::Error::msg)?;
            match std::fs::symlink_metadata(&removed.path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    anyhow::bail!("refusing to delete a workspace root that is a symlink");
                }
                Ok(meta) if meta.is_dir() => {
                    std::fs::remove_dir_all(&removed.path).map_err(|e| {
                        anyhow::anyhow!(
                            "could not delete workspace folder {}: {e}",
                            removed.path.display()
                        )
                    })?;
                }
                Ok(_) => {
                    anyhow::bail!("{} is not a folder", removed.path.display());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    anyhow::bail!("cannot inspect {}: {e}", removed.path.display());
                }
            }
        }

        let next = if next_book.workspaces.is_empty() {
            let mut fresh = WorkspaceBook::fresh(&self.config_dir);
            // The removed root (and its app_settings server_dir) must never
            // be auto-linked back into the fresh workspace on next launch.
            fresh.auto_link_done = true;
            let ws = fresh.workspaces[0].clone();
            next_book = fresh;
            ws
        } else {
            next_book.active = next_book.workspaces[0].name.clone();
            next_book
                .active_workspace()
                .cloned()
                .expect("workspaces non-empty")
        };
        next_book.save(&self.config_dir)?;
        self.book = next_book;

        // Forget the legacy GUI server dir so the deleted/removed workspace's
        // servers cannot reappear as a phantom entry after restart.
        self.base_cfg.server_dir = PathBuf::new();
        self.base_slug.clear();
        let file = crate::config::settings_path(&self.config_dir);
        if let Some(mut settings) = crate::config::load_settings(&file) {
            if !settings.server_dir.as_os_str().is_empty() {
                settings.server_dir = PathBuf::new();
                let _ = crate::config::save_settings(&file, &settings);
            }
        }

        let _ = next.ensure_layout();
        self.ws = next;
        let (index, pruned) = load_workspace_index(&self.ws, &self.book.workspaces);
        if pruned {
            let _ = index.save(&self.ws.path);
        }
        self.index = index;
        self.refresh_usage();
        self.runtimes.clear();
        self.focused = None;
        let _ = self.focus_tx.send(None);
        self.java.invalidate();

        let plural = if server_count == 1 { "" } else { "s" };
        let note = if delete_files {
            format!(
                "Deleted workspace '{}' and {server_count} server{plural} from disk",
                removed.name
            )
        } else {
            format!(
                "Removed workspace '{}' — files kept at {}",
                removed.name,
                removed.path.display()
            )
        };
        Ok(format!("{note}. Active workspace: {}", self.ws.name))
    }
}

/// Fold `[playit]` console lines into the runtime's tunnel status. Ordinary
/// game lines are ignored outright — during a log flood they must not poke
/// the GUI once per line. A connected agent with no hostname triggers the
/// Playit API lookup (the agent's own logs never print the public address).
async fn watch_playit(
    mut logs: broadcast::Receiver<LogLine>,
    sup: Arc<Supervisor>,
    info: Arc<Mutex<PlayitInfo>>,
    lookup: Arc<PlayitLookup>,
    port: u16,
    ctx: egui::Context,
) {
    loop {
        match logs.recv().await {
            Ok(line) => {
                if crate::tunnel::is_playit(&line.text) {
                    let needs_lookup = {
                        let mut state = info.lock().unwrap_or_else(|e| e.into_inner());
                        state.observe(&line.text);
                        let body = crate::tunnel::playit_body(&line.text).to_ascii_lowercase();
                        state.connected
                            && !state.has_tunnel_hostname()
                            && (body.contains("playit connected") || body.contains("tunnel_count="))
                    };
                    if needs_lookup {
                        tokio::spawn(resolve_playit_address(
                            Arc::clone(&sup),
                            Arc::clone(&info),
                            Arc::clone(&lookup),
                            port,
                            ctx.clone(),
                        ));
                    }
                    ctx.request_repaint();
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

/// Ask Playit's API for this server's public tunnel hostname and publish it
/// through the same console/status path the agent lines use. Single-flight
/// with a short retry gap so a burst of agent lines cannot hammer the API.
async fn resolve_playit_address(
    sup: Arc<Supervisor>,
    info: Arc<Mutex<PlayitInfo>>,
    lookup: Arc<PlayitLookup>,
    port: u16,
    ctx: egui::Context,
) {
    {
        let mut state = lookup.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.inflight
            || state
                .last_attempt
                .is_some_and(|t| t.elapsed() < PLAYIT_LOOKUP_GAP)
        {
            return;
        }
        state.inflight = true;
        state.last_attempt = Some(Instant::now());
    }
    let Some(address) = crate::tunnel::fetch_tunnel_address(port).await else {
        let mut state = lookup.state.lock().unwrap_or_else(|e| e.into_inner());
        state.inflight = false;
        state.last_attempt = None;
        return;
    };
    lookup
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .inflight = false;
    let changed = info
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set_resolved_address(&address);
    if changed {
        sup.report_tunnel_address(&address);
    }
    ctx.request_repaint();
}

/// Guided setup: run the agent once (`--stdout`, hidden console) until it
/// reports the account linked, streaming its claim URL and link progress to
/// the GUI. The helper is killed once linked — the engine spawns its own
/// agent per server run, and two agents would fight over the tunnels.
async fn playit_claim_run(exe: PathBuf, tx: &mpsc::Sender<WorkerMsg>, ctx: &egui::Context) {
    fn send(event: PlayitEvent, tx: &mpsc::Sender<WorkerMsg>, ctx: &egui::Context) {
        let _ = tx.send(WorkerMsg::PlayitSetup(event));
        ctx.request_repaint();
    }

    let mut cmd = tokio::process::Command::new(&exe);
    cmd.arg("--stdout")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    crate::cmd::hide_console_window(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            send(
                PlayitEvent::ClaimFailed {
                    reason: format!("could not start {}: {e}", exe.display()),
                },
                tx,
                ctx,
            );
            return;
        }
    };

    // Both streams carry agent output; fold every line into one status.
    fn forward_lines(
        pipe: Option<impl tokio::io::AsyncRead + Unpin + Send + 'static>,
        line_tx: tokio::sync::mpsc::UnboundedSender<String>,
    ) {
        let Some(pipe) = pipe else { return };
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(pipe).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line_tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    forward_lines(child.stdout.take(), line_tx.clone());
    forward_lines(child.stderr.take(), line_tx.clone());
    drop(line_tx);

    let mut info = PlayitInfo::default();
    while let Some(raw) = line_rx.recv().await {
        let line = crate::ansi::strip_ansi(&raw);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let before_url = info.claim_url.clone();
        let was_connected = info.connected;
        info.observe(&format!("[playit] {line}"));
        if info.claim_url != before_url {
            if let Some(url) = info.claim_url.clone() {
                send(PlayitEvent::ClaimUrl { url }, tx, ctx);
            }
        }
        if info.connected && !was_connected {
            send(PlayitEvent::ClaimLinked, tx, ctx);
            let _ = child.start_kill();
            return;
        }
    }
    // The agent went quiet before reporting a link.
    send(
        PlayitEvent::ClaimFailed {
            reason: info
                .error
                .unwrap_or_else(|| "the agent exited before the account was linked".to_string()),
        },
        tx,
        ctx,
    );
}

/// Re-send Targets from disk whenever the focused server changes state, so
/// the header and version chips follow a staged jar applied by a restart.
async fn watch_state(
    sup: Arc<Supervisor>,
    cfg: Config,
    slug: String,
    focus: watch::Receiver<Option<String>>,
    tx: mpsc::Sender<WorkerMsg>,
    ctx: egui::Context,
) {
    let mut state = sup.state_watch();
    loop {
        if state.changed().await.is_err() {
            break;
        }
        if focus.borrow().as_deref() == Some(slug.as_str()) {
            push_targets(&tx, &ctx, &cfg);
        }
    }
}

fn push_targets(tx: &mpsc::Sender<WorkerMsg>, ctx: &egui::Context, cfg: &Config) {
    let _ = tx.send(WorkerMsg::Versions(VersionsEvent::Targets {
        installed: versions::read_installed(cfg),
        staged: versions::read_staged(cfg),
        last_booted: versions::read_last_boot(cfg).map(|b| b.mc),
    }));
    ctx.request_repaint();
}

/// True when two folders are the same, tolerating spelling/case differences
/// (Windows paths are case-insensitive, and a deleted folder cannot be
/// canonicalized anymore).
fn same_dir(a: &Path, b: &Path) -> bool {
    if a.as_os_str().is_empty() || b.as_os_str().is_empty() {
        return false;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ if cfg!(windows) => a
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/'])),
        _ => a == b,
    }
}

/// Load `workspace.json` for `ws`, dropping any entry owned by a different
/// workspace root. Returns the index plus whether leaked entries were pruned.
fn load_workspace_index(ws: &Workspace, workspaces: &[Workspace]) -> (WorkspaceIndex, bool) {
    let mut index = WorkspaceIndex::load(&ws.path);
    let pruned = index.retain_workspace_owned_entries(ws, workspaces);
    (index, pruned)
}

fn find_by_dir<'a>(
    index: &'a WorkspaceIndex,
    ws: &Workspace,
    dir: &Path,
) -> Option<&'a ServerEntry> {
    index
        .servers
        .iter()
        .find(|e| same_dir(&ws.server_path(e), dir))
}

/// Entry for the GUI's own server when the workspace does not list it yet.
fn legacy_entry(index: &WorkspaceIndex, cfg: &Config) -> ServerEntry {
    // Relative sidecar paths (`updates`) belong next to config_dir, not
    // whatever directory the process was launched from.
    let mut resolved = cfg.clone();
    if resolved.updates_dir.is_relative() {
        resolved.updates_dir = resolved.config_dir.join(&resolved.updates_dir);
    }
    let cfg = &resolved;
    let name = {
        let n = cfg.server_name.trim();
        if n.is_empty() || n == "My Minecraft Server" {
            cfg.server_dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Server".to_string())
        } else {
            n.to_string()
        }
    };
    let slug = index.unique_slug(&name);
    let mut entry = ServerEntry::linked(&slug, &name, cfg.server_dir.clone());
    entry.jar_name = cfg.jar_name.clone();
    entry.port = server_files::port(&cfg.server_dir).unwrap_or(25565);
    entry.max_players = server_files::max_players(&cfg.server_dir).unwrap_or(20);
    // Seed the heap picker from hand-written supervisor.toml flags so the
    // slider starts where the old `-Xmx` left off (clamped to the plan).
    if let Some(mb) = validation::xmx_mb(&cfg.java_args) {
        entry.ram_mb = workspace::PlanLimits::free().clamp_ram_mb(mb);
    }
    entry.playit = cfg.resolved_playit_command().is_some();
    entry.mc = versions::read_installed(cfg)
        .map(|t| t.mc)
        .or_else(|| versions::read_last_boot(cfg).map(|b| b.mc))
        .unwrap_or_else(|| cfg.minecraft_version.clone());
    if let Some(t) = versions::read_installed(cfg) {
        entry.build = t.build;
    }
    entry
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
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
            *cache = Some(java::scan(&cfg.runtimes_root()));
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
/// hands out a ticket whose `Drop` frees the slot. The JDK download's cancel
/// flag lives here too: `CancelJdk` flips it, the job observes it per chunk.
#[derive(Default)]
struct JobGuard {
    busy: Arc<AtomicBool>,
    jdk_cancel: Arc<AtomicBool>,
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

    /// Arm a fresh cancel flag for a new JDK download job.
    fn jdk_start(&self) -> Arc<AtomicBool> {
        self.jdk_cancel.store(false, Ordering::SeqCst);
        Arc::clone(&self.jdk_cancel)
    }

    /// Ask the in-flight JDK download (if any) to abort.
    fn jdk_cancel(&self) {
        self.jdk_cancel.store(true, Ordering::SeqCst);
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

/// Provision a fresh managed server inline (fast local work), then spawn its
/// verified jar install. The entry is saved before the install starts, so a
/// failed download leaves it registered for a retry from the Versions tab.
fn start_create_job(
    runtime: &tokio::runtime::Runtime,
    reg: &mut Registry,
    request: workspace::CreateRequest,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
) {
    let send = |ev: CreateEvent| {
        let _ = msg_tx.send(WorkerMsg::Create(ev));
        ctx.request_repaint();
    };

    let entry = match workspace::provision_server(
        &reg.ws,
        &mut reg.index,
        &request,
        &workspace::PlanLimits::free(),
    ) {
        Ok(entry) => entry,
        Err(e) => {
            send(CreateEvent::Failed(e));
            return;
        }
    };
    // The new card must appear before the install finishes.
    reg.refresh_usage();
    push_hub(msg_tx, ctx, reg);

    let cfg = reg.runtime_config(&entry);
    let target = request.target.clone();
    let installer = crate::installer::is_installer_engine(&target.project);
    let installer_java = if installer {
        let runtimes = reg.java.scan(&cfg);
        match pick_installer_java(
            reg.java.override_major(),
            &runtimes,
            &target.project,
            &target.mc,
        ) {
            Ok(path) => Some(path),
            Err(e) => {
                send(CreateEvent::Failed(e.to_string()));
                return;
            }
        }
    } else {
        None
    };
    let Some(ticket) = reg.jobs.try_acquire() else {
        send(CreateEvent::Failed(
            "another install/stage job is already running — wait for it to finish".into(),
        ));
        return;
    };
    let slug = entry.slug.clone();
    let tx = msg_tx.clone();
    let jctx = ctx.clone();
    runtime.spawn(async move {
        let _ticket = ticket;
        let source = match EngineSource::new(&target.project) {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(WorkerMsg::Create(CreateEvent::Failed(e.to_string())));
                jctx.request_repaint();
                return;
            }
        };
        // A fresh folder has no world to lose, so the swap never needs the
        // world-change confirmation gate.
        let outcome = if installer {
            let java = match installer_java {
                Some(path) => path,
                None => {
                    let _ = tx.send(WorkerMsg::Create(CreateEvent::Failed(
                        "Java runtime was not resolved for this installer".into(),
                    )));
                    jctx.request_repaint();
                    return;
                }
            };
            let mut last: Option<Instant> = None;
            let mut last_phase: Option<crate::installer::InstallPhase> = None;
            let tx_p = tx.clone();
            let ctx_p = jctx.clone();
            let mut phase_cb = move |phase: crate::installer::InstallPhase,
                                     downloaded: u64,
                                     total: Option<u64>| {
                let changed = last_phase != Some(phase);
                if changed || should_emit(last, Instant::now(), downloaded, total) {
                    last_phase = Some(phase);
                    last = Some(Instant::now());
                    let _ = tx_p.send(WorkerMsg::Create(CreateEvent::Phase {
                        phase,
                        downloaded,
                        total,
                    }));
                    ctx_p.request_repaint();
                }
            };
            versions::install_engine(&cfg, &source, &target, true, &java, &mut phase_cb).await
        } else {
            let mut last: Option<Instant> = None;
            let tx_p = tx.clone();
            let ctx_p = jctx.clone();
            let mut progress = move |downloaded: u64, total: Option<u64>| {
                if should_emit(last, Instant::now(), downloaded, total) {
                    last = Some(Instant::now());
                    let _ = tx_p.send(WorkerMsg::Create(CreateEvent::Progress {
                        downloaded,
                        total,
                    }));
                    ctx_p.request_repaint();
                }
            };
            versions::install_now(&cfg, &source, &target, true, &mut progress).await
        };
        match outcome {
            Ok(_) => {
                let _ = tx.send(WorkerMsg::Create(CreateEvent::Created { slug }));
            }
            Err(e) => {
                let _ = tx.send(WorkerMsg::Create(CreateEvent::Failed(e.to_string())));
            }
        }
        jctx.request_repaint();
    });
}

/// Download + unpack one Temurin JDK into the workspace runtimes dir. The
/// workspace-global counterpart of a versions download: no focused server
/// is needed, while the shared [`JobGuard`] still allows one download.
fn start_jdk_download(
    runtime: &tokio::runtime::Runtime,
    reg: &Registry,
    major: u32,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
) {
    let send = |ev: VersionsEvent| {
        let _ = msg_tx.send(WorkerMsg::Versions(ev));
        ctx.request_repaint();
    };
    let Some(ticket) = reg.jobs.try_acquire() else {
        send(VersionsEvent::Failed(
            "another install/stage job is already running — wait for it to finish".into(),
        ));
        return;
    };
    send(VersionsEvent::JdkStarted { major });

    let mut cfg = reg.base_cfg.clone();
    cfg.workspace_root = Some(reg.ws.path.clone());
    let java_state = Arc::clone(&reg.java);
    let cancel = reg.jobs.jdk_start();
    let tx = msg_tx.clone();
    let ctx = ctx.clone();
    runtime.spawn(async move {
        // Held for the whole task; dropping it frees the guard.
        let _ticket = ticket;
        run_jdk_job(&cfg, major, &java_state, &cancel, &tx, &ctx).await;
    });
}

/// Body of a JDK download job: verified download, extract into
/// `runtimes/jdk-<major>/`, then republish the runtime list. A cancelled
/// job drops its partial zip and announces [`VersionsEvent::JdkCancelled`].
async fn run_jdk_job(
    cfg: &Config,
    major: u32,
    java_state: &Arc<JavaState>,
    cancel: &std::sync::atomic::AtomicBool,
    tx: &mpsc::Sender<WorkerMsg>,
    ctx: &egui::Context,
) {
    let send = |ev: VersionsEvent| {
        let _ = tx.send(WorkerMsg::Versions(ev));
        ctx.request_repaint();
    };
    // Zip lives beside the runtimes it feeds (updates/ is reserved
    // for apply_updates' staged files — never drop our temp there).
    let runtimes_dir = cfg.runtimes_root();
    let dest_zip = runtimes_dir.join(format!(".tmp-jdk-{major}.zip"));
    let _ = std::fs::create_dir_all(&runtimes_dir);

    // Throttled progress: `Fn` via Cell (see download_jdk's bound).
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

    // download_jdk verifies SHA-256 against the API checksum as it streams,
    // so a bad zip never reaches extract_jdk.
    let outcome = async {
        java::download_jdk(major, &dest_zip, cancel, progress).await?;
        java::extract_jdk(&dest_zip, &runtimes_dir, major, java::probe_major)?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    // A cancelled job's partial zip (or a failed one's) never stays behind.
    let _ = std::fs::remove_file(&dest_zip);

    match outcome {
        Ok(()) => {
            // New JDK on disk → drop the cached scan, publish the
            // fresh list, then announce readiness (order matters:
            // JdkReady's consumers read Runtimes first).
            java_state.invalidate();
            let entries = java_state.scan(cfg);
            send(VersionsEvent::Runtimes { entries });
            send(VersionsEvent::JdkReady { major });
        }
        Err(_) if cancel.load(Ordering::Relaxed) => send(VersionsEvent::JdkCancelled),
        Err(e) => send(VersionsEvent::Failed(e.to_string())),
    }
}

/// Remove the workspace-managed `runtimes/jdk-<major>/` and rescan. System
/// JDKs live outside the runtimes dir and can never be removed from here.
fn remove_jdk(reg: &mut Registry, major: u32) -> anyhow::Result<(String, Vec<java::Runtime>)> {
    let mut cfg = reg.base_cfg.clone();
    cfg.workspace_root = Some(reg.ws.path.clone());
    let dir = cfg.runtimes_root().join(format!("jdk-{major}"));
    if !dir.is_dir() {
        anyhow::bail!("JDK {major} is not installed in this workspace");
    }
    std::fs::remove_dir_all(&dir)
        .map_err(|e| anyhow::anyhow!("cannot remove {}: {e}", dir.display()))?;
    reg.java.invalidate();
    Ok((format!("Removed JDK {major}"), reg.java.scan(&cfg)))
}

/// Validate + spawn a backups job on the runtime. Refusals are reported as
/// `Failed`; every outcome travels back through `msg_tx`. The caller already
/// checked the server is OFFLINE; the job body re-verifies before mutating.
fn start_backups_job(
    runtime: &tokio::runtime::Runtime,
    sup: &Arc<Supervisor>,
    cmd: BackupsCmd,
    jobs: &Arc<JobGuard>,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
) {
    let send = |ev: BackupsEvent| {
        let _ = msg_tx.send(WorkerMsg::Backups(ev));
        ctx.request_repaint();
    };

    // World copies are mutually exclusive with each other and with the
    // versions jobs — one mutating job at a time.
    let Some(ticket) = jobs.try_acquire() else {
        send(BackupsEvent::Failed(
            "another install/stage job is already running — wait for it to finish".into(),
        ));
        return;
    };

    let sup = Arc::clone(sup);
    let ctx = ctx.clone();
    let msg_tx = msg_tx.clone();
    runtime.spawn(async move {
        // Held for the whole task; dropping it frees the guard.
        let _ticket = ticket;
        run_backups_job(&sup, cmd, &msg_tx, &ctx);
    });
}

/// Body of a backups job: copy the live worlds into a fresh snapshot, or
/// copy a snapshot back over the live worlds after the `PreRestore` safety
/// snapshot. A fresh `Rows` follows every success so the list and the toast
/// agree on the next frame.
fn run_backups_job(
    sup: &Arc<Supervisor>,
    cmd: BackupsCmd,
    tx: &mpsc::Sender<WorkerMsg>,
    ctx: &egui::Context,
) {
    let send = |ev: BackupsEvent| {
        let _ = tx.send(WorkerMsg::Backups(ev));
        ctx.request_repaint();
    };
    // Re-verify: the state may have changed since the click.
    if sup.state() != ServerState::Offline {
        send(BackupsEvent::Failed(
            "stop the server before snapshotting or restoring worlds".into(),
        ));
        return;
    }
    let cfg = sup.config();
    let outcome = match &cmd {
        BackupsCmd::Snapshot => {
            backups::snapshot_now(cfg).map(|s| format!("Snapshot {} created", s.id))
        }
        BackupsCmd::Restore(id) => {
            backups::restore(cfg, id).map(|()| format!("Restored worlds from {id}"))
        }
        // Fast local work handled inline in `handle_focused`.
        BackupsCmd::List | BackupsCmd::Delete(_) => return,
    };
    match outcome {
        Ok(note) => {
            send(BackupsEvent::Rows(backups::list(cfg)));
            send(BackupsEvent::Done(note));
        }
        Err(e) => send(BackupsEvent::Failed(e.to_string())),
    }
}

/// Validate + spawn a worlds job on the runtime (export, import, or the
/// snapshot + remove behind Reset). Refusals are reported as `Failed`.
fn start_worlds_job(
    runtime: &tokio::runtime::Runtime,
    sup: &Arc<Supervisor>,
    cmd: WorldsCmd,
    jobs: &Arc<JobGuard>,
    ctx: &egui::Context,
    msg_tx: &mpsc::Sender<WorkerMsg>,
) {
    let send = |ev: WorldsEvent| {
        let _ = msg_tx.send(WorkerMsg::Worlds(ev));
        ctx.request_repaint();
    };

    // Copies are mutually exclusive with each other and with the versions
    // jobs — one mutating job at a time.
    let Some(ticket) = jobs.try_acquire() else {
        send(WorldsEvent::Failed(
            "another install/stage job is already running — wait for it to finish".into(),
        ));
        return;
    };

    let sup = Arc::clone(sup);
    let ctx = ctx.clone();
    let msg_tx = msg_tx.clone();
    runtime.spawn(async move {
        // Held for the whole task; dropping it frees the guard.
        let _ticket = ticket;
        run_worlds_job(&sup, cmd, &msg_tx, &ctx);
    });
}

/// Body of a worlds job. Reset re-verifies OFFLINE, snapshots the live
/// worlds first, and only then removes the folder. A fresh `Rows` follows
/// every success.
fn run_worlds_job(
    sup: &Arc<Supervisor>,
    cmd: WorldsCmd,
    tx: &mpsc::Sender<WorkerMsg>,
    ctx: &egui::Context,
) {
    let send = |ev: WorldsEvent| {
        let _ = tx.send(WorkerMsg::Worlds(ev));
        ctx.request_repaint();
    };
    let cfg = sup.config();
    let outcome = match cmd {
        WorldsCmd::Export { name, dest } => worlds::export_zip(&cfg.server_dir, &name, &dest)
            .map(|()| format!("Exported {name} to {}", dest.display())),
        WorldsCmd::Import(path) => {
            worlds::import_zip(&cfg.server_dir, &path).map(|name| format!("Imported {name}"))
        }
        WorldsCmd::Reset(name) => {
            // Re-verify: the state may have changed since the click.
            if sup.state() != ServerState::Offline {
                send(WorldsEvent::Failed(
                    "stop the server before resetting a world".into(),
                ));
                return;
            }
            // Safety net first: a reset only ever runs from a snapshot.
            match backups::snapshot_now(cfg) {
                Ok(s) => worlds::reset_world(&cfg.server_dir, &name)
                    .map(|()| format!("Reset {name} — snapshot {} kept", s.id)),
                Err(e) => Err(e),
            }
        }
        // Fast local work handled inline in `handle_focused`.
        WorldsCmd::List => return,
    };
    match outcome {
        Ok(note) => {
            send(WorldsEvent::Rows(worlds::world_info(&cfg.server_dir)));
            send(WorldsEvent::Done(note));
        }
        Err(e) => send(WorldsEvent::Failed(e.to_string())),
    }
}

/// Validate + spawn a versions job on the runtime. Refusals are reported as
/// `Failed`; every outcome travels back through `msg_tx`.
fn start_versions_job(
    runtime: &tokio::runtime::Runtime,
    reg: &Registry,
    sup: &Arc<Supervisor>,
    cmd: VersionsCmd,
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
    let mut installer_java: Option<PathBuf> = None;
    match &cmd {
        VersionsCmd::Stage { target, .. } => {
            if crate::installer::is_installer_engine(&target.project) {
                send(VersionsEvent::Failed(format!(
                    "{} installs run headless inside the server folder while OFFLINE — stop the server and choose Install",
                    crate::engines::label(&target.project)
                )));
                return;
            }
            let Some(t) = reg.jobs.try_acquire() else {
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
            if crate::installer::is_installer_engine(&target.project) {
                match resolve_installer_java(reg, sup, &target.project, &target.mc) {
                    Ok(path) => installer_java = Some(path),
                    Err(e) => {
                        send(VersionsEvent::Failed(e.to_string()));
                        return;
                    }
                }
            }
            let Some(t) = reg.jobs.try_acquire() else {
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
        _ => {}
    }

    let sup = Arc::clone(sup);
    let ctx = ctx.clone();
    let msg_tx = msg_tx.clone();
    runtime.spawn(async move {
        // Held for the whole task; dropping it frees the guard.
        let _ticket = ticket;
        run_versions_job(&sup, cmd, installer_java, &msg_tx, &ctx).await;
    });
}

/// Body of a versions job: API fetch or verified download + stage/install.
async fn run_versions_job(
    sup: &Arc<Supervisor>,
    cmd: VersionsCmd,
    installer_java: Option<PathBuf>,
    tx: &mpsc::Sender<WorkerMsg>,
    ctx: &egui::Context,
) {
    let send = |ev: VersionsEvent| {
        let _ = tx.send(WorkerMsg::Versions(ev));
        ctx.request_repaint();
    };
    let cfg = sup.config().clone();

    match cmd {
        VersionsCmd::FetchVersions => {
            let source = match EngineSource::new(&cfg.paper_project) {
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
            let source = match EngineSource::new(&cfg.paper_project) {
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
            let source = match EngineSource::new(&target.project) {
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
            let source = match EngineSource::new(&target.project) {
                Ok(s) => s,
                Err(e) => {
                    send(VersionsEvent::Failed(e.to_string()));
                    return;
                }
            };
            let outcome = if crate::installer::is_installer_engine(&target.project) {
                let java = match installer_java {
                    Some(path) => path,
                    None => {
                        send(VersionsEvent::Failed(
                            "Java runtime was not resolved for this installer".into(),
                        ));
                        return;
                    }
                };
                let mut last_phase: Option<crate::installer::InstallPhase> = None;
                let mut last: Option<Instant> = None;
                let tx_p = tx.clone();
                let ctx_p = ctx.clone();
                let mut phase_cb = move |phase: crate::installer::InstallPhase,
                                         downloaded: u64,
                                         total: Option<u64>| {
                    let changed = last_phase != Some(phase);
                    if changed || should_emit(last, Instant::now(), downloaded, total) {
                        last_phase = Some(phase);
                        last = Some(Instant::now());
                        let _ = tx_p.send(WorkerMsg::Versions(VersionsEvent::Phase {
                            phase,
                            downloaded,
                            total,
                        }));
                        ctx_p.request_repaint();
                    }
                };
                versions::install_engine(
                    &cfg,
                    &source,
                    &target,
                    acknowledge_world_change,
                    &java,
                    &mut phase_cb,
                )
                .await
            } else {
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
                versions::install_now(
                    &cfg,
                    &source,
                    &target,
                    acknowledge_world_change,
                    &mut progress,
                )
                .await
            };
            match outcome {
                Ok(installed) => {
                    send(VersionsEvent::Installed {
                        target: installed.target,
                        world_change: installed.world_change,
                        backup: installed.backup,
                    });
                    // The freshly installed build must show as CURRENT/CACHED
                    // immediately — no restart, no manual refresh.
                    if !crate::installer::is_installer_engine(&target.project) {
                        push_cache(tx, ctx, &cfg);
                    }
                }
                Err(e) => send(VersionsEvent::Failed(e.to_string())),
            }
        }

        // Handled inline in `handle` — they never reach the spawned job.
        VersionsCmd::RefreshTargets
        | VersionsCmd::CancelStaged
        | VersionsCmd::ScanCache
        | VersionsCmd::ScanJava
        | VersionsCmd::ScanTemurin
        | VersionsCmd::ImportJava { .. }
        | VersionsCmd::DeleteCached { .. }
        | VersionsCmd::DownloadJdk { .. }
        | VersionsCmd::CancelJdk
        | VersionsCmd::RemoveJdk { .. } => {}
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

    // -- Multi-server registry ---------------------------------------------

    use tempfile::TempDir;

    /// Registry with two managed entries and no live runtimes yet. Every path
    /// lives under the temp dir, so nothing touches real app data.
    fn registry(tmp: &TempDir) -> Registry {
        let config_dir = tmp.path().join("config");
        let ws = Workspace {
            name: "Default".to_string(),
            path: tmp.path().join("ws"),
        };
        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("alpha", "Alpha"));
        index.upsert(ServerEntry::managed("beta", "Beta"));

        let (focus_tx, focus_rx) = watch::channel(None);
        // A watch sender only stores values while a receiver is alive; the
        // real GUI holds one in `WorkerHandles`, so keep this one around.
        std::mem::forget(focus_rx);

        let mut base_cfg =
            Config::with_defaults(tmp.path().join("legacy"), "server.jar".to_string());
        // A hand-written flag only `supervisor.toml` could carry, so the test
        // can prove the legacy config (and not the defaults) is reused.
        base_cfg.java_args = vec![
            "-Xms1G".to_string(),
            "-Xmx3G".to_string(),
            "-Dlegacy.marker=1".to_string(),
        ];

        Registry {
            usage: WorkspaceUsage::default(),
            config_dir: config_dir.clone(),
            book: WorkspaceBook::fresh(&config_dir),
            ws,
            index,
            runtimes: HashMap::new(),
            focused: None,
            focus_tx,
            hub_mode: false,
            base_cfg,
            base_slug: "alpha".to_string(),
            jobs: Arc::new(JobGuard::default()),
            java: Arc::new(JavaState::default()),
            playit_claim: None,
        }
    }

    fn engine() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().expect("tokio runtime")
    }

    #[test]
    fn focusing_another_server_keeps_the_previous_runtime_alive() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();

        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let alpha = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        reg.focus("beta", &rt, &ctx, &tx).expect("focus beta");

        assert_eq!(reg.focused.as_deref(), Some("beta"));
        assert_eq!(
            reg.runtimes.len(),
            2,
            "returning to the hub must not drop a runtime"
        );
        let still = reg.runtimes.get("alpha").expect("alpha stays registered");
        assert!(
            Arc::ptr_eq(&alpha, &still.sup),
            "alpha kept its own supervisor"
        );
        assert!(
            reg.index.entry("beta").unwrap().last_active > 0,
            "visiting a dashboard records the visit"
        );
    }

    #[test]
    fn set_ram_clamps_persists_and_moves_the_live_override() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();

        let reply = handle(&rt, &mut reg, EngineCmd::SetRam { mb: 2048 }, &ctx, &tx);
        assert!(
            matches!(reply, Some(WorkerMsg::Error(_))),
            "no server focused → a refusal, not a crash"
        );

        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let sup = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        assert_eq!(sup.ram_mb(), Some(2048), "the entry's pick applies at boot");

        let reply = handle(&rt, &mut reg, EngineCmd::SetRam { mb: 99_999 }, &ctx, &tx);
        assert!(
            matches!(reply, Some(WorkerMsg::Info(_))),
            "a committed slider reports back through the status line"
        );
        assert_eq!(
            reg.index.entry("alpha").unwrap().ram_mb,
            4096,
            "clamped to the free-edition plan window"
        );
        assert_eq!(sup.ram_mb(), Some(4096), "the live override followed");
        assert_eq!(
            WorkspaceIndex::load(&reg.ws.path)
                .entry("alpha")
                .unwrap()
                .ram_mb,
            4096,
            "persisted in workspace.json"
        );
    }

    #[test]
    fn set_playit_domain_persists_and_reaches_the_live_supervisor() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();

        let reply = handle(
            &rt,
            &mut reg,
            EngineCmd::SetPlayitDomain {
                domain: Some("mine.joinmc.link".into()),
            },
            &ctx,
            &tx,
        );
        assert!(
            matches!(reply, Some(WorkerMsg::Error(_))),
            "no server focused → a refusal, not a crash"
        );

        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let sup = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        assert_eq!(sup.join_address(), "localhost:25565", "nothing set yet");

        let reply = handle(
            &rt,
            &mut reg,
            EngineCmd::SetPlayitDomain {
                domain: Some("mine.joinmc.link".into()),
            },
            &ctx,
            &tx,
        );
        assert!(
            matches!(reply, Some(WorkerMsg::Info(_))),
            "a saved override reports back through the status line"
        );
        assert_eq!(
            reg.index.entry("alpha").unwrap().playit_domain.as_deref(),
            Some("mine.joinmc.link"),
            "persisted in workspace.json"
        );
        assert_eq!(
            sup.join_address(),
            "mine.joinmc.link",
            "the live supervisor picked it up"
        );

        // A runtime built later (fresh visit / next boot) reads it back.
        reg.runtimes.clear();
        reg.focus("alpha", &rt, &ctx, &tx).expect("refocus alpha");
        let fresh = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        assert_eq!(fresh.join_address(), "mine.joinmc.link");

        // Clearing falls back to whatever the tunnel reports.
        let reply = handle(
            &rt,
            &mut reg,
            EngineCmd::SetPlayitDomain { domain: None },
            &ctx,
            &tx,
        );
        assert!(matches!(reply, Some(WorkerMsg::Info(_))));
        assert_eq!(reg.index.entry("alpha").unwrap().playit_domain, None);
        assert_eq!(fresh.join_address(), "localhost:25565");
    }

    #[test]
    fn a_resolved_tunnel_address_persists_and_never_replaces_a_saved_domain() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");

        // The agent publishes its public hostname mid-run.
        {
            let alpha = reg.runtimes.get("alpha").expect("runtime");
            let mut info = alpha.playit.lock().unwrap_or_else(|e| e.into_inner());
            info.observe("[playit] Tunnel running on alpha.joinmc.link:25565");
        }
        reg.persist_resolved_playit();
        assert_eq!(
            reg.index.entry("alpha").unwrap().playit_domain.as_deref(),
            Some("alpha.joinmc.link:25565"),
            "captured from the run"
        );
        assert_eq!(
            WorkspaceIndex::load(&reg.ws.path)
                .entry("alpha")
                .unwrap()
                .playit_domain
                .as_deref(),
            Some("alpha.joinmc.link:25565"),
            "persisted in workspace.json so OFFLINE keeps the address"
        );

        // A different endpoint on a later run never replaces the first one…
        {
            let alpha = reg.runtimes.get("alpha").expect("runtime");
            let mut info = alpha.playit.lock().unwrap_or_else(|e| e.into_inner());
            info.observe("[playit] Tunnel running on other.joinmc.link:25565");
        }
        reg.persist_resolved_playit();
        assert_eq!(
            reg.index.entry("alpha").unwrap().playit_domain.as_deref(),
            Some("alpha.joinmc.link:25565"),
            "first write wins"
        );

        // …and neither does a hostname the operator saves by hand.
        let _ = handle(
            &rt,
            &mut reg,
            EngineCmd::SetPlayitDomain {
                domain: Some("mine.joinmc.link".into()),
            },
            &ctx,
            &tx,
        );
        reg.persist_resolved_playit();
        assert_eq!(
            reg.index.entry("alpha").unwrap().playit_domain.as_deref(),
            Some("mine.joinmc.link"),
            "the operator's domain is never overwritten"
        );

        // A runtime-less entry (never visited) is left alone.
        reg.persist_resolved_playit();
        assert_eq!(reg.index.entry("beta").unwrap().playit_domain, None);
    }

    #[test]
    fn resolved_hostname_upgrades_a_saved_raw_ip_and_the_supervisors_join_address() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.index.entry_mut("alpha").unwrap().playit_domain = Some("144.185.221.217:25565".into());
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let sup = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        assert_eq!(sup.join_address(), "144.185.221.217:25565");

        {
            let alpha = reg.runtimes.get("alpha").expect("runtime");
            let mut info = alpha.playit.lock().unwrap_or_else(|e| e.into_inner());
            assert!(info.set_resolved_address("mcgraw-peru.tun.ply.gg"));
        }
        reg.persist_resolved_playit();

        assert_eq!(
            reg.index.entry("alpha").unwrap().playit_domain.as_deref(),
            Some("mcgraw-peru.tun.ply.gg"),
            "the saved raw-IP fallback is upgraded in workspace.json"
        );
        assert_eq!(
            sup.join_address(),
            "mcgraw-peru.tun.ply.gg",
            "the live supervisor announces the real hostname"
        );
    }

    #[test]
    fn the_legacy_entry_takes_its_heap_from_hand_written_flags() {
        let tmp = TempDir::new().unwrap();
        let reg = registry(&tmp);

        // base_cfg carries `-Xmx3G` in the fixture: the slider starts at 3 GB
        // instead of silently dropping the hand-written heap to the default.
        assert_eq!(legacy_entry(&reg.index, &reg.base_cfg).ram_mb, 3072);

        let mut cfg = reg.base_cfg.clone();
        cfg.java_args = vec!["-Dlegacy.marker=1".to_string()];
        assert_eq!(
            legacy_entry(&reg.index, &cfg).ram_mb,
            workspace::default_ram_mb(),
            "no -Xmx flag → the plan default"
        );
    }

    #[test]
    fn snapshot_lists_unvisited_servers_as_offline() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");

        let snap = reg.snapshot().statuses;
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].slug, "alpha");
        assert_eq!(snap[0].kind, ServerKind::Managed);
        assert_eq!(snap[1].slug, "beta");
        assert_eq!(snap[1].state, ServerState::Offline);
        assert_eq!(snap[1].players, 0);
        assert!(!snap[1].playit.configured);
    }

    #[test]
    fn snapshot_reports_live_state_and_players() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");

        let sup = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        sup.force_state_for_test(ServerState::Online);
        sup.force_players_for_test(&["Alex", "Steve"]);

        let snap = reg.snapshot().statuses;
        assert_eq!(snap[0].state, ServerState::Online);
        assert_eq!(snap[0].players, 2);
    }

    #[test]
    fn hub_counts_tally_states_and_kinds() {
        let status = |slug: &str, kind: ServerKind, state: ServerState| ServerStatus {
            slug: slug.to_string(),
            name: slug.to_string(),
            kind,
            state,
            players: 0,
            playit: PlayitInfo::default(),
        };
        let statuses = vec![
            status("a", ServerKind::Managed, ServerState::Online),
            status("b", ServerKind::Linked, ServerState::Offline),
            status("c", ServerKind::Linked, ServerState::Starting),
        ];

        assert_eq!(
            HubCounts::of(&statuses),
            HubCounts {
                servers: 3,
                online: 2,
                managed: 1,
                linked: 2,
            }
        );
    }

    #[test]
    fn focus_refuses_an_unknown_slug() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();

        let err = reg
            .focus("ghost", &rt, &ctx, &tx)
            .expect_err("unknown slug must be refused");
        assert!(err.to_string().contains("ghost"), "{err}");
        assert!(reg.runtimes.is_empty(), "no runtime for an unknown slug");
        assert!(reg.focused.is_none());
    }

    #[test]
    fn runtime_config_keeps_the_legacy_server_flags() {
        let tmp = TempDir::new().unwrap();
        let reg = registry(&tmp);

        let alpha = reg.index.entry("alpha").expect("alpha").clone();
        let cfg = reg.runtime_config(&alpha);
        assert_eq!(cfg.java_args, vec!["-Xms1G", "-Xmx3G", "-Dlegacy.marker=1"]);
        assert_eq!(cfg.server_dir, reg.ws.server_path(&alpha));
        assert_eq!(
            cfg.workspace_root.as_deref(),
            Some(reg.ws.path.as_path()),
            "workspace paths replace the legacy cache/updates dirs"
        );
        assert_eq!(cfg.updates_dir, reg.ws.state_dir("alpha"));

        let beta = reg.index.entry("beta").expect("beta").clone();
        let cfg = reg.runtime_config(&beta);
        assert_eq!(cfg.workspace_slug.as_deref(), Some("beta"));
        assert_eq!(cfg.server_dir, reg.ws.server_dir("beta"));
        assert!(
            !cfg.java_args.iter().any(|a| a == "-Dlegacy.marker=1"),
            "only the GUI's own server inherits supervisor.toml"
        );
    }

    #[test]
    fn switch_workspace_clears_runtimes() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        reg.book.workspaces.push(Workspace {
            name: "Second".to_string(),
            path: tmp.path().join("ws2"),
        });
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        assert_eq!(reg.runtimes.len(), 1);

        let name = reg.switch_workspace("Second").expect("switch");
        assert_eq!(name, "Second");
        assert_eq!(reg.book.active, "Second");
        assert!(reg.runtimes.is_empty());
        assert!(reg.focused.is_none());
        assert_eq!(reg.index.servers.len(), 0, "the new workspace starts empty");
    }

    #[test]
    fn switching_workspaces_keeps_nested_workspaces_isolated() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let default_root = reg.ws.path.clone();
        reg.book.workspaces[0].path = default_root.clone();
        let other_ws = Workspace {
            name: "Other".to_string(),
            path: default_root.join("other"),
        };
        reg.book.workspaces.push(other_ws.clone());

        // Other owns a server in its nested root.
        let other_server = other_ws.server_dir("other-srv");
        std::fs::create_dir_all(&other_server).unwrap();
        other_ws.ensure_layout().unwrap();
        let mut other_index = WorkspaceIndex::default();
        other_index.upsert(ServerEntry::managed("other-srv", "Other Server"));
        other_index.save(&other_ws.path).unwrap();

        // Default's workspace.json has its own server plus a leaked link into
        // Other's folder (what the old auto-link/adoption bug produced).
        let mut default_index = WorkspaceIndex::default();
        default_index.upsert(ServerEntry::managed("alpha", "Alpha"));
        default_index.upsert(ServerEntry::linked(
            "leaked",
            "Other Server",
            other_server.clone(),
        ));
        default_index.save(&default_root).unwrap();
        reg.index = default_index;
        // The GUI's remembered server points into Other's folder.
        reg.base_cfg.server_dir = other_server.clone();
        reg.base_slug = "leaked".to_string();

        reg.switch_workspace("Other").expect("switch to Other");
        assert_eq!(reg.index.servers.len(), 1);
        assert_eq!(reg.index.servers[0].slug, "other-srv");

        reg.switch_workspace("Default")
            .expect("switch back to Default");
        assert_eq!(
            reg.index.servers.len(),
            1,
            "Other's server must not leak into Default: {:?}",
            reg.index.servers
        );
        assert_eq!(reg.index.servers[0].slug, "alpha");
        let persisted = WorkspaceIndex::load(&default_root);
        assert_eq!(
            persisted
                .servers
                .iter()
                .map(|e| e.slug.as_str())
                .collect::<Vec<_>>(),
            ["alpha"],
            "pruning is written back to Default's workspace.json"
        );
        assert!(
            reg.base_slug.is_empty(),
            "the remembered legacy server must not carry across workspaces"
        );
    }

    #[test]
    fn opening_default_does_not_adopt_or_keep_another_workspaces_server() {
        let tmp = TempDir::new().unwrap();
        let config_dir = tmp.path().join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        let mut book = WorkspaceBook::fresh(&config_dir);
        let default_root = workspace::default_root(&config_dir);
        let other_ws = book
            .add("Other", &default_root.join("other"))
            .expect("add Other");
        book.save(&config_dir).unwrap();

        let other_server = other_ws.server_dir("other-srv");
        std::fs::create_dir_all(&other_server).unwrap();
        std::fs::write(
            other_server.join("server.properties"),
            "server-port=25570\n",
        )
        .unwrap();
        // A leaked linked entry left in Default's workspace.json.
        let mut default_index = WorkspaceIndex::default();
        default_index.upsert(ServerEntry::linked(
            "leaked",
            "Other Server",
            other_server.clone(),
        ));
        default_index.save(&default_root).unwrap();

        // Legacy app settings still remember Other's server folder.
        let file = crate::config::settings_path(&config_dir);
        crate::config::save_settings(
            &file,
            &crate::config::AppSettings {
                server_dir: other_server.clone(),
                jar_name: "server.jar".to_string(),
                validated_at: String::new(),
                java_override: None,
                versions_rail_width: None,
                sidebar_width: None,
            },
        )
        .expect("seed app_settings");
        let mut cfg = Config::with_defaults(other_server.clone(), "server.jar".to_string());
        cfg.config_dir = config_dir.clone();

        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        let (focus_tx, _focus_rx) = watch::channel(None);
        let reg = Registry::open(&cfg, &rt, &ctx, &tx, focus_tx);

        assert!(
            reg.index.servers.is_empty(),
            "Default must neither keep nor adopt Other's server: {:?}",
            reg.index.servers
        );
        assert!(reg.base_slug.is_empty(), "no foreign server is focused");
        assert!(
            WorkspaceIndex::load(&default_root).servers.is_empty(),
            "the leaked entry is pruned from disk"
        );
    }

    #[test]
    fn switch_workspace_is_refused_while_a_server_runs() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        reg.book.workspaces.push(Workspace {
            name: "Second".to_string(),
            path: tmp.path().join("ws2"),
        });
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let sup = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        sup.force_state_for_test(ServerState::Online);

        let err = reg
            .switch_workspace("Second")
            .expect_err("a live server pins the workspace");
        assert!(err.to_string().contains("stop"), "{err}");
        assert_eq!(reg.book.active, "Default");
        assert_eq!(reg.runtimes.len(), 1);
    }

    #[test]
    fn creating_a_workspace_lays_it_out_and_switches_into_it() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);

        let (note, switched) = reg.create_workspace("My SMP!").expect("create");
        assert!(switched, "nothing was running, so it switches");
        assert!(note.contains("My SMP!"), "{note}");
        assert_eq!(reg.book.active, "My SMP!");
        assert_eq!(reg.ws.name, "My SMP!");
        assert!(
            reg.ws.path.ends_with("my-smp"),
            "the folder is slugified under the workspace root, got {}",
            reg.ws.path.display()
        );
        assert!(reg.ws.servers_dir().is_dir(), "layout created eagerly");
        assert!(reg.index.servers.is_empty(), "a new workspace starts empty");

        // Both the switch and the new entry survive to disk.
        let reloaded = WorkspaceBook::load(&reg.config_dir);
        assert_eq!(reloaded.active, "My SMP!");
        assert_eq!(reloaded.workspaces.len(), 2);
    }

    #[test]
    fn creating_a_duplicate_workspace_is_refused() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        reg.create_workspace("Second").expect("first");

        let err = reg
            .create_workspace("second")
            .expect_err("names collide case-insensitively");
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(reg.book.workspaces.len(), 2, "nothing was pushed");
        assert_eq!(reg.book.active, "Second");
    }

    #[test]
    fn a_live_server_defers_the_switch_but_the_workspace_still_appears() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let sup = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        sup.force_state_for_test(ServerState::Online);

        let (note, switched) = reg.create_workspace("Second").expect("create");
        assert!(!switched, "a running child pins the active workspace");
        assert!(note.contains("stop"), "{note}");
        assert_eq!(reg.book.active, "Default");
        assert!(reg.book.workspaces.iter().any(|w| w.name == "Second"));
        assert_eq!(reg.runtimes.len(), 1, "the live runtime is untouched");
    }

    fn seed_legacy_settings(reg: &Registry, server_dir: &Path) {
        let file = crate::config::settings_path(&reg.config_dir);
        crate::config::save_settings(
            &file,
            &crate::config::AppSettings {
                server_dir: server_dir.to_path_buf(),
                jar_name: "server.jar".to_string(),
                validated_at: String::new(),
                java_override: None,
                versions_rail_width: None,
                sidebar_width: None,
            },
        )
        .expect("seed app_settings");
    }

    #[test]
    fn removing_workspace_keeps_files_and_clears_settings() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let old_path = reg.ws.path.clone();
        let server_dir = old_path.join("servers").join("alpha");
        std::fs::create_dir_all(&server_dir).unwrap();
        std::fs::write(server_dir.join("server.jar"), b"jar").unwrap();
        reg.base_cfg.server_dir = server_dir.clone();
        reg.base_slug = "alpha".to_string();
        seed_legacy_settings(&reg, &server_dir);

        let note = reg
            .remove_workspace(&old_path, false)
            .expect("keep-files removal");
        assert!(note.contains("Removed workspace 'Default'"), "{note}");
        assert!(note.contains("files kept at"), "{note}");
        assert!(old_path.is_dir(), "keep-files removal leaves the folder");
        assert!(
            server_dir.join("server.jar").is_file(),
            "servers stay intact"
        );

        // No workspaces remain: a fresh, auto-link-done Default replaces it
        // so the removed root can never be re-linked on restart.
        assert!(reg.book.auto_link_done);
        assert_eq!(reg.book.active, "Default");
        assert_eq!(reg.book.workspaces.len(), 1);
        assert_ne!(reg.ws.path, old_path);
        assert!(reg.ws.path.starts_with(&reg.config_dir));
        assert!(reg.index.servers.is_empty(), "old server list is gone");
        assert_eq!(reg.usage.server_count, 0);
        assert!(reg.runtimes.is_empty());
        assert!(reg.focused.is_none());
        assert!(reg.base_cfg.server_dir.as_os_str().is_empty());
        assert!(reg.base_slug.is_empty());

        let file = crate::config::settings_path(&reg.config_dir);
        let saved = crate::config::load_settings(&file).expect("app_settings still written");
        assert!(
            saved.server_dir.as_os_str().is_empty(),
            "legacy server_dir is cleared"
        );
        let reloaded = WorkspaceBook::load(&reg.config_dir);
        assert!(reloaded.auto_link_done);
        assert_eq!(reloaded.workspaces.len(), 1);
        assert_ne!(reloaded.workspaces[0].path, old_path);

        let mut book = reloaded;
        let mut index = WorkspaceIndex::load(&book.workspaces[0].path);
        assert!(
            !workspace::auto_link_once(&reg.config_dir, &mut book, &mut index),
            "cleared app_settings cannot auto-link the removed servers back"
        );
        assert!(index.servers.is_empty());
    }

    #[test]
    fn deleting_workspace_removes_folder_and_entries_permanently() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let removed_path = reg.ws.path.clone();
        let server_dir = removed_path.join("servers").join("alpha");
        std::fs::create_dir_all(&server_dir).unwrap();
        std::fs::write(server_dir.join("server.jar"), b"jar").unwrap();
        let second_path = tmp.path().join("ws2");
        reg.book.workspaces.push(Workspace {
            name: "Second".to_string(),
            path: second_path.clone(),
        });
        reg.base_cfg.server_dir = server_dir.clone();
        reg.base_slug = "alpha".to_string();
        seed_legacy_settings(&reg, &server_dir);

        let note = reg
            .remove_workspace(&removed_path, true)
            .expect("permanent delete");
        assert!(note.contains("Deleted workspace 'Default'"), "{note}");
        assert!(note.contains("2 servers"), "{note}");
        assert!(!removed_path.exists(), "the workspace root is deleted");
        assert_eq!(reg.book.active, "Second");
        assert_eq!(reg.book.workspaces.len(), 1);
        assert_eq!(reg.ws.name, "Second");
        assert_eq!(reg.ws.path, second_path);
        assert!(
            second_path.is_dir(),
            "remaining workspace layout is ensured"
        );
        assert!(reg.index.servers.is_empty());
        assert!(reg.base_cfg.server_dir.as_os_str().is_empty());
        assert!(reg.base_slug.is_empty());

        let reloaded = WorkspaceBook::load(&reg.config_dir);
        assert_eq!(reloaded.active, "Second");
        assert_eq!(reloaded.workspaces.len(), 1);
        assert!(
            reloaded
                .workspaces
                .iter()
                .all(|w| w.name != "Default" && w.path != removed_path),
            "the deleted workspace does not reappear from workspaces.toml"
        );
        let file = crate::config::settings_path(&reg.config_dir);
        let saved = crate::config::load_settings(&file).unwrap();
        assert!(saved.server_dir.as_os_str().is_empty());
    }

    #[test]
    fn removing_workspace_is_refused_while_a_server_runs() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let old_path = reg.ws.path.clone();
        std::fs::create_dir_all(&old_path).unwrap();
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let sup = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        sup.force_state_for_test(ServerState::Online);

        for delete_files in [false, true] {
            let err = reg
                .remove_workspace(&old_path, delete_files)
                .expect_err("a running server pins the workspace");
            assert!(err.to_string().contains("stop"), "{err}");
            assert!(old_path.is_dir(), "nothing was deleted");
            assert!(reg.book.workspaces.iter().any(|w| w.name == "Default"));
            assert_eq!(reg.index.servers.len(), 2);
        }
    }

    #[test]
    fn removing_workspace_refuses_a_mismatched_path() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let old_path = reg.ws.path.clone();
        std::fs::create_dir_all(&old_path).unwrap();
        let other = tmp.path().join("other");

        let err = reg
            .remove_workspace(&other, true)
            .expect_err("only the active workspace can be removed");
        assert!(err.to_string().contains("changed"), "{err}");
        assert!(
            old_path.is_dir(),
            "the active workspace folder is untouched"
        );
        assert!(reg.book.workspaces.iter().any(|w| w.name == "Default"));
    }

    #[test]
    fn deleting_workspace_refuses_config_or_parent_roots() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        std::fs::create_dir_all(&reg.config_dir).unwrap();
        let config_dir = reg.config_dir.clone();
        let parent = tmp.path().to_path_buf();

        for dangerous in [config_dir, parent] {
            reg.ws.path = dangerous.clone();
            let err = reg
                .remove_workspace(&dangerous, true)
                .expect_err("config folder and its ancestors are refused");
            let msg = err.to_string();
            assert!(msg.contains("refus") || msg.contains("config"), "{msg}");
            assert!(dangerous.is_dir(), "dangerous target is left intact");
            assert!(
                reg.book.workspaces.iter().any(|w| w.name == "Default"),
                "the workspace entry stays when the guard refuses"
            );
        }
    }

    #[test]
    fn deleting_an_unknown_slug_is_refused() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);

        let err = reg
            .delete_server("ghost", true)
            .expect_err("unknown slug must be refused");
        assert!(err.to_string().contains("ghost"), "{err}");
        assert_eq!(reg.index.servers.len(), 2, "nothing was removed");
    }

    #[test]
    fn deleting_a_running_server_is_refused() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let sup = Arc::clone(&reg.runtimes.get("alpha").expect("runtime").sup);
        sup.force_state_for_test(ServerState::Online);

        let err = reg
            .delete_server("alpha", true)
            .expect_err("a live server cannot be deleted");
        assert!(err.to_string().contains("stop"), "{err}");
        assert_eq!(reg.index.servers.len(), 2);
    }

    #[test]
    fn purge_removes_the_managed_folder_and_the_entry() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let dir = reg.ws.server_dir("alpha");
        std::fs::create_dir_all(&dir).expect("server dir");
        std::fs::write(dir.join("server.jar"), b"jar").expect("jar");

        let note = reg.delete_server("alpha", true).expect("purge");
        assert!(note.starts_with("Deleted"), "{note}");
        assert!(reg.index.entry("alpha").is_none(), "entry gone");
        assert!(!dir.exists(), "the managed folder must be gone with it");
        assert_eq!(reg.index.servers.len(), 1, "beta is untouched");
    }

    #[test]
    fn deleting_the_remembered_server_forgets_app_settings() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let dir = reg.ws.server_dir("alpha");
        std::fs::create_dir_all(&dir).expect("server dir");
        reg.base_cfg.server_dir = dir.clone();
        reg.base_slug = "alpha".to_string();
        let file = crate::config::settings_path(&reg.config_dir);
        crate::config::save_settings(
            &file,
            &crate::config::AppSettings {
                server_dir: dir.clone(),
                jar_name: "server.jar".to_string(),
                validated_at: String::new(),
                java_override: None,
                versions_rail_width: None,
                sidebar_width: None,
            },
        )
        .expect("seed app_settings");

        reg.delete_server("alpha", true).expect("purge");

        assert!(reg.base_cfg.server_dir.as_os_str().is_empty());
        assert!(reg.base_slug.is_empty());
        let saved = crate::config::load_settings(&file).expect("app_settings still written");
        assert!(
            saved.server_dir.as_os_str().is_empty(),
            "remembered server_dir must be cleared, got {:?}",
            saved.server_dir
        );
    }

    #[test]
    fn reopening_never_resurrects_a_missing_server() {
        let tmp = TempDir::new().unwrap();
        let missing = tmp.path().join("deleted-server");
        let mut cfg = Config::with_defaults(missing.clone(), "server.jar".to_string());
        cfg.config_dir = tmp.path().join("config");
        assert!(!missing.exists());

        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        let (focus_tx, _focus_rx) = watch::channel(None);
        let reg = Registry::open(&cfg, &rt, &ctx, &tx, focus_tx);

        assert!(reg.base_slug.is_empty(), "no ghost server focused");
        assert!(
            reg.index.servers.is_empty(),
            "a missing legacy folder must not be re-adopted: {:?}",
            reg.index.servers
        );
    }

    #[test]
    fn unlinking_keeps_the_files_and_skips_a_linked_folder() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        // A linked entry pointing at a folder outside the workspace: even a
        // `purge` must leave it alone.
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).expect("outside dir");
        std::fs::write(outside.join("server.jar"), b"jar").expect("jar");
        reg.index
            .upsert(ServerEntry::linked("linked", "Linked", outside.clone()));

        let note = reg.delete_server("linked", true).expect("unlink");
        assert!(note.starts_with("Unlinked"), "{note}");
        assert!(outside.join("server.jar").exists(), "files stay");
        assert!(reg.index.entry("linked").is_none());
    }

    #[test]
    fn a_purge_releases_the_runtime_so_the_folder_can_go() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        let rt = engine();
        let ctx = egui::Context::default();
        let (tx, _rx) = mpsc::channel();
        reg.focus("alpha", &rt, &ctx, &tx).expect("focus alpha");
        let dir = reg.ws.server_dir("alpha");
        std::fs::create_dir_all(&dir).expect("server dir");
        assert_eq!(reg.runtimes.len(), 1);
        assert_eq!(reg.focused.as_deref(), Some("alpha"));

        reg.delete_server("alpha", true).expect("purge");

        assert!(reg.runtimes.is_empty(), "runtime dropped with the entry");
        assert!(reg.focused.is_none(), "focus cleared");
        assert!(!dir.exists());
    }

    #[test]
    fn usage_is_cached_until_the_structure_changes() {
        let tmp = TempDir::new().unwrap();
        let mut reg = registry(&tmp);
        reg.refresh_usage();
        assert_eq!(reg.usage.server_count, 2);

        // Simulate a stale cache: the snapshot must serve it verbatim
        // instead of walking the tree again.
        reg.usage.used_bytes = 42;
        assert_eq!(reg.snapshot().usage.used_bytes, 42, "cached value wins");

        reg.delete_server("beta", true).expect("delete beta");
        assert_eq!(
            reg.usage.server_count, 1,
            "a structural change recomputes the cache"
        );
    }

    #[test]
    fn installer_java_picks_exact_major_then_override_and_reports_missing() {
        let runtimes = vec![
            java::Runtime {
                java_exe: PathBuf::from("j17"),
                major: 17,
            },
            java::Runtime {
                java_exe: PathBuf::from("j21"),
                major: 21,
            },
        ];
        assert_eq!(
            pick_installer_java(None, &runtimes, "neoforge", "1.21.11").unwrap(),
            PathBuf::from("j21")
        );
        assert_eq!(
            pick_installer_java(Some(17), &runtimes, "neoforge", "1.21.11").unwrap(),
            PathBuf::from("j17")
        );
        let err = pick_installer_java(None, &runtimes, "neoforge", "26.1")
            .unwrap_err()
            .to_string();
        assert!(err.contains("Java 25"), "{err}");
    }
}
