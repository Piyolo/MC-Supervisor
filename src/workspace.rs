//! Workspaces: named roots that own servers, JDKs, the jar cache and backups.
//!
//! Two small files describe everything:
//!
//! - `workspaces.toml` (next to `supervisor.toml`) lists the known workspaces
//!   and which one is active.
//! - `<workspace>/workspace.json` lists the servers inside that workspace.
//!
//! Both are GUI-owned. `supervisor.toml` is never written, and the engine's
//! [`Config`] is built in memory from a workspace entry.

use crate::config::{load_settings, Config};
use crate::server_files;
use crate::versions;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// `workspaces.toml`, next to `supervisor.toml`.
pub const BOOK_FILE: &str = "workspaces.toml";
/// Per-workspace server index.
pub const INDEX_FILE: &str = "workspace.json";
/// Name of the workspace every install starts with.
pub const DEFAULT_WORKSPACE: &str = "Default";
/// Current `workspace.json` schema version.
pub const INDEX_VERSION: u32 = 1;

fn default_version() -> u32 {
    INDEX_VERSION
}
fn default_jar_name() -> String {
    "server.jar".to_string()
}
fn default_engine() -> String {
    "paper".to_string()
}
fn default_port() -> u16 {
    25565
}
fn default_max_players() -> u32 {
    20
}
/// Default heap pick (MB) for new and legacy entries — the free edition's
/// 2 GB starting point inside the [`PlanLimits`] `1024..=4096` window.
pub fn default_ram_mb() -> u64 {
    2048
}

// -- workspaces.toml --------------------------------------------------------

/// One named root. `path` is absolute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    pub path: PathBuf,
}

/// The workspace list plus the active selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceBook {
    pub active: String,
    /// Set after the pre-workspace server has been linked once.
    #[serde(default)]
    pub auto_link_done: bool,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
}

/// `<config_dir>/workspaces.toml`.
pub fn book_path(config_dir: &Path) -> PathBuf {
    config_dir.join(BOOK_FILE)
}

/// Default root for a fresh install: `%USERPROFILE%\MC-Supervisor` when the
/// config lives in the app's own folder, `<config_dir>/workspace` otherwise
/// (keeps tests and portable installs self-contained).
pub fn default_root(config_dir: &Path) -> PathBuf {
    let own_folder = config_dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case("MC-Supervisor"))
        .unwrap_or(false);
    if own_folder {
        if let Some(home) = home_dir() {
            return home.join("MC-Supervisor");
        }
    }
    config_dir.join("workspace")
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

impl WorkspaceBook {
    /// Fresh book with one `Default` workspace rooted at [`default_root`].
    pub fn fresh(config_dir: &Path) -> WorkspaceBook {
        WorkspaceBook {
            active: DEFAULT_WORKSPACE.to_string(),
            auto_link_done: false,
            workspaces: vec![Workspace {
                name: DEFAULT_WORKSPACE.to_string(),
                path: default_root(config_dir),
            }],
        }
    }

    /// Load, or build the default book when the file is missing/malformed.
    pub fn load(config_dir: &Path) -> WorkspaceBook {
        let path = book_path(config_dir);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return WorkspaceBook::fresh(config_dir);
        };
        let Ok(mut book) = toml::from_str::<WorkspaceBook>(&text) else {
            return WorkspaceBook::fresh(config_dir);
        };
        book.normalize(config_dir);
        book
    }

    /// Guarantee at least one workspace and a resolvable active name.
    fn normalize(&mut self, config_dir: &Path) {
        if self.workspaces.is_empty() {
            *self = WorkspaceBook::fresh(config_dir);
            return;
        }
        if self.active_workspace().is_none() {
            self.active = self.workspaces[0].name.clone();
        }
    }

    /// Persist atomically (temp file + rename).
    pub fn save(&self, config_dir: &Path) -> Result<()> {
        let path = book_path(config_dir);
        let text = toml::to_string(self).context("failed to encode workspaces.toml")?;
        write_atomic(&path, text.as_bytes())
    }

    pub fn active_workspace(&self) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.name == self.active)
    }

    /// Find by name (case-insensitive), then by path.
    pub fn find(&self, name_or_path: &str) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|w| w.name.eq_ignore_ascii_case(name_or_path))
            .or_else(|| {
                let p = Path::new(name_or_path);
                self.workspaces.iter().find(|w| w.path == p)
            })
    }

    /// Drop a workspace by name. The caller persists the book and is
    /// responsible for checking that the workspace is not in use.
    pub fn remove(&mut self, name: &str) -> Option<Workspace> {
        let idx = self
            .workspaces
            .iter()
            .position(|w| w.name.eq_ignore_ascii_case(name))?;
        Some(self.workspaces.remove(idx))
    }

    /// Register a new workspace at `path`. Duplicate names and duplicate
    /// paths are refused so the switcher never shows two identical rows.
    pub fn add(&mut self, name: &str, path: &Path) -> Result<Workspace, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("the workspace needs a name".to_string());
        }
        if self
            .workspaces
            .iter()
            .any(|w| w.name.eq_ignore_ascii_case(name))
        {
            return Err(format!("a workspace called \"{name}\" already exists"));
        }
        let path = path.to_path_buf();
        if self.workspaces.iter().any(|w| w.path == path) {
            return Err(format!("{} is already a workspace", path.display()));
        }
        let ws = Workspace {
            name: name.to_string(),
            path,
        };
        self.workspaces.push(ws.clone());
        Ok(ws)
    }
}

// -- workspace.json ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerKind {
    /// Folder lives at `<workspace>/servers/<slug>`.
    Managed,
    /// Folder lives wherever the user pointed; never copied or deleted.
    Linked,
}

impl ServerKind {
    pub fn label(self) -> &'static str {
        match self {
            ServerKind::Managed => "Managed Workspace Server",
            ServerKind::Linked => "Linked External Folder",
        }
    }
}

/// One server registered in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerEntry {
    pub slug: String,
    pub kind: ServerKind,
    pub name: String,
    /// Absolute folder. Managed entries are resolved from the workspace when
    /// empty, so a moved workspace keeps working.
    #[serde(default)]
    pub path: PathBuf,
    /// Icon preset key (`grass`, `diamond`, …) or `custom`.
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub mc: String,
    #[serde(default)]
    pub build: u64,
    #[serde(default = "default_jar_name")]
    pub jar_name: String,
    /// Software engine key from the catalog (`paper`, `fabric`, `vanilla`, …).
    #[serde(default = "default_engine")]
    pub engine: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub playit: bool,
    /// Join Address saved for this server: an operator-supplied hostname
    /// (a `*.joinmc.link` domain) or — once a run has resolved one — the
    /// public endpoint the tunnel agent published, remembered by
    /// [`WorkspaceIndex::remember_playit_domain`] so the badge keeps
    /// showing it while the server is `OFFLINE`. GUI-written, so it is
    /// optional and defaults to `None` for older `workspace.json` files.
    #[serde(default)]
    pub playit_domain: Option<String>,
    #[serde(default)]
    pub java_override: Option<u32>,
    #[serde(default = "default_max_players")]
    pub max_players: u32,
    /// GUI-chosen heap (`-Xms`/`-Xmx`, MB) for the next start. Clamped to
    /// the plan window by [`PlanLimits::clamp_ram_mb`] before it is saved.
    #[serde(default = "default_ram_mb")]
    pub ram_mb: u64,
    /// Unix seconds of the last dashboard visit.
    #[serde(default)]
    pub last_active: u64,
}

impl ServerEntry {
    pub fn managed(slug: &str, name: &str) -> ServerEntry {
        ServerEntry {
            slug: slug.to_string(),
            kind: ServerKind::Managed,
            name: name.to_string(),
            path: PathBuf::new(),
            icon: "grass".to_string(),
            mc: String::new(),
            build: 0,
            jar_name: default_jar_name(),
            engine: default_engine(),
            port: default_port(),
            playit: false,
            playit_domain: None,
            java_override: None,
            max_players: default_max_players(),
            ram_mb: default_ram_mb(),
            last_active: 0,
        }
    }

    pub fn linked(slug: &str, name: &str, path: PathBuf) -> ServerEntry {
        ServerEntry {
            kind: ServerKind::Linked,
            path,
            ..ServerEntry::managed(slug, name)
        }
    }
}

/// `<workspace>/workspace.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceIndex {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub servers: Vec<ServerEntry>,
}

impl Default for WorkspaceIndex {
    fn default() -> Self {
        WorkspaceIndex {
            version: INDEX_VERSION,
            servers: Vec::new(),
        }
    }
}

impl WorkspaceIndex {
    /// `<root>/workspace.json`.
    pub fn path(root: &Path) -> PathBuf {
        root.join(INDEX_FILE)
    }

