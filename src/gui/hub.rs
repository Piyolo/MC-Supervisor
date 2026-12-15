//! Photoshop-style **Home & Projects** hub: the app's landing screen.
//!
//! The hub is pure presentation. It reads a [`HubSnapshot`] published by the
//! worker (workspace + entries + live statuses + disk usage) and returns
//! [`Action`]s for the shell to translate into `EngineCmd`s — nothing here
//! talks to the worker or the filesystem directly.
//!
//! Palette, spacing and card anatomy follow
//! `mc_supervisor_projects_hub_workspace_prototype.html`.

use std::path::PathBuf;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};

use super::icons;
use crate::gui::worker::{HubCounts, HubSnapshot, ServerStatus};
use crate::java;
use crate::process::ServerState;
use crate::versions::{self, Build, VersionGroup};
use crate::workspace::{
    slugify, BackupRow, CreateRequest, ImportRequest, JdkRow, PlanLimits, ScanReport, ServerEntry,
    ServerKind, Workspace, WorkspaceUsage,
};

// ---------------------------------------------------------------------------
// Palette (the hub's, alongside the dashboard's older tones in `theme`)
// ---------------------------------------------------------------------------

/// App canvas behind every hub surface.
pub const CANVAS: Color32 = Color32::from_rgb(11, 15, 20);
/// Sidebar / header surface.
pub const PANEL: Color32 = Color32::from_rgb(17, 22, 31);
/// Sidebar hairline.
pub const PANEL_BORDER: Color32 = Color32::from_rgb(30, 38, 52);
/// Card surface.
pub const CARD: Color32 = Color32::from_rgb(21, 28, 39);
/// Card surface while hovered.
pub const CARD_HOVER: Color32 = Color32::from_rgb(25, 34, 48);
/// Card hairline.
pub const CARD_BORDER: Color32 = Color32::from_rgb(34, 44, 60);
/// Card hairline while hovered.
pub const CARD_BORDER_HOVER: Color32 = Color32::from_rgb(50, 65, 88);
/// Well / input surface (darker than a card).
pub const WELL: Color32 = Color32::from_rgb(14, 19, 27);
/// Primary accent: managed servers, the create tile, the storage bar.
pub const EMERALD: Color32 = Color32::from_rgb(16, 185, 129);
/// Accent hover.
pub const EMERALD_HOVER: Color32 = Color32::from_rgb(5, 150, 105);
/// Linked external folders.
pub const AMBER: Color32 = Color32::from_rgb(245, 158, 11);
/// Tunnel / network line.
pub const SKY: Color32 = Color32::from_rgb(56, 189, 248);
/// Create-tile accent (the prototype's teal).
pub const TEAL: Color32 = Color32::from_rgb(20, 184, 166);
/// Primary text.
pub const TEXT: Color32 = Color32::from_rgb(241, 245, 249);
/// Secondary text.
pub const TEXT_MUTED: Color32 = Color32::from_rgb(148, 163, 184);
/// Tertiary text (paths, timestamps).
pub const TEXT_DIM: Color32 = Color32::from_rgb(100, 116, 139);

/// Fixed project-card height. Every line inside truncates instead of
/// wrapping, so one number keeps the grid's rows aligned. Sized so the
/// footer buttons land inside the border at the app's theme metrics.
const CARD_HEIGHT: f32 = 320.0;

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

/// The hub's left rail. Every entry is a real destination: `Projects` is the
/// card grid, the rest are honest panes (filled in by later slices).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HubTab {
    #[default]
    Projects,
    Migration,
    Runtimes,
    Tunnels,
    Backups,
    Settings,
}

impl HubTab {
    pub const ALL: [HubTab; 6] = [
        HubTab::Projects,
        HubTab::Migration,
        HubTab::Runtimes,
        HubTab::Tunnels,
        HubTab::Backups,
        HubTab::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HubTab::Projects => "Home & Projects",
            HubTab::Migration => "Migration Assistant",
            HubTab::Runtimes => "Java Runtimes",
            HubTab::Tunnels => "Playit Tunnels",
            HubTab::Backups => "Workspace Backups",
            HubTab::Settings => "App Settings",
        }
    }

    /// The vector glyph drawn left of this tab's sidebar row.
    fn nav_icon(self) -> icons::NavIcon {
        match self {
            HubTab::Projects => icons::NavIcon::Grid,
            HubTab::Migration => icons::NavIcon::ImportFolder,
            HubTab::Runtimes => icons::NavIcon::Terminal,
            HubTab::Tunnels => icons::NavIcon::Globe,
            HubTab::Backups => icons::NavIcon::SnapshotClock,
            HubTab::Settings => icons::NavIcon::Sliders,
        }
    }

    /// One-line description for a pane that has no content yet.
    pub fn blurb(self) -> &'static str {
        match self {
            HubTab::Projects => "",
            HubTab::Migration => {
                "Scan an existing server folder and bring it into this workspace, \
                 or link it in place without moving a byte."
            }
            HubTab::Runtimes => {
                "Minecraft needs Java to run. Servers use Java installed on this \
                 computer, or Eclipse Temurin JDKs downloaded into <workspace>/runtimes."
            }
            HubTab::Tunnels => {
                "The shared <workspace>/tools/playit.exe agent and the tunnel \
                 address each running server publishes."
            }
            HubTab::Backups => {
                "World snapshots taken before version switches and restores, \
                 one folder per server."
            }
            HubTab::Settings => "Active workspace root, edition limits and app preferences.",
        }
    }
}

// ---------------------------------------------------------------------------
// Card model
// ---------------------------------------------------------------------------

/// One row of the card grid: an entry joined with its live status.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub slug: String,
    pub name: String,
    pub kind: ServerKind,
    pub state: ServerState,
    pub players: usize,
    pub max_players: u32,
    pub mc: String,
    pub build: u64,
    pub port: u16,
    pub playit: bool,
    pub tunnel: String,
    /// Workspace-relative for managed servers, absolute for linked folders.
    pub directory: String,
    /// Unix seconds of the last dashboard visit (0 = never).
    pub last_active: u64,
    /// Icon preset key, or `custom` when a real PNG owns the tile.
    pub icon: String,
}

impl Card {
    /// Join an index entry with its live status. A missing status (the
    /// worker has not published a snapshot yet) reads as OFFLINE.
    fn new(entry: &ServerEntry, status: Option<&ServerStatus>, directory: String) -> Card {
        let playit = status.map(|s| s.playit.clone()).unwrap_or_default();
        Card {
            slug: entry.slug.clone(),
            name: entry.name.clone(),
            kind: entry.kind,
            state: status.map(|s| s.state).unwrap_or(ServerState::Offline),
            players: status.map(|s| s.players).unwrap_or(0),
            max_players: entry.max_players,
            mc: entry.mc.clone(),
            build: entry.build,
            port: entry.port,
            playit: entry.playit,
            // Join Address shown on the card: the operator's custom hostname
            // first, then whatever the tunnel agent published (a real tunnel
            // hostname supersedes any legacy raw-IP fallback).
            tunnel: crate::tunnel::preferred_join_address(
                entry.playit_domain.as_deref(),
                playit.best_address(),
            )
            .unwrap_or_default(),
            directory: win_path(&directory),
            last_active: entry.last_active,
            icon: icons::normalize(&entry.icon),
        }
    }

    pub fn online(&self) -> bool {
        self.state != ServerState::Offline
    }

    pub fn managed(&self) -> bool {
        self.kind == ServerKind::Managed
    }

    /// Java major the entry's Minecraft version needs (17/21/25…).
    pub fn java_major(&self) -> u32 {
        java::required_java(&self.mc)
    }

    /// `Paper 1.21.11 (build 132) • Java 21`, dropping the build when the
    /// folder never recorded one (linked vanilla/spigot servers).
    pub fn version_line(&self) -> String {
        let java = self.java_major();
        if self.build > 0 {
            format!("Paper {} (build {}) • Java {java}", self.mc, self.build)
        } else if self.mc.is_empty() {
            format!("Unknown version • Java {java}")
        } else {
            format!("Paper {} • Java {java}", self.mc)
        }
    }

    /// The network row: a live tunnel address when the agent published one,
    /// otherwise the plain port line.
    pub fn network_line(&self) -> String {
        if self.online() && self.playit && !self.tunnel.is_empty() {
            format!("Tunnel: {}", self.tunnel)
        } else {
            format!(
                "Port: {}{}",
                self.port,
                if self.playit { "" } else { " • Playit Off" }
            )
        }
    }

    /// Search haystack: name, version, jar and directory.
    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        self.name.to_ascii_lowercase().contains(query)
            || self.mc.to_ascii_lowercase().contains(query)
            || self.directory.to_ascii_lowercase().contains(query)
    }
}

// ---------------------------------------------------------------------------
// State & actions
// ---------------------------------------------------------------------------

/// A destructive card-menu choice waiting for confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    /// Registered entry: files stay, the workspace stops tracking them.
    Unlink(String),
    /// Managed server: entry *and* `<workspace>/servers/<slug>` go.
    Delete(String),
}

/// What the shell should do after a frame of hub UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Attach the dashboard to a server (`EngineCmd::Focus`) and open it.
    Open(String),
    /// Focus a server *without* leaving the hub (a card click).
    Focus(String),
    /// Show the server's folder in the OS file manager.
    Reveal(String),
    /// Show an arbitrary folder in the OS file manager (e.g. `tools/`).
    RevealPath(String),
    Start(String),
    Stop(String),
    Unlink(String),
    Delete(String),
    SwitchWorkspace(String),
    /// Register a new workspace under the workspace root.
    CreateWorkspace(String),
    SetTab(HubTab),
    /// Open the inline Create Server panel (Slice D).
    OpenCreate,
    /// Open the onboarding wizard to import an existing folder.
    OpenImport,
    /// Fetch the build list for one Minecraft version (create panel).
    FetchBuilds(String),
    /// Provision a fresh managed server and install its jar.
    Create(CreateRequest),
    /// Migration Assistant: fingerprint an existing server folder.
    ScanFolder(String),
    /// Migration Assistant: bring the scanned folder into the workspace.
    Migrate(ImportRequest),
    /// Global Java Runtimes: fetch + unpack one Temurin JDK.
    DownloadJdk(u32),
    /// Global Java Runtimes: abort the in-flight JDK download.
    CancelJdk(u32),
    /// Global Java Runtimes: drop the managed `runtimes/jdk-<major>/`.
    RemoveJdk(u32),
    /// Playit Tunnels: toggle one server's agent on its next start.
    SetPlayit(String, bool),
    /// Playit Tunnels setup: scan Downloads and import `playit*.exe` into
    /// `<workspace>/tools/`.
    ScanImportPlayit,
    /// Playit Tunnels setup: import a user-picked agent into `tools/`.
    ImportPlayit(String),
    /// Playit Tunnels setup: run the agent once to get the account-claim URL.
    ClaimPlayit,
    /// Open a playit.gg page (download, tunnels, claim) in the browser.
    OpenUrl(String),
    /// App Settings: re-point the active workspace at another folder.
    RelocateWorkspace(String),
    /// Re-walk `<workspace>/backups/` (Workspace Backups pane).
    RescanBackups,
    /// Re-read usage and entries (`EngineCmd::RefreshHub`).
    Refresh,
    /// Java Runtimes: rescan system Java installations.
    ScanJava,
    /// Java Runtimes: rescan Eclipse Temurin + the managed runtime catalog.
    ScanTemurin,
    /// Java Runtimes: pick a Java executable manually and remember it.
    BrowseJava,
    /// Java Runtimes: pick an Eclipse Temurin executable manually.
    BrowseTemurin,
}

/// Live state of the inline Create Server panel: the fields of the original
/// "Create New Server" modal, plus the fetch/job state behind them.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatePanel {
    pub open: bool,
    pub name: String,
    /// Preset key written as the 64×64 `server-icon.png`.
    pub icon: String,
    /// Engine project the version list came from (normally `paper`).
    pub project: String,
    /// Selected Minecraft version ("" before the list arrives).
    pub mc: String,
    pub port: u16,
    pub gamemode: String,
    pub difficulty: String,
    pub max_players: u32,
    pub online_mode: bool,
    pub playit: bool,
    pub eula: bool,
    /// A provision + install job is in flight (the form locks).
    pub busy: bool,
    /// Download progress of the install job.
    pub progress: Option<(u64, Option<u64>)>,
    /// Last validation or job error, shown under the form.
    pub error: String,
    pub versions: Vec<VersionGroup>,
    pub versions_loading: bool,
    /// Build list for `builds_mc` (a version change refetches).
    pub builds: Vec<Build>,
    pub builds_mc: String,
    pub builds_loading: bool,
    /// JDKs known to the workspace (the `Java N ✓` badge), scanned on open.
    pub runtimes: Vec<java::Runtime>,
    pub runtimes_scanned: bool,
}

impl Default for CreatePanel {
    fn default() -> Self {
        CreatePanel {
            open: false,
            name: String::new(),
            icon: icons::DEFAULT_PRESET.to_string(),
            project: "paper".to_string(),
            mc: String::new(),
            port: 25565,
            gamemode: "survival".to_string(),
            difficulty: "normal".to_string(),
            max_players: 20,
            online_mode: true,
            playit: false,
            eula: false,
            busy: false,
            progress: None,
            error: String::new(),
            versions: Vec::new(),
            versions_loading: false,
            builds: Vec::new(),
            builds_mc: String::new(),
            builds_loading: false,
            runtimes: Vec::new(),
            runtimes_scanned: false,
        }
    }
}

impl CreatePanel {
    /// Managed directory the form prefills: `<workspace>/servers/<slug>`.
    pub fn target_dir(&self, ws: &Workspace) -> PathBuf {
        ws.path.join("servers").join(slugify(&self.name))
    }

    /// Version list arrived: select the newest by default, then return the
    /// MC version whose build list the caller must fetch (if any).
    pub fn on_versions(&mut self, project: String, groups: Vec<VersionGroup>) -> Option<String> {
        self.project = project;
        self.versions = groups;
        self.versions_loading = false;
        if self.mc.is_empty() {
            self.mc = self
                .versions
                .first()
                .and_then(|g| g.versions.first())
                .cloned()
                .unwrap_or_default();
        }
        self.request_builds()
    }

    /// Build list arrived; a stale answer for a superseded selection is
    /// dropped so it can never label the wrong version.
    pub fn on_builds(&mut self, mc: &str, builds: Vec<Build>) {
        if mc != self.builds_mc {
            return;
        }
        self.builds = builds;
        self.builds_loading = false;
    }

    /// The MC selection needs its build list: reset and flag the fetch.
    /// `None` when nothing is selected or the list is already current.
    pub fn request_builds(&mut self) -> Option<String> {
        if self.mc.is_empty() || self.builds_mc == self.mc {
            return None;
        }
        self.builds_mc = self.mc.clone();
        self.builds.clear();
        self.builds_loading = true;
        Some(self.mc.clone())
    }

    /// The concrete build the form installs: the latest stable for the
    /// selected version, falling back to its newest published build.
    pub fn resolved_build(&self) -> Option<&Build> {
        versions::latest_stable(&self.builds).or_else(|| self.builds.first())
    }

    /// Validate the form into a create request. Every problem surfaces at
    /// once (the [`CreateRequest::validate`] contract).
    pub fn request(
        &self,
        server_count: usize,
        limits: &PlanLimits,
    ) -> Result<CreateRequest, String> {
        if self.versions_loading {
            return Err("the Minecraft version list is still loading".to_string());
        }
        if self.builds_loading {
            return Err(format!(
                "the build list for Minecraft {} is still loading",
                self.mc
            ));
        }
        let Some(build) = self.resolved_build() else {
            let mc = if self.mc.is_empty() {
                "(none selected)".to_string()
            } else {
                self.mc.clone()
            };
            return Err(format!(
                "no published build for Minecraft {mc} — pick another version"
            ));
        };
        let request = CreateRequest {
            name: self.name.trim().to_string(),
            icon: self.icon.clone(),
            target: versions::Target {
                project: self.project.clone(),
                mc: self.mc.clone(),
                build: build.id,
                channel: build.channel,
                sha256: build.sha256.clone(),
            },
            port: self.port,
            gamemode: self.gamemode.clone(),
            difficulty: self.difficulty.clone(),
            max_players: self.max_players,
            online_mode: self.online_mode,
            playit: self.playit,
            eula: self.eula,
        };
        let errors = request.validate(server_count, limits);
        if errors.is_empty() {
            Ok(request)
        } else {
            Err(errors.join(" "))
        }
    }
}

/// Live state of the Migration Assistant pane: the folder under inspection
/// plus the chosen strategy and job state.
#[derive(Debug, Clone, PartialEq)]
pub struct MigrationPanel {
    pub path: String,
    /// Fingerprint of the scanned folder, if any.
    pub scan: Option<ScanReport>,
    pub scanning: bool,
    /// `true` = copy into the workspace (Import); `false` = link in place.
    pub import: bool,
    /// An import job is in flight (the form locks).
    pub busy: bool,
    pub error: String,
}

impl Default for MigrationPanel {
    fn default() -> Self {
        MigrationPanel {
            path: String::new(),
            scan: None,
            scanning: false,
            // "Import into Workspace" is the recommended strategy.
            import: true,
            busy: false,
            error: String::new(),
        }
    }
}

impl MigrationPanel {
    /// The import/link request the submit button stands for.
    pub fn request(
        &self,
        server_count: usize,
        limits: &PlanLimits,
    ) -> Result<ImportRequest, String> {
        if self.busy || self.scanning {
            return Err("A migration is still running — wait for it to finish.".to_string());
        }
        if self.path.trim().is_empty() {
            return Err("Choose a server folder to migrate.".to_string());
        }
        let Some(scan) = &self.scan else {
            return Err("Scan the folder first.".to_string());
        };
        if scan.path != *self.path.trim() {
            return Err("The folder changed since the scan — scan it again.".to_string());
        }
        if !limits.can_add_server(server_count) {
            return Err(format!(
                "Free Edition allows {} active server{} in the workspace \
                 (unlink or remove the current server to add another).",
                limits.max_servers,
                if limits.max_servers == 1 { "" } else { "s" }
            ));
        }
        Ok(ImportRequest {
            path: PathBuf::from(self.path.trim()),
            name: scan.name.clone(),
            link: !self.import,
        })
    }
}

/// State of the Java Runtimes pane.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimesPane {
    /// Catalog rows, fed from [`Workspace::jdk_rows`].
    pub rows: Vec<JdkRow>,
    /// Java installations found on this computer (system + workspace JDKs).
    pub detected: Vec<java::Runtime>,
    /// At least one Java scan has landed.
    pub scanned: bool,
    /// System Java scan/import is in flight; independent of `loading`.
    pub scanning_java: bool,
    /// The Temurin/workspace catalog is being scanned on the worker.
    pub loading: bool,
    /// A JDK download is in flight for this major.
    pub busy_major: Option<u32>,
    pub progress: (u64, Option<u64>),
    pub error: String,
}

/// State of the App Settings pane.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SettingsPane {
    /// The "Active Workspace Root" editor (prefilled when the pane opens).
    pub root_edit: String,
    pub error: String,
}

/// State of the guided Playit setup card (Tunnels pane).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayitSetup {
    /// The one-click claim helper is running.
    pub claiming: bool,
    /// The `https://playit.gg/claim/…` URL the agent printed, if any.
    pub claim_url: Option<String>,
    /// The agent reported the account linked and connected.
    pub linked: bool,
    /// Last import/claim error, shown under the card.
    pub error: String,
}

pub struct HubState {
    pub tab: HubTab,
    pub search: String,
    pub workspace: Workspace,
    pub workspaces: Vec<Workspace>,
    pub usage: WorkspaceUsage,
    pub cards: Vec<Card>,
    /// Card-menu choice awaiting a yes/no confirmation.
    pub pending: Option<Pending>,
    /// The `•••` popup currently open (slug), dismissed by click-away.
    pub card_menu: Option<String>,
    /// Transient confirmation toast: (message, expiry instant). Rendered as
    /// a floating bottom-right overlay.
    pub toast: Option<(String, std::time::Instant)>,
    /// The inline Create Server panel (fields, fetches, job state).
    pub create: CreatePanel,
    /// The Migration Assistant pane.
    pub migration: MigrationPanel,
    /// The Global Java Runtimes pane.
    pub runtimes: RuntimesPane,
    /// Workspace snapshot rows (`None` until the pane is first opened).
    pub backups: Option<Vec<BackupRow>>,
    /// The snapshot index is being re-walked on the worker; the pane shows
    /// a spinner instead of blocking the UI thread.
    pub backups_loading: bool,
    /// A `RefreshHub` round-trip is in flight; the header and Tunnels
    /// buttons show a spinner until the next `Hub` snapshot lands.
    pub refreshing: bool,
    /// The App Settings pane.
    pub settings: SettingsPane,
    /// Edition limits; the free build caps the workspace at one server.
    pub limits: PlanLimits,
    /// The shared playit agent binary exists in `tools/` (Tunnels pane).
    pub playit_installed: bool,
    /// Guided Playit setup card progress (Tunnels pane).
    pub playit: PlayitSetup,
    /// Slug the engine is currently focused on (highlighted card).
    pub focused: Option<String>,
    /// The workspace switcher popup is open.
    pub ws_menu_open: bool,
    /// Name typed into the switcher's "create workspace" box.
    pub new_workspace: String,
}

