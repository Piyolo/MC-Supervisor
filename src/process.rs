//! Process lifecycle, state machine, live console streaming and telemetry.
//!
//! The supervisor owns the server child process: it spawns it with piped
//! stdin/stdout/stderr, streams output over a broadcast channel, parses key
//! events (ready / join / leave / drain marker), samples CPU+RAM via sysinfo,
//! and drives the OFFLINE → STARTING → ONLINE → PAUSED/DRAINING state machine.
//!
//! Everything server-specific (messages, drain command, marker) comes from
//! `Config` — this module contains zero server branding or hardcoded hooks.

use crate::ansi;
use crate::config::Config;
use crate::server_files;
use crate::updater;

use anyhow::{bail, Context, Result};
use std::collections::BTreeSet;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use std::process::Stdio;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{broadcast, watch, Mutex};

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerState {
    Offline,
    Starting,
    Online,
    Paused,
    Draining,
}

impl ServerState {
    pub fn as_str(self) -> &'static str {
        match self {
            ServerState::Offline => "OFFLINE",
            ServerState::Starting => "STARTING",
            ServerState::Online => "ONLINE",
            ServerState::Paused => "PAUSED",
            ServerState::Draining => "DRAINING",
        }
    }
}

impl fmt::Display for ServerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One line of server console output (stdout or stderr).
#[derive(Debug, Clone)]
pub struct LogLine {
    pub from_stderr: bool,
    pub text: String,
}

/// Latest sampled resource usage of the server process.
///
/// The dashboard's status strip reads every field from this one watch
/// value, so the sampler fills `pid`/`uptime_secs`/`players` alongside the
/// CPU/memory sample (same `inner` lock — no extra channels).
#[derive(Debug, Clone, Default)]
pub struct Telemetry {
    pub cpu_percent: f32,
    pub mem_bytes: u64,
    pub total_mem_bytes: u64,
    /// OS pid of the server process; `None` while offline.
    pub pid: Option<u32>,
    /// Seconds since the process started; `None` while offline.
    pub uptime_secs: Option<u64>,
    /// Online player names, sorted (empty while offline).
    pub players: Vec<String>,
}

struct Inner {
    stdin: Option<tokio::process::ChildStdin>,
    pid: Option<u32>,
    started_at: Option<Instant>,
    players: BTreeSet<String>,
    /// Tunnel agent (playit) child, tied to this server run. Started after
    /// Java and killed by the reaper when Java exits (stop, restart, crash).
    playit: Option<tokio::process::Child>,
}

impl Inner {
    fn new() -> Self {
        Inner {
            stdin: None,
            pid: None,
            started_at: None,
            players: BTreeSet::new(),
            playit: None,
        }
    }

    /// Snapshot the process bookkeeping into a [`Telemetry`]. Callers hold
    /// the `inner` lock; an offline `Inner` (no pid/started_at/players)
    /// yields `None`/empty fields, and the `BTreeSet` iteration order keeps
    /// the player list sorted.
    fn snapshot_telemetry(
        &self,
        cpu_percent: f32,
        mem_bytes: u64,
        total_mem_bytes: u64,
    ) -> Telemetry {
        Telemetry {
            cpu_percent,
            mem_bytes,
            total_mem_bytes,
            pid: self.pid,
            uptime_secs: self.started_at.map(|t| t.elapsed().as_secs()),
            players: self.players.iter().cloned().collect(),
        }
    }
}

/// What the Join Address announcement knows for one server run. Kept apart
/// from [`PlayitInfo`]-style GUI state because the *console line itself* is
/// emitted here, where the log channel lives.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct JoinState {
    /// Operator override from `workspace.json` (`playit_domain`).
    domain: Option<String>,
    /// Domain-shaped tunnel hostname published by the agent.
    host: Option<String>,
    /// Raw `ip:port` connect endpoint published by the agent.
    connect: Option<String>,
    /// Address carried by the last `[SUPERVISOR]` announcement (None → the
    /// server has not come up yet this run).
    announced: Option<String>,
}

pub struct Supervisor {
    cfg: Config,
    state_tx: watch::Sender<ServerState>,
    /// GUI-resolved Java binary for the next start (None → `cfg.java_bin`,
    /// which is exactly what the CLI uses). Written by the worker before a
    /// lifecycle Start, read once in `start()`.
    java_launch: std::sync::RwLock<Option<PathBuf>>,
    /// GUI-chosen heap (MB) for the next start (None → `cfg.java_args`
    /// unchanged, which is exactly what the CLI uses). Written by the worker
    /// before a lifecycle Start, read once in `start()`.
    ram_mb: std::sync::RwLock<Option<u64>>,
    /// Join Address bookkeeping for the `[SUPERVISOR]` console announcement:
    /// the operator's custom hostname, the best endpoint folded from
    /// `[playit]` lines, and the address the last announcement carried.
    join: std::sync::RwLock<JoinState>,
    /// A watch `Sender` only persists/notifies while a receiver exists.
    /// We hold one alive for the process lifetime so `send()` always works
    /// (state transitions + `changed()` waiters), rather than failing because
    /// every receiver was dropped at construction.
    _state_rx: watch::Receiver<ServerState>,
    log_tx: broadcast::Sender<LogLine>,
    telemetry_tx: watch::Sender<Telemetry>,
    _telemetry_rx: watch::Receiver<Telemetry>,
    marker_tx: watch::Sender<bool>,
    _marker_rx: watch::Receiver<bool>,
    inner: Mutex<Inner>,
}

// ---------------------------------------------------------------------------
// Construction / accessors
// ---------------------------------------------------------------------------