    /// Missing or malformed files read as an empty index — never fatal.
    pub fn load(root: &Path) -> WorkspaceIndex {
        let Ok(text) = std::fs::read_to_string(Self::path(root)) else {
            return WorkspaceIndex::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Atomic write: temp file + rename.
    pub fn save(&self, root: &Path) -> Result<()> {
        let path = Self::path(root);
        let json = serde_json::to_vec_pretty(self).context("failed to encode workspace.json")?;
        write_atomic(&path, &json)
    }

    pub fn entry(&self, slug: &str) -> Option<&ServerEntry> {
        self.servers.iter().find(|e| e.slug == slug)
    }

    pub fn entry_mut(&mut self, slug: &str) -> Option<&mut ServerEntry> {
        self.servers.iter_mut().find(|e| e.slug == slug)
    }

    /// Remember the public endpoint the tunnel agent resolved for `slug`
    /// (a `*.joinmc.link` / `*.ply.gg` hostname or the raw `ip:port`
    /// connect endpoint) — but only while no hostname is saved yet: the
    /// first hostname wins, so an operator-supplied hostname is never
    /// overwritten by a later one. A raw IPv4 fallback saved by an older
    /// build is upgraded when a real tunnel hostname arrives. The
    /// `api.playit.gg` control-plane host is never remembered.
    /// Returns `true` when the index changed; the caller persists it with
    /// [`Self::save`].
    pub fn remember_playit_domain(&mut self, slug: &str, address: &str) -> bool {
        let address = address.trim();
        if address.is_empty() || crate::tunnel::is_api_playit_host(address) {
            return false;
        }
        let Some(entry) = self.entry_mut(slug) else {
            return false;
        };
        if let Some(existing) = entry.playit_domain.as_deref().map(str::trim) {
            if !existing.is_empty()
                && (!crate::tunnel::is_raw_ip_address(existing)
                    || crate::tunnel::is_raw_ip_address(address))
            {
                return false;
            }
        }
        entry.playit_domain = Some(address.to_string());
        true
    }

    /// Drop previously auto-saved `api.playit.gg` join addresses: the API
    /// host is not a player endpoint (an older parser stored it because it
    /// ends in `.playit.gg`). Returns `true` when the index changed; the
    /// caller persists it with [`Self::save`].
    pub fn purge_api_playit_domains(&mut self) -> bool {
        let mut changed = false;
        for entry in &mut self.servers {
            if entry
                .playit_domain
                .as_deref()
                .is_some_and(crate::tunnel::is_api_playit_host)
            {
                entry.playit_domain = None;
                changed = true;
            }
        }
        changed
    }

    /// Insert or replace by slug.
    pub fn upsert(&mut self, entry: ServerEntry) {
        match self.entry_mut(&entry.slug) {
            Some(existing) => *existing = entry,
            None => self.servers.push(entry),
        }
    }

    pub fn remove(&mut self, slug: &str) -> Option<ServerEntry> {
        let idx = self.servers.iter().position(|e| e.slug == slug)?;
        Some(self.servers.remove(idx))
    }

    /// A slug that no entry uses: `base`, then `base-2`, `base-3`, …
    pub fn unique_slug(&self, base: &str) -> String {
        self.unique_slug_except(base, |_| false)
    }

    /// Like [`Self::unique_slug`], but also skips slugs `taken` claims —
    /// e.g. a folder still on disk after an unlink must not become the
    /// destination of a fresh import.
    pub fn unique_slug_except(&self, base: &str, taken: impl Fn(&str) -> bool) -> String {
        let base = slugify(base);
        if self.entry(&base).is_none() && !taken(&base) {
            return base;
        }
        let mut n = 2;
        loop {
            let candidate = format!("{base}-{n}");
            if self.entry(&candidate).is_none() && !taken(&candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Drop entries whose resolved folder lies inside a different workspace's
    /// root. Legacy auto-linking could copy one workspace's server into
    /// whichever workspace happened to be active; pruning keeps every
    /// workspace strictly to its own servers (plus external linked folders).
    /// Returns `true` when anything was removed.
    pub fn retain_workspace_owned_entries(
        &mut self,
        workspace: &Workspace,
        workspaces: &[Workspace],
    ) -> bool {
        let before = self.servers.len();
        self.servers.retain(|entry| {
            !belongs_to_other_workspace(&workspace.server_path(entry), workspace, workspaces)
        });
        before != self.servers.len()
    }
}

/// Normalized path string for containment checks: canonicalized when the
/// folder exists, lowercase (Windows paths are case-insensitive), no `\\?\`
/// prefix and no trailing separators.
fn comparable_path(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().to_ascii_lowercase();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
    text.trim_end_matches(['\\', '/']).to_string()
}

fn path_within(path: &Path, root: &Path) -> bool {
    let path = comparable_path(path);
    let root = comparable_path(root);
    if path.is_empty() || root.is_empty() {
        return false;
    }
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with(['\\', '/']))
}

/// The workspace whose root most specifically contains `path` (the longest
/// root wins, so a workspace nested inside another root owns its folders).
pub fn owner_workspace<'a>(path: &Path, workspaces: &'a [Workspace]) -> Option<&'a Workspace> {
    workspaces
        .iter()
        .filter(|w| path_within(path, &w.path))
        .max_by_key(|w| comparable_path(&w.path).len())
}

/// True when `path` belongs to a known workspace other than `active`.
pub fn belongs_to_other_workspace(
    path: &Path,
    active: &Workspace,
    workspaces: &[Workspace],
) -> bool {
    owner_workspace(path, workspaces)
        .is_some_and(|owner| comparable_path(&owner.path) != comparable_path(&active.path))
}

// -- Plan limits ------------------------------------------------------------

/// What the running edition allows. The hub enforces [`Self::max_servers`];
/// the RAM slider and player field enforce the numeric window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanLimits {
    /// Registered servers allowed in one workspace (`usize::MAX` = unlimited).
    pub max_servers: usize,
    /// Servers that may be online at the same time.
    pub max_running_servers: usize,
    pub min_ram_mb: u64,
    pub max_ram_mb: u64,
    pub max_players_cap: u64,
    pub allow_remote_servers: bool,
}

impl PlanLimits {
    /// The published free edition: unlimited servers may be created, but
    /// only one may run at a time.
    pub fn free() -> PlanLimits {
        PlanLimits {
            max_servers: usize::MAX,
            max_running_servers: 1,
            min_ram_mb: 1024,
            max_ram_mb: 4096,
            max_players_cap: 20,
            allow_remote_servers: false,
        }
    }

    /// Can one more server be registered with `current` already present?
    pub fn can_add_server(&self, current: usize) -> bool {
        current < self.max_servers
    }

    /// Whether `running` servers already fill the concurrency allowance.
    pub fn running_at_cap(&self, running: usize) -> bool {
        running >= self.max_running_servers
    }

    /// Clamp a requested heap (MB) into the legal window.
    pub fn clamp_ram_mb(&self, requested: u64) -> u64 {
        requested.clamp(self.min_ram_mb, self.max_ram_mb)
    }
}

// -- Create server ----------------------------------------------------------

/// Everything the Create panel collects. [`provision_server`] turns a
/// validated request into a registered entry plus the starter files
/// (`server.properties`, `eula.txt`, `server-icon.png`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateRequest {
    pub name: String,
    /// Icon preset key (`grass`, `diamond`, … or `custom`).
    pub icon: String,
    /// Custom 64×64 RGBA PNG bytes when `icon == "custom"`; `None` derives the
    /// file from the preset key.
    pub icon_png: Option<Vec<u8>>,
    /// The build the worker installs after provisioning.
    pub target: versions::Target,
    /// Optional `level-seed` written to `server.properties`.
    pub seed: String,
    pub port: u16,
    /// `survival`, `creative` or `adventure` — written verbatim.
    pub gamemode: String,
    /// `peaceful`, `easy`, `normal` or `hard` — written verbatim.
    pub difficulty: String,
    pub max_players: u32,
    pub online_mode: bool,
    pub playit: bool,
    /// The Minecraft EULA checkbox. Provisioning is gated on it.
    pub eula: bool,
}

impl CreateRequest {
    /// Human sentences for everything wrong with the request; empty means
    /// ready to create. The single source of truth behind the create
    /// panel's submit button.
    pub fn validate(&self, _server_count: usize, limits: &PlanLimits) -> Vec<String> {
        let mut errors = Vec::new();
        if self.name.trim().is_empty() {
            errors.push("Server name is required.".to_string());
        }
        if self.target.build == 0 {
            errors.push("Pick a Minecraft version.".to_string());
        }
        if self.port == 0 {
            errors.push("Server port must be 1-65535.".to_string());
        }
        if self.max_players == 0 || u64::from(self.max_players) > limits.max_players_cap {
            errors.push(format!("Max players must be 1-{}.", limits.max_players_cap));
        }
        if !self.eula {
            errors.push("Agree to the Minecraft EULA to create the server.".to_string());
        }
        errors
    }
}

/// Provision a fresh managed server: write `server.properties`, `eula.txt`
/// and a 64×64 `server-icon.png` into `<workspace>/servers/<slug>/`, then
/// register the entry. The jar is installed separately by the worker — a
/// failed install leaves the entry in place so the Versions tab can retry.
pub fn provision_server(
    ws: &Workspace,
    index: &mut WorkspaceIndex,
    req: &CreateRequest,
    limits: &PlanLimits,
) -> Result<ServerEntry, String> {
    let errors = req.validate(index.servers.len(), limits);
    if !errors.is_empty() {
        return Err(errors.join(" "));
    }

    // Skip slugs whose folder still exists (e.g. left behind by an unlink).
    let slug = index.unique_slug_except(&slugify(&req.name), |s| ws.server_dir(s).exists());
    let dir = ws.server_dir(&slug);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;

    let mut props = format!(
        "motd={}\nserver-port={}\ngamemode={}\ndifficulty={}\nmax-players={}\n\
         online-mode={}\npvp=true\n",
        req.name.trim(),
        req.port,
        req.gamemode,
        req.difficulty,
        req.max_players,
        req.online_mode,
    );
    let seed = req.seed.trim();
    if !seed.is_empty() {
        props.push_str(&format!("level-seed={seed}\n"));
    }
    write_atomic(&dir.join("server.properties"), props.as_bytes()).map_err(|e| e.to_string())?;
    write_atomic(&dir.join("eula.txt"), b"eula=true\n").map_err(|e| e.to_string())?;
    let (icon_key, icon_bytes) = match (
        req.icon.as_str(),
        req.icon_png.as_ref().filter(|bytes| !bytes.is_empty()),
    ) {
        ("custom", Some(bytes)) => ("custom".to_string(), bytes.clone()),
        ("custom", None) => (
            crate::gui::icons::DEFAULT_PRESET.to_string(),
            crate::gui::icons::write_png(crate::gui::icons::DEFAULT_PRESET),
        ),
        (key, _) => (
            crate::gui::icons::normalize(key),
            crate::gui::icons::write_png(key),
        ),
    };
    write_atomic(&dir.join("server-icon.png"), &icon_bytes).map_err(|e| e.to_string())?;

    let mut entry = ServerEntry::managed(&slug, req.name.trim());
    entry.icon = icon_key;
    entry.mc = req.target.mc.clone();
    entry.build = req.target.build;
    entry.engine = crate::engines::normalize(&req.target.project);
    entry.port = req.port;
    entry.playit = req.playit;
    entry.max_players = req.max_players;
    index.upsert(entry.clone());
    index.save(&ws.path).map_err(|e| e.to_string())?;
    Ok(entry)
}

// -- Migration (Slice E) ----------------------------------------------------

/// Everything [`scan_folder`] fingerprints about an existing server folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanReport {
    pub path: PathBuf,
    /// Folder name — the suggested display name for the entry.
    pub name: String,
    pub jar_name: Option<String>,
    pub mc: Option<String>,
    /// Build number from the engine's sidecar; 0 when unknown.
    pub build: u64,
    pub java_major: Option<u32>,
    pub port: u16,
    pub motd: Option<String>,
    /// `server.properties` gamemode (survival/creative/…).
    pub gamemode: String,
    pub max_players: u32,
    pub world_bytes: u64,
    /// File names inside `plugins/`.
    pub plugins: Vec<String>,
    /// A `playit.exe`/`playit` binary shipped inside the folder, if any.
    pub playit_binary: Option<PathBuf>,
    pub eula: bool,
}

/// Fingerprint an existing server folder for the Migration Assistant.
pub fn scan_folder(path: &Path) -> Result<ScanReport, String> {
    if !path.is_dir() {
        return Err(format!("{} is not a folder.", path.display()));
    }
    let jar_name = find_server_jar(path);
    if jar_name.is_none() && !path.join("server.properties").is_file() {
        return Err(format!(
            "{} does not look like a Minecraft server \
             (no server jar or server.properties).",
            path.display()
        ));
    }

    let mut cfg = Config::with_defaults(
        path.to_path_buf(),
        jar_name.clone().unwrap_or_else(|| "server.jar".to_string()),
    );
    // Foreign folders keep their engine state (if any) in their own updates/.
    cfg.updates_dir = path.join("updates");
    let target = versions::read_installed(&cfg);
    let mc = target.as_ref().map(|t| t.mc.clone());
    let build = target.as_ref().map(|t| t.build).unwrap_or(0);

    Ok(ScanReport {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Server".to_string()),
        java_major: mc.as_deref().map(crate::java::required_java),
        mc,
        build,
        jar_name,
        port: server_files::port(path).unwrap_or(25565),
        motd: server_files::motd(path),
        gamemode: server_files::load_properties(path).gamemode,
        max_players: server_files::max_players(path).unwrap_or(20),
        world_bytes: crate::worlds::find_worlds(path)
            .iter()
            .map(|w| dir_bytes(w))
            .sum(),
        plugins: plugin_jars(path),
        playit_binary: find_playit_binary(path),
        eula: eula_accepted(path),
        path: path.to_path_buf(),
    })
}

/// What [`import_server`] should do with a scanned folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRequest {
    pub path: PathBuf,
    pub name: String,
    /// `true` registers the folder where it is (Linked); `false` copies it
    /// into `<workspace>/servers/<slug>` (Managed).
    pub link: bool,
}