impl Default for HubState {
    fn default() -> Self {
        HubState {
            tab: HubTab::Projects,
            search: String::new(),
            workspace: Workspace {
                name: String::new(),
                path: PathBuf::new(),
            },
            workspaces: Vec::new(),
            usage: WorkspaceUsage::default(),
            cards: Vec::new(),
            pending: None,
            card_menu: None,
            toast: None,
            create: CreatePanel::default(),
            migration: MigrationPanel::default(),
            runtimes: RuntimesPane::default(),
            backups: None,
            backups_loading: false,
            refreshing: false,
            settings: SettingsPane::default(),
            limits: PlanLimits::free(),
            playit_installed: false,
            playit: PlayitSetup::default(),
            focused: None,
            ws_menu_open: false,
            new_workspace: String::new(),
        }
    }
}

impl HubState {
    /// True when the workspace already holds its maximum number of servers,
    /// so every "add a server" affordance must stand down.
    pub fn at_cap(&self) -> bool {
        !self.limits.can_add_server(self.cards.len())
    }

    /// The banner shown once the edition limit is reached.
    pub fn cap_banner(&self) -> String {
        format!(
            "Free Edition allows {} active server{} in the workspace \
             (unlink or remove the current server to add another).",
            self.limits.max_servers,
            if self.limits.max_servers == 1 {
                ""
            } else {
                "s"
            }
        )
    }

    /// True when the engine currently focuses this slug — the card the
    /// dashboard would open, outlined in teal.
    pub fn is_focused(&self, slug: &str) -> bool {
        self.focused.as_deref() == Some(slug)
    }

    /// Queue a brief bottom-right toast (e.g. "Copied folder path"); the
    /// newest message wins.
    pub fn toast(&mut self, message: impl Into<String>) {
        self.toast = Some((
            message.into(),
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        ));
    }
}

impl HubState {
    /// Absorb a worker snapshot: workspace list, entries joined with live
    /// statuses, and the cached disk usage.
    pub fn apply(&mut self, snapshot: HubSnapshot) {
        self.workspace = snapshot.workspace;
        self.workspaces = snapshot.workspaces;
        self.usage = snapshot.usage;
        self.focused = snapshot.focused;

        let ws = self.workspace.clone();
        self.cards = snapshot
            .entries
            .iter()
            .map(|entry| {
                let status = snapshot.statuses.iter().find(|s| s.slug == entry.slug);
                let directory = ws.display_dir(entry);
                Card::new(entry, status, directory)
            })
            .collect();

        // A workspace switch invalidates any in-flight confirmation and
        // leaves any open card menu pointing at nothing.
        if let Some(pending) = &self.pending {
            let slug = match pending {
                Pending::Unlink(s) | Pending::Delete(s) => s,
            };
            if !self.cards.iter().any(|c| &c.slug == slug) {
                self.pending = None;
            }
        }
        if let Some(slug) = &self.card_menu {
            if !self.cards.iter().any(|c| &c.slug == slug) {
                self.card_menu = None;
            }
        }
    }

    /// The header pill: `N Servers • X Online • Y Managed • Z Linked`.
    pub fn counts(&self) -> HubCounts {
        let mut counts = HubCounts {
            servers: self.cards.len(),
            ..HubCounts::default()
        };
        for card in &self.cards {
            if card.online() {
                counts.online += 1;
            }
            if card.managed() {
                counts.managed += 1;
            } else {
                counts.linked += 1;
            }
        }
        counts
    }

    /// Cards matching the search box, in index order.
    pub fn filtered(&self) -> Vec<&Card> {
        let query = self.search.trim().to_ascii_lowercase();
        self.cards.iter().filter(|c| c.matches(&query)).collect()
    }

    /// True when the search box hides at least one card (drives the
    /// "no matches" state distinct from "no servers yet").
    pub fn filtered_out(&self) -> bool {
        self.filtered().len() != self.cards.len()
    }

    /// Grid columns for the available width: 1–4, matching the prototype's
    /// `grid-cols-1 md:grid-cols-2 xl:grid-cols-3` breakpoints plus a fourth
    /// column for very wide windows.
    pub fn columns(width: f32) -> usize {
        if width < 620.0 {
            1
        } else if width < 1000.0 {
            2
        } else if width < 1360.0 {
            3
        } else {
            4
        }
    }

    pub fn active_workspace_label(&self) -> String {
        if self.workspace.name.is_empty() {
            "Workspace".to_string()
        } else {
            format!("Workspace: {}", self.workspace.name)
        }
    }
}

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

/// The 198 px hub rail: brand, nav, pinned Workspace Root card, version.
/// Returns an action when a nav row was picked.
pub fn sidebar(ui: &mut egui::Ui, state: &mut HubState, online: usize) -> Option<Action> {
    let mut action = None;

    ui.add_space(4.0);
    // Brand header: typography only, left-aligned with the nav labels (12px).
    Frame::new()
        .inner_margin(Margin::symmetric(12, 0))
        .show(ui, |ui| {
            ui.label(
                RichText::new("MC-Supervisor")
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new("SERVER CONTROL HUB")
                    .size(9.0)
                    .strong()
                    .color(TEXT_DIM),
            );
        });
    ui.add_space(16.0);

    ui.label(
        RichText::new("WORKSPACE")
            .size(9.5)
            .strong()
            .color(TEXT_DIM),
    );
    ui.add_space(6.0);

    for tab in HubTab::ALL {
        let selected = state.tab == tab;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, selected, tab.label())
        });

        let hovered = response.hovered();
        if selected || hovered {
            let fill = if selected {
                TEAL.gamma_multiply(0.15)
            } else {
                CARD.gamma_multiply(0.75)
            };
            ui.painter().rect_filled(rect, CornerRadius::same(0), fill);
        }
        if selected {
            ui.painter().rect_filled(
                egui::Rect::from_min_size(rect.left_top(), egui::vec2(2.0, rect.height())),
                CornerRadius::same(0),
                TEAL,
            );
        }
        let color = if selected {
            Color32::from_rgb(45, 212, 191)
        } else if hovered {
            TEXT
        } else {
            TEXT_MUTED
        };
        // 14×14 vector glyph, vertically centred in the row, then the label.
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 12.0 + 7.0, rect.center().y),
            egui::vec2(14.0, 14.0),
        );
        icons::nav(ui.painter(), icon_rect, tab.nav_icon(), color);
        ui.painter().text(
            rect.left_center() + egui::vec2(33.0, 0.0),
            egui::Align2::LEFT_CENTER,
            tab.label(),
            egui::FontId::proportional(13.0),
            color,
        );
        if response.clicked() {
            action = Some(Action::SetTab(tab));
        }
    }

    // Pin the bottom block (version row + Workspace Root card) to the bottom
    // of the rail. A bottom-up layout inside the remaining space keeps it
    // above the 12px bottom margin instead of pushing it off-screen and
    // clipping it at the window edge.
    let remaining = ui.available_rect_before_wrap();
    let mut bottom = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(remaining)
            .layout(egui::Layout::bottom_up(egui::Align::Min)),
    );
    bottom.horizontal(|ui| {
        ui.label(
            RichText::new(env!("CARGO_PKG_VERSION"))
                .monospace()
                .size(11.0)
                .color(TEXT_DIM),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if online > 0 {
                ui.label(
                    RichText::new(format!("● {online} Online"))
                        .monospace()
                        .size(11.0)
                        .color(EMERALD),
                );
            } else {
                ui.label(RichText::new("Idle").monospace().size(11.0).color(TEXT_DIM));
            }
        });
    });
    workspace_root_card(&mut bottom, state);

    action
}

/// The pinned Workspace Root card: name, path, storage bar, server count.
fn workspace_root_card(ui: &mut egui::Ui, state: &HubState) {
    let used = state.usage.used_bytes;
    let total = state.usage.total_volume_bytes;
    let pct = if total > 0 {
        ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
    } else {
        0.0
    };
    let name = if state.workspace.name.is_empty() {
        "—".to_string()
    } else {
        state.workspace.name.clone()
    };
    let path = win_path(&state.workspace.path.to_string_lossy());
    let count = state.usage.server_count;

    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Workspace Root")
                        .size(11.0)
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(name).monospace().size(11.0).color(TEAL));
                });
            });
            ui.label(RichText::new(path).monospace().size(10.0).color(TEXT_DIM));
            ui.add_space(8.0);

            // Storage bar: a 6 px well with an emerald→teal fill.
            let (bar_rect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
            let painter = ui.painter_at(bar_rect);
            painter.rect_filled(bar_rect, CornerRadius::same(3), WELL);
            let fill = egui::Rect::from_min_size(
                bar_rect.min,
                egui::vec2(
                    bar_rect.width() * (pct / 100.0).max(0.02),
                    bar_rect.height(),
                ),
            );
            painter.rect_filled(fill, CornerRadius::same(3), EMERALD);

            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "{} / {} used • {} {}",
                    bytes_label(used),
                    bytes_label(total),
                    count,
                    if count == 1 { "Server" } else { "Servers" }
                ))
                .size(11.0)
                .color(TEXT_MUTED),
            );
        });
}

// ---------------------------------------------------------------------------
// Projects screen
// ---------------------------------------------------------------------------

/// The `Projects` screen: header + CTAs, filter row, responsive card grid.
/// Returns every action the frame produced.
pub fn projects(ui: &mut egui::Ui, state: &mut HubState) -> Vec<Action> {
    let mut actions = Vec::new();

    egui::ScrollArea::vertical()
        .id_salt("hub-projects")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(8.0);
            header(ui, state, &mut actions);
            if state.at_cap() {
                ui.add_space(10.0);
                limit_banner(ui, state);
            }
            ui.add_space(16.0);
            let _ = filter_row(ui, state);
            ui.add_space(16.0);

            if state.create.open {
                create_panel(ui, state, &mut actions);
                ui.add_space(14.0);
            }

            grid(ui, state, &mut actions);
            ui.add_space(16.0);
        });

    // The Unlink/Delete confirmation is a true modal: it floats over the
    // pane with its own scrim, so the card grid never shifts for it.
    if let Some(pending) = state.pending.clone() {
        confirm_modal(ui.ctx(), &pending, state, &mut actions);
    }

    toast_ui(ui, state);
    actions
}

/// Transient confirmation toast (e.g. "Copied …"), floating over the
/// bottom-right corner so it never pushes the pane's layout around. The ×
/// dismisses it immediately and the 5 s deadline expires it otherwise.
fn toast_ui(ui: &mut egui::Ui, state: &mut HubState) {
    let Some((message, expiry)) = state.toast.clone() else {
        return;
    };
    if std::time::Instant::now() >= expiry {
        state.toast = None;
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(250));
    let mut dismiss = false;
    egui::Area::new(egui::Id::unique("hub-toast"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
        .show(ui.ctx(), |ui| {
            ui.set_max_width(380.0);
            Frame::new()
                .fill(Color32::from_rgb(21, 28, 39)) // #151C27
                .stroke(Stroke::new(1.0, Color32::from_rgb(42, 53, 70))) // #2A3546
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("✓").size(12.5).strong().color(EMERALD));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").clicked() {
                                dismiss = true;
                            }
                        });
                    });
                    ui.add_space(2.0);
                    ui.add(egui::Label::new(RichText::new(message).size(12.5).color(TEXT)).wrap());
                });
        });
    if dismiss {
        state.toast = None;
    }
}

fn header(ui: &mut egui::Ui, state: &mut HubState, actions: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new("Projects").size(26.0).strong().color(TEXT));
            ui.label(
                RichText::new(
                    "Select an existing server, create a new one, or import an existing folder",
                )
                .size(13.5)
                .color(TEXT_MUTED),
            );
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            // Workspace switcher: the list renders as a popup anchored to
            // this button and closes on a pick, an outside click or Escape.
            let label = state.active_workspace_label();
            let ws_button = ui
                .add(
                    egui::Button::new(RichText::new(format!("{label}  ▾")).size(13.0).color(TEXT))
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(CornerRadius::same(10)),
                )
                .on_hover_text("Switch the active workspace root");
            if ws_button.clicked() {
                state.ws_menu_open = !state.ws_menu_open;
                state.new_workspace.clear();
            }
            if state.ws_menu_open {
                workspace_menu(ui, &ws_button, state, actions);
            }

            ui.add_space(8.0);

            let cap = state.at_cap();
            let import = ui
                .add_enabled(
                    !cap,
                    egui::Button::new(
                        RichText::new("Import Existing Folder…")
                            .size(13.0)
                            .color(if cap { TEXT_DIM } else { TEXT }),
                    )
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, CARD_BORDER))
                    .corner_radius(CornerRadius::same(10)),
                )
                .on_hover_text(if cap {
                    cap_hint()
                } else {
                    "Scan a folder and link or import it"
                });
            if import.clicked() {
                actions.push(Action::OpenImport);
            }

            ui.add_space(8.0);

            // At the edition cap both create paths are disabled with muted
            // styling so the Free-Edition limit reads at a glance.
            let mut create_label = RichText::new("+ Create Server").size(13.0).strong();
            if cap {
                create_label = create_label.color(TEXT_DIM);
            }
            let create = ui.add_enabled(
                !cap,
                egui::Button::new(create_label)
                    .fill(if cap {
                        EMERALD.gamma_multiply(0.35)
                    } else {
                        EMERALD
                    })
                    .stroke(Stroke::new(1.0, EMERALD.gamma_multiply(0.5)))
                    .corner_radius(CornerRadius::same(10)),
            );
            let clicked = create.clicked();
            create.on_hover_text(if cap {
                cap_hint()
            } else {
                "Create a fresh PaperMC server"
            });
            if clicked {
                actions.push(Action::OpenCreate);
            }

            ui.add_space(8.0);

            let refresh = ui
                .add_enabled(
                    !state.refreshing,
                    egui::Button::new(RichText::new("⟳ Refresh").size(13.0).color(TEXT))
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(CornerRadius::same(10)),
                )
                .on_hover_text("Re-scan projects, usage and the playit agent");
            if refresh.clicked() {
                actions.push(Action::Refresh);
            }
            super::theme::refresh_indicator(ui, state.refreshing, "Refreshing…");
        });
    });
}

/// The workspace switcher popup: one row per workspace (active one marked),
/// then an inline create box. Anchored under the header button.
fn workspace_menu(
    ui: &mut egui::Ui,
    button: &egui::Response,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    let mut close = false;
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let shown = egui::Area::new(egui::Id::unique("workspace-menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(button.rect.left_bottom() + egui::vec2(0.0, 6.0))
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, Color32::from_rgb(49, 64, 86)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(300.0);
                    ui.label(
                        RichText::new("WORKSPACES")
                            .size(9.5)
                            .strong()
                            .color(TEXT_DIM),
                    );
                    ui.add_space(4.0);

                    for ws in state.workspaces.clone() {
                        let active = ws.name == state.workspace.name;
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 36.0),
                            egui::Sense::click(),
                        );
                        if response.hovered() {
                            ui.painter().rect_filled(rect, CornerRadius::same(8), CARD);
                        }
                        ui.painter().text(
                            rect.left_center() + egui::vec2(8.0, -6.0),
                            egui::Align2::LEFT_CENTER,
                            ws.name.clone(),
                            egui::FontId::proportional(13.0),
                            if active { TEAL } else { TEXT },
                        );
                        ui.painter().text(
                            rect.left_center() + egui::vec2(8.0, 9.0),
                            egui::Align2::LEFT_CENTER,
                            win_path(&ws.path.to_string_lossy()),
                            egui::FontId::monospace(9.5),
                            TEXT_DIM,
                        );
                        if active {
                            ui.painter().text(
                                rect.right_center() + egui::vec2(-8.0, 0.0),
                                egui::Align2::RIGHT_CENTER,
                                "●",
                                egui::FontId::proportional(11.0),
                                EMERALD,
                            );
                        }
                        if response.clicked() && !active {
                            actions.push(Action::SwitchWorkspace(ws.name.clone()));
                            close = true;
                        }
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("+").size(14.0).strong().color(TEAL));
                        let entry = ui.add(
                            egui::TextEdit::singleline(&mut state.new_workspace)
                                .hint_text("New workspace name")
                                .desired_width(200.0),
                        );
                        let typed = !state.new_workspace.trim().is_empty();
                        let enter =
                            entry.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let add = ui.add_enabled(
                            typed,
                            egui::Button::new(RichText::new("Create").size(12.5).strong())
                                .fill(TEAL.gamma_multiply(0.25))
                                .corner_radius(CornerRadius::same(8)),
                        );
                        if (add.clicked() || enter) && typed {
                            actions.push(Action::CreateWorkspace(
                                state.new_workspace.trim().to_string(),
                            ));
                            state.new_workspace.clear();
                            close = true;
                        }
                    });
                });
        });

    // Outside click or Escape dismisses without acting.
    let inside = match pointer {
        Some(p) => button.rect.contains(p) || shown.response.rect.contains(p),
        None => false,
    };
    let clicked_outside = ui.input(|i| i.pointer.any_click()) && !inside;
    if close || clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.ws_menu_open = false;
    }
}

/// Hover text for every stand-down affordance while the cap holds.
fn cap_hint() -> &'static str {
    "Free Edition allows 1 active server — unlink or remove it first"
}

/// The amber banner shown when the workspace is already at its limit.
fn limit_banner(ui: &mut egui::Ui, state: &HubState) {
    Frame::new()
        .fill(AMBER.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0, AMBER.gamma_multiply(0.30)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 9))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("◆").size(12.0).color(AMBER));
                ui.label(
                    RichText::new(state.cap_banner())
                        .size(12.5)
                        .color(Color32::from_rgb(253, 230, 138)),
                );
            });
        });
}

/// Search box + stats pill. Both are pinned to the identical outer size
/// (equal width, 36px height) on one baseline, so their borders share the
/// exact top and bottom `y` at any window width. Returns both responses for
/// layout assertions.
fn filter_row(ui: &mut egui::Ui, state: &mut HubState) -> (egui::Response, egui::Response) {
    let counts = state.counts();

    const ROW_H: f32 = 36.0;
    const GAP: f32 = 10.0;
    // Equal split of the row: the pill follows the search box width so the
    // two stay the same size and level at every window width.
    let w = ((ui.available_width() - GAP) / 2.0).max(160.0);

    // Bounded to one 36px row: `horizontal_centered` allocates the full
    // remaining pane height and drops a giant vertical spacer in its place.
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ROW_H),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut state.search)
                    .hint_text("Search servers…")
                    .desired_width(w)
                    .margin(Margin::symmetric(12, 8))
                    .min_size(egui::vec2(w, ROW_H)),
            );

            ui.add_space(GAP);

            // `N Servers • X Online • Y Managed • Z Linked`, painted at an
            // exact size: an inner widget row would let theme metrics
            // (interact_size) inflate the plate off the shared baseline.
            let (rect, pill) = ui.allocate_exact_size(egui::vec2(w, ROW_H), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(10), CARD);
            ui.painter().rect_stroke(
                rect,
                egui::CornerRadius::same(10),
                Stroke::new(1.0, CARD_BORDER),
                egui::StrokeKind::Inside,
            );
            let seg = |color| egui::text::TextFormat {
                font_id: egui::FontId::proportional(12.0),
                color,
                ..Default::default()
            };
            let mut job = egui::text::LayoutJob::default();
            job.append(&format!("{} Servers", counts.servers), 0.0, seg(TEXT));
            job.append(" • ", 0.0, seg(TEXT_DIM));
            if counts.online > 0 {
                job.append(&format!("{} Online", counts.online), 0.0, seg(EMERALD));
            } else {
                job.append("0 Online", 0.0, seg(TEXT_MUTED));
            }
            job.append(" • ", 0.0, seg(TEXT_DIM));
            job.append(&format!("{} Managed", counts.managed), 0.0, seg(TEXT));
            job.append(" • ", 0.0, seg(TEXT_DIM));
            job.append(&format!("{} Linked", counts.linked), 0.0, seg(TEXT));
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            // One galley centred on the plate — vertical and horizontal.
            let pos = rect.center() - galley.size() / 2.0;
            ui.painter().add(egui::Shape::galley(pos, galley, TEXT));

            (search, pill)
        },
    )
    .inner
}