impl Supervisor {
    pub fn new(cfg: Config) -> Arc<Self> {
        // Keep one receiver alive per watch channel so `Sender::send()` always
        // has a live listener to store the new value against (see struct docs).
        let (state_tx, state_rx) = watch::channel(ServerState::Offline);
        let (log_tx, _) = broadcast::channel(1024);
        let (telemetry_tx, telemetry_rx) = watch::channel(Telemetry::default());
        let (marker_tx, marker_rx) = watch::channel(false);
        Arc::new(Supervisor {
            cfg,
            state_tx,
            java_launch: std::sync::RwLock::new(None),
            ram_mb: std::sync::RwLock::new(None),
            join: std::sync::RwLock::new(JoinState::default()),
            _state_rx: state_rx,
            log_tx,
            telemetry_tx,
            _telemetry_rx: telemetry_rx,
            marker_tx,
            _marker_rx: marker_rx,
            inner: Mutex::new(Inner::new()),
        })
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// The Java binary the next `start()` will use, if the GUI resolved one.
    pub fn java_launch(&self) -> Option<PathBuf> {
        self.java_launch.read().ok().and_then(|g| g.clone())
    }

    /// Set (or clear) the Java binary for the next start.
    pub fn set_java_launch(&self, p: Option<PathBuf>) {
        if let Ok(mut g) = self.java_launch.write() {
            *g = p;
        }
    }

    /// The heap size (MB) the next `start()` will use, if the GUI picked one.
    pub fn ram_mb(&self) -> Option<u64> {
        self.ram_mb.read().ok().and_then(|g| *g)
    }

    /// Set (or clear) the heap size (MB) for the next start.
    pub fn set_ram_mb(&self, mb: Option<u64>) {
        if let Ok(mut g) = self.ram_mb.write() {
            *g = mb;
        }
    }

    /// Set (or clear) the operator's custom Join Address hostname. A server
    /// that is already up re-announces when the address actually changed.
    pub fn set_join_domain(&self, domain: Option<String>) {
        let cleaned = domain
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty());
        self.join_state().domain = cleaned;
        if self.state() == ServerState::Online {
            self.announce_join_address();
        }
    }

    /// The write side of [`Supervisor::join`], poison-tolerant like the rest
    /// of the GUI's shared state.
    fn join_state(&self) -> std::sync::RwLockWriteGuard<'_, JoinState> {
        self.join.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Best-known Join Address: the operator's hostname, else the tunnel's
    /// domain-shaped host, else its raw connect endpoint, else the local
    /// endpoint the server is listening on.
    pub fn join_address(&self) -> String {
        {
            let st = self.join.read().unwrap_or_else(|e| e.into_inner());
            let resolved = st.host.as_deref().or(st.connect.as_deref());
            if let Some(addr) =
                crate::tunnel::preferred_join_address(st.domain.as_deref(), resolved)
            {
                return addr;
            }
        }
        let port = crate::server_files::port(&self.cfg.server_dir).unwrap_or(25565);
        format!("localhost:{port}")
    }

    /// Publish a public tunnel hostname resolved out-of-band (Playit API).
    /// Writes it through the same `[playit]` console path so the GUI, hub and
    /// Join Address announcement all pick it up.
    pub fn report_tunnel_address(&self, address: &str) {
        let address = address.trim();
        if address.is_empty() || crate::tunnel::is_api_playit_host(address) {
            return;
        }
        let line = format!("[playit] Tunnel address: {address}");
        let _ = self.log_tx.send(LogLine {
            from_stderr: false,
            text: line.clone(),
        });
        self.observe_join_line(crate::tunnel::playit_body(&line));
    }

    /// Fold one `[playit]` line into the Join Address bookkeeping. When the
    /// server is already ONLINE and the address improved (the tunnel usually
    /// resolves a beat after the jar finishes booting), announce it.
    fn observe_join_line(&self, body: &str) {
        let changed = {
            let mut st = self.join_state();
            let before = st.host.clone().or_else(|| st.connect.clone());
            if let Some(a) = crate::tunnel::extract_playit_address(body) {
                if crate::tunnel::is_tunnel_hostname(&a) {
                    st.host = Some(a);
                } else {
                    st.connect = Some(a);
                }
            }
            if let Some(c) = crate::tunnel::extract_connect_addr(body) {
                st.connect = Some(c);
            }
            before != st.host.clone().or_else(|| st.connect.clone())
        };
        if changed && self.state() == ServerState::Online {
            self.announce_join_address();
        }
    }

    /// Append the `[SUPERVISOR]` Join Address line to the shared console.
    /// Each distinct address is announced at most once per run, so the
    /// "refresh once when the tunnel resolves later" case emits exactly one
    /// extra line and a Pause/Resume never repeats it.
    fn announce_join_address(&self) {
        let address = self.join_address();
        {
            let mut st = self.join_state();
            if st.announced.as_deref() == Some(address.as_str()) {
                return;
            }
            st.announced = Some(address.clone());
        }
        let _ = self.log_tx.send(LogLine {
            from_stderr: false,
            text: format!(
                "[SUPERVISOR] Server ready — Join address: {address} \
                 (click the address bar above to copy)"
            ),
        });
    }

    pub fn state(&self) -> ServerState {
        *self.state_tx.borrow()
    }

    pub fn subscribe_logs(&self) -> broadcast::Receiver<LogLine> {
        self.log_tx.subscribe()
    }

    /// Fresh watch receiver for state transitions; a new subscriber always
    /// sees the current state (tokio watch guarantees it).
    pub fn state_watch(&self) -> watch::Receiver<ServerState> {
        self.state_tx.subscribe()
    }

    /// Fresh watch receiver for resource telemetry (current value visible
    /// immediately on subscribe).
    pub fn telemetry_watch(&self) -> watch::Receiver<Telemetry> {
        self.telemetry_tx.subscribe()
    }