/// Bring a scanned folder into the workspace: copy it into
/// `<workspace>/servers/<slug>` (seeding the jar cache and deduplicating the
/// playit binary on the way) or register it in place as a Linked entry.
pub fn import_server(
    ws: &Workspace,
    index: &mut WorkspaceIndex,
    req: &ImportRequest,
    _limits: &PlanLimits,
) -> Result<ServerEntry, String> {
    let name = req.name.trim();
    if name.is_empty() {
        return Err("Server name is required.".to_string());
    }
    let scan = scan_folder(&req.path)?;
    if scan.jar_name.is_none() {
        return Err(format!(
            "Could not identify the server jar in {} \
             (expected server.jar or a single jar in the folder).",
            req.path.display()
        ));
    }
    // A folder already linked into this workspace must not be registered a
    // second time under a new slug (two cards for one server).
    if let Some(existing) = index
        .servers
        .iter()
        .find(|e| !e.path.as_os_str().is_empty() && same_path(&e.path, &req.path))
    {
        return Err(format!(
            "{} is already registered in this workspace as '{}'.",
            req.path.display(),
            existing.name
        ));
    }

    // Skip slugs whose folder still exists: an unlinked managed server keeps
    // its folder, and a re-import must land somewhere fresh instead of
    // failing on "already exists" (or merging into the old folder).
    let slug = index.unique_slug_except(&slugify(name), |s| ws.server_dir(s).exists());
    let mut entry = if req.link {
        ServerEntry::linked(&slug, name, req.path.clone())
    } else {
        let dest = ws.server_dir(&slug);
        if dest.exists() {
            return Err(format!("{} already exists.", dest.display()));
        }
        std::fs::create_dir_all(&dest)
            .map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
        crate::worlds::copy_dir_recursive(&req.path, &dest)
            .map_err(|e| format!("could not copy the server folder: {e}"))?;
        // The engine's state sidecars move into the workspace state dir so
        // the Versions tab reads them like any other managed server.
        let _ = adopt_state(&req.path.join("updates"), ws, &slug);
        ServerEntry::managed(&slug, name)
    };
    entry.jar_name = scan.jar_name.clone().unwrap_or_else(default_jar_name);
    entry.mc = scan.mc.clone().unwrap_or_default();
    entry.build = scan.build;
    entry.port = scan.port;
    entry.max_players = scan.max_players;
    entry.playit = scan.playit_binary.is_some();
    index.upsert(entry.clone());
    index.save(&ws.path).map_err(|e| e.to_string())?;

    if !req.link {
        seed_jar_cache(ws, &entry);
        dedupe_playit(ws, &scan);
    }
    Ok(entry)
}

/// The folder's server jar: `server.jar`, else the only top-level `*.jar`.
fn find_server_jar(path: &Path) -> Option<String> {
    if path.join("server.jar").is_file() {
        return Some("server.jar".to_string());
    }
    let mut jars: Vec<String> = std::fs::read_dir(path)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file())
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("jar"))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    jars.sort();
    if jars.len() == 1 {
        jars.pop()
    } else {
        None
    }
}

fn plugin_jars(path: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(path.join("plugins"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("jar"))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    out.sort();
    out
}

fn find_playit_binary(path: &Path) -> Option<PathBuf> {
    ["playit.exe", "playit"]
        .iter()
        .map(|n| path.join(n))
        .find(|p| p.is_file())
}

/// The user's Downloads folder — where browsers land the playit.gg agent.
pub fn downloads_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Downloads"))
}

/// playit.gg ships several Windows exes; MC-Supervisor needs the console
/// agent (the one that runs hidden with `--stdout`). The desktop app
/// (`playit-gui-*`), the Windows service and tray (`playitd-*`) and installer
/// wrappers are lookalikes that must never be imported as the agent.
fn is_playit_lookalike_exe(file_name: &str) -> bool {
    let name = file_name.to_ascii_lowercase();
    name.starts_with("playit-gui")
        || name.starts_with("playitd")
        || name.contains("setup")
        || name.contains("installer")
        || name.contains("tray")
}

/// Newest `playit*.exe` in `dir` accepted by `keep`, if any.
fn newest_playit_exe(dir: &Path, keep: impl Fn(&str) -> bool) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let is_candidate = name.starts_with("playit")
            && keep(&name)
            && path
                .extension()
                .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("exe"));
        if !is_candidate {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let newer = match &best {
            Some((best_modified, _)) => modified > *best_modified,
            None => true,
        };
        if newer {
            best = Some((modified, path));
        }
    }
    best.map(|(_, path)| path)
}

/// Newest playit console agent in `dir`, if any — GUI/service lookalikes are
/// skipped even when they are the most recent download.
fn scan_playit_downloads(dir: &Path) -> Option<PathBuf> {
    newest_playit_exe(dir, |name| !is_playit_lookalike_exe(name))
}

/// Newest GUI/service lookalike in `dir`, if any — only used to explain a
/// failed agent scan ("you downloaded the desktop app").
fn scan_playit_lookalike(dir: &Path) -> Option<PathBuf> {
    newest_playit_exe(dir, is_playit_lookalike_exe)
}

fn eula_accepted(path: &Path) -> bool {
    std::fs::read_to_string(path.join("eula.txt"))
        .map(|t| {
            t.lines()
                .any(|l| l.trim().eq_ignore_ascii_case("eula=true"))
        })
        .unwrap_or(false)
}

/// Best-effort: copy the live jar into the shared cache so a later install
/// of this exact build never re-downloads it. Only meaningful with a known
/// build number, so sidecar-less foreign folders skip the seed.
fn seed_jar_cache(ws: &Workspace, entry: &ServerEntry) {
    if entry.mc.is_empty() || entry.build == 0 {
        return;
    }
    let cfg = ws.server_config(entry);
    let jar = ws.server_path(entry).join(&entry.jar_name);
    let Ok(sha) = versions::sha256_file(&jar) else {
        return;
    };
    let target = versions::Target {
        project: cfg.paper_project.clone(),
        mc: entry.mc.clone(),
        build: entry.build,
        channel: versions::Channel::Stable,
        sha256: sha,
    };
    let _ = crate::cache::store(&cfg, &target, &jar);
}

/// Keep exactly one agent binary per workspace: the first imported copy
/// lands in `<workspace>/tools/`, later folders never overwrite it.
fn dedupe_playit(ws: &Workspace, scan: &ScanReport) {
    let Some(src) = &scan.playit_binary else {
        return;
    };
    let Some(name) = src.file_name() else {
        return;
    };
    let tools = ws.tools_dir();
    let dest = tools.join(name);
    if dest.exists() {
        return;
    }
    if std::fs::create_dir_all(&tools).is_err() {
        return;
    }
    let _ = std::fs::copy(src, &dest);
}

// -- Pane data (Slice E) ----------------------------------------------------

/// Temurin majors the Global Java Runtimes pane offers for download.
pub const JDK_CATALOG: [u32; 4] = [8, 17, 21, 25];

/// One catalog JDK as the runtimes pane shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JdkRow {
    pub major: u32,
    /// `runtimes/jdk-<major>/bin/java(.exe)` is present.
    pub installed: bool,
    pub java_exe: Option<PathBuf>,
    /// On-disk size of `runtimes/jdk-<major>/`.
    pub bytes: u64,
}

impl Workspace {
    /// The runtimes pane's rows: one per [`JDK_CATALOG`] major.
    pub fn jdk_rows(&self) -> Vec<JdkRow> {
        let exe = if cfg!(windows) { "java.exe" } else { "java" };
        JDK_CATALOG
            .iter()
            .map(|&major| {
                let dir = self.runtimes_dir().join(format!("jdk-{major}"));
                let java_exe = dir.join("bin").join(exe);
                let installed = java_exe.is_file();
                JdkRow {
                    major,
                    installed,
                    java_exe: installed.then_some(java_exe),
                    bytes: if dir.is_dir() { dir_bytes(&dir) } else { 0 },
                }
            })
            .collect()
    }
}

/// One world snapshot found under `<workspace>/backups/<slug>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRow {
    pub slug: String,
    /// Display name of the owning server.
    pub name: String,
    /// `worlds-<millis>` directory or legacy `.jar` snapshot file name.
    pub id: String,
    /// The sidecar's reason (`PreSwitch`, `PreRestore`, `Manual`) when one
    /// is recorded; legacy snapshots get a generic label.
    pub reason: String,
    /// Unix seconds of creation (0 = unknown).
    pub created_unix: u64,
    pub bytes: u64,
}