/// Yes/no confirmation for Unlink / Delete as a true centered modal
/// pop-up: a subtle dark scrim dims the pane and blocks input to the grid
/// behind it, so the card flow never shifts down for it. `Esc`, a backdrop
/// click or Cancel dismiss it; the destructive action is right-aligned.
fn confirm_modal(
    ctx: &egui::Context,
    pending: &Pending,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    let slug = match pending {
        Pending::Unlink(slug) | Pending::Delete(slug) => slug.clone(),
    };
    let card = state.cards.iter().find(|c| c.slug == slug);
    let name = card.map(|c| c.name.clone()).unwrap_or_else(|| slug.clone());

    let (title, body, confirm_label) = match pending {
        Pending::Unlink(_) => (
            format!("Unlink \"{name}\"?"),
            format!(
                "'{slug}' stops being tracked by this workspace. \
                 Its files are untouched and it can be linked again later."
            ),
            "Unlink",
        ),
        Pending::Delete(_) => {
            // Deleting a *linked* folder only unlinks it — its files live
            // outside the workspace and are never touched.
            let linked = card.is_some_and(|c| !c.managed());
            let body = if linked {
                "This removes the server from your workspace. \
                 Your external folder on disk will not be deleted."
            } else {
                "This will permanently delete the server entry and its folder \
                 on disk. This cannot be undone."
            };
            (
                format!("Delete \"{name}\"?"),
                body.to_string(),
                "Delete Server",
            )
        }
    };

    let mut confirmed = false;
    let mut dismissed = false;

    // Spec: a fixed 420 px box with a 1 px `#3A2528` border and 16 px of
    // padding inside it (so the content column is 420 − 2×16 wide).
    const WIDTH: f32 = 420.0;
    const PADDING: i8 = 16;
    let response = egui::Modal::new(egui::Id::unique("hub-confirm"))
        .backdrop_color(Color32::from_black_alpha(120))
        .frame(
            Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0, Color32::from_rgb(0x3A, 0x25, 0x28)))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(PADDING)),
        )
        .show(ctx, |ui| {
            ui.set_width(WIDTH - 2.0 * PADDING as f32);
            ui.label(RichText::new(&title).size(15.0).strong().color(TEXT));
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(&body).size(12.5).color(TEXT_MUTED)).wrap());
            ui.add_space(16.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new(confirm_label).size(12.5).strong())
                            .fill(Color32::from_rgb(120, 35, 35))
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    confirmed = true;
                }
                ui.add_space(8.0);
                if ui
                    .add(
                        egui::Button::new(RichText::new("Cancel").size(12.5))
                            .fill(CARD_HOVER)
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    dismissed = true;
                }
            });
        });

    if confirmed {
        match pending {
            Pending::Unlink(slug) => actions.push(Action::Unlink(slug.clone())),
            Pending::Delete(slug) => actions.push(Action::Delete(slug.clone())),
        }
        state.pending = None;
    } else if dismissed || response.should_close() {
        state.pending = None;
    }
}

/// The inline Create Server panel: the original "Create New Server" modal's
/// form. The submit travels as [`Action::Create`] and gets provisioned
/// through the engine (`provision_server` + the verified install path).
fn create_panel(ui: &mut egui::Ui, state: &mut HubState, actions: &mut Vec<Action>) {
    let mut close = false;
    let mut submit = false;
    let mut fetch_builds: Option<String> = None;

    let required = java::required_java(&state.create.mc);
    let picked = java::pick(required, &state.create.runtimes);
    let runtime_label = picked.as_ref().and_then(|exe| {
        state
            .create
            .runtimes
            .iter()
            .find(|r| &r.java_exe == exe)
            .map(|r| java::runtime_name(r, &state.workspace.runtimes_dir()))
    });
    let runtime_ready = state.create.runtimes_scanned && runtime_label.is_some();

    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, TEAL.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Create New Server")
                            .size(15.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.label(
                        RichText::new(
                            "Provisions directly into your unified workspace with \
                             auto-matched Java & cache",
                        )
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("✕").size(12.5))
                                .fill(CARD_HOVER)
                                .corner_radius(CornerRadius::same(8)),
                        )
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
            ui.add_space(10.0);

            let busy = state.create.busy;
            let max_players_cap = state.limits.max_players_cap;
            egui::Grid::new("create-server-form")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Server Name").size(12.5).color(TEXT_MUTED));
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut state.create.name)
                            .hint_text("e.g. CreativeBuilders")
                            .desired_width(280.0),
                    );
                    ui.end_row();

                    ui.label(
                        RichText::new("Managed Workspace Directory")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    let dir = state.create.target_dir(&state.workspace);
                    ui.label(
                        RichText::new(win_path(&dir.display().to_string()))
                            .size(11.5)
                            .color(TEXT_DIM),
                    );
                    ui.end_row();

                    ui.label(
                        RichText::new("Server Icon Preset")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    ui.horizontal(|ui| {
                        for key in icons::PRESETS {
                            let selected = state.create.icon == key;
                            let (width, color) = if selected {
                                (1.5, TEAL)
                            } else {
                                (1.0, CARD_BORDER)
                            };
                            let tile = egui::Frame::new()
                                .stroke(Stroke::new(width, color))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(3))
                                .show(ui, |ui| icons::tile(ui, key, 36.0));
                            let picked = tile
                                .response
                                .interact(egui::Sense::click())
                                .on_hover_text(key)
                                .clicked();
                            if picked && !busy {
                                state.create.icon = key.to_string();
                            }
                        }
                        ui.label(
                            RichText::new("saved as 64×64 server-icon.png")
                                .size(11.0)
                                .color(TEXT_DIM),
                        );
                    });
                    ui.end_row();

                    ui.label(
                        RichText::new("Minecraft Version & Engine")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    ui.horizontal(|ui| {
                        let selected_text = if state.create.mc.is_empty() {
                            if state.create.versions_loading {
                                "Loading version list…".to_string()
                            } else {
                                "—".to_string()
                            }
                        } else if state.create.builds_loading {
                            format!("Paper {} (loading builds…)", state.create.mc)
                        } else {
                            match state.create.resolved_build() {
                                Some(build) => {
                                    format!("Paper {} (build {})", state.create.mc, build.id)
                                }
                                None => format!("Paper {}", state.create.mc),
                            }
                        };
                        ui.add_enabled_ui(!busy, |ui| {
                            egui::ComboBox::from_id_salt("create-mc-version")
                                .selected_text(selected_text)
                                .width(250.0)
                                .show_ui(ui, |ui| {
                                    for group in &state.create.versions {
                                        for version in &group.versions {
                                            ui.selectable_value(
                                                &mut state.create.mc,
                                                version.clone(),
                                                format!("Paper {version}"),
                                            );
                                        }
                                    }
                                });
                        });
                        if state
                            .create
                            .versions
                            .iter()
                            .any(|g| g.versions.iter().any(|v| v == &state.create.mc))
                            && !state.create.builds_mc.is_empty()
                            && state.create.builds_mc != state.create.mc
                        {
                            fetch_builds = state.create.request_builds();
                        }
                    });
                    ui.end_row();

                    ui.label(
                        RichText::new("Required Runtime")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    let (verdict, color) = if !state.create.runtimes_scanned {
                        ("checking installed JDKs…".to_string(), TEXT_MUTED)
                    } else if let Some(label) = &runtime_label {
                        (format!("✓ Ready — {label}"), EMERALD)
                    } else {
                        (
                            format!("✗ not installed — Java {required} required"),
                            AMBER,
                        )
                    };
                    ui.horizontal(|ui| {
                        if !state.create.runtimes_scanned {
                            // The JDK probe runs on the worker; keep the
                            // badge honest with a spinner while it lands.
                            ui.spinner();
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(16));
                        }
                        ui.label(
                            RichText::new(format!("Java {required}"))
                                .size(12.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(RichText::new(verdict).size(12.0).color(color));
                        if state.create.runtimes_scanned && !runtime_ready {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("Download Java {required}"))
                                            .size(11.5),
                                    )
                                    .corner_radius(CornerRadius::same(8)),
                                )
                                .clicked()
                            {
                                actions.push(Action::DownloadJdk(required));
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Java Runtimes").size(11.5),
                                    )
                                    .corner_radius(CornerRadius::same(8)),
                                )
                                .clicked()
                            {
                                actions.push(Action::SetTab(HubTab::Runtimes));
                            }
                        }
                    });
                    ui.end_row();

                    ui.label(RichText::new("Server Port").size(12.5).color(TEXT_MUTED));
                    ui.add_enabled(
                        !busy,
                        egui::DragValue::new(&mut state.create.port).range(1..=65535),
                    );
                    ui.end_row();

                    ui.label(RichText::new("Gamemode").size(12.5).color(TEXT_MUTED));
                    ui.add_enabled_ui(!busy, |ui| {
                        egui::ComboBox::from_id_salt("create-gamemode")
                            .selected_text(match state.create.gamemode.as_str() {
                                "creative" => "Creative",
                                "adventure" => "Adventure",
                                _ => "Survival",
                            })
                            .width(140.0)
                            .show_ui(ui, |ui| {
                                for (value, label) in [
                                    ("survival", "Survival"),
                                    ("creative", "Creative"),
                                    ("adventure", "Adventure"),
                                ] {
                                    ui.selectable_value(
                                        &mut state.create.gamemode,
                                        value.to_string(),
                                        label,
                                    );
                                }
                            });
                    });
                    ui.end_row();

                    ui.label(RichText::new("Difficulty").size(12.5).color(TEXT_MUTED));
                    ui.add_enabled_ui(!busy, |ui| {
                        egui::ComboBox::from_id_salt("create-difficulty")
                            .selected_text(match state.create.difficulty.as_str() {
                                "peaceful" => "Peaceful",
                                "easy" => "Easy",
                                "hard" => "Hard",
                                _ => "Normal",
                            })
                            .width(140.0)
                            .show_ui(ui, |ui| {
                                for (value, label) in [
                                    ("peaceful", "Peaceful"),
                                    ("easy", "Easy"),
                                    ("normal", "Normal"),
                                    ("hard", "Hard"),
                                ] {
                                    ui.selectable_value(
                                        &mut state.create.difficulty,
                                        value.to_string(),
                                        label,
                                    );
                                }
                            });
                    });
                    ui.end_row();

                    ui.label(RichText::new("Max Players").size(12.5).color(TEXT_MUTED));
                    ui.add_enabled(
                        !busy,
                        egui::DragValue::new(&mut state.create.max_players)
                            .range(1..=max_players_cap),
                    );
                    ui.end_row();
                });

            ui.add_space(8.0);
            option_row(
                ui,
                !busy,
                &mut state.create.online_mode,
                "Online Mode (Mojang Auth)",
                "Disable this if you or your friends are playing on a cracked / offline \
                 Minecraft launcher.",
            );
            option_row(
                ui,
                !busy,
                &mut state.create.playit,
                "Auto-Link Playit.gg Tunnel",
                "Automatically starts the shared <workspace>\\tools\\playit.exe tunnel so \
                 friends can join over the internet.",
            );
            option_row(
                ui,
                !busy,
                &mut state.create.eula,
                "I agree to the Minecraft EULA (aka.ms/MinecraftEULA)",
                "Required to generate eula=true and boot the PaperMC server.",
            );

            if !state.create.error.is_empty() {
                ui.add_space(6.0);
                ui.colored_label(ui.visuals().error_fg_color, &state.create.error);
            }
            if busy {
                ui.add_space(6.0);
                let (text, fraction) = match state.create.progress {
                    Some((done, Some(total))) if total > 0 => (
                        format!(
                            "Downloading build… {} / {}",
                            bytes_label(done),
                            bytes_label(total)
                        ),
                        done as f32 / total as f32,
                    ),
                    Some((done, _)) => (format!("Downloading build… {}", bytes_label(done)), 0.0),
                    None => ("Provisioning…".to_string(), 0.0),
                };
                ui.add(egui::ProgressBar::new(fraction).animate(true).text(text));
                // Keep the pulse animating for the whole job.
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(16));
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let create = ui
                        .add_enabled(
                            !busy && runtime_ready,
                            egui::Button::new(
                                RichText::new("Create & Open Server").size(13.0).strong(),
                            )
                            .fill(EMERALD)
                            .corner_radius(CornerRadius::same(10)),
                        )
                        .on_disabled_hover_text(if !state.create.runtimes_scanned {
                            "Checking installed Java…".to_string()
                        } else {
                            format!("Install Java {required} first")
                        });
                    if create.clicked() {
                        submit = true;
                    }
                    ui.add_space(8.0);
                    let cancel = ui.add_enabled(
                        !busy,
                        egui::Button::new(RichText::new("Cancel").size(13.0))
                            .fill(CARD_HOVER)
                            .corner_radius(CornerRadius::same(8)),
                    );
                    if cancel.clicked() {
                        close = true;
                    }
                });
            });
        });

    if let Some(mc) = fetch_builds {
        actions.push(Action::FetchBuilds(mc));
    }
    if submit {
        match state.create.request(state.cards.len(), &state.limits) {
            Ok(request) => {
                state.create.busy = true;
                state.create.error.clear();
                state.create.progress = None;
                actions.push(Action::Create(request));
            }
            Err(error) => state.create.error = error,
        }
    }
    if close {
        state.create.open = false;
        actions.push(Action::Refresh);
    }
}

/// One stacked option row of the create form: the checkbox with its title,
/// and a concise one-line description directly underneath (indented to sit
/// under the title, past the checkbox box). Replaces the old cramped
/// horizontal checkbox row with its single combined wall of helper text.
fn option_row(ui: &mut egui::Ui, enabled: bool, value: &mut bool, title: &str, description: &str) {
    ui.vertical(|ui| {
        ui.add_enabled(
            enabled,
            egui::Checkbox::new(value, RichText::new(title).size(12.5)),
        );
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add(egui::Label::new(RichText::new(description).size(11.0).color(TEXT_DIM)).wrap());
        });
    });
    ui.add_space(8.0);
}

/// The card grid: the dashed create tile first, then every matching card.
fn grid(ui: &mut egui::Ui, state: &mut HubState, actions: &mut Vec<Action>) {
    let columns = HubState::columns(ui.available_width());
    let cards: Vec<Card> = state.filtered().into_iter().cloned().collect();

    if cards.is_empty() {
        empty_state(ui, state, actions);
        return;
    }

    // Tile first so the create entry point is always top-left.
    let mut items: Vec<Option<Card>> = vec![None];
    items.extend(cards.into_iter().map(Some));

    for row in items.chunks(columns) {
        ui.columns(columns, |cols| {
            let enabled = !state.at_cap();
            for (i, item) in row.iter().enumerate() {
                let col = &mut cols[i];
                col.add_space(0.0);
                match item {
                    None => create_tile(col, enabled, actions),
                    Some(card) => server_card(col, card, state, actions),
                }
                col.add_space(18.0);
            }
        });
    }
}

fn empty_state(ui: &mut egui::Ui, state: &mut HubState, actions: &mut Vec<Action>) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(28))
        .show(ui, |ui| {
            ui.set_min_height(220.0);
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                if state.cards.is_empty() {
                    ui.label(
                        RichText::new("No servers in this workspace yet")
                            .size(16.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Create one, or bring an existing folder across.")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(16.0);
                    let cap = state.at_cap();
                    let mut create_label = RichText::new("+ Create Server").size(13.0).strong();
                    if cap {
                        create_label = create_label.color(TEXT_DIM);
                    }
                    let create = ui.add_enabled(
                        !cap,
                        egui::Button::new(create_label)
                            .fill(if cap {
                                EMERALD.gamma_multiply(0.35)
                            } else {
                                EMERALD
                            })
                            .corner_radius(CornerRadius::same(10)),
                    );
                    if cap {
                        create.on_hover_text(cap_hint());
                    } else if create.clicked() {
                        actions.push(Action::OpenCreate);
                    }
                } else {
                    ui.label(
                        RichText::new(format!("No servers match '{}'", state.search.trim()))
                            .size(16.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Try a different name, version or folder.")
                            .size(12.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(16.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Clear search").size(13.0))
                                .fill(CARD_HOVER)
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .clicked()
                    {
                        state.search.clear();
                    }
                }
            });
        });
}

/// The dashed `+ Create Server` hero tile. `enabled` is false while the
/// edition cap holds: the tile stays visible (it explains the limit) but
/// never fires.
fn create_tile(ui: &mut egui::Ui, enabled: bool, actions: &mut Vec<Action>) {
    // Same fixed height as every server card so a row never mismatches.
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), CARD_HEIGHT),
        egui::Sense::click(),
    );
    let painter = ui.painter_at(rect);

    let fill = if response.hovered() && enabled {
        CARD_HOVER
    } else {
        CARD
    };
    let border = if response.hovered() && enabled {
        TEAL
    } else {
        Color32::from_rgb(42, 55, 74)
    };
    painter.rect_filled(rect, CornerRadius::same(16), fill);
    // Dashed border tracing the same rounded shape as the fill.
    dashed_border(&painter, rect, 16.0, border, 7.0, 5.0);

    let mut body = ui.new_child(
        egui::UiBuilder::new()
            // 20px sides/top, 14px bottom: the bottom-pinned button keeps
            // clear of the dashed border.
            .max_rect(egui::Rect::from_min_max(
                rect.min + egui::vec2(20.0, 20.0),
                rect.max - egui::vec2(20.0, 14.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    body.add_space(14.0);

    // The glowing "+" disc. The allocation is 8px wider than the disc so
    // the 2px stroke ring can never clip at the edges.
    let disc = egui::vec2(56.0, 56.0);
    let (disc_rect, _) =
        body.allocate_exact_size(disc + egui::vec2(8.0, 8.0), egui::Sense::hover());
    let dp = body.painter_at(disc_rect);
    dp.circle_filled(disc_rect.center(), disc.x / 2.0, TEAL.gamma_multiply(0.15));
    dp.circle_stroke(disc_rect.center(), disc.x / 2.0, Stroke::new(2.0, TEAL));
    dp.text(
        disc_rect.center(),
        egui::Align2::CENTER_CENTER,
        "+",
        egui::FontId::proportional(26.0),
        Color32::from_rgb(45, 212, 191),
    );

    body.add_space(10.0);
    body.label(
        RichText::new("Create Server")
            .size(19.0)
            .strong()
            .color(TEXT),
    );
    body.label(
        RichText::new("Spin up a fresh PaperMC server in seconds")
            .size(12.5)
            .color(TEXT_MUTED),
    );
    body.add_space(12.0);

    body.horizontal_wrapped(|ui| {
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                chip(ui, "Auto-Java 8-25");
                chip(ui, "Direct Playit.gg Setup");
            });
        });
    });

    // Pin `+ Start Setup` to the tile bottom (14px inset above).
    body.add_space((body.available_height() - 34.0).max(0.0));
    let mut label = RichText::new("+ Start Setup")
        .size(13.0)
        .strong()
        .color(TEXT);
    if !enabled {
        label = label.color(TEXT_DIM);
    }
    let button = body.add_enabled(
        enabled,
        egui::Button::new(label)
            .fill(if enabled {
                CARD_HOVER
            } else {
                CARD_HOVER.gamma_multiply(0.7)
            })
            .stroke(Stroke::new(1.0, Color32::from_rgb(47, 61, 82)))
            .corner_radius(CornerRadius::same(10)),
    );
    let clicked = button.clicked();
    button.on_hover_text(if enabled {
        "Open the Create Server panel"
    } else {
        cap_hint()
    });
    if enabled && clicked {
        actions.push(Action::OpenCreate);
    }

    // The whole tile is a hit target too.
    if enabled && response.clicked() {
        actions.push(Action::OpenCreate);
    }
}

fn chip(ui: &mut egui::Ui, text: &str) {
    Frame::new()
        .fill(CARD_HOVER)
        .stroke(Stroke::new(1.0, Color32::from_rgb(44, 56, 75)))
        .corner_radius(CornerRadius::same(128))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(TEXT_MUTED));
        });
}