    pub fn telemetry(&self) -> Telemetry {
        self.telemetry_tx.borrow().clone()
    }

    pub async fn players(&self) -> Vec<String> {
        self.inner.lock().await.players.iter().cloned().collect()
    }

    pub async fn is_running(&self) -> bool {
        self.inner.lock().await.pid.is_some()
    }

    /// Test hook: publish a state transition with no child process behind it,
    /// so registry/snapshot tests can exercise every state.
    #[cfg(test)]
    pub fn force_state_for_test(&self, next: ServerState) {
        let _ = self.state_tx.send(next);
    }

    /// Test hook: publish a telemetry sample with no child process behind it.
    #[cfg(test)]
    pub fn force_players_for_test(&self, players: &[&str]) {
        let mut telemetry = self.telemetry();
        telemetry.players = players.iter().map(|p| (*p).to_string()).collect();
        let _ = self.telemetry_tx.send(telemetry);
    }

    fn set_state(&self, next: ServerState) {
        let was_online = *self.state_tx.borrow() == ServerState::Online;
        // Reaching ONLINE means a jar actually ran: record which MC version
        // the world booted on (the base for the downgrade warning). Unknown
        // jar → nothing to record. Best-effort — never blocks the transition.
        if next == ServerState::Online {
            if let Some(v) = crate::versions::installed_version(&self.cfg) {
                let _ = crate::versions::write_last_boot(&self.cfg, &v.mc);
            }
        }
        let _ = self.state_tx.send(next);
        // Fresh boot into ONLINE: announce the Join Address with whatever is
        // known right now. A tunnel that resolves a beat later refreshes it
        // once from `observe_join_line`.
        if next == ServerState::Online && !was_online {
            self.announce_join_address();
        }
    }
}

// ---------------------------------------------------------------------------
// Line handling / event parsing
// ---------------------------------------------------------------------------

/// Extract the message payload after the log's `[timestamp ...]:` prefix.
fn payload_of(line: &str) -> &str {
    match line.find("]:") {
        Some(i) => line[i + 2..].trim(),
        None => line.trim(),
    }
}