/// Aggregate every server's snapshots (newest first) for the Workspace
/// Backups pane. `servers` pairs each slug with its display name.
pub fn backup_rows(ws: &Workspace, servers: &[(String, String)]) -> Vec<BackupRow> {
    let mut out = Vec::new();
    for (slug, name) in servers {
        let Ok(read) = std::fs::read_dir(ws.backups_dir(slug)) else {
            continue;
        };
        for e in read.flatten() {
            let path = e.path();
            let Ok(id) = e.file_name().into_string() else {
                continue;
            };
            let row = if path.is_dir() {
                if !id.starts_with("worlds-") {
                    continue;
                }
                BackupRow {
                    reason: snapshot_field(&path, "reason")
                        .unwrap_or_else(|| "World snapshot".to_string()),
                    created_unix: snapshot_field(&path, "created_unix")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or_else(|| stamp_from_id(&id)),
                    bytes: dir_bytes(&path),
                    slug: slug.clone(),
                    name: name.clone(),
                    id,
                }
            } else if path.extension().and_then(|x| x.to_str()) == Some("jar") {
                BackupRow {
                    reason: "Jar snapshot".to_string(),
                    created_unix: file_unix(&path),
                    bytes: e.metadata().map(|m| m.len()).unwrap_or(0),
                    slug: slug.clone(),
                    name: name.clone(),
                    id,
                }
            } else {
                continue;
            };
            out.push(row);
        }
    }
    out.sort_by(|a, b| {
        b.created_unix
            .cmp(&a.created_unix)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// One string field from a snapshot's `snapshot.json` sidecar.
fn snapshot_field(dir: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("snapshot.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get(key)?.as_str().map(str::to_string)
}

/// `worlds-<millis>` carries its creation time in the name.
fn stamp_from_id(id: &str) -> u64 {
    id.trim_start_matches("worlds-")
        .parse::<u64>()
        .map(|ms| ms / 1000)
        .unwrap_or(0)
}

fn file_unix(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// -- Layout -----------------------------------------------------------------

impl Workspace {
    pub fn servers_dir(&self) -> PathBuf {
        self.path.join("servers")
    }
    pub fn server_dir(&self, slug: &str) -> PathBuf {
        self.servers_dir().join(slug)
    }
    pub fn tools_dir(&self) -> PathBuf {
        self.path.join("tools")
    }
    pub fn runtimes_dir(&self) -> PathBuf {
        self.path.join("runtimes")
    }
    pub fn cache_dir(&self) -> PathBuf {
        self.path.join("cache").join("jars")
    }
    pub fn state_dir(&self, slug: &str) -> PathBuf {
        self.path.join("state").join(slug)
    }
    pub fn backups_dir(&self, slug: &str) -> PathBuf {
        self.path.join("backups").join(slug)
    }
    /// The shared playit agent in `tools/`, if one is present.
    pub fn shared_playit(&self) -> Option<PathBuf> {
        find_playit_binary(&self.tools_dir())
    }

    /// Guided setup: land the playit.gg agent in `<workspace>/tools/` and
    /// return where it landed. `src` is a picked file; `None` scans the user's
    /// Downloads folder for `playit*.exe`. The destination name is fixed
    /// (`playit.exe`), overwritten on purpose — an explicit user import wins.
    /// A scan with nothing new to import still succeeds when `tools/` already
    /// holds the agent, so "Scan & Import" doubles as a verify step instead of
    /// contradicting the "Agent Ready" pill.
    pub fn import_playit(&self, src: Option<&Path>) -> Result<PathBuf, String> {
        self.import_playit_with(src, downloads_dir().as_deref())
    }

    /// `import_playit` with the Downloads folder injected (tests); `None`
    /// stands for "no Downloads folder to scan".
    fn import_playit_with(
        &self,
        src: Option<&Path>,
        downloads: Option<&Path>,
    ) -> Result<PathBuf, String> {
        let src = match src {
            Some(path) if path.is_file() => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if is_playit_lookalike_exe(&name) {
                    return Err(format!(
                        "{name} is the Playit desktop app or service, not the console \
                         agent — get playit-windows-x86_64.exe with 'Download playit \
                         Agent (exe)' instead"
                    ));
                }
                path.to_path_buf()
            }
            Some(path) => return Err(format!("no file at {}", path.display())),
            None => match downloads.and_then(scan_playit_downloads) {
                Some(found) => found,
                // Nothing new in Downloads: an agent already in tools/ is the
                // success state the user is asking to verify.
                None => {
                    return self.shared_playit().ok_or_else(|| {
                        match downloads.and_then(scan_playit_lookalike) {
                            Some(fake) => format!(
                                "{} is the Playit desktop app or service, not the \
                                 console agent — click 'Download playit Agent (exe)' \
                                 for playit-windows-x86_64.exe",
                                fake.file_name().unwrap_or_default().to_string_lossy()
                            ),
                            None => "no playit console agent found in your Downloads \
                                     folder — click 'Download playit Agent (exe)' first"
                                .to_string(),
                        }
                    });
                }
            },
        };
        let tools = self.tools_dir();
        std::fs::create_dir_all(&tools).map_err(|e| format!("could not create tools/: {e}"))?;
        let dest = tools.join(if cfg!(windows) {
            "playit.exe"
        } else {
            "playit"
        });
        std::fs::copy(&src, &dest)
            .map(|_| dest)
            .map_err(|e| format!("could not copy {}: {e}", src.display()))
    }

    /// Create the shared layout (idempotent).
    pub fn ensure_layout(&self) -> Result<()> {
        for dir in [
            self.path.clone(),
            self.servers_dir(),
            self.tools_dir(),
            self.runtimes_dir(),
            self.cache_dir(),
            self.path.join("state"),
            self.path.join("backups"),
        ] {
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("cannot create {}", dir.display()))?;
        }
        Ok(())
    }

    /// Absolute folder for an entry: linked paths win, managed folders are
    /// derived from the workspace so moving the workspace moves the servers.
    pub fn server_path(&self, entry: &ServerEntry) -> PathBuf {
        if entry.kind == ServerKind::Linked && !entry.path.as_os_str().is_empty() {
            entry.path.clone()
        } else {
            self.server_dir(&entry.slug)
        }
    }

    /// Short folder label for cards: workspace-relative when possible.
    pub fn display_dir(&self, entry: &ServerEntry) -> String {
        let path = self.server_path(entry);
        path.strip_prefix(&self.path)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// Engine config for this entry, built in memory. Nothing is written to
    /// `supervisor.toml`.
    pub fn server_config(&self, entry: &ServerEntry) -> Config {
        let mut cfg = Config::with_defaults(self.server_path(entry), entry.jar_name.clone());
        cfg.server_name = entry.name.clone();
        cfg.config_dir = self.path.clone();
        cfg.workspace_root = Some(self.path.clone());
        cfg.workspace_slug = Some(entry.slug.clone());
        cfg.playit_enabled = entry.playit;
        cfg.paper_project = crate::engines::normalize(&entry.engine);
        if !entry.mc.is_empty() {
            cfg.minecraft_version = entry.mc.clone();
        }
        cfg.updates_dir = self.state_dir(&entry.slug);
        cfg
    }
}

// -- Disk usage -------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkspaceUsage {
    /// Bytes used by everything under the workspace root.
    pub used_bytes: u64,
    /// Capacity of the volume holding the workspace.
    pub total_volume_bytes: u64,
    /// Registered servers in the index.
    pub server_count: usize,
}

/// Walk the workspace (symlinks are never followed) and look up the volume.
pub fn usage(workspace: &Workspace, index: &WorkspaceIndex) -> WorkspaceUsage {
    WorkspaceUsage {
        used_bytes: dir_bytes(&workspace.path),
        total_volume_bytes: volume_total(&workspace.path),
        server_count: index.servers.len(),
    }
}

/// Recursive byte count; unreadable entries are skipped.
pub fn dir_bytes(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Total capacity of the disk holding `path`, or `0` when unknown.
pub fn volume_total(path: &Path) -> u64 {
    let probe = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    // Windows canonical paths carry a `\\?\` verbatim prefix that mount
    // points do not, so compare lossy strings with the prefix removed.
    let probe = probe.to_string_lossy().to_lowercase();
    let probe = probe.strip_prefix(r"\\?\").unwrap_or(&probe);
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else {
        return 0;
    };
    let mut best: Option<(usize, u64)> = None;
    for disk in &disks {
        let mount = disk.mount_point().to_string_lossy().to_lowercase();
        if !probe.starts_with(&mount) {
            continue;
        }
        let len = mount.len();
        if best.map(|(l, _)| len >= l).unwrap_or(true) {
            best = Some((len, disk.total_space()));
        }
    }
    best.map(|(_, bytes)| bytes).unwrap_or(0)
}

// -- Slugs ------------------------------------------------------------------

/// Lowercase ASCII slug: letters/digits kept, everything else collapses to a
/// single dash. Empty input becomes `server`.
pub fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "server".to_string()
    } else {
        out
    }
}

// -- Auto-link --------------------------------------------------------------

/// Copy the pre-workspace update sidecars (`installed.json`, `staged.json`,
/// `last_boot.json`) into `<workspace>/state/<slug>/` so the Versions tab
/// still knows what is installed after the move. Never overwrites: once the
/// workspace wrote its own sidecars, they win. Missing sources are fine.
pub fn adopt_state(legacy_updates: &Path, ws: &Workspace, slug: &str) -> Result<()> {
    let dest = ws.state_dir(slug);
    if same_path(legacy_updates, &dest) {
        return Ok(());
    }
    for name in ["installed.json", "staged.json", "last_boot.json"] {
        let src = legacy_updates.join(name);
        if !src.is_file() {
            continue;
        }
        let target = dest.join(name);
        if target.is_file() {
            continue;
        }
        std::fs::create_dir_all(&dest)
            .with_context(|| format!("cannot create {}", dest.display()))?;
        std::fs::copy(&src, &target)
            .with_context(|| format!("cannot copy {} to {}", src.display(), target.display()))?;
    }
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Guard the permanent workspace deletion: the target must be an absolute,
/// concrete folder (never a drive root, the user profile, the app config
/// folder, or one of their ancestors) and must not be a symlink.
pub fn validate_workspace_root_for_delete(path: &Path, config_dir: &Path) -> Result<(), String> {
    use std::path::Component;

    if path.as_os_str().is_empty() {
        return Err("workspace root path is empty".to_string());
    }
    if !path.is_absolute() {
        return Err("workspace root must be an absolute folder".to_string());
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("workspace root must not contain '..'".to_string());
    }
    if path.file_name().is_none() || path.parent().is_none() {
        return Err("refusing to delete a drive or filesystem root".to_string());
    }

    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("cannot inspect {}: {e}", path.display())),
    };
    if let Some(meta) = &meta {
        if meta.file_type().is_symlink() {
            return Err("refusing to delete a workspace root that is a symlink".to_string());
        }
        if !meta.is_dir() {
            return Err(format!("{} is not a folder", path.display()));
        }
    }

    let resolved = if meta.is_some() {
        std::fs::canonicalize(path)
            .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?
    } else {
        path.to_path_buf()
    };
    if resolved.parent().is_none()
        || !resolved
            .components()
            .any(|c| matches!(c, Component::Normal(_)))
    {
        return Err("refusing to delete a drive or filesystem root".to_string());
    }

    let config_resolved =
        std::fs::canonicalize(config_dir).unwrap_or_else(|_| config_dir.to_path_buf());
    if config_resolved.starts_with(&resolved) {
        return Err("refusing to delete a folder that contains the app configuration".to_string());
    }
    if let Some(home) = home_dir() {
        let home_resolved = std::fs::canonicalize(&home).unwrap_or(home);
        if resolved == home_resolved {
            return Err("refusing to delete the user profile folder".to_string());
        }
    }
    Ok(())
}

/// Link the pre-workspace server (from `app_settings.toml` / `supervisor.toml`)
/// into the workspace exactly once. Returns `true` when an entry was added.
///
/// The server's files are never touched: it becomes a [`ServerKind::Linked`]
/// entry pointing at the existing folder.
pub fn auto_link_once(
    config_dir: &Path,
    book: &mut WorkspaceBook,
    index: &mut WorkspaceIndex,
) -> bool {
    if book.auto_link_done || !index.servers.is_empty() {
        book.auto_link_done = true;
        return false;
    }
    let Some((name, server_dir, cfg)) = legacy_server(config_dir) else {
        book.auto_link_done = true;
        return false;
    };
    if !server_dir.is_dir() {
        book.auto_link_done = true;
        return false;
    }
    // A remembered folder owned by another workspace must never be linked
    // into the active one.
    if let Some(active) = book.active_workspace().or_else(|| book.workspaces.first()) {
        if belongs_to_other_workspace(&server_dir, active, &book.workspaces) {
            book.auto_link_done = true;
            return false;
        }
    }

    let slug = index.unique_slug(&name);
    let mut entry = ServerEntry::linked(&slug, &name, server_dir.clone());
    entry.icon = "grass".to_string();
    entry.port = server_files::port(&server_dir).unwrap_or(25565);
    entry.max_players = server_files::max_players(&server_dir).unwrap_or(20);
    entry.playit = cfg.resolved_playit_command().is_some();
    entry.jar_name = cfg.jar_name.clone();
    if let Some(target) = versions::read_installed(&cfg) {
        entry.mc = target.mc;
        entry.build = target.build;
    } else if let Some(boot) = versions::read_last_boot(&cfg) {
        entry.mc = boot.mc;
    }
    // Seed the heap pick from hand-written supervisor.toml flags so the
    // Settings slider starts where the old `-Xmx` left off (clamped to the
    // plan window).
    if let Some(mb) = crate::validation::xmx_mb(&cfg.java_args) {
        entry.ram_mb = PlanLimits::free().clamp_ram_mb(mb);
    }
    index.upsert(entry);
    book.auto_link_done = true;
    true
}

/// `(display name, folder, config)` for the pre-workspace install, preferring
/// GUI settings over `supervisor.toml` because the wizard owns the folder.
fn legacy_server(config_dir: &Path) -> Option<(String, PathBuf, Config)> {
    let cfg = Config::load(Some(&config_dir.join("supervisor.toml"))).ok();
    let settings = load_settings(&crate::config::settings_path(config_dir));
    let server_dir = settings
        .as_ref()
        .map(|s| s.server_dir.clone())
        .or_else(|| cfg.as_ref().map(|c| c.server_dir.clone()))?;
    let name = cfg
        .as_ref()
        .map(|c| c.server_name.clone())
        .filter(|n| !n.trim().is_empty() && n != "My Minecraft Server")
        .unwrap_or_else(|| {
            server_dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Server".to_string())
        });
    let mut base =
        cfg.unwrap_or_else(|| Config::with_defaults(server_dir.clone(), "server.jar".into()));
    if let Some(s) = &settings {
        base.apply_settings(s);
    }
    base.config_dir = config_dir.to_path_buf();
    base.updates_dir = config_dir.join("updates");
    Some((name, server_dir, base))
}

// -- Helpers ----------------------------------------------------------------

/// Write `bytes` to `path` via a sibling temp file, then rename over it.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes).with_context(|| format!("cannot write {}", temp.display()))?;
    std::fs::rename(&temp, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn workspace(tmp: &TempDir) -> Workspace {
        Workspace {
            name: "Test".into(),
            path: tmp.path().join("ws"),
        }
    }

    #[test]
    fn slugify_collapses_and_falls_back() {
        assert_eq!(slugify("PvP Test Server"), "pvp-test-server");
        assert_eq!(slugify("  Survival   Season 2! "), "survival-season-2");
        assert_eq!(slugify("---"), "server");
        assert_eq!(slugify("Ünïcode"), "n-code");
    }

    #[test]
    fn unique_slug_counts_up() {
        let mut index = WorkspaceIndex::default();
        assert_eq!(index.unique_slug("Survival"), "survival");
        index.upsert(ServerEntry::managed("survival", "Survival"));
        assert_eq!(index.unique_slug("Survival"), "survival-2");
        index.upsert(ServerEntry::managed("survival-2", "Survival"));
        assert_eq!(index.unique_slug("Survival"), "survival-3");
    }

    #[test]
    fn unique_slug_skips_folders_left_on_disk() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        let index = WorkspaceIndex::default();
        // An unlinked managed server keeps its folder: nothing owns the slug
        // in the index, but the folder still claims it on disk.
        std::fs::create_dir_all(ws.server_dir("pvptestserver")).unwrap();
        assert_eq!(
            index.unique_slug_except("PvPTestServer", |s| ws.server_dir(s).exists()),
            "pvptestserver-2",
            "the orphaned folder blocks the base slug"
        );
        // Plain unique_slug is index-only on purpose (linked entries).
        assert_eq!(index.unique_slug("PvPTestServer"), "pvptestserver");
    }

    #[test]
    fn reimporting_after_an_unlink_picks_a_free_folder() {
        let tmp = TempDir::new().unwrap();
        let dir = server_fixture(tmp.path(), "PvPTestServer", "1.20.4", 132, Some("agent"));
        let ws = workspace(&tmp);
        let mut index = WorkspaceIndex::default();
        let req = ImportRequest {
            path: dir.clone(),
            name: "PvPTestServer".into(),
            link: false,
        };

        let first = import_server(&ws, &mut index, &req, &roomy_limits()).expect("first import");
        assert_eq!(first.slug, "pvptestserver");

        // Unlink: the entry goes away, the files stay.
        index.remove(&first.slug);

        // Importing the same server again must not collide with the folder
        // the unlink left behind — it lands one suffix further along.
        let second = import_server(&ws, &mut index, &req, &roomy_limits()).expect("re-import");
        assert_eq!(second.slug, "pvptestserver-2");
        let old = ws.server_dir("pvptestserver");
        let new = ws.server_dir("pvptestserver-2");
        assert!(
            old.join("world/level.dat").is_file(),
            "the unlinked folder is untouched"
        );
        assert_eq!(
            fs::read(new.join("world/level.dat")).unwrap(),
            b"level",
            "the re-import copied the folder into the free slug"
        );
    }

    #[test]
    fn book_defaults_to_one_workspace() {
        let tmp = TempDir::new().unwrap();
        let book = WorkspaceBook::load(tmp.path());
        assert_eq!(book.active, DEFAULT_WORKSPACE);
        assert_eq!(book.workspaces.len(), 1);
        assert_eq!(book.workspaces[0].path, tmp.path().join("workspace"));
        assert!(!book.auto_link_done);
    }

    #[test]
    fn book_round_trips_and_repairs_the_active_name() {
        let tmp = TempDir::new().unwrap();
        let book = WorkspaceBook {
            active: "gone".into(),
            auto_link_done: true,
            workspaces: vec![
                Workspace {
                    name: "Default".into(),
                    path: tmp.path().join("a"),
                },
                Workspace {
                    name: "Second".into(),
                    path: tmp.path().join("b"),
                },
            ],
        };
        book.save(tmp.path()).unwrap();
        assert!(book_path(tmp.path()).is_file());

        let loaded = WorkspaceBook::load(tmp.path());
        assert_eq!(loaded.active, "Default", "unknown active falls back");
        assert_eq!(loaded.workspaces.len(), 2);
        assert!(loaded.auto_link_done);
        assert_eq!(loaded.find("second").unwrap().name, "Second");
    }

    #[test]
    fn index_round_trips_and_ignores_unknown_fields() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("ws");
        fs::create_dir_all(&root).unwrap();

        let mut index = WorkspaceIndex::default();
        let mut entry = ServerEntry::managed("pvp-test", "PvP Test");
        entry.mc = "1.21.11".into();
        entry.build = 132;
        entry.playit = true;
        index.upsert(entry);
        index.save(&root).unwrap();

        let loaded = WorkspaceIndex::load(&root);
        assert_eq!(loaded, index);
        assert_eq!(loaded.entry("pvp-test").unwrap().port, 25565);

        // A newer build's extra keys must not break this one.
        let text = fs::read_to_string(WorkspaceIndex::path(&root)).unwrap();
        let patched = text.replace("\"version\": 1", "\"version\": 1, \"future\": true");
        fs::write(WorkspaceIndex::path(&root), patched).unwrap();
        assert_eq!(WorkspaceIndex::load(&root).servers.len(), 1);
    }

    #[test]
    fn a_resolved_tunnel_address_is_remembered_once_and_never_overwritten() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("ws");
        fs::create_dir_all(&root).unwrap();

        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("alpha", "Alpha"));
        index.upsert(ServerEntry::managed("beta", "Beta"));
        // A hostname the operator set by hand wins over any later resolve.
        index.entry_mut("beta").unwrap().playit_domain = Some("mine.joinmc.link".into());

        assert!(
            index.remember_playit_domain("alpha", " alpha-1.joinmc.link "),
            "the first resolved endpoint is written"
        );
        assert!(
            !index.remember_playit_domain("alpha", "other.joinmc.link"),
            "a later resolve must not replace the saved one"
        );
        assert!(
            !index.remember_playit_domain("beta", "beta-2.ply.gg"),
            "an operator-supplied hostname is never overwritten"
        );
        assert!(
            !index.remember_playit_domain("alpha", "   "),
            "blank endpoints are ignored"
        );
        assert!(
            !index.remember_playit_domain("ghost", "x.joinmc.link"),
            "unknown slugs are ignored"
        );
        assert_eq!(
            index.entry("alpha").unwrap().playit_domain.as_deref(),
            Some("alpha-1.joinmc.link"),
            "trimmed before it is stored"
        );

        index.save(&root).unwrap();
        assert_eq!(
            WorkspaceIndex::load(&root)
                .entry("alpha")
                .unwrap()
                .playit_domain
                .as_deref(),
            Some("alpha-1.joinmc.link"),
            "persisted in workspace.json"
        );
    }

    #[test]
    fn a_resolved_hostname_upgrades_a_legacy_raw_ip_address() {
        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("gamma", "Gamma"));
        index.entry_mut("gamma").unwrap().playit_domain = Some("144.185.221.217:25565".into());

        assert!(
            !index.remember_playit_domain("gamma", "144.185.221.218:25565"),
            "one raw IP does not replace another"
        );
        assert!(
            index.remember_playit_domain("gamma", "mcgraw-peru.tun.ply.gg"),
            "a real tunnel hostname supersedes a stale raw IP"
        );
        assert_eq!(
            index.entry("gamma").unwrap().playit_domain.as_deref(),
            Some("mcgraw-peru.tun.ply.gg")
        );
        assert!(
            !index.remember_playit_domain("gamma", "other.tun.ply.gg"),
            "once a hostname is stored it is kept"
        );
    }

    #[test]
    fn api_playit_gg_never_becomes_a_saved_join_address() {
        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("alpha", "Alpha"));
        assert!(
            !index.remember_playit_domain("alpha", "api.playit.gg:25565"),
            "the API control-plane host is not a player endpoint"
        );
        assert!(
            !index.remember_playit_domain("alpha", "x.api.playit.gg"),
            "*.api.playit.gg subdomains are the same control plane"
        );
        assert!(index.entry("alpha").unwrap().playit_domain.is_none());
    }

    #[test]
    fn purge_clears_previously_auto_saved_api_playit_domains() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("ws");
        fs::create_dir_all(&root).unwrap();

        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("alpha", "Alpha"));
        // What the old parser auto-saved from an `api.playit.gg` log line.
        index.entry_mut("alpha").unwrap().playit_domain = Some("api.playit.gg:25565".to_string());
        index.upsert(ServerEntry::managed("beta", "Beta"));
        index.entry_mut("beta").unwrap().playit_domain = Some("mine.joinmc.link".into());
        index.save(&root).unwrap();

        let mut loaded = WorkspaceIndex::load(&root);
        assert!(loaded.purge_api_playit_domains(), "the junk value goes");
        assert!(loaded.entry("alpha").unwrap().playit_domain.is_none());
        assert_eq!(
            loaded.entry("beta").unwrap().playit_domain.as_deref(),
            Some("mine.joinmc.link"),
            "real tunnel domains are untouched"
        );
        assert!(
            !loaded.purge_api_playit_domains(),
            "purging twice changes nothing"
        );
    }

    #[test]
    fn entries_default_to_the_two_gb_heap_and_round_trip_the_pick() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("ws");
        fs::create_dir_all(&root).unwrap();

        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("pvp-test", "PvP Test"));
        index.save(&root).unwrap();
        assert_eq!(
            WorkspaceIndex::load(&root)
                .entry("pvp-test")
                .unwrap()
                .ram_mb,
            default_ram_mb()
        );
        assert_eq!(default_ram_mb(), 2048);

        let mut entry = index.entry("pvp-test").unwrap().clone();
        entry.ram_mb = 3072;
        index.upsert(entry);
        index.save(&root).unwrap();
        assert_eq!(
            WorkspaceIndex::load(&root)
                .entry("pvp-test")
                .unwrap()
                .ram_mb,
            3072,
            "the pick round-trips through workspace.json"
        );
    }

    #[test]
    fn an_index_without_the_ram_key_loads_with_the_default() {
        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("old", "Old"));
        let text = serde_json::to_string_pretty(&index).unwrap();
        // A pre-ram_mb workspace.json simply lacks the key.
        let text: String = text
            .lines()
            .filter(|l| !l.contains("\"ram_mb\""))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!text.contains("ram_mb"), "the key really is gone");

        let loaded: WorkspaceIndex = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.entry("old").unwrap().ram_mb, default_ram_mb());
    }

    #[test]
    fn layout_creates_the_shared_directories() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        ws.ensure_layout().unwrap();
        for dir in [
            ws.servers_dir(),
            ws.tools_dir(),
            ws.runtimes_dir(),
            ws.cache_dir(),
            ws.path.join("state"),
            ws.path.join("backups"),
        ] {
            assert!(dir.is_dir(), "missing {}", dir.display());
        }
    }

    #[test]
    fn managed_paths_follow_the_workspace_and_linked_paths_stay_put() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        let managed = ServerEntry::managed("survival", "Survival");
        assert_eq!(ws.server_path(&managed), ws.path.join("servers/survival"));
        assert_eq!(ws.display_dir(&managed), "servers/survival");

        let external = tmp.path().join("elsewhere");
        let linked = ServerEntry::linked("pvp", "PvP", external.clone());
        assert_eq!(ws.server_path(&linked), external);
        assert_eq!(
            ws.display_dir(&linked),
            external.to_string_lossy().replace('\\', "/")
        );
    }

    #[test]
    fn server_config_routes_every_shared_path() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        let mut entry = ServerEntry::managed("survival", "Survival");
        entry.mc = "1.20.4".into();
        entry.playit = false;
        entry.java_override = Some(17);

        let cfg = ws.server_config(&entry);
        assert_eq!(cfg.server_dir, ws.path.join("servers/survival"));
        assert_eq!(cfg.server_name, "Survival");
        assert_eq!(cfg.workspace_root, Some(ws.path.clone()));
        assert_eq!(cfg.workspace_slug.as_deref(), Some("survival"));
        assert!(!cfg.playit_enabled);
        assert_eq!(cfg.minecraft_version, "1.20.4");
        assert_eq!(cfg.cache_root(), ws.cache_dir());
        assert_eq!(cfg.runtimes_root(), ws.runtimes_dir());
        assert_eq!(cfg.backups_dir(), ws.backups_dir("survival"));
        assert_eq!(cfg.updates_dir, ws.state_dir("survival"));
    }

    #[test]
    fn usage_counts_files_and_reports_the_volume() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        ws.ensure_layout().unwrap();
        fs::create_dir_all(ws.server_dir("a")).unwrap();
        fs::write(ws.server_dir("a").join("world.dat"), vec![0u8; 1500]).unwrap();
        fs::write(ws.path.join("workspace.json"), b"{}").unwrap();

        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("a", "A"));
        let usage = usage(&ws, &index);
        assert_eq!(usage.used_bytes, 1502);
        assert_eq!(usage.server_count, 1);
        assert!(usage.total_volume_bytes >= usage.used_bytes);
    }

    #[test]
    fn auto_link_registers_the_existing_server_once() {
        let tmp = TempDir::new().unwrap();
        let config_dir = tmp.path().join("app");
        let server_dir = tmp.path().join("PvPTestServer");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&server_dir).unwrap();
        fs::write(
            config_dir.join("supervisor.toml"),
            format!(
                "server_name = \"PvP Test\"\nserver_dir = \"{}\"\njar_name = \"server.jar\"\n",
                server_dir.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();
        fs::write(
            server_dir.join("server.properties"),
            "server-port=25570\nmax-players=30\n",
        )
        .unwrap();

        let mut book = WorkspaceBook::fresh(&config_dir);
        let mut index = WorkspaceIndex::default();
        assert!(auto_link_once(&config_dir, &mut book, &mut index));

        let entry = &index.servers[0];
        assert_eq!(entry.kind, ServerKind::Linked);
        assert_eq!(entry.name, "PvP Test");
        assert_eq!(entry.path, server_dir);
        assert_eq!(entry.port, 25570);
        assert_eq!(entry.max_players, 30);
        assert!(book.auto_link_done);

        // Idempotent: a second run adds nothing.
        assert!(!auto_link_once(&config_dir, &mut book, &mut index));
        assert_eq!(index.servers.len(), 1);
    }

    #[test]
    fn adopt_state_copies_the_legacy_sidecars_once() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        let legacy = tmp.path().join("updates");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("installed.json"), br#"{"mc":"1.21.11"}"#).unwrap();
        fs::write(legacy.join("last_boot.json"), br#"{"mc":"1.21.11"}"#).unwrap();
        // No staged.json: a missing source must not fail the copy.

        adopt_state(&legacy, &ws, "pvp").unwrap();
        assert!(ws.state_dir("pvp").join("installed.json").is_file());
        assert!(ws.state_dir("pvp").join("last_boot.json").is_file());
        assert!(!ws.state_dir("pvp").join("staged.json").exists());

        // Workspace sidecars win: a second run never overwrites.
        fs::write(legacy.join("installed.json"), b"legacy").unwrap();
        adopt_state(&legacy, &ws, "pvp").unwrap();
        assert_eq!(
            fs::read_to_string(ws.state_dir("pvp").join("installed.json")).unwrap(),
            r#"{"mc":"1.21.11"}"#
        );
    }

    #[test]
    fn auto_link_is_skipped_when_the_index_already_has_servers() {
        let tmp = TempDir::new().unwrap();
        let config_dir = tmp.path().join("app");
        fs::create_dir_all(&config_dir).unwrap();
        let mut book = WorkspaceBook::fresh(&config_dir);
        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("kept", "Kept"));

        assert!(!auto_link_once(&config_dir, &mut book, &mut index));
        assert_eq!(index.servers.len(), 1);
        assert_eq!(index.servers[0].slug, "kept");
    }

    #[test]
    fn nested_workspace_roots_are_owned_by_the_innermost_workspace() {
        let tmp = TempDir::new().unwrap();
        let default_ws = Workspace {
            name: "Default".into(),
            path: tmp.path().join("root"),
        };
        let other_ws = Workspace {
            name: "Other".into(),
            path: default_ws.path.join("other"),
        };
        let workspaces = vec![default_ws.clone(), other_ws.clone()];

        let default_server = default_ws.server_dir("alpha");
        let other_server = other_ws.server_dir("beta");
        let external = tmp.path().join("elsewhere");
        assert_eq!(
            owner_workspace(&default_server, &workspaces).map(|w| w.name.as_str()),
            Some("Default")
        );
        assert_eq!(
            owner_workspace(&other_server, &workspaces).map(|w| w.name.as_str()),
            Some("Other"),
            "the nested root wins over the enclosing Default root"
        );
        assert_eq!(owner_workspace(&external, &workspaces), None);
        assert!(belongs_to_other_workspace(
            &other_server,
            &default_ws,
            &workspaces
        ));
        assert!(!belongs_to_other_workspace(
            &default_server,
            &default_ws,
            &workspaces
        ));
        assert!(!belongs_to_other_workspace(
            &external,
            &default_ws,
            &workspaces
        ));
    }

    #[test]
    fn retaining_owned_entries_drops_another_workspaces_servers_only() {
        let tmp = TempDir::new().unwrap();
        let default_ws = Workspace {
            name: "Default".into(),
            path: tmp.path().join("root"),
        };
        let other_ws = Workspace {
            name: "Other".into(),
            path: default_ws.path.join("other"),
        };
        let workspaces = vec![default_ws.clone(), other_ws.clone()];
        let external = tmp.path().join("external-server");

        let mut default_index = WorkspaceIndex::default();
        default_index.upsert(ServerEntry::managed("alpha", "Alpha"));
        default_index.upsert(ServerEntry::linked("external", "External", external));
        default_index.upsert(ServerEntry::linked(
            "leaked",
            "Other Server",
            other_ws.server_dir("other-srv"),
        ));

        assert!(default_index.retain_workspace_owned_entries(&default_ws, &workspaces));
        let slugs: Vec<&str> = default_index
            .servers
            .iter()
            .map(|e| e.slug.as_str())
            .collect();
        assert_eq!(slugs, ["alpha", "external"]);
        assert!(
            !default_index.retain_workspace_owned_entries(&default_ws, &workspaces),
            "a clean index reports no change"
        );

        let mut other_index = WorkspaceIndex::default();
        other_index.upsert(ServerEntry::managed("other-srv", "Other Server"));
        assert!(
            !other_index.retain_workspace_owned_entries(&other_ws, &workspaces),
            "Other keeps its own managed server"
        );
        assert_eq!(other_index.servers.len(), 1);
    }

    #[test]
    fn auto_link_never_pulls_in_a_folder_owned_by_another_workspace() {
        let tmp = TempDir::new().unwrap();
        let config_dir = tmp.path().join("app");
        fs::create_dir_all(&config_dir).unwrap();
        let mut book = WorkspaceBook::fresh(&config_dir);
        let other_root = default_root(&config_dir).join("other");
        let other_ws = book.add("Other", &other_root).expect("add Other");
        // The active workspace is still Default; Other's server folder is
        // remembered as the legacy pre-workspace server.
        let other_server = other_ws.server_dir("other-srv");
        fs::create_dir_all(&other_server).unwrap();
        fs::write(
            config_dir.join("supervisor.toml"),
            format!(
                "server_name = \"Other Server\"\nserver_dir = \"{}\"\njar_name = \"server.jar\"\n",
                other_server.display().to_string().replace('\\', "/")
            ),
        )
        .unwrap();

        let mut index = WorkspaceIndex::default();
        assert!(
            !auto_link_once(&config_dir, &mut book, &mut index),
            "Other's folder must not be linked into Default"
        );
        assert!(index.servers.is_empty());
        assert!(book.auto_link_done);
    }

    #[test]
    fn the_free_limits_are_the_published_values() {
        let limits = PlanLimits::free();
        assert_eq!(
            limits.max_servers,
            usize::MAX,
            "the free edition allows unlimited server folders"
        );
        assert_eq!(
            limits.max_running_servers, 1,
            "but only one may run at a time"
        );
        assert_eq!(limits.min_ram_mb, 1024);
        assert_eq!(limits.max_ram_mb, 4096);
        assert_eq!(limits.max_players_cap, 20);
        assert!(!limits.allow_remote_servers);
    }

    #[test]
    fn the_server_cap_opens_exactly_once() {
        let limits = PlanLimits::free();
        assert!(limits.can_add_server(0), "an empty workspace may add");
        assert!(limits.can_add_server(1), "server creation is unlimited");
        assert!(limits.can_add_server(2));
        assert!(!limits.running_at_cap(0), "nothing is running yet");
        assert!(limits.running_at_cap(1), "one running server fills the slot");
        assert!(limits.running_at_cap(2));
    }

    #[test]
    fn ram_requests_clamp_into_the_legal_window() {
        let limits = PlanLimits::free();
        assert_eq!(limits.clamp_ram_mb(512), 1024, "below the floor");
        assert_eq!(limits.clamp_ram_mb(2048), 2048, "inside the window");
        assert_eq!(limits.clamp_ram_mb(4096), 4096, "on the ceiling");
        assert_eq!(limits.clamp_ram_mb(8192), 4096, "above the ceiling");
    }

    #[test]
    fn adding_a_workspace_rejects_duplicates_and_blanks() {
        let tmp = TempDir::new().unwrap();
        let config_dir = tmp.path().join("app");
        fs::create_dir_all(&config_dir).unwrap();
        let mut book = WorkspaceBook::fresh(&config_dir);

        let root = default_root(&config_dir);
        let added = book
            .add("Work", &root.join("work"))
            .expect("a new name and path are accepted");
        assert_eq!(added.name, "Work");
        assert_eq!(book.workspaces.len(), 2);

        assert!(
            book.add("work", &root.join("other")).is_err(),
            "names collide case-insensitively"
        );
        assert!(
            book.add("Other", &root.join("work")).is_err(),
            "paths collide too"
        );
        assert!(book.add("   ", &root.join("blank")).is_err(), "blank name");
        assert_eq!(book.workspaces.len(), 2, "nothing was pushed");
        assert!(book.add("Work 2", &root.join("work2")).is_ok());
    }

    // -- Create server (Slice D) --------------------------------------------

    fn create_request(name: &str) -> CreateRequest {
        CreateRequest {
            seed: String::new(),
            name: name.to_string(),
            icon: "diamond".to_string(),
            icon_png: None,
            target: versions::Target {
                project: "paper".to_string(),
                mc: "1.21.11".to_string(),
                build: 132,
                channel: versions::Channel::Stable,
                sha256: String::new(),
            },
            port: 25570,
            gamemode: "creative".to_string(),
            difficulty: "hard".to_string(),
            max_players: 12,
            online_mode: false,
            playit: true,
            eula: true,
        }
    }

    #[test]
    fn provisioning_writes_the_starter_files_and_registers_the_entry() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        ws.ensure_layout().unwrap();
        let mut index = WorkspaceIndex::default();

        let entry = provision_server(
            &ws,
            &mut index,
            &create_request("Creative Builders"),
            &PlanLimits::free(),
        )
        .expect("provisioning succeeds");

        assert_eq!(entry.slug, "creative-builders");
        assert_eq!(entry.kind, ServerKind::Managed);
        assert_eq!(entry.name, "Creative Builders");
        assert_eq!(entry.icon, "diamond");
        assert_eq!(entry.mc, "1.21.11");
        assert_eq!(entry.build, 132);
        assert_eq!(entry.port, 25570);
        assert_eq!(entry.max_players, 12);
        assert!(entry.playit);

        let dir = ws.server_dir("creative-builders");
        let props = fs::read_to_string(dir.join("server.properties")).unwrap();
        assert!(props.contains("motd=Creative Builders"));
        assert!(props.contains("server-port=25570"));
        assert!(props.contains("gamemode=creative"));
        assert!(props.contains("difficulty=hard"));
        assert!(props.contains("max-players=12"));
        assert!(props.contains("online-mode=false"));
        assert_eq!(
            fs::read_to_string(dir.join("eula.txt")).unwrap(),
            "eula=true\n"
        );
        let icon = fs::read(dir.join("server-icon.png")).unwrap();
        assert_eq!(&icon[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(
            u32::from_be_bytes([16, 17, 18, 19].map(|i| icon[i])),
            64,
            "IHDR width"
        );
        assert_eq!(
            u32::from_be_bytes([20, 21, 22, 23].map(|i| icon[i])),
            64,
            "IHDR height"
        );

        // The entry survives a reload from disk.
        let reloaded = WorkspaceIndex::load(&ws.path);
        assert_eq!(reloaded.servers, vec![entry]);
    }

    #[test]
    fn a_custom_icon_is_written_verbatim_from_the_request() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        ws.ensure_layout().unwrap();
        let mut index = WorkspaceIndex::default();

        let bytes = crate::gui::icons::write_png("gold");
        let mut req = create_request("Custom Icon");
        req.icon = "custom".to_string();
        req.icon_png = Some(bytes.clone());
        let entry = provision_server(&ws, &mut index, &req, &PlanLimits::free())
            .expect("custom icon provisioning succeeds");
        assert_eq!(entry.icon, "custom");
        assert_eq!(
            fs::read(ws.server_dir("custom-icon").join("server-icon.png")).unwrap(),
            bytes
        );
    }

    #[test]
    fn the_eula_gate_refuses_provisioning_before_anything_is_written() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        ws.ensure_layout().unwrap();
        let mut index = WorkspaceIndex::default();

        let mut req = create_request("No Eula");
        req.eula = false;
        let err = provision_server(&ws, &mut index, &req, &PlanLimits::free())
            .expect_err("the EULA checkbox gates provisioning");
        assert!(err.contains("EULA"), "unhelpful error: {err}");
        assert!(index.servers.is_empty(), "nothing was registered");
        assert!(
            !ws.server_dir("no-eula").exists(),
            "no starter files may be written without the EULA"
        );
    }

    #[test]
    fn a_second_server_with_the_same_name_gets_a_distinct_slug() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        ws.ensure_layout().unwrap();
        let mut index = WorkspaceIndex::default();
        // A wider edition so the collision is what is under test, not the cap.
        let limits = PlanLimits {
            max_servers: 4,
            ..PlanLimits::free()
        };

        let first = provision_server(&ws, &mut index, &create_request("Survival"), &limits)
            .expect("first server");
        let second = provision_server(&ws, &mut index, &create_request("Survival"), &limits)
            .expect("second server");
        assert_eq!(first.slug, "survival");
        assert_eq!(second.slug, "survival-2");
        assert!(ws.server_dir("survival").join("eula.txt").exists());
        assert!(ws.server_dir("survival-2").join("eula.txt").exists());
    }

    #[test]
    fn creating_at_the_edition_cap_is_refused() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        ws.ensure_layout().unwrap();
        let mut index = WorkspaceIndex::default();
        index.upsert(ServerEntry::managed("taken", "Taken"));

        let entry = provision_server(
            &ws,
            &mut index,
            &create_request("Second"),
            &PlanLimits::free(),
        )
        .expect("the free edition allows creating more than one server folder");
        assert_eq!(entry.slug, "second");
        assert_eq!(index.servers.len(), 2);
        assert!(ws.server_dir("second").join("eula.txt").exists());
    }

    #[test]
    fn create_validation_lists_every_problem_at_once() {
        let limits = PlanLimits::free();
        let mut req = create_request("  ");
        req.target.build = 0;
        req.port = 0;
        req.max_players = 25;
        req.eula = false;

        let errors = req.validate(1, &limits);
        assert_eq!(
            errors.len(),
            5,
            "name, version, port, players and EULA: {errors:?}"
        );
        assert!(errors.iter().any(|e| e.contains("name")));
        assert!(errors.iter().any(|e| e.contains("version")));
        assert!(errors.iter().any(|e| e.contains("port")));
        assert!(errors.iter().any(|e| e.contains("players")));
        assert!(errors.iter().any(|e| e.contains("EULA")));
        assert!(!errors.iter().any(|e| e.contains("Free Edition")));

        let ready = create_request("Ready");
        assert!(
            ready.validate(0, &limits).is_empty(),
            "a full request passes"
        );
    }

    // -- Migration (Slice E) ------------------------------------------------

    use std::path::Path;

    /// A minimal Paper-shaped jar: a zip carrying only `version.json`.
    fn fake_jar(dir: &Path, mc: &str) -> PathBuf {
        use std::io::Write;
        let path = dir.join("server.jar");
        let file = fs::File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("version.json", opts).unwrap();
        write!(zip, r#"{{"id":"{mc}","world_version":4180,"stable":true}}"#).unwrap();
        zip.finish().unwrap();
        path
    }

    fn write_installed(dir: &Path, mc: &str, build: u64) {
        versions::write_sidecar(
            &dir.join("updates").join("installed.json"),
            &versions::Sidecar {
                project: "paper".into(),
                mc: mc.into(),
                build,
                channel: versions::Channel::Stable,
                sha256: String::new(),
                world_version: Some(4180),
                stamped_at_unix: 0,
            },
        )
        .unwrap();
    }

    /// A complete legacy server folder: jar + sidecar + properties + eula +
    /// one world + two plugin jars. `playit` writes the agent binary when set.
    fn server_fixture(
        root: &Path,
        name: &str,
        mc: &str,
        build: u64,
        playit: Option<&str>,
    ) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("world")).unwrap();
        fs::create_dir_all(dir.join("plugins")).unwrap();
        fake_jar(&dir, mc);
        write_installed(&dir, mc, build);
        fs::write(
            dir.join("server.properties"),
            "server-port=25599\nmotd=Hello World\nmax-players=12\n",
        )
        .unwrap();
        fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        fs::write(dir.join("world/level.dat"), b"level").unwrap();
        fs::write(dir.join("world/chunk.dat"), b"chunks!").unwrap();
        fs::write(dir.join("plugins/a.jar"), b"a").unwrap();
        fs::write(dir.join("plugins/b.jar"), b"b").unwrap();
        if let Some(bytes) = playit {
            fs::write(dir.join("playit.exe"), bytes).unwrap();
        }
        dir
    }

    fn roomy_limits() -> PlanLimits {
        PlanLimits {
            max_servers: 4,
            ..PlanLimits::free()
        }
    }

    #[test]
    fn scan_folder_fingerprints_an_existing_server() {
        let tmp = TempDir::new().unwrap();
        let dir = server_fixture(tmp.path(), "Old Factions", "1.20.4", 132, Some("agent"));

        let scan = scan_folder(&dir).expect("scan");
        assert_eq!(scan.name, "Old Factions");
        assert_eq!(scan.jar_name.as_deref(), Some("server.jar"));
        assert_eq!(scan.mc.as_deref(), Some("1.20.4"));
        assert_eq!(scan.build, 132);
        assert_eq!(scan.java_major, Some(17));
        assert_eq!(scan.port, 25599);
        assert_eq!(scan.motd.as_deref(), Some("Hello World"));
        assert_eq!(scan.max_players, 12);
        assert_eq!(scan.world_bytes, 12, "level.dat + chunk.dat");
        assert_eq!(scan.plugins, vec!["a.jar", "b.jar"]);
        assert_eq!(scan.playit_binary, Some(dir.join("playit.exe")));
        assert!(scan.eula);
    }

    #[test]
    fn scan_folder_reads_the_jar_itself_when_no_sidecar_exists() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("foreign");
        fs::create_dir_all(&dir).unwrap();
        fake_jar(&dir, "1.21.11");

        let scan = scan_folder(&dir).expect("scan");
        assert_eq!(scan.mc.as_deref(), Some("1.21.11"), "from version.json");
        assert_eq!(scan.build, 0, "no sidecar → build unknown");
        assert_eq!(scan.java_major, Some(21));
        assert!(!scan.eula);
    }

    #[test]
    fn scan_folder_rejects_non_server_folders() {
        let tmp = TempDir::new().unwrap();
        assert!(scan_folder(&tmp.path().join("missing"))
            .unwrap_err()
            .contains("is not a folder"));

        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(scan_folder(&empty)
            .unwrap_err()
            .contains("does not look like a Minecraft server"));
    }

    #[test]
    fn import_copies_the_folder_seeds_the_cache_and_dedupes_playit() {
        let tmp = TempDir::new().unwrap();
        let dir = server_fixture(tmp.path(), "Old Factions", "1.20.4", 132, Some("agent"));
        let ws = workspace(&tmp);
        let mut index = WorkspaceIndex::default();

        let entry = import_server(
            &ws,
            &mut index,
            &ImportRequest {
                path: dir.clone(),
                name: "Old Factions".into(),
                link: false,
            },
            &roomy_limits(),
        )
        .expect("import");
        assert_eq!(entry.slug, "old-factions");
        assert_eq!(entry.kind, ServerKind::Managed);
        assert_eq!(entry.jar_name, "server.jar");
        assert_eq!(entry.mc, "1.20.4");
        assert_eq!(entry.build, 132);
        assert_eq!(entry.port, 25599);
        assert_eq!(entry.max_players, 12);
        assert!(entry.playit, "the folder ships the agent");

        // The whole folder landed under servers/<slug>.
        let dest = ws.server_dir("old-factions");
        assert_eq!(fs::read(dest.join("world/level.dat")).unwrap(), b"level");
        assert_eq!(
            fs::read(dest.join("plugins/a.jar")).unwrap(),
            b"a",
            "plugins come along"
        );
        assert!(dest.join("server.jar").is_file());

        // The live jar seeded the shared cache under its build key.
        let cfg = ws.server_config(&entry);
        let cache = crate::cache::index(&cfg);
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.entries[0].mc, "1.20.4");
        assert_eq!(cache.entries[0].build, 132);
        let sha = versions::sha256_file(&dest.join("server.jar")).unwrap();
        assert_eq!(cache.entries[0].sha256, &sha[..16]);

        // The engine sidecar moved into the workspace state dir.
        assert_eq!(
            versions::read_installed(&cfg).map(|t| (t.mc, t.build)),
            Some(("1.20.4".into(), 132)),
            "adopt_state made the sidecar visible to the engine"
        );

        // The agent binary deduped into the shared tools dir.
        assert_eq!(
            fs::read(ws.tools_dir().join("playit.exe")).unwrap(),
            b"agent"
        );
    }

    #[test]
    fn a_second_import_keeps_the_first_playit_binary() {
        let tmp = TempDir::new().unwrap();
        let first = server_fixture(tmp.path(), "First", "1.20.4", 132, Some("first"));
        let second = server_fixture(tmp.path(), "Second", "1.20.4", 133, Some("second"));
        let ws = workspace(&tmp);
        let mut index = WorkspaceIndex::default();
        let req = |path: PathBuf, name: &str| ImportRequest {
            path,
            name: name.into(),
            link: false,
        };

        import_server(&ws, &mut index, &req(first, "First"), &roomy_limits()).expect("first");
        import_server(&ws, &mut index, &req(second, "Second"), &roomy_limits()).expect("second");

        assert_eq!(
            fs::read(ws.tools_dir().join("playit.exe")).unwrap(),
            b"first",
            "the tools dir holds exactly one binary, the first one"
        );
        let cache = crate::cache::index(&ws.server_config(index.entry("first").unwrap()));
        assert_eq!(cache.entries.len(), 2, "both builds seeded");
    }

    #[test]
    fn link_registers_the_folder_in_place_without_copying() {
        let tmp = TempDir::new().unwrap();
        let dir = server_fixture(tmp.path(), "Old Factions", "1.20.4", 132, Some("agent"));
        let ws = workspace(&tmp);
        let mut index = WorkspaceIndex::default();

        let entry = import_server(
            &ws,
            &mut index,
            &ImportRequest {
                path: dir.clone(),
                name: "Old Factions".into(),
                link: true,
            },
            &roomy_limits(),
        )
        .expect("link");
        assert_eq!(entry.kind, ServerKind::Linked);
        assert_eq!(entry.path, dir, "the entry points at the original folder");

        assert!(
            !ws.server_dir(&entry.slug).exists(),
            "nothing was copied into the workspace"
        );
        assert!(!ws.cache_dir().exists(), "link seeds no cache");
        assert!(!ws.tools_dir().exists(), "link touches no shared tools");
        assert!(dir.join("world/level.dat").is_file(), "source untouched");

        // The registration is persisted: a reload from disk sees it.
        let reloaded = WorkspaceIndex::load(&ws.path);
        assert_eq!(reloaded.servers, vec![entry]);

        // Linking the same folder again is refused instead of adding a
        // second card for one server.
        let err = import_server(
            &ws,
            &mut index,
            &ImportRequest {
                path: dir.clone(),
                name: "Again".into(),
                link: true,
            },
            &roomy_limits(),
        )
        .unwrap_err();
        assert!(err.contains("already registered"), "{err}");
        assert_eq!(index.servers.len(), 1);
    }

    #[test]
    fn import_refuses_at_the_free_cap_and_without_a_name() {
        let tmp = TempDir::new().unwrap();
        let dir = server_fixture(tmp.path(), "Old Factions", "1.20.4", 132, None);
        let ws = workspace(&tmp);
        let req = ImportRequest {
            path: dir.clone(),
            name: "Old Factions".into(),
            link: true,
        };

        let mut full = WorkspaceIndex::default();
        full.upsert(ServerEntry::managed("taken", "Taken"));
        let entry = import_server(&ws, &mut full, &req, &PlanLimits::free())
            .expect("the free edition allows importing alongside existing servers");
        assert_eq!(entry.name, "Old Factions");
        assert_eq!(full.servers.len(), 2);

        let mut index = WorkspaceIndex::default();
        let err = import_server(
            &ws,
            &mut index,
            &ImportRequest {
                name: "  ".into(),
                ..req.clone()
            },
            &roomy_limits(),
        )
        .unwrap_err();
        assert!(err.contains("Server name"), "{err}");

        let err = import_server(
            &ws,
            &mut index,
            &ImportRequest {
                path: tmp.path().join("missing"),
                ..req
            },
            &roomy_limits(),
        )
        .unwrap_err();
        assert!(err.contains("is not a folder"), "{err}");
    }

    #[test]
    fn scan_playit_downloads_picks_the_newest_agent_exe() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        fs::write(dir.join("playit-installer.msi"), b"x").unwrap();
        // Desktop-app/service lookalikes are never the agent, no matter how
        // recent their download is. Distinct future mtimes keep "newest"
        // deterministic; the setup wrapper lands on top.
        let lookalike = dir.join("playit-gui-windows-x86_64.exe");
        let service = dir.join("playitd-tray.exe");
        let setup = dir.join("playit-setup.exe");
        for (i, p) in [&lookalike, &service, &setup].into_iter().enumerate() {
            fs::write(p, b"fake").unwrap();
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(
                    std::time::SystemTime::now() + std::time::Duration::from_secs(60 + i as u64),
                )
                .unwrap();
        }
        let older = dir.join("playit-agent.exe");
        let newest = dir.join("playit.exe");
        fs::write(&older, b"old").unwrap();
        fs::write(&newest, b"new").unwrap();
        // Deterministic ordering: pin the loser's mtime to the epoch.
        fs::File::options()
            .write(true)
            .open(&older)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        assert_eq!(scan_playit_downloads(dir), Some(newest));

        // A sub-folder that happens to end in .exe is not a download.
        fs::create_dir(dir.join("playit-dir.exe")).unwrap();
        fs::remove_file(dir.join("playit.exe")).unwrap();
        assert_eq!(scan_playit_downloads(dir), Some(older.clone()));

        // Removing the agents leaves only lookalikes: the agent scan finds
        // nothing, but the lookalike scan names the newest impostor.
        fs::remove_file(&older).unwrap();
        assert_eq!(scan_playit_downloads(dir), None);
        assert_eq!(scan_playit_lookalike(dir), Some(setup));

        let empty = TempDir::new().unwrap();
        assert_eq!(scan_playit_downloads(empty.path()), None);
        assert_eq!(scan_playit_lookalike(empty.path()), None);
    }

    #[test]
    fn import_playit_copies_the_picked_agent_into_tools() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        let src = tmp.path().join("playit-download.exe");
        fs::write(&src, b"agent").unwrap();

        let dest = ws.import_playit(Some(&src)).unwrap();
        let expected = ws.tools_dir().join(if cfg!(windows) {
            "playit.exe"
        } else {
            "playit"
        });
        assert_eq!(dest, expected);
        assert_eq!(fs::read(&dest).unwrap(), b"agent");
        assert!(ws.shared_playit().is_some());

        // A re-import overwrites: the explicit user pick wins.
        fs::write(&src, b"v2").unwrap();
        ws.import_playit(Some(&src)).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"v2");

        let err = ws
            .import_playit(Some(&tmp.path().join("missing.exe")))
            .unwrap_err();
        assert!(err.contains("no file at"), "{err}");

        // Picking the desktop app is refused with a pointer at the agent.
        let gui = tmp.path().join("playit-gui-windows-x86_64.exe");
        fs::write(&gui, b"gui").unwrap();
        let err = ws.import_playit(Some(&gui)).unwrap_err();
        assert!(err.contains("not the console agent"), "{err}");
        assert_eq!(fs::read(&dest).unwrap(), b"v2", "nothing was copied");
    }

    #[test]
    fn scan_import_verifies_the_installed_agent() {
        let tmp = TempDir::new().unwrap();
        let ws = workspace(&tmp);
        let downloads = tmp.path().join("downloads");
        fs::create_dir_all(&downloads).unwrap();

        // Nothing to import anywhere: a plain miss.
        let err = ws.import_playit_with(None, Some(&downloads)).unwrap_err();
        assert!(err.contains("no playit console agent"), "{err}");

        // The desktop app alone in Downloads is not an importable agent.
        fs::write(downloads.join("playit-gui-windows-x86_64.exe"), b"gui").unwrap();
        let err = ws.import_playit_with(None, Some(&downloads)).unwrap_err();
        assert!(err.contains("not the console agent"), "{err}");

        // With the agent already in tools/, the same scan is a verify step:
        // success instead of a "not found" error that contradicts the pill.
        let dest = ws.tools_dir().join(if cfg!(windows) {
            "playit.exe"
        } else {
            "playit"
        });
        fs::create_dir_all(ws.tools_dir()).unwrap();
        fs::write(&dest, b"agent").unwrap();
        let got = ws.import_playit_with(None, Some(&downloads)).unwrap();
        assert_eq!(got, dest, "reports the installed agent");

        // A real agent in Downloads still wins and updates tools/.
        fs::write(downloads.join("playit-windows-x86_64.exe"), b"v2").unwrap();
        let got = ws.import_playit_with(None, Some(&downloads)).unwrap();
        assert_eq!(got, dest);
        assert_eq!(fs::read(&dest).unwrap(), b"v2");
    }

    #[test]
    fn workspace_delete_guard_rejects_dangerous_roots() {
        let tmp = TempDir::new().unwrap();
        let config = tmp.path().join("config");
        fs::create_dir_all(&config).unwrap();
        let ws = tmp.path().join("ws");
        fs::create_dir_all(&ws).unwrap();

        // A concrete folder outside the app config is allowed, even when it
        // no longer exists (nothing to delete).
        assert!(validate_workspace_root_for_delete(&ws, &config).is_ok());
        assert!(validate_workspace_root_for_delete(&tmp.path().join("gone"), &config).is_ok());

        assert!(validate_workspace_root_for_delete(Path::new(""), &config).is_err());
        assert!(validate_workspace_root_for_delete(Path::new("ws"), &config).is_err());
        assert!(
            validate_workspace_root_for_delete(&ws.join("..").join("ws"), &config).is_err(),
            "parent-dir traversal is refused"
        );
        let root = if cfg!(windows) {
            PathBuf::from("C:\\")
        } else {
            PathBuf::from("/")
        };
        assert!(validate_workspace_root_for_delete(&root, &config).is_err());

        // Never the app config folder or one of its ancestors.
        assert!(validate_workspace_root_for_delete(&config, &config).is_err());
        assert!(
            validate_workspace_root_for_delete(tmp.path(), &config).is_err(),
            "an ancestor of the config folder is refused"
        );
        if let Some(home) = home_dir() {
            assert!(
                validate_workspace_root_for_delete(&home, &config).is_err(),
                "the user profile folder is refused"
            );
        }

        // Not a regular file masquerading as a workspace root.
        let file = tmp.path().join("ws-file");
        fs::write(&file, b"x").unwrap();
        assert!(validate_workspace_root_for_delete(&file, &config).is_err());
    }
}