/// One server project card.
fn server_card(ui: &mut egui::Ui, card: &Card, state: &mut HubState, actions: &mut Vec<Action>) {
    let online = card.online();
    let focused = state.is_focused(&card.slug);
    // Reserve the surface *before* any inner widget: egui hands the click to
    // the topmost widget with click-sense, so the footer buttons below still
    // win while a click on empty card space reaches this handler.
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), CARD_HEIGHT),
        egui::Sense::click(),
    );
    let stroke = if focused {
        Stroke::new(1.5, TEAL)
    } else if online {
        Stroke::new(1.0, EMERALD.gamma_multiply(0.45))
    } else {
        Stroke::new(1.0, CARD_BORDER)
    };
    let fill = if response.hovered() && !focused {
        CARD_HOVER
    } else {
        CARD
    };
    ui.painter().rect_filled(rect, CornerRadius::same(14), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(14),
        stroke,
        egui::StrokeKind::Inside,
    );

    let mut body = ui.new_child(
        egui::UiBuilder::new()
            // 20px sides/top. The bottom stops 52px above the border: the
            // footer buttons below get their own pinned strip (34px row +
            // 8px gap + 10px inner margin), so the body can never push them
            // out of the card however the text lines wrap.
            .max_rect(egui::Rect::from_min_max(
                rect.min + egui::vec2(20.0, 20.0),
                rect.max - egui::vec2(20.0, 52.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    let ui = &mut body;

    // Row 1: icon + status pills.
    ui.horizontal(|ui| {
        icons::tile(ui, &card.icon, 44.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if online {
                pill(
                    ui,
                    &format!("● {}", card.state.as_str()),
                    EMERALD,
                    EMERALD.gamma_multiply(0.12),
                    EMERALD.gamma_multiply(0.35),
                );
                pill(
                    ui,
                    &format!("{}/{} Players", card.players, card.max_players),
                    TEXT_MUTED,
                    CARD_HOVER,
                    Color32::from_rgb(43, 55, 73),
                );
            } else {
                pill(
                    ui,
                    "○ OFFLINE",
                    TEXT_MUTED,
                    CARD_HOVER,
                    Color32::from_rgb(43, 55, 73),
                );
            }
        });
    });

    ui.add_space(14.0);
    ui.add(egui::Label::new(RichText::new(&card.name).size(17.0).strong().color(TEXT)).truncate());
    ui.add(
        egui::Label::new(
            RichText::new(card.version_line())
                .size(12.5)
                .color(TEXT_MUTED),
        )
        .truncate(),
    );

    ui.add_space(12.0);
    if card.managed() {
        pill(
            ui,
            "● Managed Workspace Server",
            Color32::from_rgb(110, 231, 183),
            EMERALD.gamma_multiply(0.12),
            EMERALD.gamma_multiply(0.35),
        );
    } else {
        pill(
            ui,
            "● Linked External Folder",
            Color32::from_rgb(252, 211, 141),
            AMBER.gamma_multiply(0.12),
            AMBER.gamma_multiply(0.30),
        );
    }

    ui.add_space(12.0);
    let network = card.network_line();
    let (network, tint) = if network.starts_with("Tunnel:") {
        (network, EMERALD)
    } else {
        (network, TEXT_MUTED)
    };
    ui.add(egui::Label::new(RichText::new(network).size(12.0).color(tint)).truncate());

    ui.add(
        egui::Label::new(
            RichText::new(format!("Directory: {}", card.directory))
                .size(12.0)
                .monospace()
                .color(TEXT_DIM),
        )
        .truncate(),
    );
    let last = relative_time(card.last_active);
    ui.add(
        egui::Label::new(
            RichText::new(format!("Last Active: {last}"))
                .size(12.0)
                .color(if online {
                    Color32::from_rgb(167, 243, 208)
                } else {
                    TEXT_MUTED
                }),
        )
        .truncate(),
    );

    // Footer: Open Dashboard + overflow menu, in their own 34px strip
    // pinned to the card bottom (8px gap above, 10px inner margin below).
    // The strip is a sibling of the body, not part of it, so however the
    // body content wraps the buttons stay inside the border.
    let mut footer = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                egui::pos2(rect.min.x + 20.0, rect.max.y - 44.0),
                rect.max - egui::vec2(20.0, 10.0),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let ui = &mut footer;
    let open_label = if online {
        RichText::new("Open Dashboard")
            .size(13.0)
            .strong()
            .color(Color32::from_rgb(167, 243, 208))
    } else {
        RichText::new("Open Dashboard")
            .size(13.0)
            .strong()
            .color(TEXT)
    };
    // 48 = the 40px ••• button + the 8px gap the row layout inserts.
    let open = ui.add_sized(
        [ui.available_width() - 48.0, 34.0],
        egui::Button::new(open_label)
            .fill(if online {
                EMERALD.gamma_multiply(0.14)
            } else {
                CARD_HOVER
            })
            .stroke(Stroke::new(
                1.0,
                if online {
                    EMERALD.gamma_multiply(0.5)
                } else {
                    Color32::from_rgb(43, 55, 73)
                },
            ))
            .corner_radius(CornerRadius::same(10)),
    );
    if open.clicked() {
        actions.push(Action::Open(card.slug.clone()));
    }

    let menu = ui
        .add_sized(
            [40.0, 34.0],
            egui::Button::new(RichText::new("•••").size(13.0).color(TEXT_MUTED))
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, Color32::from_rgb(43, 55, 73)))
                .corner_radius(CornerRadius::same(10)),
        )
        .on_hover_text("Server actions");
    card_menu(ui, &menu, card, state, actions);

    // A click anywhere on the card body focuses that server; the footer
    // buttons above claimed their own clicks, so this only fires on the
    // card's empty space (and never navigates away from the hub).
    if response.clicked() {
        actions.push(Action::Focus(card.slug.clone()));
    }
}

/// The `•••` popup: open the server folder, copy its path, unlink, or
/// delete. Stays open across frames (`state.card_menu`) until an item is
/// picked, a click lands outside, or Escape is pressed.
fn card_menu(
    ui: &mut egui::Ui,
    button: &egui::Response,
    card: &Card,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    let open = state.card_menu.as_deref() == Some(card.slug.as_str());
    if button.clicked() || button.secondary_clicked() {
        state.card_menu = if open { None } else { Some(card.slug.clone()) };
        return;
    }
    if !open {
        return;
    }

    let slug = card.slug.clone();
    let mut done: Option<&'static str> = None;
    let shown = egui::Area::new(egui::Id::unique(("card-menu", slug.clone())))
        .order(egui::Order::Foreground)
        .fixed_pos(button.rect.left_bottom() + egui::vec2(0.0, 6.0))
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, Color32::from_rgb(49, 64, 86)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_min_width(210.0);
                    menu_item(ui, "Open Server Folder", false, &mut done);
                    menu_item(ui, "Copy Folder Path", false, &mut done);
                    ui.separator();
                    menu_item(ui, "Unlink Server", false, &mut done);
                    menu_item(ui, "Delete Server…", true, &mut done);
                });
        });

    match done {
        Some("Open Server Folder") => actions.push(Action::Reveal(slug.clone())),
        Some("Copy Folder Path") => {
            // Managed folders resolve under the workspace root; linked ones
            // are already absolute.
            let dir = if card.managed() {
                state.workspace.path.join(&card.directory)
            } else {
                PathBuf::from(&card.directory)
            };
            let path = win_path(&dir.display().to_string());
            ui.ctx().copy_text(path.clone());
            state.toast(format!("Copied {path}"));
        }
        // Unlink keeps the files and frees the edition slot; delete goes
        // through the two-step inline confirmation card.
        Some("Unlink Server") => actions.push(Action::Unlink(slug.clone())),
        Some("Delete Server…") => state.pending = Some(Pending::Delete(slug.clone())),
        _ => {}
    }
    if done.is_some() {
        state.card_menu = None;
        return;
    }

    // Outside click or Escape dismisses without acting.
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let inside = match pointer {
        Some(p) => button.rect.contains(p) || shown.response.rect.contains(p),
        None => false,
    };
    let clicked_outside = ui.input(|i| i.pointer.any_click()) && !inside;
    if clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.card_menu = None;
    }
}

fn menu_item(ui: &mut egui::Ui, label: &'static str, danger: bool, out: &mut Option<&'static str>) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    let color = if danger {
        Color32::from_rgb(248, 113, 113)
    } else {
        TEXT
    };
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), CARD.gamma_multiply(1.4));
    }
    ui.painter().text(
        rect.left_center() + egui::vec2(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.5),
        color,
    );
    if response.clicked() {
        *out = Some(label);
    }
}

// ---------------------------------------------------------------------------
// Placeholder panes (real navigation, honest empty states)
// ---------------------------------------------------------------------------

/// A hub tab with no implementation yet: name, description, and where it
/// lands in the delivery plan.
/// Pane title + one-line blurb, matching the prototype's page headers.
fn pane_title(ui: &mut egui::Ui, tab: HubTab) {
    ui.add_space(8.0);
    ui.label(RichText::new(tab.label()).size(26.0).strong().color(TEXT));
    ui.add_space(4.0);
    ui.label(RichText::new(tab.blurb()).size(13.5).color(TEXT_MUTED));
    ui.add_space(20.0);
}

/// A titled pane section card (the Migration pane's numbered steps, the
/// Settings pane's blocks). `width` is the shared outer column width, so
/// every card in every pane ends on the same right-hand edge.
fn section(ui: &mut egui::Ui, width: f32, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(20))
        .show(ui, |ui| {
            // 20px margins each side + the 1px hairline.
            ui.set_width((width - 42.0).max(160.0));
            ui.label(RichText::new(title).size(13.0).strong().color(TEXT));
            ui.add_space(12.0);
            body(ui);
        });
    ui.add_space(12.0);
}

/// One labelled fact inside the fingerprint grid. `width` is the card's
/// outer width; every label wraps inside it instead of pushing the card
/// past the column edge.
fn artifact(ui: &mut egui::Ui, width: f32, label: &str, value: &str, sub: &str) {
    Frame::new()
        .fill(WELL)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            // `Frame::show` inherits the caller's layout, and this card is
            // drawn inside the fingerprint grid's left-to-right cells — pin
            // the stacked labels to a column.
            ui.vertical(|ui| {
                // 12px margins each side + the 1px hairline.
                ui.set_width((width - 26.0).max(80.0));
                ui.add(
                    egui::Label::new(
                        RichText::new(label.to_ascii_uppercase())
                            .size(10.5)
                            .strong()
                            .color(TEXT_DIM),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(RichText::new(value).size(13.0).strong().color(TEXT)).wrap(),
                );
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(sub).size(11.0).color(TEXT_MUTED)).wrap());
            });
        });
}

/// One migration-strategy card: title + badge line over a wrapped
/// description, outlined in its accent when selected. `width` is the card's
/// outer width, so both strategies always end on the same right-hand edge.
fn strategy_card(
    ui: &mut egui::Ui,
    width: f32,
    selected: bool,
    title: &str,
    badge: &str,
    text: &str,
    accent: Color32,
) -> egui::Response {
    Frame::new()
        .fill(if selected { CARD_HOVER } else { WELL })
        .stroke(Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected { accent } else { CARD_BORDER },
        ))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            // `Frame::show` inherits the caller's layout, and the two
            // strategy cards are drawn inside a `ui.horizontal` row — pin
            // title-over-description to a column.
            ui.vertical(|ui| {
                // 16px margins each side + the hairline.
                ui.set_width((width - 34.0).max(120.0));
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(title).size(14.0).strong().color(TEXT))
                            .wrap(),
                    );
                    ui.add_space(8.0);
                    pill(ui, badge, accent, WELL, CARD_BORDER);
                });
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(text).size(11.5).color(TEXT_MUTED)).wrap());
            });
        })
        .response
        .interact(egui::Sense::click())
}

/// Inline error box: "this folder is not a server" and friends.
fn error_box(ui: &mut egui::Ui, message: &str) {
    Frame::new()
        .fill(Color32::from_rgb(60, 22, 26))
        .stroke(Stroke::new(1.0, Color32::from_rgb(127, 29, 29)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("✕")
                        .size(12.0)
                        .strong()
                        .color(Color32::from_rgb(248, 113, 113)),
                );
                ui.label(
                    RichText::new(message)
                        .size(12.0)
                        .color(Color32::from_rgb(252, 165, 165)),
                );
            });
        });
}

// ---------------------------------------------------------------------------
// Migration Assistant
// ---------------------------------------------------------------------------

/// The Migration Assistant: folder picker (typed, Browse…, or dropped),
/// fingerprint summary, strategy cards, submit. Scans and imports leave as
/// [`Action`]s; results come back into [`MigrationPanel`].
pub fn migration(ui: &mut egui::Ui, state: &mut HubState) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("hub-pane-migration")
        .auto_shrink([false, false])
        // Keep the scrollbar visible: the submit buttons live at the bottom
        // of step 3, so the affordance to reach them must be obvious.
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .show(ui, |ui| {
            pane_title(ui, HubTab::Migration);
            let card_w = ui.available_width();
            let capped = state.at_cap();
            // The cap notice leads the pane until step 3 puts the commit
            // buttons on screen — then it moves down to stand over them, so
            // the same banner is never painted twice.
            if capped && state.migration.scan.is_none() {
                limit_banner(ui, state);
                ui.add_space(12.0);
            }

            let busy = state.migration.busy || state.migration.scanning;

            // A dropped folder is scanned right away.
            let dropped = ui.input(|i| i.raw.dropped_files.clone());
            if let Some(path) = dropped
                .first()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
            {
                if !busy && !state.at_cap() {
                    state.migration.path = path.to_string_lossy().into_owned();
                    state.migration.scan = None;
                    state.migration.error.clear();
                    state.migration.scanning = true;
                    actions.push(Action::ScanFolder(state.migration.path.trim().to_string()));
                }
            }

            // At the edition cap nothing can be brought in, so the whole
            // input row is disabled with the reason attached.
            let input_on = !busy && !capped;
            let cap_why = cap_hint();

            section(
                ui,
                card_w,
                "1. Select or Test an Existing Server Folder",
                |ui| {
                    ui.horizontal(|ui| {
                        let input = ui.add_enabled_ui(input_on, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut state.migration.path)
                                    .hint_text("C:\\Servers\\MyOldServer")
                                    .desired_width(380.0),
                            )
                        });
                        if capped {
                            input.response.on_hover_text(cap_why);
                        }
                        let browse = ui
                            .add_enabled(input_on, egui::Button::new("Browse…"))
                            .on_hover_text(if capped {
                                cap_why
                            } else {
                                "Pick a server folder to scan"
                            });
                        if browse.clicked() {
                            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                state.migration.path = folder.to_string_lossy().into_owned();
                                state.migration.scan = None;
                                state.migration.error.clear();
                                // Picking a folder scans it immediately, exactly
                                // like dropping one on the pane.
                                state.migration.scanning = true;
                                actions.push(Action::ScanFolder(
                                    state.migration.path.trim().to_string(),
                                ));
                            }
                        }
                        let scan_ready = input_on && !state.migration.path.trim().is_empty();
                        let scan = ui
                            .add_enabled(scan_ready, egui::Button::new("Scan Folder"))
                            .on_hover_text(if capped {
                                cap_why
                            } else {
                                "Fingerprint the folder's server artifacts"
                            });
                        if scan.clicked() {
                            state.migration.scanning = true;
                            state.migration.error.clear();
                            actions
                                .push(Action::ScanFolder(state.migration.path.trim().to_string()));
                        }
                        super::theme::refresh_indicator(
                            ui,
                            state.migration.scanning,
                            "Scanning folder…",
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Or drag & drop a server folder anywhere on this pane.")
                            .size(11.0)
                            .color(TEXT_DIM),
                    );
                },
            );

            // A failed scan renders as a visible inline error box right
            // below the input card.
            if state.migration.scan.is_none() && !state.migration.error.is_empty() {
                ui.add_space(8.0);
                error_box(ui, &state.migration.error);
            }

            if let Some(scan) = &state.migration.scan {
                section(ui, card_w, "2. Auto-Detected Server Artifacts", |ui| {
                    ui.horizontal(|ui| {
                        pill(
                            ui,
                            "✓ Ready to Migrate",
                            EMERALD,
                            Color32::from_rgb(6, 46, 34),
                            Color32::from_rgb(16, 110, 78),
                        );
                    });
                    ui.add_space(10.0);
                    let build_line = match (scan.mc.as_deref(), scan.build) {
                        (Some(mc), 0) => format!("Minecraft {mc}"),
                        (Some(mc), b) => format!("Minecraft {mc} (b{b})"),
                        (None, _) => "Unknown Minecraft version".to_string(),
                    };
                    let java_line = scan
                        .java_major
                        .map(|n| format!("Auto-binds Java {n}"))
                        .unwrap_or_else(|| "Java auto-detected on start".to_string());
                    let eula_line = if scan.eula {
                        "eula=true verified"
                    } else {
                        "eula not accepted yet"
                    };
                    let playit_value = if scan.playit_binary.is_some() {
                        "Agent binary detected"
                    } else {
                        "No local binary"
                    };
                    let playit_sub = scan
                        .playit_binary
                        .as_ref()
                        .map(|p| win_path(&p.display().to_string()))
                        .unwrap_or_else(|| "—".to_string());
                    let world_value = if scan.world_bytes > 0 {
                        format!("world/ • {}", bytes_label(scan.world_bytes))
                    } else {
                        "No world/ data".to_string()
                    };
                    // Four artifacts in a true 2×2 grid: each column is
                    // exactly `col_w` wide, so PLAYIT.GG can never clip past
                    // the right edge (1100–1440px window widths included).
                    let inner_w = ui.available_width();
                    let col_w = ((inner_w - 12.0) / 2.0).max(220.0);
                    egui::Grid::new("migration-artifacts")
                        .num_columns(2)
                        .spacing([10.0, 10.0])
                        .show(ui, |ui| {
                            artifact(ui, col_w, "Engine & Build", &build_line, &java_line);
                            artifact(
                                ui,
                                col_w,
                                "server.properties",
                                &format!("Port {} • {}", scan.port, scan.gamemode),
                                &format!("Max players {} • {eula_line}", scan.max_players),
                            );
                            ui.end_row();
                            artifact(
                                ui,
                                col_w,
                                "World & Plugins",
                                &world_value,
                                &format!("{} JARs in plugins/", scan.plugins.len()),
                            );
                            artifact(ui, col_w, "Playit.gg Agent", playit_value, &playit_sub);
                            ui.end_row();
                        });
                });

                section(ui, card_w, "3. Choose Migration Strategy", |ui| {
                    let (import_title, import_badge, import_text) = (
                        "Import into Workspace",
                        "Recommended",
                        "Copies server files into this workspace, seeds the jar into \
                         cache/jars/, and deduplicates playit.exe into tools/ while \
                         preserving your tunnel secret.",
                    );
                    let (link_title, link_badge, link_text) = (
                        "Link Folder In-Place",
                        "Zero Copy",
                        "Registers the folder in workspace.json as a Linked External \
                         Folder without duplicating multi-GB worlds, while still \
                         sharing workspace JDKs and JAR cache.",
                    );
                    // Two strategy cards share the row at strictly `col_w`
                    // each; below 540px inner width they stack so the
                    // wrapped descriptions never clip off the right edge.
                    let inner_w = ui.available_width();
                    let stacked = inner_w < 540.0;
                    let col_w = ((inner_w - 12.0) / 2.0).max(220.0);
                    let width = if stacked { inner_w } else { col_w };
                    let strategies = [
                        (true, import_title, import_badge, import_text, TEAL),
                        (false, link_title, link_badge, link_text, AMBER),
                    ];
                    let mut draw =
                        |ui: &mut egui::Ui, strategy: &(bool, &str, &str, &str, Color32)| {
                            let (import, title, badge, text, accent) = *strategy;
                            let selected = state.migration.import == import;
                            let card =
                                strategy_card(ui, width, selected, title, badge, text, accent);
                            if card.clicked() && !busy {
                                state.migration.import = import;
                            }
                        };
                    if stacked {
                        draw(ui, &strategies[0]);
                        ui.add_space(10.0);
                        draw(ui, &strategies[1]);
                    } else {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            draw(ui, &strategies[0]);
                            draw(ui, &strategies[1]);
                        });
                    }

                    if !state.migration.error.is_empty() {
                        ui.add_space(6.0);
                        ui.colored_label(ui.visuals().error_fg_color, &state.migration.error);
                    }
                    if busy {
                        ui.add_space(6.0);
                        ui.add(egui::ProgressBar::new(0.0).animate(true).text(
                            if state.migration.scanning {
                                "Scanning folder…"
                            } else {
                                "Migrating…"
                            },
                        ));
                        // Keep the pulse animating for the whole job.
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(16));
                    }

                    ui.add_space(10.0);
                    if capped {
                        limit_banner(ui, state);
                        ui.add_space(8.0);
                    }
                    // Two explicit submit paths: the chosen strategy is set
                    // by the button itself, so both always work.
                    ui.horizontal_wrapped(|ui| {
                        let import = ui
                            .add_enabled(
                                !busy && !capped,
                                egui::Button::new(
                                    RichText::new("Import into Workspace")
                                        .size(13.0)
                                        .strong()
                                        .color(if busy || capped { TEXT_DIM } else { TEXT }),
                                )
                                .fill(TEAL)
                                .corner_radius(CornerRadius::same(10)),
                            )
                            .on_hover_text(if capped {
                                cap_why
                            } else {
                                "Copy the server into this workspace's servers/ folder"
                            });
                        if import.clicked() {
                            state.migration.import = true;
                            match state.migration.request(state.cards.len(), &state.limits) {
                                Ok(request) => {
                                    state.migration.busy = true;
                                    state.migration.error.clear();
                                    actions.push(Action::Migrate(request));
                                }
                                Err(e) => state.migration.error = e,
                            }
                        }

                        ui.add_space(8.0);

                        let link = ui
                            .add_enabled(
                                !busy && !capped,
                                egui::Button::new(
                                    RichText::new("Link In-Place")
                                        .size(13.0)
                                        .strong()
                                        .color(if busy || capped { TEXT_DIM } else { TEXT }),
                                )
                                .fill(CARD_HOVER)
                                .stroke(Stroke::new(1.0, AMBER.gamma_multiply(0.5)))
                                .corner_radius(CornerRadius::same(10)),
                            )
                            .on_hover_text(if capped {
                                cap_why
                            } else {
                                "Register the folder where it is, without copying files"
                            });
                        if link.clicked() {
                            state.migration.import = false;
                            match state.migration.request(state.cards.len(), &state.limits) {
                                Ok(request) => {
                                    state.migration.busy = true;
                                    state.migration.error.clear();
                                    actions.push(Action::Migrate(request));
                                }
                                Err(e) => state.migration.error = e,
                            }
                        }
                    });
                });
            }
        });
    actions
}

// ---------------------------------------------------------------------------
// Java Runtimes
// ---------------------------------------------------------------------------