fn is_valid_username(s: &str) -> bool {
    let len = s.chars().count();
    (3..=16).contains(&len) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Supervisor {
    async fn handle_line(self: &Arc<Self>, raw: &str, from_stderr: bool) {
        let line = ansi::strip_ansi(raw);
        if line.trim().is_empty() {
            return; // pure TUI control output (cursor redraws, blank lines)
        }
        let _ = self.log_tx.send(LogLine {
            from_stderr,
            text: line.clone(),
        });
        // The tunnel agent's lines carry the Join Address; fold them in from
        // either stream before the stdout-only parsing below.
        if crate::tunnel::is_playit(&line) {
            self.observe_join_line(crate::tunnel::playit_body(&line));
        }
        if from_stderr {
            return; // only stdout carries the structured game log
        }
        let line = line.as_str();

        // 1. Drain-ready marker (configured via supervisor.toml).
        let marker = &self.cfg.drain_ready_marker;
        if !marker.is_empty() && line.contains(marker.as_str()) {
            let _ = self.marker_tx.send(true);
        }

        // 2. Server ready: "Done (93.030s)! For help, type \"help\""
        if line.contains("Done (")
            && line.contains(")!")
            && *self.state_tx.borrow() == ServerState::Starting
        {
            self.set_state(ServerState::Online);
        }

        let payload = payload_of(line);

        // 3. Player join / leave tracking.
        if let Some(rest) = payload.strip_suffix(" joined the game") {
            let name = rest.trim();
            if is_valid_username(name) {
                let mut inner = self.inner.lock().await;
                inner.players.insert(name.to_string());
            }
        } else if let Some(rest) = payload.strip_suffix(" left the game") {
            let name = rest.trim();
            let mut inner = self.inner.lock().await;
            inner.players.remove(name);
        } else if let Some(idx) = payload.find(" lost connection") {
            let name = payload[..idx].trim();
            if is_valid_username(name) {
                let mut inner = self.inner.lock().await;
                inner.players.remove(name);
            }
        }
    }

    fn spawn_reader(
        self: &Arc<Self>,
        reader: impl tokio::io::AsyncRead + Unpin + Send + 'static,
        from_stderr: bool,
    ) {
        let sup = Arc::clone(self);
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                sup.handle_line(&line, from_stderr).await;
            }
        });
    }

    /// Start the tunnel agent (playit) when one is configured or auto-detected
    /// inside the server folder. Its output is tagged `[playit]` in the shared
    /// console. A missing/failing agent is logged, never fatal: the server
    /// must run even when the tunnel cannot.
    async fn spawn_playit(self: &Arc<Self>) {
        let Some(exe) = self.cfg.resolved_playit_command() else {
            return;
        };

        // The agent's default UI is a full-screen TUI: alternate buffer,
        // cursor-positioning escapes, no newlines per frame. That cannot be
        // rendered in a log view (one giant wrapped line of box art), so ask
        // for plain stdout logging. Same agent, same tunnel, readable lines.
        let mut args = self.cfg.playit_args.clone();
        if !args.iter().any(|a| a == "--stdout" || a == "-s") {
            args.insert(0, "--stdout".to_string());
        }

        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .current_dir(&self.cfg.server_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::cmd::hide_console_window(&mut cmd);

        match cmd.spawn() {
            Ok(mut child) => {
                if let Some(out) = child.stdout.take() {
                    self.spawn_playit_reader(out, false);
                }
                if let Some(err) = child.stderr.take() {
                    self.spawn_playit_reader(err, true);
                }
                let mut inner = self.inner.lock().await;
                // Java can exit while we are spawning the agent; never leave
                // an orphan tunnel behind.
                if inner.pid.is_none() {
                    drop(inner);
                    let _ = child.start_kill();
                    return;
                }
                inner.playit = Some(child);
                drop(inner);
                let _ = self.log_tx.send(LogLine {
                    from_stderr: false,
                    text: format!("[playit] agent started ({})", exe.display()),
                });
            }
            Err(e) => {
                let _ = self.log_tx.send(LogLine {
                    from_stderr: true,
                    text: format!(
                        "[playit] could not start '{}': {e} — the server keeps running without the tunnel",
                        exe.display()
                    ),
                });
            }
        }
    }

    fn spawn_playit_reader(
        self: &Arc<Self>,
        reader: impl tokio::io::AsyncRead + Unpin + Send + 'static,
        from_stderr: bool,
    ) {
        let sup = Arc::clone(self);
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(raw)) = lines.next_line().await {
                let line = ansi::strip_ansi(&raw);
                let line = line.trim();
                if line.is_empty() {
                    continue; // TUI cursor/redraw noise
                }
                let _ = sup.log_tx.send(LogLine {
                    from_stderr,
                    text: format!("[playit] {line}"),
                });
                sup.observe_join_line(line);
            }
        });
    }

    fn spawn_telemetry(self: &Arc<Self>, pid: u32) {
        let sup = Arc::clone(self);
        tokio::spawn(async move {
            let Ok(mut sys) = System::new() else {
                return;
            };
            let target = Pid::from_u32(pid);
            let mut ticker = tokio::time::interval(Duration::from_secs(2));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                // Refresh the system's memory too — otherwise total_memory()
                // stays 0 because only processes are refreshed below.
                sys.refresh_memory();
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[target]),
                    true,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );
                let (cpu, mem) = match sys.process(target) {
                    Some(p) => (p.cpu_usage(), p.memory()),
                    None => break, // process vanished
                };
                let total = sys.total_memory();
                {
                    // Same `inner` lock as the rest of the process
                    // bookkeeping: pid, uptime and the sorted player list
                    // ride along with the CPU/memory sample (ruling: extend
                    // Telemetry in place — no new channels).
                    let inner = sup.inner.lock().await;
                    if inner.pid != Some(pid) {
                        break; // supervisor stopped tracking this process
                    }
                    let _ = sup
                        .telemetry_tx
                        .send(inner.snapshot_telemetry(cpu, mem, total));
                }
            }
        });
    }

    /// Waits for the child to exit, then resets supervisor state to OFFLINE.
    fn spawn_reaper(self: &Arc<Self>, mut child: tokio::process::Child) {
        let sup = Arc::clone(self);
        tokio::spawn(async move {
            let outcome = child.wait().await;
            let playit = {
                let mut inner = sup.inner.lock().await;
                inner.stdin = None;
                inner.pid = None;
                inner.started_at = None;
                inner.players.clear();
                inner.playit.take()
            };
            // The server is gone, so the tunnel must go with it — whether
            // this was a clean stop, a restart, or a crash.
            if let Some(mut playit) = playit {
                let _ = playit.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(5), playit.wait()).await;
                let _ = sup.log_tx.send(LogLine {
                    from_stderr: false,
                    text: "[playit] agent stopped".to_string(),
                });
            }

            let _ = sup.telemetry_tx.send(Telemetry::default());
            let _ = sup.marker_tx.send(false);
            sup.set_state(ServerState::Offline);

            match outcome {
                Ok(status) => {
                    let _ = sup.log_tx.send(LogLine {
                        from_stderr: false,
                        text: format!("server process exited ({status})"),
                    });
                }
                Err(e) => {
                    let _ = sup.log_tx.send(LogLine {
                        from_stderr: true,
                        text: format!("failed to wait for server process: {e}"),
                    });
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Commands → stdin
// ---------------------------------------------------------------------------

impl Supervisor {
    /// Write one command line to the server console (strips a leading `/`).
    pub async fn send_command(&self, command: &str) -> Result<()> {
        let cmd = command.trim().trim_start_matches('/');
        if cmd.is_empty() {
            bail!("empty command");
        }
        let mut inner = self.inner.lock().await;
        let Some(stdin) = inner.stdin.as_mut() else {
            bail!("server is not running — start it first");
        };
        stdin
            .write_all(cmd.as_bytes())
            .await
            .context("failed to write to server stdin")?;
        stdin
            .write_all(b"\n")
            .await
            .context("failed to write newline to server stdin")?;
        stdin
            .flush()
            .await
            .context("failed to flush server stdin")?;
        Ok(())
    }

    async fn send_optional(&self, command: &str) {
        if let Err(e) = self.send_command(command).await {
            eprintln!("! {command}: {e}");
        }
    }
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

fn fmt_uptime(d: Duration) -> String {
    let total = d.as_secs();
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// Windows `ERROR_LOCK_VIOLATION`: `fs2` surfaces lock contention as a raw
/// OS error rather than `ErrorKind::WouldBlock`.
const WINDOWS_LOCK_VIOLATION: i32 = 33;

/// True when a lock error means "another holder" (as opposed to a real I/O
/// failure): `fs2` reports contention as `WouldBlock` or a raw
/// `ERROR_LOCK_VIOLATION` / `EAGAIN`.
pub(crate) fn lock_held_error(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock
        || e.raw_os_error() == Some(WINDOWS_LOCK_VIOLATION)
        || e.raw_os_error() == Some(11) // EAGAIN (Unix)
}

/// True when another process holds `<server_dir>/world/session.lock`.
///
/// The probe opens the file, tries an exclusive lock, and **drops the handle
/// before returning** — well before `start()` spawns Java — so the probe can
/// never be what locks the server out. A missing file (fresh world) or a file
/// we cannot open means "free": a probe error must never block a start.
fn world_lock_held(server_dir: &Path) -> bool {
    let path = server_dir.join("world").join("session.lock");
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
    else {
        return false;
    };
    let held = match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => {
            let _ = fs2::FileExt::unlock(&file);
            false
        }
        Err(e) => lock_held_error(&e),
    };
    drop(file);
    held
}

/// The JVM args for one start: a GUI-chosen heap replaces the configured
/// `-Xms`/`-Xmx` pair (every other flag survives); `None` keeps the args
/// byte-identical, which is what the CLI runs with.
fn effective_java_args(args: &[String], ram_mb: Option<u64>) -> Vec<String> {
    let Some(mb) = ram_mb else {
        return args.to_vec();
    };
    let mut out = Vec::with_capacity(args.len() + 2);
    out.push(format!("-Xms{mb}M"));
    out.push(format!("-Xmx{mb}M"));
    out.extend(
        args.iter()
            .filter(|a| !(a.starts_with("-Xms") || a.starts_with("-Xmx")))
            .cloned(),
    );
    out
}

impl Supervisor {
    /// Spawn the server process and wire up streaming + telemetry.
    pub async fn start(self: Arc<Self>) -> Result<()> {
        if self.inner.lock().await.pid.is_some() {
            bail!("server is already running");
        }
        self.cfg.validate()?;
        // Second layer (user safeguard): the world itself is locked while a
        // server is up, even if that server is not ours (stale CLI instance,
        // another supervisor). Probe and drop the handle before spawning.
        if world_lock_held(&self.cfg.server_dir) {
            bail!(
                "world/session.lock is held by another process — is this server already running?"
            );
        }

        // GUI-resolved JDK if one was picked for this start, else the
        // configured binary (byte-identical to the CLI path).
        let java_bin = self
            .java_launch
            .read()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| self.cfg.java_bin.clone().into());
        let launch = crate::installer::launch_target_for(
            &self.cfg.server_dir,
            &self.cfg.jar_name,
            &self.cfg.paper_project,
        )
        .with_context(|| {
            format!(
                "no launchable jar or generated loader launcher in {} (expected '{}')",
                self.cfg.server_dir.display(),
                self.cfg.jar_name
            )
        })?;
        let mut cmd = Command::new(&java_bin);
        let java_args = effective_java_args(&self.cfg.java_args, self.ram_mb());
        match &launch {
            crate::installer::LaunchTarget::Jar(jar) => {
                cmd.args(&java_args).arg("-jar").arg(jar).arg("--nogui");
            }
            crate::installer::LaunchTarget::Args(args) => {
                if let Some(mb) = self.ram_mb() {
                    crate::installer::sync_user_jvm_args(&self.cfg.server_dir, mb)
                        .context("failed to update user_jvm_args.txt")?;
                }
                let rel = args
                    .strip_prefix(&self.cfg.server_dir)
                    .unwrap_or(args);
                cmd.args(&java_args)
                    .arg(format!("@{}", rel.to_string_lossy()))
                    .arg("--nogui");
            }
        }
        cmd.current_dir(&self.cfg.server_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::cmd::hide_console_window(&mut cmd);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn '{}'", java_bin.display()))?;
        let pid = child.id();
        let stdin = child.stdin.take().context("missing stdin pipe")?;
        let stdout = child.stdout.take().context("missing stdout pipe")?;
        let stderr = child.stderr.take().context("missing stderr pipe")?;

        self.set_state(ServerState::Starting);
        let _ = self.marker_tx.send(false);
        let _ = self.telemetry_tx.send(Telemetry::default());

        {
            let mut inner = self.inner.lock().await;
            inner.stdin = Some(stdin);
            inner.pid = pid;
            inner.started_at = Some(Instant::now());
            inner.players.clear();
        }

        self.spawn_reader(stdout, false);
        self.spawn_reader(stderr, true);
        if let Some(pid) = pid {
            self.spawn_telemetry(pid);
        }
        self.spawn_reaper(child);
        // Tunnel agent rides the server lifecycle: start it after Java, kill
        // it in the reaper (so stop/restart/crash all clean it up).
        self.spawn_playit().await;

        let name = &self.cfg.server_name;
        let target = match &launch {
            crate::installer::LaunchTarget::Jar(p) => p.display().to_string(),
            crate::installer::LaunchTarget::Args(p) => format!("@{}", p.display()),
        };
        println!("> starting '{name}' ({target}) — waiting for ready…");
        Ok(())
    }

    /// Wait until the state machine reports OFFLINE, or force-kill after timeout.
    async fn wait_offline(&self, timeout: Duration, context: &str) -> Result<()> {
        let mut rx = self.state_tx.subscribe();
        if *rx.borrow() == ServerState::Offline && self.inner.lock().await.pid.is_none() {
            return Ok(());
        }
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = rx.changed() => {
                    if *rx.borrow() == ServerState::Offline {
                        return Ok(());
                    }
                }
                _ = &mut deadline => break,
            }
        }

        // Graceful stop timed out → force kill the process.
        if let Some(pid) = self.inner.lock().await.pid {
            eprintln!("! {context}: graceful shutdown timed out — force killing pid {pid}");
            let mut sys = System::new().map_err(|e| anyhow::anyhow!("sysinfo init failed: {e}"))?;
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
                false,
                ProcessRefreshKind::nothing(),
            );
            if let Some(p) = sys.process(Pid::from_u32(pid)) {
                p.kill();
            }
            // Give the reaper a moment to reset state.
            let mut rx2 = self.state_tx.subscribe();
            let grace = tokio::time::sleep(Duration::from_secs(10));
            tokio::pin!(grace);
            loop {
                tokio::select! {
                    _ = rx2.changed() => {
                        if *rx2.borrow() == ServerState::Offline {
                            return Ok(());
                        }
                    }
                    _ = &mut grace => {
                        bail!("{context}: server did not stop (pid {pid} still alive)");
                    }
                }
            }
        }
        Ok(())
    }

    /// `save-all` → `stop` → wait for clean exit.
    pub async fn stop(self: &Arc<Self>) -> Result<()> {
        if self.inner.lock().await.pid.is_none() {
            bail!("server is not running");
        }
        self.send_optional("save-all").await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        self.send_optional("stop").await;
        println!("> stopping — waiting for clean shutdown…");
        self.wait_offline(Duration::from_secs(45), "stop").await?;
        println!("> server stopped");
        Ok(())
    }

    /// Stop (if running) → apply staged updates → boot again.
    pub async fn restart(self: &Arc<Self>) -> Result<()> {
        if self.inner.lock().await.pid.is_some() {
            self.stop().await?;
        }
        let applied = updater::apply_updates(&self.cfg)?;
        for a in &applied {
            println!("> applied: {a}");
        }
        if applied.is_empty() {
            println!("> no staged updates to apply");
        }
        Arc::clone(self).start().await
    }

    /// Turn on maintenance whitelist, kick everyone non-whitelisted, save.
    pub async fn pause(self: &Arc<Self>) -> Result<()> {
        let state = self.state();
        if state != ServerState::Online {
            bail!("pause requires an ONLINE server (current state: {state})");
        }
        self.set_state(ServerState::Paused);
        self.send_optional("whitelist on").await;

        let whitelist = server_files::whitelist_entries(&self.cfg.server_dir);
        let kick_msg = self.cfg.maintenance_kick_message.trim();
        let players: Vec<String> = self.inner.lock().await.players.iter().cloned().collect();

        let mut kicked = 0usize;
        for p in players {
            if whitelist.iter().any(|w| w.eq_ignore_ascii_case(&p)) {
                continue;
            }
            let cmd = if kick_msg.is_empty() {
                format!("kick {p}")
            } else {
                format!("kick {p} {kick_msg}")
            };
            self.send_optional(&cmd).await;
            kicked += 1;
        }

        self.send_optional("save-all").await;
        println!(
            "> paused for maintenance — whitelist ON, kicked {kicked} non-whitelisted player(s), saved world"
        );
        Ok(())
    }

    /// Turn the maintenance whitelist back off.
    pub async fn resume(self: &Arc<Self>) -> Result<()> {
        let state = self.state();
        if state != ServerState::Paused {
            bail!("resume requires a PAUSED server (current state: {state})");
        }
        self.send_optional("whitelist off").await;
        self.set_state(ServerState::Online);
        println!("!> resumed — maintenance whitelist OFF");
        Ok(())
    }

    /// Config-driven drain: optional broadcast + drain command, optional marker
    /// wait (fallback timeout), save, stop, apply staged updates, reboot.
    pub async fn drain_restart(self: Arc<Self>) -> Result<()> {
        if self.inner.lock().await.pid.is_none() {
            // Not running: nothing to drain — just apply updates and boot.
            return self.restart().await;
        }
        let state = self.state();
        if state == ServerState::Paused {
            bail!("resume the server before a drain-restart");
        }

        self.set_state(ServerState::Draining);
        let _ = self.marker_tx.send(false);

        if !self.cfg.drain_broadcast_message.trim().is_empty() {
            self.send_optional(&format!("say {}", self.cfg.drain_broadcast_message.trim()))
                .await;
        }

        let marker_set = !self.cfg.drain_ready_marker.is_empty();
        if !self.cfg.drain_command.trim().is_empty() {
            self.send_optional(self.cfg.drain_command.trim()).await;
        }

        if marker_set {
            print!(
                "> waiting for drain marker '{}' (timeout {}s)… ",
                self.cfg.drain_ready_marker, self.cfg.drain_timeout_secs
            );
            let _ = std::io::stdout().flush();
            let mut rx = self.marker_tx.subscribe();
            if !*rx.borrow() {
                let deadline = tokio::time::sleep(Duration::from_secs(self.cfg.drain_timeout_secs));
                tokio::pin!(deadline);
                loop {
                    tokio::select! {
                        changed = rx.changed() => {
                            if changed.is_err() || *rx.borrow() { break; }
                        }
                        _ = &mut deadline => {
                            println!("timed out — continuing with shutdown");
                            break;
                        }
                    }
                }
            }
            if *self.marker_tx.borrow() {
                println!("marker seen");
            }
        }

        self.send_optional("save-all").await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        self.send_optional("stop").await;
        self.wait_offline(Duration::from_secs(45), "drain-restart")
            .await?;

        let applied = updater::apply_updates(&self.cfg)?;
        for a in &applied {
            println!("> applied: {a}");
        }
        if applied.is_empty() {
            println!("> no staged updates to apply");
        }

        self.start().await
    }

    /// Human-readable status block for the `status` command.
    pub async fn status_text(&self) -> String {
        let state = self.state();
        let inner = self.inner.lock().await;
        let tel = self.telemetry();
        let mut out = String::new();

        out.push_str(&format!("Server   : {}\n", self.cfg.server_name));
        out.push_str(&format!("State    : {state}\n"));

        match inner.pid {
            Some(pid) => {
                out.push_str(&format!("PID      : {pid}\n"));
                let uptime = inner
                    .started_at
                    .map(|t| fmt_uptime(t.elapsed()))
                    .unwrap_or_else(|| "unknown".into());
                out.push_str(&format!("Uptime   : {uptime}\n"));

                let mem_gib = tel.mem_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                let total_gib = tel.total_mem_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                out.push_str(&format!("CPU      : {:.1}%\n", tel.cpu_percent));
                out.push_str(&format!(
                    "Memory   : {mem_gib:.2} GiB used / {total_gib:.2} GiB host total\n"
                ));
            }
            None => {
                out.push_str("PID      : —\n");
                out.push_str("Uptime   : —\n");
            }
        }

        let players: Vec<&String> = inner.players.iter().collect();
        if players.is_empty() {
            out.push_str("Players  : 0 online\n");
        } else {
            let names: Vec<&str> = players.iter().map(|s| s.as_str()).collect();
            out.push_str(&format!(
                "Players  : {} online → {}\n",
                names.len(),
                names.join(", ")
            ));
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- Telemetry extension (Task 8 ruling 1) -----------------------------

    #[test]
    fn default_telemetry_is_offline_shaped() {
        // The reaper resets to `Telemetry::default()` on exit, so Default
        // must read as "no process": the dashboard's status strip keys off
        // `pid == None` to show the offline placeholders.
        let t = Telemetry::default();
        assert_eq!(t.pid, None);
        assert_eq!(t.uptime_secs, None);
        assert!(t.players.is_empty());
        assert_eq!(t.cpu_percent, 0.0);
        assert_eq!(t.mem_bytes, 0);
        assert_eq!(t.total_mem_bytes, 0);
    }

    #[test]
    fn inner_snapshot_fills_pid_uptime_and_sorted_players() {
        let mut inner = Inner::new();
        inner.pid = Some(4242);
        // `checked_sub` fails only on a machine up for under an hour —
        // handle both so the test never flakes on uptime.
        inner.started_at = Instant::now().checked_sub(Duration::from_secs(3661));
        inner.players.insert("Steve".to_string());
        inner.players.insert("Alex".to_string());

        let t = inner.snapshot_telemetry(12.5, 100, 4096);

        assert_eq!(t.pid, Some(4242));
        assert_eq!(t.cpu_percent, 12.5);
        assert_eq!(t.mem_bytes, 100);
        assert_eq!(t.total_mem_bytes, 4096);
        // BTreeSet iteration → sorted names.
        assert_eq!(t.players, vec!["Alex".to_string(), "Steve".to_string()]);
        match inner.started_at {
            Some(_) => assert!(
                (3661..3666).contains(&t.uptime_secs.expect("uptime filled")),
                "uptime should be ≈3661s, got {:?}",
                t.uptime_secs
            ),
            None => assert_eq!(t.uptime_secs, None, "no start time → no uptime"),
        }
    }

    #[test]
    fn inner_snapshot_of_an_offline_inner_stays_none_and_empty() {
        let inner = Inner::new();
        let t = inner.snapshot_telemetry(0.0, 0, 0);
        assert_eq!(t.pid, None);
        assert_eq!(t.uptime_secs, None);
        assert!(t.players.is_empty());
    }

    // -- status_text is untouched (ruling: do not change its behavior) -----

    #[test]
    fn status_text_still_reads_the_old_telemetry_fields() {
        // Regression guard: `status_text` consumes `mem_bytes`/`cpu_percent`
        // through `self.telemetry()`; the extension must not break it.
        let sup = Supervisor::new(Config::with_defaults(
            std::env::temp_dir().join("mc-supervisor-status-text-test"),
            "server.jar".to_string(),
        ));
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        let text = rt.block_on(sup.status_text());
        assert!(text.contains("State    : OFFLINE"), "got: {text}");
        assert!(text.contains("PID      : —"), "got: {text}");
        assert!(text.contains("Players  : 0 online"), "got: {text}");
    }

    // -- session.lock double-start guard (bounded batch) -------------------

    #[test]
    fn world_lock_probe_treats_a_missing_lock_file_as_free() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            !world_lock_held(dir.path()),
            "fresh world (no session.lock) must not block a start"
        );
    }

    #[test]
    fn world_lock_probe_detects_contention_and_releases_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("world")).unwrap();
        let path = dir.path().join("world").join("session.lock");
        std::fs::write(&path, b"\x00\x00\x00\x00").unwrap();

        assert!(!world_lock_held(dir.path()), "an unlocked file is free");

        let holder = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        fs2::FileExt::lock_exclusive(&holder).unwrap();
        assert!(world_lock_held(dir.path()), "a held lock must be detected");

        fs2::FileExt::unlock(&holder).unwrap();
        assert!(
            !world_lock_held(dir.path()),
            "the probe must not keep holding the lock"
        );
    }

    // -- Task 6: launch-time Java injection --------------------------------

    #[test]
    fn java_launch_defaults_to_none_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let cfg =
            crate::config::Config::with_defaults(dir.path().join("server"), "server.jar".into());
        let sup = Supervisor::new(cfg);

        assert_eq!(sup.java_launch(), None, "CLI default: cfg.java_bin");

        sup.set_java_launch(Some("/jdk21/bin/java.exe".into()));
        assert_eq!(
            sup.java_launch(),
            Some(std::path::PathBuf::from("/jdk21/bin/java.exe"))
        );

        sup.set_java_launch(None);
        assert_eq!(sup.java_launch(), None, "clearing falls back to the config");
    }

    #[test]
    fn ram_mb_defaults_to_none_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let cfg =
            crate::config::Config::with_defaults(dir.path().join("server"), "server.jar".into());
        let sup = Supervisor::new(cfg);

        assert_eq!(sup.ram_mb(), None, "CLI default: cfg.java_args unchanged");

        sup.set_ram_mb(Some(3072));
        assert_eq!(sup.ram_mb(), Some(3072));

        sup.set_ram_mb(None);
        assert_eq!(sup.ram_mb(), None, "clearing falls back to the config args");
    }

    /// Pull the next console line, or panic if the announcement never came.
    fn next_line(logs: &mut broadcast::Receiver<LogLine>) -> String {
        logs.try_recv().expect("expected a console line").text
    }

    /// Nothing pending on the log channel.
    fn assert_silent(logs: &mut broadcast::Receiver<LogLine>) {
        assert!(
            matches!(logs.try_recv(), Err(broadcast::error::TryRecvError::Empty)),
            "no duplicate announcement expected"
        );
    }

    #[test]
    fn join_address_prefers_custom_then_tunnel_hostname_then_connect_then_local() {
        let dir = tempfile::tempdir().unwrap();
        let cfg =
            crate::config::Config::with_defaults(dir.path().join("server"), "server.jar".into());
        let sup = Supervisor::new(cfg);

        assert_eq!(
            sup.join_address(),
            "localhost:25565",
            "nothing known yet → the local endpoint (no server.properties → the default)"
        );

        // The agent first publishes its raw connect endpoint…
        sup.observe_join_line("tunnel up connect_addr=203.0.113.7:25565");
        assert_eq!(sup.join_address(), "203.0.113.7:25565");

        // …then the vanity hostname, which outranks it.
        sup.observe_join_line("players join at cool-name.joinmc.link:25565");
        assert_eq!(sup.join_address(), "cool-name.joinmc.link:25565");

        // The operator's override outranks everything…
        sup.set_join_domain(Some("  mine.joinmc.link  ".into()));
        assert_eq!(sup.join_address(), "mine.joinmc.link", "trimmed on save");

        // …and a blank override clears rather than blanks the display.
        sup.set_join_domain(Some("   ".into()));
        assert_eq!(sup.join_address(), "cool-name.joinmc.link:25565");
    }

    #[test]
    fn reported_tunnel_hostname_updates_join_address_and_announces() {
        let dir = tempfile::tempdir().unwrap();
        let cfg =
            crate::config::Config::with_defaults(dir.path().join("server"), "server.jar".into());
        let sup = Supervisor::new(cfg);
        let mut logs = sup.subscribe_logs();

        sup.report_tunnel_address("mcgraw-peru.tun.ply.gg");
        let line = next_line(&mut logs);
        assert_eq!(line, "[playit] Tunnel address: mcgraw-peru.tun.ply.gg");
        assert_eq!(sup.join_address(), "mcgraw-peru.tun.ply.gg");

        sup.set_state(ServerState::Starting);
        sup.set_state(ServerState::Online);
        let ready = next_line(&mut logs);
        assert!(
            ready.contains("Join address: mcgraw-peru.tun.ply.gg"),
            "the resolved hostname is announced when the server comes online: {ready}"
        );
    }

    #[test]
    fn online_announces_once_and_refreshes_when_the_tunnel_resolves_later() {
        let dir = tempfile::tempdir().unwrap();
        let cfg =
            crate::config::Config::with_defaults(dir.path().join("server"), "server.jar".into());
        let sup = Supervisor::new(cfg);
        let mut logs = sup.subscribe_logs();

        sup.set_state(ServerState::Starting);
        sup.set_state(ServerState::Online);
        let first = next_line(&mut logs);
        assert!(
            first.starts_with("[SUPERVISOR] Server ready — Join address: localhost:25565"),
            "announced at ONLINE with the best-known address: {first}"
        );
        assert!(
            first.contains("click the address bar above to copy"),
            "the line points at the header badge: {first}"
        );

        // Pause → Resume is not a fresh boot: no second line.
        sup.set_state(ServerState::Paused);
        sup.set_state(ServerState::Online);
        assert_silent(&mut logs);

        // The tunnel resolving after boot refreshes the announcement once…
        sup.observe_join_line("players join at cool-name.joinmc.link:25565");
        let second = next_line(&mut logs);
        assert!(
            second.contains("Join address: cool-name.joinmc.link:25565"),
            "refreshed with the real join address: {second}"
        );

        // …and the same address never repeats.
        sup.observe_join_line("players join at cool-name.joinmc.link:25565");
        assert_silent(&mut logs);
    }

    #[test]
    fn setting_the_join_domain_while_online_reannounces() {
        let dir = tempfile::tempdir().unwrap();
        let cfg =
            crate::config::Config::with_defaults(dir.path().join("server"), "server.jar".into());
        let sup = Supervisor::new(cfg);
        let mut logs = sup.subscribe_logs();

        sup.set_state(ServerState::Online);
        let _ = next_line(&mut logs);

        sup.set_join_domain(Some("mine.joinmc.link".into()));
        assert!(
            next_line(&mut logs).contains("Join address: mine.joinmc.link"),
            "an override saved while up is announced immediately"
        );
        // Saving the same value again changes nothing.
        sup.set_join_domain(Some("mine.joinmc.link".into()));
        assert_silent(&mut logs);
    }

    #[test]
    fn effective_java_args_replaces_only_the_heap_flags() {
        let args = vec![
            "-Xms1G".to_string(),
            "-Xmx3G".to_string(),
            "-Dlegacy.marker=1".to_string(),
        ];

        assert_eq!(
            effective_java_args(&args, None),
            args,
            "no override → byte-identical (the CLI path)"
        );

        let overridden = effective_java_args(&args, Some(2048));
        assert_eq!(
            overridden,
            vec![
                "-Xms2048M".to_string(),
                "-Xmx2048M".to_string(),
                "-Dlegacy.marker=1".to_string(),
            ],
            "the heap pair is replaced and every other flag survives"
        );
        assert_eq!(
            effective_java_args(&[String::from("-Xmx3G")], Some(4096)),
            vec!["-Xms4096M".to_string(), "-Xmx4096M".to_string()],
            "an override also works on args without a -Xms"
        );
    }
}