/// Detected system Java + the workspace's Temurin JDKs: download or remove
/// 8/17/21/25.
pub fn runtimes(ui: &mut egui::Ui, state: &mut HubState) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("hub-pane-runtimes")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            pane_title(ui, HubTab::Runtimes);

            // Every runtime card shares one width — the full pane width —
            // so the cards read as one uniform stack stretching across the
            // pane and using up all available space.
            let card_w = ui.available_width();

            Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0, CARD_BORDER))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width((card_w - 34.0).max(200.0));
                    ui.label(
                        RichText::new("Minecraft servers need Java")
                            .size(14.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "MC-Supervisor runs servers with Java already installed on \
                                 this computer when it is compatible, or with a Temurin JDK \
                                 downloaded below into the workspace. Each server picks its \
                                 Java automatically by Minecraft version; override it in the \
                                 server's Settings tab.",
                            )
                            .size(12.0)
                            .color(TEXT_MUTED),
                        )
                        .wrap(),
                    );
                });
            ui.add_space(14.0);

            // Java found on this computer (outside the workspace runtimes).
            let managed_root = state.workspace.runtimes_dir();
            let has_ws = !state.workspace.path.as_os_str().is_empty();
            let system: Vec<java::Runtime> = state
                .runtimes
                .detected
                .iter()
                .filter(|r| !has_ws || !r.java_exe.starts_with(&managed_root))
                .cloned()
                .collect();
            // System Java header: Scan/Browse act independently of the
            // Temurin catalog so one slow walk never blocks the other.
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Detected on this computer")
                        .size(13.0)
                        .strong()
                        .color(TEXT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !state.runtimes.scanning_java,
                            egui::Button::new(RichText::new("Scan Java").size(12.0))
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .on_hover_text("Scan JAVA_HOME, PATH, and common Java install folders")
                        .clicked()
                    {
                        actions.push(Action::ScanJava);
                    }
                    if ui
                        .add_enabled(
                            !state.runtimes.scanning_java,
                            egui::Button::new(RichText::new("Browse Java…").size(12.0))
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .on_hover_text("Locate a Java executable manually (JDK bin\\java.exe)")
                        .clicked()
                    {
                        actions.push(Action::BrowseJava);
                    }
                });
            });
            if state.runtimes.scanning_java {
                ui.add_space(8.0);
                ui.add(
                    egui::ProgressBar::new(0.5)
                        .animate(true)
                        .desired_width(card_w.max(200.0)),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Scanning installed Java…")
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(16));
            }
            ui.add_space(8.0);
            if !state.runtimes.scanned {
                if !state.runtimes.scanning_java {
                    ui.label(
                        RichText::new("Not scanned yet — click Scan Java or Browse Java…")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                }
            } else if system.is_empty() {
                let managed_installed = state.runtimes.rows.iter().any(|r| r.installed);
                Frame::new()
                    .fill(WELL)
                    .stroke(Stroke::new(1.0, CARD_BORDER))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width((card_w - 30.0).max(200.0));
                        ui.label(
                            RichText::new(
                                "No system-wide Java installation found on this computer.",
                            )
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                        if state.runtimes.loading {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Checking workspace runtimes…")
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                            );
                        } else if managed_installed {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Workspace-managed Eclipse Temurin is ready below.",
                                )
                                .size(11.5)
                                .color(TEXT_MUTED),
                            );
                        } else {
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                let free = state.runtimes.busy_major.is_none();
                                if ui
                                    .add_enabled(
                                        free,
                                        egui::Button::new(
                                            RichText::new("Download Temurin 21")
                                                .size(12.0)
                                                .strong(),
                                        )
                                        .fill(TEAL)
                                        .corner_radius(CornerRadius::same(10)),
                                    )
                                    .clicked()
                                {
                                    actions.push(Action::DownloadJdk(21));
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Browse Java…").size(12.0),
                                        )
                                        .corner_radius(CornerRadius::same(10)),
                                    )
                                    .clicked()
                                {
                                    actions.push(Action::BrowseJava);
                                }
                            });
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(
                                    "If Java is already installed elsewhere, Browse Java to its \
                                 bin\\java.exe.",
                                )
                                .size(11.0)
                                .color(TEXT_DIM),
                            );
                        }
                    });
            } else {
                for rt in &system {
                    Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width((card_w - 34.0).max(200.0));
                            ui.horizontal(|ui| {
                                Frame::new()
                                    .fill(WELL)
                                    .stroke(Stroke::new(1.0, CARD_BORDER))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(12, 10))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!("J{}", rt.major))
                                                .size(15.0)
                                                .strong()
                                                .color(TEAL),
                                        );
                                    });
                                ui.add_space(10.0);
                                ui.vertical(|ui| {
                                    let label = if java::is_temurin(rt, &managed_root) {
                                        format!("Eclipse Temurin {}", rt.major)
                                    } else {
                                        format!("Java {}", rt.major)
                                    };
                                    ui.label(
                                        RichText::new(label)
                                            .size(14.0)
                                            .strong()
                                            .color(TEXT),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(win_path(
                                                &rt.java_exe.display().to_string(),
                                            ))
                                            .size(11.0)
                                            .color(TEXT_DIM),
                                        )
                                        .truncate(),
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        pill(
                                            ui,
                                            "Installed on system",
                                            TEAL,
                                            WELL,
                                            CARD_BORDER,
                                        );
                                    },
                                );
                            });
                        });
                    ui.add_space(10.0);
                }
            }
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Managed Runtimes (downloaded by MC-Supervisor)")
                        .size(13.0)
                        .strong()
                        .color(TEXT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !state.runtimes.loading,
                            egui::Button::new(RichText::new("Scan Temurin").size(12.0))
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .on_hover_text(
                            "Rescan Eclipse Temurin installs and workspace runtimes",
                        )
                        .clicked()
                    {
                        actions.push(Action::ScanTemurin);
                    }
                    if ui
                        .add_enabled(
                            !state.runtimes.loading,
                            egui::Button::new(RichText::new("Browse Temurin…").size(12.0))
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .on_hover_text(
                            "Locate an Eclipse Temurin java.exe manually (JDK bin\\java.exe)",
                        )
                        .clicked()
                    {
                        actions.push(Action::BrowseTemurin);
                    }
                });
            });
            if state.runtimes.loading {
                ui.add_space(8.0);
                ui.add(
                    egui::ProgressBar::new(0.5)
                        .animate(true)
                        .desired_width(card_w.max(200.0)),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Scanning Eclipse Temurin…")
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(16));
            }
            ui.add_space(8.0);

            for row in &state.runtimes.rows {
                // A missing workspace JDK may still be satisfied by a
                // system-wide install of the same major (e.g. Temurin 21 under
                // Program Files). Prefer a Temurin system install over other
                // vendors when several match.
                let system_rt = state
                    .runtimes
                    .detected
                    .iter()
                    .filter(|r| {
                        r.major == row.major
                            && (!has_ws || !r.java_exe.starts_with(&managed_root))
                    })
                    .max_by_key(|r| {
                        (java::is_temurin(r, &managed_root), r.java_exe.clone())
                    })
                    .cloned();
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, CARD_BORDER))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 32.0);
                        ui.horizontal(|ui| {
                            Frame::new()
                                .fill(WELL)
                                .stroke(Stroke::new(1.0, CARD_BORDER))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::symmetric(12, 10))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!("J{}", row.major))
                                            .size(15.0)
                                            .strong()
                                            .color(TEAL),
                                    );
                                });
                            ui.add_space(10.0);

                            // Left column: name + resolved java path, given
                            // only the width the action column leaves free.
                            // Both lines truncate so the row stays one row.
                            // 68 Cancel + 8 + 112 readout + 8 + 160 bar, all fixed.
                            let action_width = 360.0;
                            let text_width = (ui.available_width() - action_width - 8.0).max(120.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(text_width, 40.0),
                                egui::Layout::top_down(egui::Align::LEFT),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("Eclipse Temurin {}", row.major))
                                                .size(14.0)
                                                .strong()
                                                .color(TEXT),
                                        )
                                        .truncate(),
                                    );
                                    let resolved_exe = row
                                        .java_exe
                                        .clone()
                                        .or_else(|| {
                                            system_rt
                                                .as_ref()
                                                .map(|r| r.java_exe.clone())
                                        })
                                        .unwrap_or_else(|| {
                                            state
                                                .workspace
                                                .runtimes_dir()
                                                .join(format!("jdk-{}/bin/java", row.major))
                                        });
                                    let hint = win_path(&resolved_exe.display().to_string());
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(hint).size(11.0).color(TEXT_DIM),
                                        )
                                        .truncate(),
                                    );
                                },
                            );

                            // Right-hand action column. While downloading,
                            // the progress bar + readout + Cancel replace the
                            // idle badge/button pair *in place* so nothing
                            // wraps onto a second line under the J17 badge.
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if state.runtimes.busy_major == Some(row.major) {
                                        // Fixed-width Cancel so the whole
                                        // progress cluster never shifts.
                                        if ui
                                            .add_sized(
                                                [68.0, 26.0],
                                                egui::Button::new(
                                                    RichText::new("Cancel").size(12.0).color(TEXT),
                                                )
                                                .fill(CARD_HOVER)
                                                .stroke(Stroke::new(
                                                    1.0,
                                                    Color32::from_rgb(127, 29, 29),
                                                ))
                                                .corner_radius(CornerRadius::same(10)),
                                            )
                                            .clicked()
                                        {
                                            actions.push(Action::CancelJdk(row.major));
                                        }
                                        let (done, total) = state.runtimes.progress;
                                        let fraction = match total {
                                            Some(t) if t > 0 => done as f32 / t as f32,
                                            _ => 0.0,
                                        };
                                        // Whole megabytes, zero-padded, in a
                                        // monospace face: the readout grows
                                        // 6 MB → 105 MB without reflowing.
                                        let readout = match total {
                                            Some(t) => {
                                                format!("{:>3} MB / {:>3} MB", done >> 20, t >> 20)
                                            }
                                            None => format!("{:>3} MB", done >> 20),
                                        };
                                        ui.add_space(8.0);
                                        // Fixed 112px, right-aligned: the
                                        // byte counter can never nudge the
                                        // bar left as the digits grow.
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(112.0, 20.0),
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(readout)
                                                            .monospace()
                                                            .size(11.0)
                                                            .color(TEXT_MUTED),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );
                                        ui.add_space(8.0);
                                        ui.add(
                                            egui::ProgressBar::new(fraction)
                                                .animate(true)
                                                .desired_width(160.0),
                                        );
                                        // Keep the pulse animating while
                                        // the download runs.
                                        ui.ctx().request_repaint_after(
                                            std::time::Duration::from_millis(16),
                                        );
                                    } else if row.installed {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Remove").size(12.0),
                                                )
                                                .corner_radius(CornerRadius::same(10)),
                                            )
                                            .clicked()
                                        {
                                            actions.push(Action::RemoveJdk(row.major));
                                        }
                                        ui.add_space(10.0);
                                        pill(
                                            ui,
                                            &format!("✓ Installed • {}", bytes_label(row.bytes)),
                                            EMERALD,
                                            Color32::from_rgb(6, 46, 34),
                                            Color32::from_rgb(16, 110, 78),
                                        );
                                    } else if let Some(sys) = &system_rt {
                                        let free = state.runtimes.busy_major.is_none();
                                        if ui
                                            .add_enabled(
                                                free,
                                                egui::Button::new(
                                                    RichText::new("Download Temurin")
                                                        .size(12.0)
                                                        .strong(),
                                                )
                                                .fill(CARD_HOVER)
                                                .stroke(Stroke::new(1.0, CARD_BORDER))
                                                .corner_radius(CornerRadius::same(10)),
                                            )
                                            .on_hover_text(
                                                "Optional — downloads a workspace copy of Temurin",
                                            )
                                            .clicked()
                                        {
                                            actions.push(Action::DownloadJdk(row.major));
                                        }
                                        ui.add_space(10.0);
                                        if java::is_temurin(sys, &managed_root) {
                                            pill(
                                                ui,
                                                "✓ Installed on system",
                                                EMERALD,
                                                Color32::from_rgb(6, 46, 34),
                                                Color32::from_rgb(16, 110, 78),
                                            );
                                        } else {
                                            pill(
                                                ui,
                                                &format!("✓ System Java {}", row.major),
                                                TEAL,
                                                WELL,
                                                CARD_BORDER,
                                            );
                                        }
                                    } else {
                                        let free = state.runtimes.busy_major.is_none();
                                        if ui
                                            .add_enabled(
                                                free,
                                                egui::Button::new(
                                                    RichText::new("Download Temurin")
                                                        .size(12.0)
                                                        .strong(),
                                                )
                                                .fill(TEAL)
                                                .corner_radius(CornerRadius::same(10)),
                                            )
                                            .clicked()
                                        {
                                            actions.push(Action::DownloadJdk(row.major));
                                        }
                                        ui.add_space(10.0);
                                        pill(ui, "Not Installed", TEXT_MUTED, WELL, CARD_BORDER);
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(10.0);
            }

            if !state.runtimes.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &state.runtimes.error);
            }
        });
    actions
}

// ---------------------------------------------------------------------------
// Playit Tunnels
// ---------------------------------------------------------------------------

/// The shared playit agent and one row per server's tunnel.
pub fn tunnels(ui: &mut egui::Ui, state: &mut HubState) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("hub-pane-tunnels")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            pane_title(ui, HubTab::Tunnels);
            let card_w = ui.available_width();

            // Bounded 32px status row, same rhythm as the other panes'
            // header toolbars.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 32.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    if state.playit_installed {
                        pill(
                            ui,
                            "● Agent Ready",
                            EMERALD,
                            Color32::from_rgb(6, 46, 34),
                            Color32::from_rgb(16, 110, 78),
                        );
                    } else {
                        pill(ui, "Agent not installed", TEXT_MUTED, WELL, CARD_BORDER);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !state.refreshing,
                                egui::Button::new(RichText::new("⟳ Refresh").size(12.0))
                                    .corner_radius(CornerRadius::same(10)),
                            )
                            .on_hover_text("Re-check the playit agent and tunnels")
                            .clicked()
                        {
                            actions.push(Action::Refresh);
                        }
                        super::theme::refresh_indicator(ui, state.refreshing, "Refreshing…");
                    });
                },
            );
            ui.add_space(14.0);

            // Until the agent is in tools/ *and* the account is linked, a
            // guided 3-step card replaces the bare "drop it in tools/"
            // guesswork. A card already publishing a tunnel hostname proves
            // the link across sessions; `playit.linked` keeps the card up
            // through its own "✓ Agent Linked & Connected" confirmation.
            let linked = state.playit.linked || state.cards.iter().any(|c| !c.tunnel.is_empty());
            if !state.playit_installed || !linked || state.playit.linked {
                playit_setup_card(ui, card_w, state, &mut actions);
            }

            for card in &state.cards {
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, CARD_BORDER))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        // 16px margins each side + the hairline.
                        ui.set_width((card_w - 34.0).max(200.0));
                        ui.horizontal_wrapped(|ui| {
                            icons::tile(ui, &card.icon, 30.0);
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&card.name).size(14.0).strong().color(TEXT));
                                let endpoint = if card.tunnel.is_empty() {
                                    format!("localhost:{}", card.port)
                                } else {
                                    format!("{} → localhost:{}", card.tunnel, card.port)
                                };
                                ui.label(RichText::new(endpoint).size(11.5).color(TEXT_DIM));
                            });
                            ui.add_space(20.0);
                            let live = card.online() && !card.tunnel.is_empty();
                            if live {
                                pill(
                                    ui,
                                    "● Tunnel Active",
                                    EMERALD,
                                    Color32::from_rgb(6, 46, 34),
                                    Color32::from_rgb(16, 110, 78),
                                );
                            } else {
                                pill(ui, "○ Standby", TEXT_MUTED, WELL, CARD_BORDER);
                            }
                            ui.add_space(10.0);
                            if ui
                                .add_enabled(
                                    !card.tunnel.is_empty(),
                                    egui::Button::new(RichText::new("Copy Address").size(11.5))
                                        .corner_radius(CornerRadius::same(10)),
                                )
                                .clicked()
                            {
                                ui.ctx().copy_text(card.tunnel.clone());
                            }
                            ui.add_space(6.0);
                            let toggle = if card.playit {
                                "Playit: on"
                            } else {
                                "Playit: off"
                            };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(toggle).size(11.5))
                                        .corner_radius(CornerRadius::same(10)),
                                )
                                .clicked()
                            {
                                actions.push(Action::SetPlayit(card.slug.clone(), !card.playit));
                            }
                        });
                    });
                ui.add_space(10.0);
            }
        });
    actions
}

/// The guided 3-step Playit setup card: get `playit.exe`, link the account
/// (one-click claim), then create the tunnel and paste the join address.
fn playit_setup_card(
    ui: &mut egui::Ui,
    width: f32,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    let button = |text: &str| {
        egui::Button::new(RichText::new(text).size(11.5))
            .fill(CARD_HOVER)
            .stroke(Stroke::new(1.0, CARD_BORDER))
            .corner_radius(CornerRadius::same(8))
    };
    section(ui, width, "Set up Playit.gg tunnels", |ui| {
        // Step 1 — Get playit.exe (Windows x64)
        ui.label(
            RichText::new("Step 1 — Get playit.exe (Windows x64)")
                .size(12.0)
                .strong()
                .color(TEXT),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Playit.gg lets friends join your server over the internet \
                 without router port forwarding. Download the console agent \
                 (playit.exe) below — not the Playit desktop app or the .msi \
                 installer — then import it here.",
            )
            .size(11.5)
            .color(TEXT_MUTED),
        );
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add(button("Download playit Agent (exe)")).clicked() {
                actions.push(Action::OpenUrl(
                    "https://github.com/playit-cloud/playit-agent/releases/latest/download/playit-windows-x86_64.exe"
                        .to_string(),
                ));
            }
            if ui.add(button("Scan & Import playit.exe")).clicked() {
                actions.push(Action::ScanImportPlayit);
            }
            if ui.add(button("Browse for playit.exe...")).clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("playit agent", &["exe"])
                    .pick_file()
                {
                    actions.push(Action::ImportPlayit(path.display().to_string()));
                }
            }
            if ui.add(button("Open tools folder")).clicked() {
                let tools = win_path(&state.workspace.tools_dir().display().to_string());
                actions.push(Action::RevealPath(tools));
            }
        });
        if !state.playit.error.is_empty() {
            ui.add_space(6.0);
            error_box(ui, &state.playit.error);
        }

        ui.add_space(12.0);

        // Step 2 — Link Your Playit Account (One-Click Claim)
        ui.label(
            RichText::new("Step 2 — Link Your Playit Account (One-Click Claim)")
                .size(12.0)
                .strong()
                .color(TEXT),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(state.playit_installed, button("Link Playit Account"))
                .clicked()
            {
                actions.push(Action::ClaimPlayit);
            }
            if state.playit.linked {
                pill(
                    ui,
                    "✓ Agent Linked & Connected",
                    EMERALD,
                    Color32::from_rgb(6, 46, 34),
                    Color32::from_rgb(16, 110, 78),
                );
            } else if state.playit.claiming {
                pill(
                    ui,
                    "Waiting for browser claim...",
                    AMBER,
                    AMBER.gamma_multiply(0.12),
                    AMBER.gamma_multiply(0.30),
                );
            }
            if let Some(url) = state.playit.claim_url.clone() {
                if ui.add(button("Open Claim URL in Browser")).clicked() {
                    actions.push(Action::OpenUrl(url));
                }
            }
        });
        if let Some(url) = &state.playit.claim_url {
            ui.add_space(4.0);
            ui.label(RichText::new(url).size(11.0).color(TEXT_DIM));
        }

        ui.add_space(12.0);

        // Step 3 — Create Tunnel & Paste Your Join Address
        ui.label(
            RichText::new("Step 3 — Create Tunnel & Paste Your Join Address")
                .size(12.0)
                .strong()
                .color(TEXT),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new("In the Playit dashboard: Add Tunnel → Minecraft Java → 127.0.0.1:25565")
                .size(11.5)
                .color(TEXT_MUTED),
        );
        ui.add_space(8.0);
        if ui.add(button("Open Playit Tunnels Page")).clicked() {
            actions.push(Action::OpenUrl(
                "https://playit.gg/account/tunnels".to_string(),
            ));
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Paste your .ply.gg / .joinmc.link address using the ✎ button \
                 on your server's Overview page.",
            )
            .size(11.5)
            .color(TEXT_DIM),
        );
    });
}

// ---------------------------------------------------------------------------
// Workspace Backups
// ---------------------------------------------------------------------------

/// Aggregate snapshot list across every server (read-only until the Backups
/// tab lands with restore/delete).
pub fn backups(ui: &mut egui::Ui, state: &mut HubState) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("hub-pane-backups")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            pane_title(ui, HubTab::Backups);
            let card_w = ui.available_width();

            // The spinner tracks the real worker round-trip: it turns from
            // the click until the re-walked rows arrive, instead of running
            // a fixed window over a synchronous scan.
            let loading = state.backups_loading;
            // Bounded 32px toolbar row: `horizontal_centered` allocates the
            // full remaining pane height and pushes the snapshot list into a
            // giant black gap below.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 32.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    if ui
                        .add_enabled(
                            !loading,
                            egui::Button::new(RichText::new("Refresh").size(12.0))
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .clicked()
                    {
                        actions.push(Action::RescanBackups);
                    }
                    if loading {
                        ui.spinner();
                        ui.label(RichText::new("Refreshing…").size(11.5).color(TEXT_MUTED));
                        // Keep the spinner turning for the whole walk.
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(16));
                    }
                },
            );
            ui.add_space(16.0);

            let rows = state.backups.clone().unwrap_or_default();
            if rows.is_empty() {
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, CARD_BORDER))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(24))
                    .show(ui, |ui| {
                        // 24px margins each side + the hairline.
                        ui.set_width((card_w - 50.0).max(200.0));
                        ui.set_min_height(160.0);
                        ui.vertical_centered(|ui| {
                            ui.add_space(36.0);
                            if loading {
                                // First open: the walk is still on the
                                // worker — a spinner, not an instant
                                // "nothing here" flash.
                                ui.spinner();
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Loading snapshots…")
                                        .size(14.0)
                                        .color(TEXT_MUTED),
                                );
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_millis(16));
                            } else {
                                ui.label(
                                    RichText::new("No snapshots yet")
                                        .size(16.0)
                                        .strong()
                                        .color(TEXT),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "World snapshots taken before version switches and \
                                         restores land here, one folder per server.",
                                    )
                                    .size(12.5)
                                    .color(TEXT_MUTED),
                                );
                            }
                        });
                    });
                return;
            }

            for row in &rows {
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, CARD_BORDER))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        // 16px margins each side + the hairline.
                        ui.set_width((card_w - 34.0).max(200.0));
                        ui.horizontal_wrapped(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&row.name).size(14.0).strong().color(TEXT),
                                    );
                                    ui.add_space(8.0);
                                    Frame::new()
                                        .fill(WELL)
                                        .stroke(Stroke::new(1.0, CARD_BORDER))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(8, 2))
                                        .show(ui, |ui| {
                                            ui.label(RichText::new(&row.id).size(10.5).color(TEAL));
                                        });
                                });
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(format!(
                                        "{} • {} • {}",
                                        row.reason,
                                        relative_time(row.created_unix),
                                        bytes_label(row.bytes)
                                    ))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                                );
                            });
                        });
                    });
                ui.add_space(10.0);
            }
        });
    actions
}

// ---------------------------------------------------------------------------
// App Settings
// ---------------------------------------------------------------------------

/// Workspace root (display + move), edition limits, app preferences.
pub fn settings(ui: &mut egui::Ui, state: &mut HubState) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("hub-pane-settings")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            pane_title(ui, HubTab::Settings);
            // All three cards share this column width, so their right-hand
            // edges align exactly.
            let card_w = ui.available_width();

            section(ui, card_w, "Active Workspace Root", |ui| {
                ui.label(
                    RichText::new(win_path(&state.workspace.path.display().to_string()))
                        .size(12.0)
                        .color(TEAL),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Subdirectories: servers/, tools/, runtimes/, cache/jars/, backups/",
                    )
                    .size(11.5)
                    .color(TEXT_MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.settings.root_edit)
                            .hint_text("D:\\Minecraft\\workspace")
                            .desired_width(380.0),
                    );
                    // Browse… fills the input with a picked folder.
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Browse…").size(12.0))
                                .fill(CARD_HOVER)
                                .stroke(Stroke::new(1.0, CARD_BORDER))
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .clicked()
                    {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            state.settings.root_edit = folder.to_string_lossy().into_owned();
                            state.settings.error.clear();
                        }
                    }
                    // Move Root only lights up when the typed path actually
                    // differs from the current root.
                    let changed = win_path(state.settings.root_edit.trim())
                        != win_path(&state.workspace.path.display().to_string());
                    if ui
                        .add_enabled(
                            changed && !state.settings.root_edit.trim().is_empty(),
                            egui::Button::new(RichText::new("Move Root").size(12.0).strong())
                                .fill(TEAL)
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .clicked()
                    {
                        state.settings.error.clear();
                        actions.push(Action::RelocateWorkspace(
                            state.settings.root_edit.trim().to_string(),
                        ));
                    }
                });
                if !state.settings.error.is_empty() {
                    ui.add_space(6.0);
                    ui.colored_label(ui.visuals().error_fg_color, &state.settings.error);
                }
            });

            let limits = state.limits;
            section(ui, card_w, "Free Edition Limits", |ui| {
                for (label, value) in [
                    ("Servers per workspace", format!("{}", limits.max_servers)),
                    (
                        "RAM per server",
                        format!("{}–{} MB", limits.min_ram_mb, limits.max_ram_mb),
                    ),
                    ("Max players cap", format!("{}", limits.max_players_cap)),
                    (
                        "Remote servers",
                        if limits.allow_remote_servers {
                            "Allowed".to_string()
                        } else {
                            "Local-only".to_string()
                        },
                    ),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(label).size(12.5).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        ui.label(RichText::new(value).size(12.5).strong().color(TEXT));
                    });
                }
            });

            section(ui, card_w, "Behavior", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Keep Servers Running When Returning to Projects Hub")
                            .size(12.5)
                            .color(TEXT),
                    );
                    ui.add_space(12.0);
                    pill(
                        ui,
                        "Enabled",
                        EMERALD,
                        Color32::from_rgb(6, 46, 34),
                        Color32::from_rgb(16, 110, 78),
                    );
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Allows switching between dashboards or managing multiple \
                         servers concurrently.",
                    )
                    .size(11.5)
                    .color(TEXT_MUTED),
                );
            });
        });
    actions
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Rounded pill used for status, players and the Managed/Linked badge.
fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, fill: Color32, border: Color32) {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(128))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            // truncate: pills appear in both row and column flows; never wrap.
            ui.add(egui::Label::new(RichText::new(text).size(10.5).strong().color(fg)).truncate());
        });
}

/// Windows display convention: every rendered path uses backslashes, never
/// the mixed `/` and `\` a `Path::join` or a Unix-style label can produce.
fn win_path(path: &str) -> String {
    path.replace('/', "\\")
}

/// Dashed outline that traces `rect`'s rounded border exactly — corners
/// included — so the dashes hug the same rounded shape the tile's fill has.
fn dashed_border(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    color: Color32,
    dash: f32,
    gap: f32,
) {
    let stroke = Stroke::new(1.6, color);
    let r = radius
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0)
        .max(0.0);

    // The outline as a dense polyline: four straights + four quarter arcs,
    // walked clockwise from the top-left corner.
    let (l, t, right, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut pts: Vec<egui::Pos2> = Vec::new();
    let arc = |center: egui::Pos2, start: f32, end: f32, pts: &mut Vec<egui::Pos2>| {
        const STEPS: usize = 8;
        for i in 0..=STEPS {
            let a = start + (end - start) * (i as f32 / STEPS as f32);
            pts.push(center + r * egui::vec2(a.cos(), a.sin()));
        }
    };
    pts.push(egui::pos2(l + r, t));
    pts.push(egui::pos2(right - r, t));
    arc(
        egui::pos2(right - r, t + r),
        -std::f32::consts::FRAC_PI_2,
        0.0,
        &mut pts,
    );
    pts.push(egui::pos2(right, b - r));
    arc(
        egui::pos2(right - r, b - r),
        0.0,
        std::f32::consts::FRAC_PI_2,
        &mut pts,
    );
    pts.push(egui::pos2(l + r, b));
    arc(
        egui::pos2(l + r, b - r),
        std::f32::consts::FRAC_PI_2,
        std::f32::consts::PI,
        &mut pts,
    );
    pts.push(egui::pos2(l, t + r));
    arc(
        egui::pos2(l + r, t + r),
        std::f32::consts::PI,
        std::f32::consts::PI + std::f32::consts::FRAC_PI_2,
        &mut pts,
    );

    // Walk the loop alternating `dash` on, `gap` off, so the pattern runs
    // continuously around the corners instead of restarting per edge.
    let mut on = true;
    let mut budget = dash;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let seg = a.distance(b);
        let mut walked = 0.0;
        while walked < seg {
            let step = budget.min(seg - walked);
            if on {
                let p0 = a.lerp(b, walked / seg);
                let p1 = a.lerp(b, (walked + step) / seg);
                painter.line_segment([p0, p1], stroke);
            }
            walked += step;
            budget -= step;
            if budget <= 0.0 {
                on = !on;
                budget = if on { dash } else { gap };
            }
        }
    }
}

/// `1.4 GB` / `312 MB` / `48 KB`.
pub fn bytes_label(bytes: u64) -> String {
    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;
    const KB: u64 = 1 << 10;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{} MB", bytes / MB)
    } else if bytes >= KB {
        format!("{} KB", bytes / KB)
    } else {
        format!("{bytes} B")
    }
}

/// `Just now` / `12m ago` / `3h ago` / `2d ago` / `Never`.
pub fn relative_time(unix: u64) -> String {
    if unix == 0 {
        return "Never".to_string();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let delta = now.saturating_sub(unix);
    match delta {
        0..=59 => "Just now".to_string(),
        60..=3_599 => format!("{}m ago", delta / 60),
        3_600..=86_399 => format!("{}h ago", delta / 3600),
        _ => format!("{}d ago", delta / 86_400),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::worker::ServerStatus;
    use crate::tunnel::PlayitInfo;

    fn entry(slug: &str, name: &str, kind: ServerKind) -> ServerEntry {
        let mut e = match kind {
            ServerKind::Managed => ServerEntry::managed(slug, name),
            ServerKind::Linked => ServerEntry::linked(slug, name, PathBuf::from("C:/servers/x")),
        };
        e.mc = "1.21.11".to_string();
        e.build = 132;
        e.max_players = 20;
        e.last_active = 1_700_000_000;
        e
    }

    fn status(slug: &str, state: ServerState, players: usize) -> ServerStatus {
        ServerStatus {
            slug: slug.to_string(),
            name: slug.to_string(),
            kind: ServerKind::Managed,
            state,
            players,
            playit: PlayitInfo::default(),
        }
    }

    fn snapshot(entries: Vec<ServerEntry>, statuses: Vec<ServerStatus>) -> HubSnapshot {
        HubSnapshot {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            workspaces: vec![Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            }],
            entries,
            statuses,
            usage: WorkspaceUsage {
                used_bytes: 1_610_612_736,
                total_volume_bytes: 512_000_000_000,
                server_count: 2,
            },
            focused: None,
        }
    }

    fn state_with(cards: Vec<Card>) -> HubState {
        HubState {
            cards,
            ..HubState::default()
        }
    }

    fn card(slug: &str, name: &str, kind: ServerKind, state: ServerState) -> Card {
        Card::new(
            &entry(slug, name, kind),
            Some(&status(slug, state, 3)),
            format!("servers/{slug}"),
        )
    }

    #[test]
    fn counts_tally_states_and_kinds() {
        let state = state_with(vec![
            card("a", "A", ServerKind::Managed, ServerState::Online),
            card("b", "B", ServerKind::Linked, ServerState::Offline),
            card("c", "C", ServerKind::Linked, ServerState::Starting),
        ]);

        assert_eq!(
            state.counts(),
            HubCounts {
                servers: 3,
                online: 2,
                managed: 1,
                linked: 2,
            }
        );
    }

    #[test]
    fn search_filters_on_name_version_and_directory() {
        let state = state_with(vec![
            card(
                "alpha",
                "Alpha SMP",
                ServerKind::Managed,
                ServerState::Offline,
            ),
            card(
                "beta",
                "Beta Creative",
                ServerKind::Linked,
                ServerState::Offline,
            ),
        ]);

        let mut filtered = state;
        filtered.search = "alpha".to_string();
        assert_eq!(filtered.filtered().len(), 1);
        assert!(filtered.filtered_out());

        filtered.search = "creative".to_string();
        assert_eq!(filtered.filtered()[0].slug, "beta");

        filtered.search = "nope".to_string();
        assert!(filtered.filtered().is_empty());
        assert!(filtered.filtered_out());

        filtered.search = "  ".to_string();
        assert_eq!(
            filtered.filtered().len(),
            2,
            "blank search shows everything"
        );
        assert!(!filtered.filtered_out());
    }

    #[test]
    fn grid_columns_follow_the_available_width() {
        assert_eq!(HubState::columns(500.0), 1);
        assert_eq!(HubState::columns(700.0), 2);
        assert_eq!(HubState::columns(1100.0), 3);
        assert_eq!(HubState::columns(1500.0), 4);
        assert_eq!(HubState::columns(3000.0), 4);
    }

    #[test]
    fn the_search_box_and_stats_pill_share_one_baseline() {
        let ctx = egui::Context::default();
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 1)],
        ));

        crate::gui::theme::apply(&ctx);
        for width in [1100.0, 1440.0] {
            let mut rects = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        rects = Some(filter_row(ui, &mut state));
                    });
                },
            );
            output.drop_without_applying_deltas();

            let (search, pill) = rects.expect("the filter row renders");
            for (name, rect) in [("search box", search.rect), ("stats pill", pill.rect)] {
                assert!(
                    (rect.height() - 36.0).abs() < 0.01,
                    "{name} is 36px tall at {width}px window, got {}",
                    rect.height()
                );
            }
            assert!(
                (search.rect.width() - pill.rect.width()).abs() < 0.01,
                "search and pill are the same width at {width}px window: {} vs {}",
                search.rect.width(),
                pill.rect.width()
            );
            assert!(
                (search.rect.top() - pill.rect.top()).abs() < 0.01,
                "shared top y at {width}px"
            );
            assert!(
                (search.rect.bottom() - pill.rect.bottom()).abs() < 0.01,
                "shared bottom y at {width}px"
            );
        }
    }

    #[test]
    fn snapshot_joins_entries_with_live_statuses() {
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 5)],
        ));

        assert_eq!(state.workspace.name, "Default");
        assert_eq!(state.cards.len(), 1);
        let card = &state.cards[0];
        assert!(card.online());
        assert_eq!(card.players, 5);
        assert_eq!(card.java_major(), 21, "1.21.11 needs Java 21");
        assert_eq!(card.version_line(), "Paper 1.21.11 (build 132) • Java 21");
        assert_eq!(state.usage.server_count, 2);
    }

    #[test]
    fn an_entry_without_a_status_reads_as_offline() {
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![],
        ));
        assert!(!state.cards[0].online());
        assert_eq!(state.cards[0].players, 0);
        assert_eq!(state.cards[0].network_line(), "Port: 25565 • Playit Off");
    }

    #[test]
    fn a_live_tunnel_address_replaces_the_port_line() {
        let mut card = card("alpha", "Alpha", ServerKind::Managed, ServerState::Online);
        card.playit = true;
        card.tunnel = "cool.playit.gg:25565".to_string();
        assert_eq!(card.network_line(), "Tunnel: cool.playit.gg:25565");
    }

    /// The Tunnels pane guides a fresh install through all three Playit
    /// setup steps instead of the bare "drop it in tools/" hint.
    #[test]
    fn tunnels_show_the_guided_setup_card_with_every_step() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1200.0));
        let render = |state: &mut HubState| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = tunnels(ui, state);
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts
                .iter()
                .map(|(_, _, t)| t.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };

        let joined = render(&mut HubState::default());
        for expected in [
            "Step 1 — Get playit.exe (Windows x64)",
            "Playit.gg lets friends join your server over the internet",
            "not the Playit desktop app",
            "Download playit Agent (exe)",
            "Scan & Import playit.exe",
            "Browse for playit.exe...",
            "Step 2 — Link Your Playit Account (One-Click Claim)",
            "Link Playit Account",
            "Step 3 — Create Tunnel & Paste Your Join Address",
            "Add Tunnel → Minecraft Java → 127.0.0.1:25565",
            "Open Playit Tunnels Page",
            "✎ button",
        ] {
            assert!(
                joined.contains(expected),
                "missing {expected:?} in:\n{joined}"
            );
        }

        // Claim in flight: the live status and the claim link are up.
        let mut state = HubState {
            playit_installed: true,
            ..HubState::default()
        };
        state.playit.claiming = true;
        state.playit.claim_url = Some("https://playit.gg/claim/AbC123".to_string());
        let joined = render(&mut state);
        assert!(
            joined.contains("Waiting for browser claim..."),
            "waiting pill missing in:\n{joined}"
        );
        assert!(
            joined.contains("Open Claim URL in Browser"),
            "claim button missing in:\n{joined}"
        );
        assert!(
            joined.contains("https://playit.gg/claim/AbC123"),
            "claim URL missing in:\n{joined}"
        );

        // Account linked: the confirmation stays visible.
        state.playit.claiming = false;
        state.playit.linked = true;
        let joined = render(&mut state);
        assert!(
            joined.contains("✓ Agent Linked & Connected"),
            "linked pill missing in:\n{joined}"
        );
    }

    /// The setup card stands down once the agent is installed and a card
    /// already publishes a tunnel hostname — the account is linked.
    #[test]
    fn the_guided_setup_card_stands_down_once_linked() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.playit_installed = true;
        state.cards[0].tunnel = "cool-name.joinmc.link".to_string();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = tunnels(ui, &mut state);
                });
            },
        );
        let texts = painted_texts(&output);
        output.drop_without_applying_deltas();
        let joined = texts
            .iter()
            .map(|(_, _, t)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !joined.contains("Step 1"),
            "the card stands down once linked:\n{joined}"
        );
        assert!(!joined.contains("Scan & Import playit.exe"));
        assert!(
            joined.contains("cool-name.joinmc.link"),
            "the per-server card still shows the tunnel:\n{joined}"
        );
    }

    /// The setup buttons commit exactly the actions the app wires to the
    /// worker (import, claim) and the browser (download, tunnels, claim URL).
    #[test]
    fn the_setup_buttons_commit_their_actions() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1200.0));
        let mut state = HubState {
            playit_installed: true,
            ..HubState::default()
        };
        let render = |state: &mut HubState| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = tunnels(ui, state);
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts
        };
        let click = |state: &mut HubState, at: egui::Pos2| -> Vec<Action> {
            let mut actions = Vec::new();
            for events in [
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ] {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        egui::CentralPanel::default().show(ui, |ui| {
                            actions = tunnels(ui, state);
                        });
                    },
                );
                output.drop_without_applying_deltas();
            }
            actions
        };
        let button_at = |texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str| -> egui::Pos2 {
            let (pos, size) = texts
                .iter()
                .find(|(_, _, t)| t.as_str() == needle)
                .map(|(p, s, _)| (*p, *s))
                .unwrap_or_else(|| panic!("button label not painted: {needle:?}"));
            pos + size * 0.5
        };

        let texts = render(&mut state);
        let out = click(&mut state, button_at(&texts, "Scan & Import playit.exe"));
        assert_eq!(out, vec![Action::ScanImportPlayit], "scan button wiring");

        let out = click(&mut state, button_at(&texts, "Link Playit Account"));
        assert_eq!(out, vec![Action::ClaimPlayit], "claim button wiring");

        let out = click(&mut state, button_at(&texts, "Download playit Agent (exe)"));
        assert_eq!(
            out,
            vec![Action::OpenUrl(
                "https://github.com/playit-cloud/playit-agent/releases/latest/download/playit-windows-x86_64.exe"
                    .to_string()
            )],
            "console agent download wiring"
        );

        let out = click(&mut state, button_at(&texts, "Open Playit Tunnels Page"));
        assert_eq!(
            out,
            vec![Action::OpenUrl(
                "https://playit.gg/account/tunnels".to_string()
            )],
            "tunnels page wiring"
        );
    }

    #[test]
    fn bytes_and_relative_time_are_human_readable() {
        assert_eq!(bytes_label(0), "0 B");
        assert_eq!(bytes_label(48 * 1024), "48 KB");
        assert_eq!(bytes_label(312 * 1024 * 1024), "312 MB");
        assert_eq!(bytes_label(1_610_612_736), "1.5 GB");
        assert_eq!(relative_time(0), "Never");
        assert_eq!(
            relative_time(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs()
                    - 120
            ),
            "2m ago"
        );
    }

    #[test]
    fn the_projects_screen_renders_headless() {
        let ctx = egui::Context::default();
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![
                entry("alpha", "Alpha SMP", ServerKind::Managed),
                entry("beta", "Beta", ServerKind::Linked),
            ],
            vec![
                status("alpha", ServerState::Online, 4),
                status("beta", ServerState::Offline, 0),
            ],
        ));

        let mut actions = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    actions = projects(ui, &mut state);
                });
            },
        );
        output.drop_without_applying_deltas();
        assert!(actions.is_empty(), "no click → no action");
    }

    #[test]
    fn clicking_the_card_body_focuses_without_opening_the_dashboard() {
        let ctx = egui::Context::default();
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Offline, 0)],
        ));
        let card = state.cards[0].clone();
        let mut actions = Vec::new();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));

        let frame = |ctx: &egui::Context,
                     state: &mut HubState,
                     actions: &mut Vec<Action>,
                     events: Vec<egui::Event>,
                     pos: &mut egui::Pos2| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    // Same opt-out as `App::ui`: labels must not steal the
                    // click from the card beneath them.
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        if *pos == egui::Pos2::ZERO {
                            // Where the card lands: top-left of the panel.
                            *pos = ui.cursor().min + egui::vec2(40.0, 96.0);
                        }
                        server_card(ui, &card, state, actions);
                    });
                },
            );
            output.drop_without_applying_deltas();
        };

        let mut pos = egui::Pos2::ZERO;
        frame(&ctx, &mut state, &mut actions, Vec::new(), &mut pos);
        actions.clear();

        // Pointer down on the card's empty body…
        frame(
            &ctx,
            &mut state,
            &mut actions,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut pos,
        );
        // …and release: the click belongs to the card, not to a button.
        frame(
            &ctx,
            &mut state,
            &mut actions,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut pos,
        );

        assert_eq!(
            actions,
            vec![Action::Focus("alpha".to_string())],
            "the card body focuses the server"
        );
        assert_eq!(
            state.tab,
            HubTab::Projects,
            "and never navigates away from the hub"
        );
    }

    #[test]
    fn the_focused_server_is_marked_on_its_card() {
        let mut state = HubState::default();
        let mut snap = snapshot(
            vec![
                entry("alpha", "Alpha", ServerKind::Managed),
                entry("beta", "Beta", ServerKind::Linked),
            ],
            vec![],
        );
        snap.focused = Some("alpha".to_string());
        state.apply(snap);

        assert!(state.is_focused("alpha"), "the attached card is marked");
        assert!(!state.is_focused("beta"));
        assert!(!state.is_focused("ghost"), "unknown slugs never match");
    }

    #[test]
    fn the_workspace_switcher_popup_lists_every_workspace() {
        let ctx = egui::Context::default();
        let mut state = HubState::default();
        let mut snap = snapshot(vec![], vec![]);
        snap.workspaces = vec![
            Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            Workspace {
                name: "SMP".to_string(),
                path: PathBuf::from("C:/ws/smp"),
            },
        ];
        state.apply(snap);
        state.ws_menu_open = true;
        state.new_workspace = "New".to_string();

        let mut actions = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    actions = projects(ui, &mut state);
                });
            },
        );
        output.drop_without_applying_deltas();

        assert!(actions.is_empty(), "rendering alone never picks a row");
        assert!(
            state.ws_menu_open,
            "no click and no Escape → the popup stays open"
        );
    }

    #[test]
    fn the_sidebar_and_every_pane_render_headless() {
        let ctx = egui::Context::default();
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 1)],
        ));

        for tab in HubTab::ALL {
            state.tab = tab;
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut action = None;
                    egui::Panel::left("rail").show(ui, |ui| {
                        action = sidebar(ui, &mut state, 1);
                    });
                    assert!(action.is_none(), "no click → no action");
                    match tab {
                        HubTab::Projects => {
                            projects(ui, &mut state);
                        }
                        HubTab::Migration => {
                            migration(ui, &mut state);
                        }
                        HubTab::Runtimes => {
                            runtimes(ui, &mut state);
                        }
                        HubTab::Tunnels => {
                            tunnels(ui, &mut state);
                        }
                        HubTab::Backups => {
                            backups(ui, &mut state);
                        }
                        HubTab::Settings => {
                            settings(ui, &mut state);
                        }
                    }
                });
            });
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn a_workspace_switch_clears_a_stale_confirmation() {
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![],
        ));
        state.pending = Some(Pending::Unlink("alpha".to_string()));

        state.apply(snapshot(vec![], vec![]));
        assert_eq!(state.pending, None, "the target no longer exists");
    }

    #[test]
    fn the_free_edition_banner_and_cap_gate_creation() {
        let mut state = HubState::default();
        assert!(!state.at_cap(), "an empty workspace may add a server");

        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![],
        ));
        assert!(state.at_cap(), "one server fills the free edition");
        assert_eq!(
            state.cap_banner(),
            "Free Edition allows 1 active server in the workspace \
             (unlink or remove the current server to add another)."
        );

        // The banner sits above the grid. Rendering alone never fires a
        // button — a headless frame has no pointer — so no action leaks out.
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    actions = projects(ui, &mut state);
                });
            },
        );
        output.drop_without_applying_deltas();
        assert!(actions.is_empty());
    }

    #[test]
    fn the_cap_disables_the_create_and_import_buttons() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let mut state = HubState::default();
        let mut actions = Vec::new();

        let frame = |ctx: &egui::Context,
                     state: &mut HubState,
                     actions: &mut Vec<Action>,
                     events: Vec<egui::Event>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        *actions = projects(ui, state);
                    });
                },
            );
            output.drop_without_applying_deltas();
        };
        let click = |ctx: &egui::Context,
                     state: &mut HubState,
                     actions: &mut Vec<Action>,
                     pos: egui::Pos2|
         -> Vec<Action> {
            actions.clear();
            frame(
                ctx,
                state,
                actions,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            frame(
                ctx,
                state,
                actions,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            let out = actions.clone();
            actions.clear();
            out
        };

        // Empty workspace: find where the header's add-server affordances
        // actually live by clicking across the header band.
        let mut create_at = None;
        let mut import_at = None;
        'scan: for y in [16.0f32, 24.0, 32.0, 40.0, 48.0] {
            for x in (850..=1390).step_by(10) {
                let pos = egui::pos2(x as f32, y);
                match click(&ctx, &mut state, &mut actions, pos).as_slice() {
                    [Action::OpenCreate] => create_at = Some(pos),
                    [Action::OpenImport] => import_at = Some(pos),
                    _ => {}
                }
                // A stray hit on the workspace switcher must not shift the
                // popup into later scan frames.
                state.ws_menu_open = false;
                if create_at.is_some() && import_at.is_some() {
                    break 'scan;
                }
            }
        }
        let create_at = create_at.expect("+ Create Server is clickable below the cap");
        let import_at = import_at.expect("Import Existing Folder… is clickable below the cap");

        // One server fills the free edition: both affordances stand down.
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![],
        ));
        assert!(
            click(&ctx, &mut state, &mut actions, create_at).is_empty(),
            "the cap disables + Create Server"
        );
        assert!(
            click(&ctx, &mut state, &mut actions, import_at).is_empty(),
            "the cap disables Import Existing Folder…"
        );
    }

    /// `(top-left, galley size, text)` for every painted label in a frame,
    /// sorted top to bottom. Walking the emitted shapes is how the layout
    /// tests measure real on-screen gaps between rows.
    fn painted_texts(output: &egui::FullOutput) -> Vec<(egui::Pos2, egui::Vec2, String)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, egui::Vec2, String)>) {
            match shape {
                egui::Shape::Text(t) => {
                    out.push((t.pos, t.galley.size(), t.galley.text().to_string()));
                }
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out.sort_by(|a, b| {
            a.0.y
                .partial_cmp(&b.0.y)
                .unwrap()
                .then(a.0.x.partial_cmp(&b.0.x).unwrap())
        });
        out
    }

    fn y_of(texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str) -> f32 {
        texts
            .iter()
            .find(|(_, _, t)| t.contains(needle))
            .map(|(p, _, _)| p.y)
            .unwrap_or_else(|| panic!("painted text not found: {needle:?}"))
    }

    /// The commit buttons are rows inside `CentralPanel`. A row built with
    /// `horizontal_centered` allocates the full remaining pane height and
    /// drops a giant black gap around it — this pins every pane's text flow
    /// to content-sized rhythm instead.
    #[test]
    fn no_hub_row_stretches_into_a_giant_vertical_gap() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0));
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 1)],
        ));
        state.migration.path = "C:\\Old".to_string();
        state.migration.scan = Some(scan("C:\\Old"));
        state.runtimes.rows = vec![JdkRow {
            major: 21,
            installed: true,
            java_exe: None,
            bytes: 1 << 30,
        }];
        state.backups = None;
        state.playit_installed = true;

        for tab in HubTab::ALL {
            state.tab = tab;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = match tab {
                            HubTab::Projects => projects(ui, &mut state),
                            HubTab::Migration => migration(ui, &mut state),
                            HubTab::Runtimes => runtimes(ui, &mut state),
                            HubTab::Tunnels => tunnels(ui, &mut state),
                            HubTab::Backups => backups(ui, &mut state),
                            HubTab::Settings => settings(ui, &mut state),
                        };
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            assert!(!texts.is_empty(), "{tab:?} paints text");

            let title = match tab {
                HubTab::Projects => "Projects",
                HubTab::Migration => "Migration Assistant",
                HubTab::Runtimes => "Java Runtimes",
                HubTab::Tunnels => "Playit Tunnels",
                HubTab::Backups => "Workspace Backups",
                HubTab::Settings => "App Settings",
            };
            let header_y = y_of(&texts, title);
            assert!(
                header_y < 100.0,
                "{tab:?} header bar sits at the top of the pane, got y={header_y}"
            );

            for pair in texts.windows(2) {
                let gap = pair[1].0.y - pair[0].0.y;
                if gap >= 150.0 {
                    for (p, s, t) in &texts {
                        eprintln!("y={:7.1} x={:7.1} h={:5.1} {:?}", p.y, p.x, s.y, t);
                    }
                }
                assert!(
                    gap < 150.0,
                    "{tab:?} has a {gap:.0}px vertical gap between {:?} and {:?}",
                    pair[0].2,
                    pair[1].2
                );
            }
        }

        // Home & Projects: the search row hugs the header's subtitle.
        state.tab = HubTab::Projects;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = projects(ui, &mut state);
                });
            },
        );
        let texts = painted_texts(&output);
        output.drop_without_applying_deltas();
        let gap = y_of(&texts, "Search servers") - y_of(&texts, "Select an existing server");
        assert!(
            gap < 140.0,
            "the search + stats row sits right under the header, got {gap:.0}px"
        );

        // Workspace Backups: title + subtitle at the top, the Refresh
        // toolbar below them, the empty state right below that.
        state.tab = HubTab::Backups;
        state.backups = None;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = backups(ui, &mut state);
                });
            },
        );
        let texts = painted_texts(&output);
        output.drop_without_applying_deltas();
        assert!(
            texts[0].2 == "Workspace Backups",
            "the pane title leads the page, got {:?}",
            texts.first().map(|t| &t.2)
        );
        assert!(
            texts[1].2.contains("World snapshots"),
            "the pane subtitle follows the title, got {:?}",
            texts.get(1).map(|t| &t.2)
        );
        let gap = y_of(&texts, "Refresh") - y_of(&texts, "World snapshots");
        assert!(
            gap < 140.0,
            "Refresh sits under the subtitle, got {gap:.0}px"
        );
        let gap = y_of(&texts, "No snapshots yet") - y_of(&texts, "Refresh");
        assert!(
            gap < 140.0,
            "the empty-state card sits right under Refresh, got {gap:.0}px"
        );
    }

    /// The disk-derived panes must spin while their walks run on the
    /// worker — never flash an instant empty state over what used to be a
    /// synchronous UI-thread freeze.
    #[test]
    fn disk_derived_panes_spin_while_the_worker_walks() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let render = |state: &mut HubState,
                      pane: fn(&mut egui::Ui, &mut HubState) -> Vec<Action>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = pane(ui, state);
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts
        };

        // Runtimes: opening the pane kicks the recursive JDK-tree walk to
        // the worker, and the pane says so instead of blocking.
        let mut state = HubState::default();
        state.runtimes.loading = true;
        let texts = render(&mut state, runtimes);
        assert!(
            texts
                .iter()
                .any(|t| t.2.contains("Scanning Eclipse Temurin")),
            "the runtimes pane spins while the catalog is walked, got {:?}",
            texts.iter().map(|t| &t.2).collect::<Vec<_>>()
        );

        // Backups: the first open must not flash "No snapshots yet"
        // before the worker's reply lands.
        let mut state = HubState {
            backups_loading: true,
            ..Default::default()
        };
        let texts = render(&mut state, backups);
        assert!(
            texts.iter().any(|t| t.2.contains("Loading snapshots")),
            "the backups pane spins while the snapshots are walked, got {:?}",
            texts.iter().map(|t| &t.2).collect::<Vec<_>>()
        );
        assert!(
            !texts.iter().any(|t| t.2.contains("No snapshots yet")),
            "an empty state must not flash while the walk is in flight"
        );

        // …and once the reply lands, the honest empty state returns.
        state.backups_loading = false;
        let texts = render(&mut state, backups);
        assert!(
            texts.iter().any(|t| t.2.contains("No snapshots yet")),
            "the empty state returns once the walk finishes"
        );
    }

    /// Free Edition allows one active server: once the workspace is full the
    /// Migration Assistant's commit buttons must stand down entirely — no
    /// action, and no half-enabled button that trips validation instead.
    #[test]
    fn the_migration_commit_buttons_respect_the_free_edition_cap() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0));
        let mut state = HubState::default();
        state.migration.path = "C:\\Old".to_string();
        state.migration.scan = Some(scan("C:\\Old"));

        let render = |ctx: &egui::Context, state: &mut HubState| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = migration(ui, state);
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts
        };
        let click = |ctx: &egui::Context, state: &mut HubState, at: egui::Pos2| -> Vec<Action> {
            let mut actions = Vec::new();
            for events in [
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ] {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            actions = migration(ui, state);
                        });
                    },
                );
                output.drop_without_applying_deltas();
            }
            actions
        };
        // The button label is painted last under its strategy card, which
        // shares the "Import into Workspace" wording — click the label
        // centre of the lower match.
        let button_at = |texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str| -> egui::Pos2 {
            let (pos, size) = texts
                .iter()
                .filter(|(_, _, t)| t.as_str() == needle)
                .map(|(p, s, _)| (*p, *s))
                .next_back()
                .unwrap_or_else(|| panic!("button label not painted: {needle:?}"));
            pos + size * 0.5
        };

        // Below the cap both commit buttons work.
        let texts = render(&ctx, &mut state);
        let import_at = button_at(&texts, "Import into Workspace");
        let link_at = button_at(&texts, "Link In-Place");
        for (needle, at) in [
            ("Import into Workspace", import_at),
            ("Link In-Place", link_at),
        ] {
            let out = click(&ctx, &mut state, at);
            assert!(
                out.iter().any(|a| matches!(a, Action::Migrate(_))),
                "{needle} commits a migration below the cap, got {out:?}"
            );
            // The app would hand the finished migration back to the hub;
            // the test stands in for that round trip.
            state.migration.busy = false;
        }

        // One active server fills the free edition.
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![],
        ));
        assert!(state.at_cap());
        let texts = render(&ctx, &mut state);
        assert!(
            texts
                .iter()
                .any(|(_, _, t)| t.contains("Free Edition allows")),
            "the amber cap notice is painted next to the commit buttons"
        );
        for needle in ["Import into Workspace", "Link In-Place"] {
            let out = click(&ctx, &mut state, button_at(&texts, needle));
            assert!(out.is_empty(), "the cap disables {needle}, got {out:?}");
            assert!(
                state.migration.error.is_empty(),
                "a disabled button never validates, got {:?}",
                state.migration.error
            );
        }
    }

    #[test]
    fn both_empty_states_render_headless() {
        let ctx = egui::Context::default();

        // No servers at all → the "create one" empty state.
        let mut empty = HubState::default();
        let mut actions = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                empty_state(ui, &mut empty, &mut actions);
            });
        });
        output.drop_without_applying_deltas();
        assert!(actions.is_empty(), "no pointer → no click");

        // Search with no hits → the "clear search" empty state instead.
        let mut no_match = state_with(vec![card(
            "a",
            "A",
            ServerKind::Managed,
            ServerState::Offline,
        )]);
        no_match.search = "zzz".to_string();
        let mut actions = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                empty_state(ui, &mut no_match, &mut actions);
            });
        });
        output.drop_without_applying_deltas();
        assert!(actions.is_empty());
    }

    // -- Create Server panel (Slice D) ------------------------------------

    fn group(versions: &[&str]) -> VersionGroup {
        VersionGroup {
            major: "1.21".to_string(),
            versions: versions.iter().map(|v| v.to_string()).collect(),
        }
    }

    fn build(id: u64) -> Build {
        Build {
            id,
            channel: versions::Channel::Stable,
            published: "2026-11-01".to_string(),
            sha256: format!("sha{id}"),
            size: 1024,
            url: "https://example.invalid/paper.jar".to_string(),
        }
    }

    #[test]
    fn the_create_form_resolves_and_validates_a_request() {
        let mut panel = CreatePanel::default();
        let fetch = panel.on_versions("paper".to_string(), vec![group(&["1.21.11", "1.21.10"])]);
        assert_eq!(
            fetch.as_deref(),
            Some("1.21.11"),
            "the newest version is preselected and needs its build list"
        );
        panel.on_builds("1.21.11", vec![build(132), build(131)]);
        panel.name = "CreativeBuilders".to_string();
        panel.eula = true;

        let request = panel.request(0, &PlanLimits::free()).expect("valid form");
        assert_eq!(request.name, "CreativeBuilders");
        assert_eq!(request.icon, icons::DEFAULT_PRESET);
        assert_eq!(request.target.project, "paper");
        assert_eq!(request.target.mc, "1.21.11");
        assert_eq!(
            request.target.build, 132,
            "the latest stable build is resolved from the list"
        );
        assert_eq!(request.target.sha256, "sha132");
        assert_eq!(request.port, 25565);
        assert_eq!(request.gamemode, "survival");
        assert_eq!(request.max_players, 20);
        assert!(request.online_mode);
    }

    #[test]
    fn the_create_form_lists_every_problem_at_once() {
        let mut panel = CreatePanel {
            versions_loading: true,
            ..Default::default()
        };
        assert!(panel
            .request(0, &PlanLimits::free())
            .unwrap_err()
            .contains("still loading"));

        panel.versions_loading = false;
        panel.mc = "1.21.11".to_string();
        assert!(panel
            .request(0, &PlanLimits::free())
            .unwrap_err()
            .contains("no published build"));

        assert_eq!(panel.request_builds().as_deref(), Some("1.21.11"));
        panel.on_builds("1.21.11", vec![build(132)]);
        panel.name = "  ".to_string();
        panel.port = 0;
        panel.max_players = 99;
        panel.eula = false;
        let err = panel.request(0, &PlanLimits::free()).unwrap_err();
        for expected in ["Server name", "Server port", "Max players", "EULA"] {
            assert!(err.contains(expected), "missing '{expected}' in: {err}");
        }

        panel.name = "Another".to_string();
        panel.port = 25565;
        panel.max_players = 20;
        panel.eula = true;
        let err = panel.request(1, &PlanLimits::free()).unwrap_err();
        assert!(err.contains("Free Edition"), "{err}");
    }

    #[test]
    fn stale_build_answers_never_label_the_wrong_version() {
        let mut panel = CreatePanel::default();
        panel.on_versions("paper".to_string(), vec![group(&["1.21.11", "1.21.10"])]);
        // The user moves on before the first build list lands.
        panel.mc = "1.21.10".to_string();
        assert_eq!(panel.request_builds().as_deref(), Some("1.21.10"));

        panel.on_builds("1.21.11", vec![build(132)]);
        assert!(panel.builds.is_empty(), "the stale answer is dropped");
        panel.on_builds("1.21.10", vec![build(7)]);
        assert_eq!(panel.builds.len(), 1);
        assert_eq!(panel.resolved_build().map(|b| b.id), Some(7));
    }

    #[test]
    fn the_managed_directory_prefills_from_the_suggested_slug() {
        let ws = Workspace {
            name: "Default".to_string(),
            path: PathBuf::from("C:/ws"),
        };
        let panel = CreatePanel {
            name: "CreativeBuilders".to_string(),
            ..Default::default()
        };
        assert_eq!(
            panel.target_dir(&ws),
            PathBuf::from("C:/ws/servers/creativebuilders")
        );
    }

    #[test]
    fn the_create_panel_renders_headless() {
        let ctx = egui::Context::default();
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        state.create.name = "A Fresh Start".to_string();
        state
            .create
            .on_versions("paper".to_string(), vec![group(&["1.21.11"])]);
        state.create.on_builds("1.21.11", vec![build(132)]);

        let mut actions = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    create_panel(ui, &mut state, &mut actions);
                });
            },
        );
        output.drop_without_applying_deltas();
        assert!(actions.is_empty(), "rendering alone submits nothing");
    }

    #[test]
    fn the_create_panel_requires_the_exact_runtime_major() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        state.create.name = "Old Paper".to_string();
        state
            .create
            .on_versions("paper".to_string(), vec![group(&["1.19.1"])]);
        state.create.on_builds("1.19.1", vec![build(106)]);
        state.create.runtimes_scanned = true;
        state.create.runtimes = vec![
            java::Runtime {
                java_exe: PathBuf::from(
                    "C:/Program Files/Eclipse Adoptium/jdk-21/bin/java.exe",
                ),
                major: 21,
            },
            java::Runtime {
                java_exe: PathBuf::from("C:/ws/runtimes/jdk-25/bin/java.exe"),
                major: 25,
            },
        ];

        let render = |state: &mut HubState| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let mut actions = Vec::new();
                        create_panel(ui, state, &mut actions);
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts
        };

        let texts = render(&mut state);
        assert!(
            texts
                .iter()
                .any(|t| t.2.contains("not installed — Java 17 required")),
            "Java 21/25 must not satisfy a Java 17 server, got {:?}",
            texts.iter().map(|t| &t.2).collect::<Vec<_>>()
        );
        assert!(
            texts.iter().any(|t| t.2 == "Download Java 17"),
            "the missing exact JDK is one click away"
        );

        state.create.runtimes.push(java::Runtime {
            java_exe: PathBuf::from("C:/ws/runtimes/jdk-17/bin/java.exe"),
            major: 17,
        });
        let texts = render(&mut state);
        assert!(
            texts
                .iter()
                .any(|t| t.2.contains("Ready — Eclipse Temurin 17")),
            "the badge names the exact managed runtime, got {:?}",
            texts.iter().map(|t| &t.2).collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_runtimes_pane_marks_system_java_as_installed_on_system() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.runtimes.scanned = true;
        state.runtimes.rows = vec![
            JdkRow {
                major: 21,
                installed: false,
                java_exe: None,
                bytes: 0,
            },
            JdkRow {
                major: 17,
                installed: false,
                java_exe: None,
                bytes: 0,
            },
        ];
        state.runtimes.detected = vec![
            java::Runtime {
                java_exe: PathBuf::from(
                    "C:/Program Files/Eclipse Adoptium/jdk-21/bin/java.exe",
                ),
                major: 21,
            },
            java::Runtime {
                java_exe: PathBuf::from("C:/Program Files/Microsoft/jdk-17/bin/java.exe"),
                major: 17,
            },
        ];
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    let actions = runtimes(ui, &mut state);
                    assert!(actions.is_empty());
                });
            },
        );
        let texts = painted_texts(&output);
        output.drop_without_applying_deltas();
        let all: Vec<&str> = texts.iter().map(|t| t.2.as_str()).collect();

        assert!(
            all.iter().any(|t| *t == "Eclipse Temurin 21"),
            "the system Eclipse Adoptium JDK is named as Temurin, got {all:?}"
        );
        assert!(
            all.iter().any(|t| *t == "✓ Installed on system"),
            "a system Temurin matching a managed row is labeled installed on system, got {all:?}"
        );
        assert!(
            all.iter().filter(|t| **t == "Installed on system").count() >= 2,
            "both detected system JDKs are labeled installed on system, got {all:?}"
        );
        assert!(
            all.iter().any(|t| *t == "✓ System Java 17"),
            "a non-Temurin system JDK is labeled by its generic vendor, got {all:?}"
        );
        assert!(
            all.iter().any(|t| t.contains("Eclipse Adoptium")),
            "the system Temurin row points at the system install, got {all:?}"
        );
        assert!(
            !all.iter().any(|t| t.contains("Not Installed")),
            "system-satisfied rows must not read as missing, got {all:?}"
        );
    }

    #[test]
    fn the_runtimes_pane_offers_download_scan_and_browse_per_section() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.runtimes.scanned = true;
        state.runtimes.rows = vec![JdkRow {
            major: 21,
            installed: false,
            java_exe: None,
            bytes: 0,
        }];
        let render = |state: &mut HubState| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let actions = runtimes(ui, state);
                        assert!(actions.is_empty());
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts
        };
        let click = |state: &mut HubState, at: egui::Pos2| -> Vec<Action> {
            let mut actions = Vec::new();
            for events in [
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ] {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        egui::CentralPanel::default().show(ui, |ui| {
                            actions = runtimes(ui, state);
                        });
                    },
                );
                output.drop_without_applying_deltas();
            }
            actions
        };
        let button_at = |texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str| -> egui::Pos2 {
            let (pos, size) = texts
                .iter()
                .find(|(_, _, t)| t.as_str() == needle)
                .map(|(p, s, _)| (*p, *s))
                .unwrap_or_else(|| panic!("button label not painted: {needle:?}"));
            pos + size * 0.5
        };

        let texts = render(&mut state);
        let all: Vec<&str> = texts.iter().map(|t| t.2.as_str()).collect();
        assert!(
            all.iter()
                .any(|t| t.contains("No system-wide Java installation found")),
            "empty Java state explains there is no system Java, got {all:?}"
        );
        assert!(
            all.iter().any(|t| *t == "Download Temurin 21"),
            "no Java installed offers a download button, got {all:?}"
        );

        let out = click(&mut state, button_at(&texts, "Download Temurin 21"));
        assert_eq!(out, vec![Action::DownloadJdk(21)]);
        let out = click(&mut state, button_at(&texts, "Scan Java"));
        assert_eq!(out, vec![Action::ScanJava]);
        let out = click(&mut state, button_at(&texts, "Scan Temurin"));
        assert_eq!(out, vec![Action::ScanTemurin]);
        let out = click(&mut state, button_at(&texts, "Browse Java…"));
        assert_eq!(out, vec![Action::BrowseJava]);
        let out = click(&mut state, button_at(&texts, "Browse Temurin…"));
        assert_eq!(out, vec![Action::BrowseTemurin]);

        state.runtimes.scanning_java = true;
        let texts = render(&mut state);
        let all: Vec<&str> = texts.iter().map(|t| t.2.as_str()).collect();
        assert!(
            all.iter().any(|t| t.contains("Scanning installed Java")),
            "Java scan shows its own loading bar, got {all:?}"
        );
        assert!(
            !all.iter()
                .any(|t| t.contains("Scanning Eclipse Temurin")),
            "Temurin scan status stays idle while only Java scans, got {all:?}"
        );

        state.runtimes.scanning_java = false;
        state.runtimes.loading = true;
        let texts = render(&mut state);
        let all: Vec<&str> = texts.iter().map(|t| t.2.as_str()).collect();
        assert!(
            all.iter()
                .any(|t| t.contains("Scanning Eclipse Temurin")),
            "Temurin scan shows its own loading bar, got {all:?}"
        );
        assert!(
            !all.iter().any(|t| t.contains("Scanning installed Java")),
            "Java scan status stays idle while only Temurin scans, got {all:?}"
        );
    }

    #[test]
    fn the_delete_confirmation_is_a_centered_modal_that_never_shifts_the_grid() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha SMP", ServerKind::Managed)],
            vec![status("alpha", ServerState::Offline, 0)],
        ));

        let render = |state: &mut HubState| -> Vec<(egui::Pos2, egui::Vec2, String)> {
            // egui's `Area` (which `Modal` wraps) runs a sizing pass on the
            // frame it first appears, measuring content without painting it —
            // so render two frames and read the second one, exactly what the
            // real app's continuous repaint loop does.
            let mut texts = Vec::new();
            for _ in 0..2 {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            let _ = projects(ui, state);
                        });
                    },
                );
                texts = painted_texts(&output);
                output.drop_without_applying_deltas();
            }
            texts
        };

        // Baseline: the card's natural spot with no confirmation open.
        let plain = render(&mut state);
        let card_y = plain
            .iter()
            .find(|t| t.2 == "Alpha SMP")
            .expect("the card paints its name")
            .0
            .y;

        state.pending = Some(Pending::Delete("alpha".to_string()));
        let modal = render(&mut state);

        // The dialog names the server and states exactly what happens.
        let title = modal
            .iter()
            .find(|t| t.2.contains("Delete \"Alpha SMP\"?"))
            .expect("the modal title names the server");
        assert!(
            modal
                .iter()
                .any(|t| t.2.contains("permanently delete the server entry")),
            "the managed body spells out the on-disk delete"
        );
        assert!(
            modal.iter().any(|t| t.2 == "Delete Server"),
            "the destructive action is labelled"
        );
        assert!(modal.iter().any(|t| t.2 == "Cancel"), "a way out");
        assert!(
            !modal.iter().any(|t| t.2.contains("Delete this server?")),
            "the old inline amber box is gone"
        );

        // Centered on the pane…
        let center_x = title.0.x + title.1.x / 2.0;
        assert!(
            (center_x - screen.center().x).abs() < 140.0,
            "the modal sits horizontally centered, got x={center_x:.0}"
        );
        // …and the grid behind it did not move a pixel.
        let card_y_modal = modal
            .iter()
            .find(|t| t.2 == "Alpha SMP")
            .expect("the card still paints behind the scrim")
            .0
            .y;
        assert!(
            (card_y_modal - card_y).abs() < 1.0,
            "the modal must not push the card grid down ({card_y} → {card_y_modal})"
        );
    }

    #[test]
    fn the_create_form_stacks_every_option_with_its_own_description() {
        let ctx = egui::Context::default();
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;

        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut actions = Vec::new();
                    create_panel(ui, &mut state, &mut actions);
                    assert!(actions.is_empty(), "rendering alone submits nothing");
                });
            },
        );
        let texts = painted_texts(&output);
        output.drop_without_applying_deltas();

        // Each option is its own row: title…
        for title in [
            "Online Mode (Mojang Auth)",
            "Auto-Link Playit.gg Tunnel",
            "I agree to the Minecraft EULA (aka.ms/MinecraftEULA)",
        ] {
            assert!(
                texts.iter().any(|t| t.2 == title),
                "missing stacked option {title:?}"
            );
        }
        // …with a concise description directly underneath.
        assert!(
            texts
                .iter()
                .any(|t| t.2.contains("cracked / offline Minecraft launcher")),
            "the online-mode description is its own line"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.2.contains("tools\\playit.exe tunnel so friends can join")),
            "the playit description is its own line"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.2.contains("Required to generate eula=true")),
            "the eula description is its own line"
        );

        // The footer stays clean: no capability pills under the buttons.
        for pill in ["Auto-Java 8-25", "Direct Playit.gg Setup", "1–4 GB heap"] {
            assert!(
                !texts.iter().any(|t| t.2 == pill),
                "the footer pill {pill:?} must be gone"
            );
        }
    }

    /// Regression: the stacked options must be *live* while the form is
    /// idle — an earlier build passed `busy` (rather than `!busy`) as the
    /// `enabled` flag, so every checkbox rendered but never responded.
    #[test]
    fn every_create_option_toggles_when_clicked() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        assert!(!state.create.busy, "the form starts idle");

        let run = |state: &mut HubState, events: Vec<egui::Event>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let mut actions = Vec::new();
                        create_panel(ui, state, &mut actions);
                        assert!(actions.is_empty(), "rendering alone submits nothing");
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts
        };
        let click = |state: &mut HubState, at: egui::Pos2| {
            run(
                state,
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            run(
                state,
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        };
        let title_at = |texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str| -> egui::Pos2 {
            let (pos, size) = texts
                .iter()
                .find(|(_, _, t)| t.as_str() == needle)
                .map(|(p, s, _)| (*p, *s))
                .unwrap_or_else(|| panic!("option title not painted: {needle:?}"));
            pos + size * 0.5
        };

        let texts = run(&mut state, vec![]);
        let online = title_at(&texts, "Online Mode (Mojang Auth)");
        let playit = title_at(&texts, "Auto-Link Playit.gg Tunnel");
        let eula = title_at(
            &texts,
            "I agree to the Minecraft EULA (aka.ms/MinecraftEULA)",
        );

        assert!(state.create.online_mode, "online mode defaults to on");
        click(&mut state, online);
        assert!(
            !state.create.online_mode,
            "Online Mode must toggle off when clicked"
        );

        assert!(!state.create.playit, "playit defaults to off");
        click(&mut state, playit);
        assert!(
            state.create.playit,
            "Auto-Link Playit.gg Tunnel must toggle on when clicked"
        );

        assert!(!state.create.eula, "eula defaults to off");
        click(&mut state, eula);
        assert!(
            state.create.eula,
            "the EULA checkbox must toggle on when clicked"
        );
    }

    fn scan(path: &str) -> ScanReport {
        ScanReport {
            path: PathBuf::from(path),
            name: "Old Factions".to_string(),
            jar_name: Some("server.jar".to_string()),
            mc: Some("1.20.4".to_string()),
            build: 132,
            java_major: Some(17),
            port: 25599,
            motd: None,
            gamemode: "survival".to_string(),
            max_players: 20,
            world_bytes: 12,
            plugins: vec![],
            playit_binary: None,
            eula: true,
        }
    }

    #[test]
    fn the_migration_panel_validates_before_it_submits() {
        let mut panel = MigrationPanel::default();
        let limits = PlanLimits::free();

        assert_eq!(
            panel.request(0, &limits),
            Err("Choose a server folder to migrate.".to_string()),
            "nothing chosen yet"
        );

        panel.path = "C:\\Old".to_string();
        assert_eq!(
            panel.request(0, &limits),
            Err("Scan the folder first.".to_string()),
            "a path alone proves nothing"
        );

        panel.scan = Some(scan("C:\\Old"));
        panel.path = "C:\\Other".to_string();
        assert_eq!(
            panel.request(0, &limits),
            Err("The folder changed since the scan — scan it again.".to_string()),
            "a stale fingerprint must be re-verified"
        );

        panel.path = "C:\\Old".to_string();
        panel.scanning = true;
        assert_eq!(
            panel.request(0, &limits),
            Err("A migration is still running — wait for it to finish.".to_string())
        );
        panel.scanning = false;

        assert_eq!(
            panel.request(1, &limits),
            Err("Free Edition allows 1 active server in the workspace \
                 (unlink or remove the current server to add another)."
                .to_string()),
            "the free cap gates migration exactly like Create Server"
        );

        // Import is the recommended default; the other card links.
        let request = panel.request(0, &limits).expect("valid request");
        assert!(!request.link, "Import copies by default");
        assert_eq!(request.name, "Old Factions");
        panel.import = false;
        assert!(panel.request(0, &limits).unwrap().link, "Link is zero copy");
    }

    #[test]
    fn every_pane_renders_headless_with_realistic_data() {
        let ctx = egui::Context::default();
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 1)],
        ));
        state.migration.path = "C:\\Old".to_string();
        state.migration.scan = Some(scan("C:\\Old"));
        state.migration.error = "disk is full".to_string();
        state.migration.busy = true;
        state.runtimes.rows = vec![
            JdkRow {
                major: 21,
                installed: true,
                java_exe: None,
                bytes: 1 << 30,
            },
            JdkRow {
                major: 8,
                installed: false,
                java_exe: None,
                bytes: 0,
            },
        ];
        state.runtimes.busy_major = Some(8);
        state.runtimes.progress = (5, Some(10));
        state.runtimes.error = "offline".to_string();
        state.backups = Some(vec![BackupRow {
            slug: "alpha".to_string(),
            name: "Alpha".to_string(),
            id: "worlds-1765000000000".to_string(),
            reason: "PreSwitch".to_string(),
            created_unix: 1765000000,
            bytes: 12,
        }]);
        state.settings.root_edit = state.workspace.path.display().to_string();
        state.playit_installed = true;

        for tab in HubTab::ALL {
            state.tab = tab;
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let actions = match tab {
                        HubTab::Projects => projects(ui, &mut state),
                        HubTab::Migration => migration(ui, &mut state),
                        HubTab::Runtimes => runtimes(ui, &mut state),
                        HubTab::Tunnels => tunnels(ui, &mut state),
                        HubTab::Backups => backups(ui, &mut state),
                        HubTab::Settings => settings(ui, &mut state),
                    };
                    assert!(actions.is_empty(), "{tab:?} renders without acting");
                });
            });
            output.drop_without_applying_deltas();
        }
    }

    /// Every painted rectangle: `(rect, corner radius, fill)`.
    fn painted_rects(output: &egui::FullOutput) -> Vec<(egui::Rect, u8, egui::Color32)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Rect, u8, egui::Color32)>) {
            match shape {
                egui::Shape::Rect(r) => out.push((r.rect, r.corner_radius.nw, r.fill)),
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// Endpoints of every painted straight segment (the dashed borders).
    fn painted_line_endpoints(output: &egui::FullOutput) -> Vec<egui::Pos2> {
        fn walk(shape: &egui::Shape, out: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::LineSegment { points, .. } => out.extend_from_slice(points),
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// Open Dashboard + ••• must sit inside the card's rounded border at
    /// every width, and the body text must end above them (item 2).
    #[test]
    fn footer_buttons_stay_inside_the_server_card() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        for width in [320.0f32, 420.0, 600.0, 900.0] {
            let mut state = state_with(vec![card(
                "alpha",
                "Alpha",
                ServerKind::Managed,
                ServerState::Online,
            )]);
            let mut actions = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let card = state.cards[0].clone();
                        server_card(ui, &card, &mut state, &mut actions);
                    });
                },
            );
            let rects = painted_rects(&output);
            let card_rect = rects
                .iter()
                .find(|(r, rad, fill)| {
                    *rad == 14 && (r.height() - CARD_HEIGHT).abs() < 0.5 && *fill == CARD
                })
                .map(|(r, _, _)| *r)
                .expect("the card plate is painted");
            let buttons: Vec<egui::Rect> = rects
                .iter()
                .filter(|(r, rad, fill)| {
                    *rad == 10
                        && (r.height() - 34.0).abs() < 0.5
                        && *fill != egui::Color32::TRANSPARENT
                })
                .map(|(r, _, _)| *r)
                .collect();
            assert_eq!(buttons.len(), 2, "Open Dashboard + ••• at {width}px");
            for btn in &buttons {
                assert!(
                    card_rect.shrink(8.0).contains_rect(*btn),
                    "footer button {btn:?} sits inside the card border {card_rect:?} at {width}px"
                );
            }
            let texts = painted_texts(&output);
            let last = texts
                .iter()
                .find(|(_, _, t)| t.contains("Last Active"))
                .expect("Last Active line");
            let last_bottom = last.0.y + last.1.y;
            let button_top = buttons
                .iter()
                .map(|r| r.top())
                .fold(f32::INFINITY, f32::min);
            assert!(
                last_bottom < button_top,
                "the body ends above the footer at {width}px ({last_bottom} vs {button_top})"
            );
            output.drop_without_applying_deltas();
        }
    }

    /// The Create Server tile's dashed outline hugs the same rounded corners
    /// the tile fill has (item 4).
    #[test]
    fn the_dashed_border_traces_the_rounded_corners() {
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(520.0, 720.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    create_tile(ui, true, &mut actions);
                });
            },
        );

        // The tile's rounded plate: the shape the dashes must hug.
        let radius = 16.0f32;
        let plate = painted_rects(&output)
            .iter()
            .find(|(_, rad, _)| *rad == radius as u8)
            .map(|(r, _, _)| *r)
            .expect("the tile plate is painted");

        let ends = painted_line_endpoints(&output);
        assert!(
            ends.len() >= 40,
            "the border is dashed, got {} endpoints",
            ends.len()
        );

        // Signed distance to the rounded-rect outline.
        let sdf = |p: egui::Pos2| {
            let half = plate.size() / 2.0;
            let q = (p - plate.center()).abs() - (half - egui::vec2(radius, radius));
            q.max(egui::Vec2::ZERO).length() + q.x.max(q.y).min(0.0) - radius
        };
        for p in &ends {
            assert!(
                sdf(*p).abs() <= 2.0,
                "dash endpoint {p:?} is {}px off the rounded border",
                sdf(*p).abs()
            );
        }

        // Each corner arc carries dashes, not just the four straight runs.
        let (l, t, r, b) = (plate.left(), plate.top(), plate.right(), plate.bottom());
        let corners: [(&str, egui::Rect); 4] = [
            (
                "top-left",
                egui::Rect::from_min_max(
                    egui::pos2(l - 2.0, t - 2.0),
                    egui::pos2(l + radius, t + radius),
                ),
            ),
            (
                "top-right",
                egui::Rect::from_min_max(
                    egui::pos2(r - radius, t - 2.0),
                    egui::pos2(r + 2.0, t + radius),
                ),
            ),
            (
                "bottom-right",
                egui::Rect::from_min_max(
                    egui::pos2(r - radius, b - radius),
                    egui::pos2(r + 2.0, b + 2.0),
                ),
            ),
            (
                "bottom-left",
                egui::Rect::from_min_max(
                    egui::pos2(l - 2.0, b - radius),
                    egui::pos2(l + radius, b + 2.0),
                ),
            ),
        ];
        for (name, region) in corners {
            assert!(
                ends.iter().any(|p| region.contains(*p)),
                "{name} arc carries dash endpoints"
            );
        }
        output.drop_without_applying_deltas();
    }

    /// Every pane's cards use the full window width instead of a 760px
    /// design cap (item 5): at 1600px the widest card must stretch well
    /// past the old cap.
    #[test]
    fn cards_stretch_across_the_full_pane() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 1)],
        ));
        state.migration.path = "C:\\Old".to_string();
        state.migration.scan = Some(scan("C:\\Old"));
        state.runtimes.rows = vec![
            JdkRow {
                major: 21,
                installed: true,
                java_exe: None,
                bytes: 1 << 30,
            },
            JdkRow {
                major: 8,
                installed: false,
                java_exe: None,
                bytes: 0,
            },
        ];
        state.backups = Some(vec![BackupRow {
            slug: "alpha".to_string(),
            name: "Alpha".to_string(),
            id: "worlds-1765000000000".to_string(),
            reason: "PreSwitch".to_string(),
            created_unix: 1765000000,
            bytes: 12,
        }]);
        state.settings.root_edit = state.workspace.path.display().to_string();
        state.playit_installed = true;

        for tab in [
            HubTab::Migration,
            HubTab::Runtimes,
            HubTab::Tunnels,
            HubTab::Backups,
            HubTab::Settings,
        ] {
            state.tab = tab;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = match tab {
                            HubTab::Projects => projects(ui, &mut state),
                            HubTab::Migration => migration(ui, &mut state),
                            HubTab::Runtimes => runtimes(ui, &mut state),
                            HubTab::Tunnels => tunnels(ui, &mut state),
                            HubTab::Backups => backups(ui, &mut state),
                            HubTab::Settings => settings(ui, &mut state),
                        };
                    });
                },
            );
            let widest = painted_rects(&output)
                .iter()
                .filter(|(_, rad, fill)| *rad == 14 && *fill == CARD)
                .map(|(r, _, _)| r.width())
                .fold(0.0f32, f32::max);
            assert!(
                widest >= 1300.0,
                "{tab:?} cards stretch across the pane (widest {widest}px, the old cap would cap them at 760px)"
            );
            output.drop_without_applying_deltas();
        }
    }
}
