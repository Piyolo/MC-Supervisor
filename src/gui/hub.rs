//! Photoshop-style **Home & Projects** hub: the app's landing screen.
//!
//! The hub is pure presentation. It reads a [`HubSnapshot`] published by the
//! worker (workspace + entries + live statuses + disk usage) and returns
//! [`Action`]s for the shell to translate into `EngineCmd`s — nothing here
//! talks to the worker or the filesystem directly.
//!
//! Palette, spacing and card anatomy follow
//! `mc_supervisor_projects_hub_workspace_prototype.html`.

use std::path::{Path, PathBuf};

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};

use super::icons;
use super::sidebar::{text_width, truncated_galley};
use super::ui_state::controls_for;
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

/// Vertical gap between stacked cards inside the Hub panes.
const CARD_GAP: f32 = 14.0;
/// Inner padding for pane cards.
const CARD_PAD: i8 = 18;

/// Legacy tall project-card height, kept for the direct card layout tests.
#[cfg(test)]
const CARD_HEIGHT: f32 = 320.0;
/// Height of the full-width horizontal server row.
const SERVER_ROW_HEIGHT: f32 = 118.0;
/// Right-hand action cluster on the horizontal server row: the `•••` menu,
/// the compact `Open` button, the power controls (or single collapsed power
/// icon), and the gaps between them.
const ROW_MENU_WIDTH: f32 = 40.0;
const ROW_OPEN_WIDTH: f32 = 64.0;
const ROW_POWER_ICON_WIDTH: f32 = 34.0;
const ROW_POWER_GAP: f32 = 6.0;
const ROW_ACTION_GAP: f32 = 6.0;
const ROW_ACTION_HEIGHT: f32 = 34.0;
/// Gap between the middle info column and the reserved action cluster.
const ROW_INFO_GAP: f32 = 12.0;
/// Minimum comfortable info width before the row collapses its power controls
/// into one menu button.
const ROW_INFO_COMFORT: f32 = 240.0;
/// Middle-column width below which the status pill beside the name is hidden.
const ROW_BADGE_MIN_INFO: f32 = 176.0;
/// Compact Start button: icon, text and reduced horizontal padding/min width.
const ROW_START_ICON: f32 = 13.0;
const ROW_START_ICON_GAP: f32 = 5.0;
const ROW_START_PAD_X: f32 = 12.0;
const ROW_START_MIN_WIDTH: f32 = 64.0;
/// Width of the compact collapsed power-controls popup.
const POWER_MENU_WIDTH: f32 = 148.0;
const POWER_MENU_MARGIN_X: i8 = 6;
const POWER_MENU_MARGIN_Y: i8 = 4;
/// Width of the compact server-card `•••` action menu.
const CARD_MENU_WIDTH: f32 = 184.0;
const CARD_MENU_MARGIN_X: i8 = 6;
const CARD_MENU_MARGIN_Y: i8 = 4;
const CARD_MENU_ROW_HEIGHT: f32 = 24.0;
const WORKSPACE_MENU_WIDTH: f32 = 300.0;
const WORKSPACE_MENU_MARGIN: i8 = 8;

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
            HubTab::Settings => icons::NavIcon::Gear,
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
                "Manage the shared Playit agent and the public join addresses \
                 your servers publish."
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
    /// Active software engine key (`paper`, `fabric`, `vanilla`, …).
    pub engine: String,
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
            engine: crate::engines::normalize(&entry.engine),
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
        crate::engines::required_java(&self.engine, &self.mc)
    }

    /// `Paper 1.21.11 (build 132) • Java 21`, dropping the build when the
    /// folder never recorded one (linked vanilla/spigot servers).
    pub fn version_line(&self) -> String {
        let java = self.java_major();
        let engine = crate::engines::label(&self.engine);
        if self.build > 0 {
            format!("{engine} {} (build {}) • Java {java}", self.mc, self.build)
        } else if self.mc.is_empty() {
            format!("Unknown version • Java {java}")
        } else {
            format!("{engine} {} • Java {java}", self.mc)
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
    /// Show the server's folder in the OS file manager.
    Reveal(String),
    /// Show an arbitrary folder in the OS file manager (e.g. `tools/`).
    RevealPath(String),
    Start(String),
    Stop(String),
    Restart(String),
    Pause(String),
    Resume(String),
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
    /// Fetch the version list for an engine (create panel).
    FetchVersions(String),
    /// Fetch the build list for one engine + Minecraft version (create panel).
    FetchBuilds { engine: String, mc: String },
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
    /// App Settings: remove (or permanently delete) the active workspace.
    RemoveWorkspace {
        path: String,
        delete_files: bool,
    },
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
    /// Preset key written as the 64×64 `server-icon.png` (`custom` when a
    /// picked PNG/JPG is in `custom_icon`).
    pub icon: String,
    /// 64×64 RGBA `server-icon.png` bytes from the Custom... picker.
    pub custom_icon: Option<Vec<u8>>,
    /// 64×64 RGBA preview raster of the picked custom icon.
    pub custom_preview: Option<Vec<u8>>,
    /// Display name of the picked custom icon file.
    pub custom_icon_name: String,
    /// Inline decode error from the last Custom... pick.
    pub custom_icon_error: String,
    /// The square icon picker popover is open.
    pub icon_picker_open: bool,
    /// Engine project the version list came from (normally `paper`).
    pub project: String,
    /// Software engine key selected in the form (`paper`, `fabric`, …).
    pub engine: String,
    /// Optional world seed written as `level-seed` in `server.properties`.
    pub seed: String,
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
    /// Headless installer phase for Quilt/NeoForge/Forge/Modrinth.
    pub phase: Option<crate::installer::InstallPhase>,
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
            custom_icon: None,
            custom_preview: None,
            custom_icon_name: String::new(),
            custom_icon_error: String::new(),
            icon_picker_open: false,
            project: "paper".to_string(),
            engine: "paper".to_string(),
            seed: String::new(),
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
            phase: None,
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

    /// Switch the selected engine and invalidate everything fetched for the
    /// previous one. Returns false when the engine did not change.
    pub fn set_engine(&mut self, engine: &str) -> bool {
        let next = crate::engines::normalize(engine);
        if next == self.engine {
            return false;
        }
        self.engine = next.clone();
        self.project = next;
        self.versions.clear();
        self.mc.clear();
        self.builds.clear();
        self.builds_mc.clear();
        self.builds_loading = false;
        self.versions_loading = true;
        self.error.clear();
        true
    }

    /// Version list arrived: select the newest by default, then return the
    /// engine + MC version whose build list the caller must fetch (if any).
    pub fn on_versions(
        &mut self,
        engine: String,
        groups: Vec<VersionGroup>,
    ) -> Option<(String, String)> {
        let engine = crate::engines::normalize(&engine);
        if engine != self.engine {
            return None;
        }
        self.project = engine;
        self.versions = groups;
        self.versions_loading = false;
        let has_mc = self
            .versions
            .iter()
            .any(|g| g.versions.iter().any(|v| *v == self.mc));
        if self.mc.is_empty() || !has_mc {
            self.mc = self
                .versions
                .first()
                .and_then(|g| g.versions.first())
                .cloned()
                .unwrap_or_default();
        }
        self.request_builds()
    }

    /// Build list arrived; a stale answer for a superseded engine or version
    /// is dropped so it can never label the wrong selection.
    pub fn on_builds(&mut self, engine: &str, mc: &str, builds: Vec<Build>) {
        if crate::engines::normalize(engine) != self.engine || mc != self.builds_mc {
            return;
        }
        self.builds = builds;
        self.builds_loading = false;
    }

    /// The MC selection needs its build list: reset and flag the fetch.
    /// `None` when nothing is selected or the list is already current.
    pub fn request_builds(&mut self) -> Option<(String, String)> {
        if self.mc.is_empty() || self.builds_mc == self.mc {
            return None;
        }
        self.builds_mc = self.mc.clone();
        self.builds.clear();
        self.builds_loading = true;
        Some((self.engine.clone(), self.mc.clone()))
    }

    /// The concrete build the form installs: the latest stable for the
    /// selected version, falling back to its newest published build.
    pub fn resolved_build(&self) -> Option<&Build> {
        versions::latest_stable(&self.builds).or_else(|| self.builds.first())
    }

    /// Switch back to a built-in preset, dropping any custom icon selection,
    /// preview, filename, and stale decode error.
    pub fn select_preset(&mut self, key: &str) {
        self.icon = key.to_string();
        self.custom_icon = None;
        self.custom_preview = None;
        self.custom_icon_name.clear();
        self.custom_icon_error.clear();
    }

    /// Decode/resize a picked image into the custom icon slot. A decode
    /// failure surfaces inline and leaves the current selection untouched.
    pub fn set_custom_icon(&mut self, path: &Path) -> Result<(), String> {
        match icons::custom_icon(path) {
            Ok(icon) => {
                self.icon = "custom".to_string();
                self.custom_icon = Some(icon.png);
                self.custom_preview = Some(icon.rgba);
                self.custom_icon_name = icon.name;
                self.custom_icon_error.clear();
                self.error.clear();
                Ok(())
            }
            Err(err) => {
                self.custom_icon_error = err.clone();
                Err(err)
            }
        }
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
            icon_png: if self.icon == "custom" {
                self.custom_icon.clone()
            } else {
                None
            },
            target: versions::Target {
                project: self.engine.clone(),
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
            seed: self.seed.trim().to_string(),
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
    /// Whether the inline manual-path input row is expanded under the drop
    /// hero.
    pub manual_open: bool,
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
            manual_open: true,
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
        let _ = (server_count, limits);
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
    /// The workspace removal/delete confirmation modal, when open.
    pub removal: Option<WorkspaceRemovalDialog>,
}

/// The Danger Zone confirmation dialog: a snapshot of what the user is
/// about to unlink or permanently delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRemovalDialog {
    pub delete_files: bool,
    pub workspace_name: String,
    pub workspace_path: String,
    pub server_count: usize,
    pub used_bytes: u64,
    /// Typed confirmation (required for permanent deletion).
    pub confirm: String,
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
    /// The collapsed "Setup & Reconfigure" section is expanded (Tunnels pane).
    pub setup_open: bool,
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
    /// The collapsed power-controls popup open for a server row (slug).
    pub power_menu: Option<String>,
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
    /// Slug whose tunnel address was just copied, with the instant the
    /// "Copied" confirmation reverts to the Copy button (Tunnels pane).
    pub tunnel_copied: Option<(String, std::time::Instant)>,
    /// Slug the engine is currently focused on (tracking only; cards never
    /// paint a persistent selection border).
    pub focused: Option<String>,
    /// The workspace switcher popup is open.
    pub ws_menu_open: bool,
    /// Name typed into the switcher's "create workspace" box.
    pub new_workspace: String,
    /// The header stats pill is expanded to its labelled form.
    pub stats_expanded: bool,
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
            power_menu: None,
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
            tunnel_copied: None,
            focused: None,
            ws_menu_open: false,
            new_workspace: String::new(),
            stats_expanded: false,
        }
    }
}

impl HubState {
    /// True when the workspace already holds its maximum number of servers,
    /// so every "add a server" affordance must stand down. Free Edition now
    /// allows unlimited servers, so this stays false; kept for callers that
    /// still gate on a workspace server cap.
    pub fn at_cap(&self) -> bool {
        !self.limits.can_add_server(self.cards.len())
    }

    /// True when the Free Edition concurrency limit is already taken by a
    /// running server, so no other server may start.
    pub fn running_at_cap(&self) -> bool {
        self.limits.running_at_cap(self.cards.iter().filter(|c| c.online()).count())
    }

    /// True when `card` is offline but another server is already running, so
    /// its Start control must stand down.
    pub fn start_blocked(&self, card: &Card) -> bool {
        !card.online() && self.running_at_cap()
    }

    /// The banner shown while the running-server limit is in effect.
    pub fn cap_banner(&self) -> String {
        format!(
            "Free Edition allows {} running server{} at a time — stop the active server \
             before starting another.",
            self.limits.max_running_servers,
            if self.limits.max_running_servers == 1 {
                ""
            } else {
                "s"
            }
        )
    }

    /// Drop transient card interaction state when returning to Home &
    /// Projects so no stale menu or selection survives a dashboard visit.
    pub fn reset_card_highlight(&mut self) {
        self.focused = None;
        self.card_menu = None;
        self.power_menu = None;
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
        if let Some(slug) = &self.power_menu {
            if !self.cards.iter().any(|c| &c.slug == slug) {
                self.power_menu = None;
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

/// Left hub rail: navigation rows and pinned footer with two cards
/// (Servers / Workspace Root and Disk Usage). `layout` drives the responsive
/// width plus the label slide/fade and footer reveal animation.
pub fn sidebar(
    ui: &mut egui::Ui,
    state: &mut HubState,
    online: usize,
    layout: super::sidebar::SidebarLayout,
) -> Option<Action> {
    let mut action = None;
    let label_t = layout.label_t.clamp(0.0, 1.0);

    ui.add_space(4.0);

    for tab in HubTab::ALL {
        if tab == HubTab::Settings {
            continue;
        }
        if let Some(a) = sidebar_row(ui, state, tab, label_t, layout.compact) {
            action = Some(a);
        }
    }

    // Pin App Settings and the footer to the bottom of the rail. A bottom-up
    // child keeps the animated block above the bottom margin while leaving a
    // flexible spacer between the top navigation and App Settings.
    let remaining = ui.available_rect_before_wrap();
    let mut bottom = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(remaining)
            .layout(egui::Layout::bottom_up(egui::Align::Min)),
    );
    let footer_w = bottom.available_width();
    let footer_h = footer_height(label_t);
    bottom.allocate_ui_with_layout(
        egui::vec2(footer_w, footer_h),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            footer_block(ui, state, online, label_t);
        },
    );
    bottom.add_space(14.0);
    if let Some(a) = sidebar_row(
        &mut bottom,
        state,
        HubTab::Settings,
        label_t,
        layout.compact,
    ) {
        action = Some(a);
    }

    action
}

fn sidebar_row(
    ui: &mut egui::Ui,
    state: &mut HubState,
    tab: HubTab,
    label_t: f32,
    compact: bool,
) -> Option<Action> {
    let mut action = None;
    let selected = state.tab == tab;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, tab.label())
    });

    let hovered = response.hovered();
    let hover_t = super::theme::anim_bool(
        ui,
        ("hub-nav-hover", tab.label()),
        hovered,
        super::theme::ANIM_HOVER,
    );
    let sel_t = super::theme::anim_bool(
        ui,
        ("hub-nav-selected", tab.label()),
        selected,
        super::theme::ANIM_SLIDE,
    );
    if hover_t > 0.0 || sel_t > 0.0 {
        let fill = CARD
            .gamma_multiply(0.75 * hover_t)
            .lerp_to_gamma(super::theme::NAV_ACTIVE_BG, sel_t);
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    }
    let color = TEXT_MUTED
        .lerp_to_gamma(TEXT, hover_t)
        .lerp_to_gamma(TEXT, sel_t);
    // The icon slides to the row centre as the labels retract.
    let icon_x = rect.center().x * (1.0 - label_t) + (rect.left() + 19.0) * label_t;
    let icon_rect =
        egui::Rect::from_center_size(egui::pos2(icon_x, rect.center().y), egui::vec2(14.0, 14.0));
    icons::nav(ui.painter(), icon_rect, tab.nav_icon(), color);
    // Labels slide out from / retract toward the icon while fading, and
    // truncate to one line with an ellipsis when the rail is narrowed.
    let label_font = egui::FontId::proportional(13.0);
    let label_x = (icon_x + 4.0) + ((rect.left() + 33.0) - (icon_x + 4.0)) * label_t;
    let label_max_w = (rect.right() - 8.0 - label_x).max(1.0);
    let mut truncated = false;
    if label_t > 0.001 {
        let full_w = text_width(ui, tab.label(), label_font.clone());
        truncated = full_w > label_max_w + 0.5;
        let galley = truncated_galley(ui, tab.label(), label_font, color, label_max_w);
        ui.painter().galley_with_override_text_color(
            egui::pos2(label_x, rect.center().y - galley.size().y * 0.5),
            galley,
            color.gamma_multiply(label_t),
        );
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let response = if compact || label_t < 0.99 || truncated {
        response.on_hover_text(tab.label())
    } else {
        response
    };
    if response.clicked() && tab != state.tab {
        action = Some(Action::SetTab(tab));
    }
    action
}

/// Prerelease channel shown beside the version in both sidebar footers.
pub(crate) const RELEASE_CHANNEL: &str = "BETA";

/// Package version without its semver pre-release suffix, since the footer
/// already renders the channel as a pill (`1.1.0` + `BETA`, not `1.1.0-beta BETA`).
pub(crate) fn display_version() -> &'static str {
    let version = env!("CARGO_PKG_VERSION");
    match version.split_once('-') {
        Some((core, _)) => core,
        None => version,
    }
}
pub(crate) const FOOTER_BETA_FONT: f32 = 8.0;
pub(crate) const FOOTER_BETA_HEIGHT: f32 = 13.0;
pub(crate) const FOOTER_BETA_PAD_X: f32 = 3.0;
pub(crate) const FOOTER_BETA_GAP: f32 = 3.0;
pub(crate) const FOOTER_STATUS_GAP: f32 = 3.0;

pub(crate) fn beta_badge_size(ui: &egui::Ui, scale: f32) -> egui::Vec2 {
    let s = scale.clamp(0.0, 1.0);
    let font = egui::FontId::proportional(FOOTER_BETA_FONT * s);
    let text_w = text_width(ui, RELEASE_CHANNEL, font);
    egui::vec2(
        text_w + FOOTER_BETA_PAD_X * 2.0 * s,
        (FOOTER_BETA_HEIGHT * s).max(1.0),
    )
}

pub(crate) fn paint_beta_badge(
    painter: &egui::Painter,
    left: f32,
    center_y: f32,
    scale: f32,
    alpha: f32,
) -> f32 {
    let s = scale.clamp(0.0, 1.0);
    let a = alpha.clamp(0.0, 1.0);
    if s <= 0.001 || a <= 0.001 {
        return 0.0;
    }
    let text_color = TEAL.gamma_multiply(a);
    let galley = painter.layout_no_wrap(
        RELEASE_CHANNEL.to_string(),
        egui::FontId::proportional(FOOTER_BETA_FONT * s),
        text_color,
    );
    let width = galley.size().x + FOOTER_BETA_PAD_X * 2.0 * s;
    let height = FOOTER_BETA_HEIGHT * s;
    let rect = egui::Rect::from_min_size(
        egui::pos2(left, center_y - height * 0.5),
        egui::vec2(width, height),
    );
    let radius = CornerRadius::same(((height * 0.5).round() as u8).max(1));
    painter.rect_filled(rect, radius, TEAL.gamma_multiply(0.18 * a));
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, TEAL.gamma_multiply(0.42 * a)),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        text_color,
    );
    width
}

const FOOTER_SERVER_COMPACT_H: f32 = 32.0;
const FOOTER_DISK_COMPACT_H: f32 = 36.0;
const FOOTER_COMPACT_GAP: f32 = 4.0;
const FOOTER_SERVER_CARD_H: f32 = 72.0;
const FOOTER_DISK_CARD_H: f32 = 70.0;
const FOOTER_CARD_GAP: f32 = 8.0;
const FOOTER_VERSION_H: f32 = 14.0;
const FOOTER_VERSION_GAP: f32 = 8.0;

fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn fade_color(color: Color32, t: f32) -> Color32 {
    let a = (color.a() as f32 * t.clamp(0.0, 1.0))
        .round()
        .clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

fn footer_height(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let h1 = lerp_f32(FOOTER_SERVER_COMPACT_H, FOOTER_SERVER_CARD_H, t);
    let h2 = lerp_f32(FOOTER_DISK_COMPACT_H, FOOTER_DISK_CARD_H, t);
    let gap = lerp_f32(FOOTER_COMPACT_GAP, FOOTER_CARD_GAP, t);
    h1 + gap + h2 + (FOOTER_VERSION_H + FOOTER_VERSION_GAP) * t
}

/// The two-card footer. At `t == 0` it is two compact stacked indicators;
/// at `t == 1` it is the Servers / Workspace Root card, the Disk Usage card,
/// and the small version/online row. In between both forms slide/fade
/// smoothly as the sidebar width animates.
fn footer_block(ui: &mut egui::Ui, state: &HubState, online: usize, t: f32) {
    let t = t.clamp(0.0, 1.0);
    let width = ui.available_width();
    let h1 = lerp_f32(FOOTER_SERVER_COMPACT_H, FOOTER_SERVER_CARD_H, t);
    let h2 = lerp_f32(FOOTER_DISK_COMPACT_H, FOOTER_DISK_CARD_H, t);
    let gap = lerp_f32(FOOTER_COMPACT_GAP, FOOTER_CARD_GAP, t);
    let version_gap = FOOTER_VERSION_GAP * t;
    let version_h = FOOTER_VERSION_H * t;
    let total_h = h1 + gap + h2 + version_gap + version_h;
    let (block, _) = ui.allocate_exact_size(egui::vec2(width, total_h), egui::Sense::hover());
    let card1 = egui::Rect::from_min_size(block.min, egui::vec2(width, h1));
    let card2 = egui::Rect::from_min_size(
        egui::pos2(block.left(), card1.bottom() + gap),
        egui::vec2(width, h2),
    );
    let version_rect = egui::Rect::from_min_size(
        egui::pos2(block.left(), card2.bottom() + version_gap),
        egui::vec2(width, version_h),
    );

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

    let server_response = ui.interact(
        card1,
        egui::Id::unique("hub-rail-server-card"),
        egui::Sense::hover(),
    );
    let disk_response = ui.interact(
        card2,
        egui::Id::unique("hub-rail-disk-card"),
        egui::Sense::hover(),
    );
    let server_hover = super::theme::anim_bool(
        ui,
        "hub-rail-server-hover",
        server_response.hovered(),
        super::theme::ANIM_HOVER,
    );
    let disk_hover = super::theme::anim_bool(
        ui,
        "hub-rail-disk-hover",
        disk_response.hovered(),
        super::theme::ANIM_HOVER,
    );
    let painter = ui.painter();
    let compact_a = 1.0 - t;
    let icon_x = |rect: egui::Rect| rect.center().x * (1.0 - t) + (rect.left() + 19.0) * t;

    // --- Card 1: Servers / Workspace Root ---
    if compact_a > 0.001 {
        if server_hover > 0.0 {
            painter.rect_filled(
                card1.shrink2(egui::vec2(4.0, 2.0)),
                CornerRadius::same(6),
                CARD.gamma_multiply(0.75 * server_hover * compact_a),
            );
        }
        let ix = icon_x(card1);
        let color = TEXT_MUTED
            .lerp_to_gamma(TEXT, server_hover)
            .gamma_multiply(compact_a);
        let galley = ui.fonts_mut(|f| {
            f.layout_no_wrap(count.to_string(), egui::FontId::proportional(11.5), color)
        });
        let glyph_w = 13.0;
        let gap_px = 4.0;
        let total_w = glyph_w + gap_px + galley.size().x;
        let start_x = ix - total_w * 0.5;
        paint_rack_glyph(
            painter,
            egui::pos2(start_x + glyph_w * 0.5, card1.center().y),
            color,
        );
        painter.galley(
            egui::pos2(
                start_x + glyph_w + gap_px,
                card1.center().y - galley.size().y * 0.5,
            ),
            galley,
            color,
        );
    }
    if t > 0.001 {
        let fill = if compact_a > 0.999 {
            CARD
        } else {
            fade_color(CARD, t)
        };
        let stroke = if compact_a > 0.999 {
            CARD_BORDER
        } else {
            fade_color(CARD_BORDER, t)
        };
        painter.rect_filled(card1, CornerRadius::same(12), fill);
        painter.rect_stroke(
            card1,
            CornerRadius::same(12),
            Stroke::new(1.0, stroke),
            egui::StrokeKind::Inside,
        );
        let clip = painter.with_clip_rect(card1.intersect(painter.clip_rect()));
        let inner = card1.shrink2(egui::vec2(10.0, 9.0));
        let header_font = egui::FontId::proportional(10.5);
        let header_color = fade_color(TEXT_MUTED, t);
        let header = truncated_galley(ui, "Servers", header_font, header_color, inner.width());
        let header_h = header.size().y;
        clip.galley_with_override_text_color(
            egui::pos2(inner.left(), inner.top()),
            header,
            header_color,
        );
        let name_font = egui::FontId::monospace(10.0);
        let name_a = fade_color(TEAL, t);
        let name_w = inner.width() * 0.48;
        let name_galley = truncated_galley(ui, &name, name_font, name_a, name_w);
        clip.galley_with_override_text_color(
            egui::pos2(inner.right() - name_galley.size().x, inner.top()),
            name_galley,
            name_a,
        );
        let count_a = fade_color(TEXT, t);
        let count_text = format!("{} Server{}", count, if count == 1 { "" } else { "s" });
        let count_galley = truncated_galley(
            ui,
            &count_text,
            egui::FontId::proportional(12.0),
            count_a,
            inner.width(),
        );
        let count_y = inner.top() + header_h + 3.0;
        let count_h = count_galley.size().y;
        clip.galley_with_override_text_color(
            egui::pos2(inner.left(), count_y),
            count_galley,
            count_a,
        );
        let path_a = fade_color(TEXT_DIM, t);
        let path_galley = truncated_galley(
            ui,
            &path,
            egui::FontId::monospace(9.5),
            path_a,
            inner.width(),
        );
        clip.galley_with_override_text_color(
            egui::pos2(inner.left(), count_y + count_h + 3.0),
            path_galley,
            path_a,
        );
    }

    // --- Card 2: Disk Usage ---
    if compact_a > 0.001 {
        if disk_hover > 0.0 {
            painter.rect_filled(
                card2.shrink2(egui::vec2(4.0, 3.0)),
                CornerRadius::same(6),
                CARD.gamma_multiply(0.75 * disk_hover * compact_a),
            );
        }
        let ix = icon_x(card2);
        let color = TEXT_MUTED
            .lerp_to_gamma(TEXT, disk_hover)
            .gamma_multiply(compact_a);
        let drive = egui::Rect::from_center_size(
            egui::pos2(ix, card2.center().y - 5.0),
            egui::vec2(18.0, 11.0),
        );
        painter.rect_stroke(
            drive,
            CornerRadius::same(2),
            Stroke::new(1.2, color),
            egui::StrokeKind::Inside,
        );
        painter.line_segment(
            [
                egui::pos2(drive.left() + 3.0, drive.center().y),
                egui::pos2(drive.right() - 7.0, drive.center().y),
            ],
            Stroke::new(1.0, color.gamma_multiply(0.7)),
        );
        painter.circle_filled(
            egui::pos2(drive.right() - 3.5, drive.center().y),
            1.0,
            color,
        );
        let ratio = if total > 0 {
            (used as f64 / total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let bar = egui::Rect::from_center_size(
            egui::pos2(ix, card2.center().y + 8.0),
            egui::vec2(26.0, 4.0),
        );
        let track = if compact_a > 0.999 {
            WELL
        } else {
            fade_color(WELL, compact_a)
        };
        painter.rect_filled(bar, CornerRadius::same(2), track);
        if used > 0 {
            let fill_w = (bar.width() * ratio).max(2.0).min(bar.width());
            let accent = if compact_a > 0.999 {
                super::theme::ACCENT
            } else {
                fade_color(super::theme::ACCENT, compact_a)
            };
            painter.rect_filled(
                egui::Rect::from_min_size(bar.min, egui::vec2(fill_w, bar.height())),
                CornerRadius::same(2),
                accent,
            );
        }
    }
    if t > 0.001 {
        let fill = if compact_a > 0.999 {
            CARD
        } else {
            fade_color(CARD, t)
        };
        let stroke = if compact_a > 0.999 {
            CARD_BORDER
        } else {
            fade_color(CARD_BORDER, t)
        };
        painter.rect_filled(card2, CornerRadius::same(12), fill);
        painter.rect_stroke(
            card2,
            CornerRadius::same(12),
            Stroke::new(1.0, stroke),
            egui::StrokeKind::Inside,
        );
        let clip = painter.with_clip_rect(card2.intersect(painter.clip_rect()));
        let inner = card2.shrink2(egui::vec2(10.0, 9.0));
        let header_a = fade_color(TEXT_MUTED, t);
        let header = truncated_galley(
            ui,
            "Disk Usage",
            egui::FontId::proportional(10.5),
            header_a,
            inner.width(),
        );
        let header_h = header.size().y;
        clip.galley_with_override_text_color(
            egui::pos2(inner.left(), inner.top()),
            header,
            header_a,
        );
        let pct_text = format!("{pct:.1}%");
        let pct_a = fade_color(TEXT_DIM, t);
        let pct_galley = truncated_galley(
            ui,
            &pct_text,
            egui::FontId::monospace(10.0),
            pct_a,
            inner.width() * 0.45,
        );
        clip.galley_with_override_text_color(
            egui::pos2(inner.right() - pct_galley.size().x, inner.top()),
            pct_galley,
            pct_a,
        );
        let bar_y = inner.top() + header_h + 7.0;
        let bar = egui::Rect::from_min_size(
            egui::pos2(inner.left(), bar_y),
            egui::vec2(inner.width(), 6.0),
        );
        let well = if compact_a > 0.999 {
            WELL
        } else {
            fade_color(WELL, t)
        };
        painter.rect_filled(bar, CornerRadius::same(3), well);
        let fill_w = (bar.width() * (pct / 100.0).max(0.02)).max(2.0);
        let emerald = if compact_a > 0.999 {
            EMERALD
        } else {
            fade_color(EMERALD, t)
        };
        painter.rect_filled(
            egui::Rect::from_min_size(bar.min, egui::vec2(fill_w, bar.height())),
            CornerRadius::same(3),
            emerald,
        );
        let usage_a = fade_color(TEXT_MUTED, t);
        let usage = format!("{} / {} used", bytes_label(used), bytes_label(total));
        let usage_galley = truncated_galley(
            ui,
            &usage,
            egui::FontId::proportional(10.5),
            usage_a,
            inner.width(),
        );
        clip.galley_with_override_text_color(
            egui::pos2(inner.left(), bar.bottom() + 7.0),
            usage_galley,
            usage_a,
        );
    }

    // --- Version / online row (scales and slides out from bottom-left) ---
    if t > 0.001 {
        let clip = painter.with_clip_rect(block.intersect(painter.clip_rect()));
        let scale = 0.6 + 0.4 * t;
        let version_a = fade_color(TEXT_DIM, t);
        let version_font = egui::FontId::monospace(11.0 * scale);
        let badge = beta_badge_size(ui, scale);
        let badge_gap = FOOTER_BETA_GAP * scale;
        let (status, status_raw) = if online > 0 {
            (format!("● {online} Online"), EMERALD)
        } else {
            ("Idle".to_string(), TEXT_DIM)
        };
        let status_a = fade_color(status_raw, t);
        let status_font = egui::FontId::monospace(11.0);
        let natural_version = text_width(ui, display_version(), version_font.clone());
        let max_left = (version_rect.width() - FOOTER_STATUS_GAP - 1.0).max(1.0);
        let version_max = if natural_version + badge_gap + badge.x <= max_left {
            natural_version
        } else {
            (max_left - badge_gap - badge.x).max(1.0)
        };
        let version = truncated_galley(
            ui,
            display_version(),
            version_font,
            version_a,
            version_max,
        );
        let left_w = version.size().x + badge_gap + badge.x;
        let status_max = (version_rect.width() - left_w - FOOTER_STATUS_GAP).max(1.0);
        let status_galley = truncated_galley(ui, &status, status_font, status_a, status_max);
        let final_y = version_rect.center().y - version.size().y * 0.5;
        let start_y = block.bottom() - version.size().y;
        let vy = start_y + (final_y - start_y) * t;
        let version_w = version.size().x;
        let version_center_y = vy + version.size().y * 0.5;
        clip.galley_with_override_text_color(egui::pos2(block.left(), vy), version, version_a);
        paint_beta_badge(
            &clip,
            block.left() + version_w + badge_gap,
            version_center_y,
            scale,
            t,
        );
        let sy = version_rect.center().y - status_galley.size().y * 0.5;
        clip.galley_with_override_text_color(
            egui::pos2(version_rect.right() - status_galley.size().x, sy),
            status_galley,
            status_a,
        );
    }

    let _ = server_response.on_hover_text(server_workspace_tooltip(count, &name, &path));
    let _ = disk_response.on_hover_text(disk_usage_tooltip(used, total, &path));
}

fn server_count_tooltip(count: usize) -> String {
    format!("{count} Server{}", if count == 1 { "" } else { "s" })
}

fn server_workspace_tooltip(count: usize, name: &str, path: &str) -> String {
    format!("{}\n{name} · {path}", server_count_tooltip(count))
}

fn disk_usage_tooltip(used: u64, total: u64, path: &str) -> String {
    let pct = if total > 0 {
        (used as f64 / total as f64) * 100.0
    } else {
        0.0
    };
    format!(
        "{} / {} used ({pct:.1}%)\n{path}",
        bytes_label(used),
        bytes_label(total)
    )
}

fn paint_rack_glyph(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let outer = egui::Rect::from_center_size(center, egui::vec2(13.0, 12.0));
    let stroke = Stroke::new(1.2, color);
    painter.rect_stroke(
        outer,
        CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [
            egui::pos2(outer.left() + 1.0, center.y),
            egui::pos2(outer.right() - 1.0, center.y),
        ],
        Stroke::new(1.0, color.gamma_multiply(0.7)),
    );
    let led_x = outer.left() + 3.2;
    painter.circle_filled(egui::pos2(led_x, center.y - 3.0), 0.9, color);
    painter.circle_filled(egui::pos2(led_x, center.y + 3.0), 0.9, color);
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
            pane_column(ui, |ui| {
                ui.add_space(8.0);
                header(ui, state, &mut actions);
                if state.running_at_cap() {
                    ui.add_space(10.0);
                    limit_banner(ui, state);
                }
                ui.add_space(16.0);
                filter_row(ui, state, &mut actions);
                ui.add_space(16.0);

                if state.create.open {
                    create_panel(ui, state, &mut actions);
                    ui.add_space(14.0);
                }

                grid(ui, state, &mut actions);
                ui.add_space(16.0);
            });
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
                            let close = ui.small_button("×");
                            super::theme::hover_polish(ui, "hub-alert-dismiss", &close, 6);
                            if close.clicked() {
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
            super::theme::hover_polish(ui, "hub-workspace-switcher", &ws_button, 10);
            if ws_button.clicked() {
                state.ws_menu_open = !state.ws_menu_open;
                state.new_workspace.clear();
            }
            workspace_menu(ui, &ws_button, state, actions);
        });
    });
}

fn stats_pill(ui: &mut egui::Ui, state: &mut HubState) -> egui::Response {
    let counts = state.counts();
    let compact = format!(
        "{} · {} · {} · {}",
        counts.servers, counts.online, counts.managed, counts.linked
    );
    let full = format!(
        "{} Server{} · {} Online · {} Managed · {} Linked",
        counts.servers,
        if counts.servers == 1 { "" } else { "s" },
        counts.online,
        counts.managed,
        counts.linked
    );
    let font = egui::FontId::proportional(12.5);
    let width_of = |ui: &egui::Ui, s: &str| {
        ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), TEXT).size().x)
    };
    let arrow_w = width_of(ui, "◂") + 8.0;
    let compact_w = width_of(ui, &compact) + 26.0 + arrow_w;
    let full_w = width_of(ui, &full) + 26.0 + arrow_w;
    let t = super::theme::anim_bool(
        ui,
        "hub-stats-pill",
        state.stats_expanded,
        super::theme::ANIM_REVEAL,
    );
    let width = compact_w + (full_w - compact_w) * t;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 34.0), egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(10), CARD);
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, CARD_BORDER),
        egui::StrokeKind::Inside,
    );
    let paint_text = |text: &str, alpha: f32| {
        if alpha <= 0.001 {
            return;
        }
        let color = TextColor::rgba(TEXT, alpha);
        let galley = painter.layout_no_wrap(text.to_string(), font.clone(), color);
        let pos = egui::pos2(
            rect.center().x - arrow_w * 0.5 - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(pos, galley, color);
    };
    paint_text(&compact, 1.0 - t);
    paint_text(&full, t);
    let (arrow, arrow_alpha) = if state.stats_expanded {
        ("▸", t)
    } else {
        ("◂", 1.0 - t)
    };
    if arrow_alpha > 0.001 {
        let color = TextColor::rgba(TEXT_MUTED, arrow_alpha);
        let galley = painter.layout_no_wrap(arrow.to_string(), font.clone(), color);
        painter.galley(
            egui::pos2(
                rect.right() - 12.0 - galley.size().x,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            color,
        );
    }
    let response = response.on_hover_text(full);
    super::theme::hover_polish(ui, "hub-stats-pill", &response, 10);
    if response.clicked() {
        state.stats_expanded = !state.stats_expanded;
    }
    response
}

struct TextColor;
impl TextColor {
    fn rgba(c: Color32, alpha: f32) -> Color32 {
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (alpha.clamp(0.0, 1.0) * 255.0) as u8)
    }
}

/// The workspace switcher popup: one row per workspace (active one marked),
/// then an inline create box. Anchored under the header button.
fn workspace_menu(
    ui: &mut egui::Ui,
    button: &egui::Response,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    let open = state.ws_menu_open;
    let t = super::theme::anim_bool(ui, "workspace-menu-open", open, super::theme::ANIM_POPUP);
    if t <= 0.0 && !open {
        return;
    }
    let mut close = false;
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let anchor = egui::pos2(button.rect.right(), button.rect.bottom() + 6.0);
    let shown_rect = super::theme::animated_popup(
        ui.ctx(),
        "workspace-menu",
        t,
        anchor,
        egui::Align2::RIGHT_TOP,
        open,
        0.92,
        egui::vec2(0.0, -6.0),
        |ui| {
            Frame::new()
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, Color32::from_rgb(49, 64, 86)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(WORKSPACE_MENU_MARGIN))
                .show(ui, |ui| {
                    // The frame's 1px stroke expands its outer rect by 1px
                    // per side; keep the outer popup exactly
                    // WORKSPACE_MENU_WIDTH wide.
                    ui.set_width(
                        WORKSPACE_MENU_WIDTH - 2.0 * f32::from(WORKSPACE_MENU_MARGIN) - 2.0,
                    );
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
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let typed = !state.new_workspace.trim().is_empty();
                            let add = ui.add_enabled(
                                typed,
                                egui::Button::new(RichText::new("Create").size(12.5).strong())
                                    .fill(TEAL.gamma_multiply(0.25))
                                    .corner_radius(CornerRadius::same(8)),
                            );
                            super::theme::hover_polish(ui, "hub-ws-create", &add, 8);
                            // Leave room for the "+" glyph and its gap so
                            // the input fills the rest of the row cleanly.
                            let edit_w = (ui.available_width() - 20.0).max(80.0);
                            let entry = ui.add(
                                egui::TextEdit::singleline(&mut state.new_workspace)
                                    .hint_text("New workspace name")
                                    .desired_width(edit_w),
                            );
                            ui.label(RichText::new("+").size(14.0).strong().color(TEAL));
                            let enter =
                                entry.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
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
        },
    );

    // Outside click or Escape dismisses without acting.
    if open {
        let inside = pointer.is_some_and(|p| button.rect.contains(p) || shown_rect.contains(p));
        let clicked_outside = ui.input(|i| i.pointer.any_click()) && !inside;
        if close || clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.ws_menu_open = false;
        }
    }
}

/// Hover text for every stand-down affordance while the running cap holds.
fn cap_hint() -> &'static str {
    "Free Edition allows 1 running server at a time — stop the active server first"
}

/// The amber banner shown while another server is already running.
fn limit_banner(ui: &mut egui::Ui, state: &HubState) {
    Frame::new()
        .fill(AMBER.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0, AMBER.gamma_multiply(0.30)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 9))
        .show(ui, |ui| {
            // Span the full pane column so the amber banner sits on the same
            // left and right edges across every hub tab.
            ui.set_width(ui.available_width());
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

/// Full-width search box with Refresh on the left and the expandable stats
/// pill on the right of the row directly below.
fn filter_row(
    ui: &mut egui::Ui,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) -> egui::Response {
    const ROW_H: f32 = 36.0;
    let search_w = ui.available_width().max(160.0);
    let search = ui.add(
        egui::TextEdit::singleline(&mut state.search)
            .hint_text("Search servers…")
            .desired_width(search_w)
            .margin(Margin::symmetric(12, 8))
            .min_size(egui::vec2(search_w, ROW_H)),
    );
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let refresh = hub_refresh_button(ui, "hub-header-refresh", "Refresh", !state.refreshing)
            .on_hover_text("Re-scan projects, usage and the playit agent");
        if refresh.clicked() {
            actions.push(Action::Refresh);
        }
        super::theme::refresh_indicator(ui, state.refreshing, "Refreshing…");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            stats_pill(ui, state);
        });
    });
    search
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

    let destructive = matches!(pending, Pending::Delete(_));

    // A fixed 420 px card (including the shared modal padding).
    const WIDTH: f32 = 420.0;
    let response = if super::theme::modal_backdrop(ctx) {
        Some(
            egui::Modal::new(egui::Id::unique("hub-confirm"))
                .backdrop_color(Color32::TRANSPARENT)
                .frame(super::theme::modal_frame())
                .show(ctx, |ui| {
                    ui.set_width(WIDTH - 2.0 * super::theme::MODAL_PADDING as f32);
                    super::theme::modal_title(ui, &title);
                    ui.add_space(8.0);
                    super::theme::modal_body(ui, &body);
                    super::theme::modal_actions(ui, |ui| {
                        let kind = if destructive {
                            super::theme::ModalButtonKind::Danger
                        } else {
                            super::theme::ModalButtonKind::Primary
                        };
                        let confirm = super::theme::modal_button(
                            ui,
                            "hub-confirm-ok",
                            confirm_label,
                            kind,
                            true,
                        );
                        if confirm.clicked() {
                            confirmed = true;
                        }
                        let cancel = super::theme::modal_button(
                            ui,
                            "hub-confirm-cancel",
                            "Cancel",
                            super::theme::ModalButtonKind::Ghost,
                            true,
                        );
                        if cancel.clicked() {
                            dismissed = true;
                        }
                    });
                }),
        )
    } else {
        None
    };

    if confirmed {
        match pending {
            Pending::Unlink(slug) => actions.push(Action::Unlink(slug.clone())),
            Pending::Delete(slug) => actions.push(Action::Delete(slug.clone())),
        }
        state.pending = None;
    } else if dismissed || response.as_ref().is_some_and(|r| r.should_close()) {
        state.pending = None;
    }
}

/// The inline Create Server panel: the original "Create New Server" modal's
/// form. The submit travels as [`Action::Create`] and gets provisioned
/// through the engine (`provision_server` + the verified install path).
fn create_panel(ui: &mut egui::Ui, state: &mut HubState, actions: &mut Vec<Action>) {
    const PANEL_PAD: i8 = 18;
    const GROUP_PAD: i8 = 14;

    let mut close = false;
    let mut submit = false;
    let mut fetch_versions: Option<String> = None;
    let mut fetch_builds: Option<(String, String)> = None;

    let required = crate::engines::required_java(&state.create.engine, &state.create.mc);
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

    let panel_outer = ui.available_width();
    let panel_inner = (panel_outer - 2.0 * f32::from(PANEL_PAD)).max(120.0);

    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, TEAL.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(PANEL_PAD))
        .show(ui, |ui| {
            ui.set_width(panel_inner);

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
                    let close_button = ui.add(
                        egui::Button::new(RichText::new("✕").size(12.5))
                            .fill(CARD_HOVER)
                            .corner_radius(CornerRadius::same(8)),
                    );
                    super::theme::hover_polish(ui, "hub-create-close", &close_button, 8);
                    if close_button.clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(12.0);

            let busy = state.create.busy;
            let max_players_cap = state.limits.max_players_cap;
            let group_w = panel_inner;

            // 1. Identity & Engine -----------------------------------------
            create_section(ui, group_w, GROUP_PAD, "Identity & Engine", |ui| {
                let mut picked_custom = false;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    icon_picker(ui, &mut state.create, busy, &mut picked_custom);
                    let right_w = ui.available_width().max(120.0);
                    ui.vertical(|ui| {
                        ui.set_width(right_w);
                        ui.label(RichText::new("Server Name").size(11.5).color(TEXT_MUTED));
                        ui.add_space(4.0);
                        ui.add_enabled(
                            !busy,
                            egui::TextEdit::singleline(&mut state.create.name)
                                .hint_text("e.g. CreativeBuilders")
                                .desired_width(right_w),
                        );
                        ui.add_space(4.0);
                        let dir = state.create.target_dir(&state.workspace);
                        let target = format!("Target: {}", win_path(&dir.display().to_string()));
                        let response = ui.add(
                            egui::Label::new(RichText::new(&target).size(11.0).color(TEXT_DIM))
                                .truncate(),
                        );
                        response.on_hover_text(target);
                    });
                });
                if !state.create.custom_icon_error.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "Custom icon failed: {}",
                            state.create.custom_icon_error
                        ))
                        .size(11.0)
                        .color(AMBER),
                    );
                }
                if picked_custom {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Image", &["png", "jpg", "jpeg"])
                        .pick_file()
                    {
                        let _ = state.create.set_custom_icon(&path);
                    }
                }
                ui.add_space(12.0);

                let col_gap = 16.0;
                let col_w = ((ui.available_width() - col_gap) / 2.0).floor().max(140.0);
                let mut picked_version = false;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = col_gap;
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.label(
                            RichText::new("Server Software")
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(4.0);
                        let engine_info = crate::engines::info(&state.create.engine);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            super::software_icon::tile(ui, &state.create.engine, 28.0);
                            let dd_w = (col_w - 28.0 - 8.0).max(80.0);
                            ui.add_enabled_ui(!busy, |ui| {
                                let options: Vec<(String, String)> = crate::engines::ENGINES
                                    .iter()
                                    .map(|e| {
                                        (
                                            e.key.to_string(),
                                            format!("{} · {}", e.name, e.category),
                                        )
                                    })
                                    .collect();
                                let config = super::theme::DropdownConfig {
                                    max_height: dropdown_cap(ui),
                                    ..Default::default()
                                };
                                if let Some(picked) = super::theme::dropdown_with(
                                    ui,
                                    "create-engine",
                                    dd_w,
                                    engine_info.name,
                                    &state.create.engine,
                                    options,
                                    config,
                                    |_, _| false,
                                ) {
                                    if state.create.set_engine(&picked) {
                                        fetch_versions = Some(picked);
                                    }
                                }
                            });
                        });
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(engine_info.summary).size(11.0).color(TEXT_DIM),
                            )
                            .wrap(),
                        );
                    });

                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.label(
                            RichText::new("Minecraft Version & Engine")
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(4.0);
                        let engine_label = crate::engines::label(&state.create.engine);
                        let mc = state.create.mc.clone();
                        let (selected_text, suffix, tooltip) = if mc.is_empty() {
                            (
                                if state.create.versions_loading {
                                    "Loading version list…".to_string()
                                } else {
                                    "—".to_string()
                                },
                                None,
                                None,
                            )
                        } else if state.create.builds_loading {
                            (
                                format!("{engine_label} {mc}"),
                                Some("loading builds…".to_string()),
                                Some(format!("{engine_label} {mc} — loading builds…")),
                            )
                        } else {
                            match state.create.resolved_build() {
                                Some(build) => (
                                    format!("{engine_label} {mc}"),
                                    Some(format!("build {}", build.id)),
                                    Some(format!(
                                        "{engine_label} {mc}\nBuild {} • {} • {}",
                                        build.id,
                                        build.channel.label(),
                                        build.published
                                    )),
                                ),
                                None => (
                                    format!("{engine_label} {mc}"),
                                    None,
                                    Some(format!("{engine_label} {mc}")),
                                ),
                            }
                        };
                        ui.add_enabled_ui(!busy, |ui| {
                            let options: Vec<(String, String)> = state
                                .create
                                .versions
                                .iter()
                                .flat_map(|group| group.versions.iter())
                                .map(|version| {
                                    (version.clone(), format!("{engine_label} {version}"))
                                })
                                .collect();
                            let config = super::theme::DropdownConfig {
                                max_height: dropdown_cap(ui),
                                search_hint: Some("Filter versions..."),
                                stable_toggle: Some("Stable only"),
                                suffix,
                                tooltip,
                            };
                            if let Some(picked) = super::theme::dropdown_with(
                                ui,
                                "create-mc-version",
                                col_w,
                                &selected_text,
                                &mc,
                                options,
                                config,
                                |version, _| is_prerelease_version(version),
                            ) {
                                state.create.mc = picked;
                                picked_version = true;
                            }
                        });
                    });
                });
                if picked_version
                    || (state
                        .create
                        .versions
                        .iter()
                        .any(|g| g.versions.iter().any(|v| v == &state.create.mc))
                        && !state.create.builds_mc.is_empty()
                        && state.create.builds_mc != state.create.mc)
                {
                    fetch_builds = state.create.request_builds();
                }

                ui.add_space(12.0);
                java_status_bar(
                    ui,
                    required,
                    runtime_label.as_deref(),
                    state.create.runtimes_scanned,
                    busy,
                    actions,
                );
            });
            ui.add_space(12.0);

            // 2. Gameplay & Network ----------------------------------------
            create_section(ui, group_w, GROUP_PAD, "Gameplay & Network", |ui| {
                let gap = 16.0;
                let cell_w = ((ui.available_width() - gap) / 2.0).floor().max(120.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    gameplay_field(ui, cell_w, "Gamemode", |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            let current = state.create.gamemode.clone();
                            let label = match current.as_str() {
                                "creative" => "Creative",
                                "adventure" => "Adventure",
                                _ => "Survival",
                            };
                            let options = [
                                ("survival", "Survival"),
                                ("creative", "Creative"),
                                ("adventure", "Adventure"),
                            ]
                            .map(|(value, label)| (value.to_string(), label.to_string()));
                            if let Some(picked) = super::theme::dropdown(
                                ui,
                                "create-gamemode",
                                cell_w,
                                label,
                                &current,
                                options,
                            ) {
                                state.create.gamemode = picked;
                            }
                        });
                    });
                    gameplay_field(ui, cell_w, "Difficulty", |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            let current = state.create.difficulty.clone();
                            let label = match current.as_str() {
                                "peaceful" => "Peaceful",
                                "easy" => "Easy",
                                "hard" => "Hard",
                                _ => "Normal",
                            };
                            let options = [
                                ("peaceful", "Peaceful"),
                                ("easy", "Easy"),
                                ("normal", "Normal"),
                                ("hard", "Hard"),
                            ]
                            .map(|(value, label)| (value.to_string(), label.to_string()));
                            if let Some(picked) = super::theme::dropdown(
                                ui,
                                "create-difficulty",
                                cell_w,
                                label,
                                &current,
                                options,
                            ) {
                                state.create.difficulty = picked;
                            }
                        });
                    });
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    gameplay_field(ui, cell_w, "Server Port", |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            ui.add_sized(
                                [cell_w, 27.0],
                                egui::DragValue::new(&mut state.create.port).range(1..=65535),
                            );
                        });
                    });
                    gameplay_field(ui, cell_w, "Max Players", |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            ui.add_sized(
                                [cell_w, 27.0],
                                egui::DragValue::new(&mut state.create.max_players)
                                    .range(1..=max_players_cap),
                            );
                        });
                    });
                });
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("World Seed (optional)").size(11.5).color(TEXT_MUTED));
                    ui.add_space(4.0);
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut state.create.seed)
                            .hint_text("Leave empty for a random seed")
                            .desired_width(ui.available_width()),
                    );
                });
            });
            ui.add_space(12.0);

            // 3. Connectivity & Legal --------------------------------------
            create_section(ui, group_w, GROUP_PAD, "Connectivity & Legal", |ui| {
                toggle_row(
                    ui,
                    !busy,
                    "hub-create-online-mode",
                    &mut state.create.online_mode,
                    "Online Mode (Mojang Auth)",
                    "Disable this if you or your friends are playing on a cracked / offline \
                     Minecraft launcher.",
                );
                ui.add_space(10.0);
                toggle_row(
                    ui,
                    !busy,
                    "hub-create-playit",
                    &mut state.create.playit,
                    "Auto-Link Playit.gg Tunnel",
                    "Automatically starts the shared <workspace>\\tools\\playit.exe tunnel so \
                     friends can join over the internet.",
                );
            });
            ui.add_space(12.0);

            let eula = state.create.eula;
            let eula_outer = group_w;
            Frame::new()
                .fill(WELL)
                .stroke(Stroke::new(
                    1.0,
                    if eula {
                        EMERALD.gamma_multiply(0.55)
                    } else {
                        CARD_BORDER
                    },
                ))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width((eula_outer - 24.0 - 2.0).max(120.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add_enabled(
                            !busy,
                            egui::Checkbox::new(
                                &mut state.create.eula,
                                RichText::new("I agree to the Minecraft EULA")
                                    .size(12.5)
                                    .strong(),
                            ),
                        );
                        let link = ui
                            .add(egui::Link::new(
                                RichText::new("aka.ms/MinecraftEULA")
                                    .size(11.5)
                                    .color(TEAL)
                                    .underline(),
                            ))
                            .on_hover_text("Open the Minecraft EULA in your browser");
                        if link.clicked() {
                            actions
                                .push(Action::OpenUrl("https://aka.ms/MinecraftEULA".to_string()));
                        }
                    });
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Required to generate eula=true and boot the server.",
                                )
                                .size(11.0)
                                .color(TEXT_DIM),
                            )
                            .wrap(),
                        );
                    });
                });

            if !state.create.error.is_empty() {
                ui.add_space(8.0);
                ui.colored_label(ui.visuals().error_fg_color, &state.create.error);
            }
            if busy {
                ui.add_space(8.0);
                let (text, fraction) = if let Some(phase) = state.create.phase {
                    match phase {
                        crate::installer::InstallPhase::Downloading => match state.create.progress {
                            Some((done, Some(total))) if total > 0 => (
                                format!(
                                    "Downloading… {} / {}",
                                    bytes_label(done),
                                    bytes_label(total)
                                ),
                                done as f32 / total as f32,
                            ),
                            Some((done, _)) => {
                                (format!("Downloading… {}", bytes_label(done)), 0.0)
                            }
                            None => ("Downloading…".to_string(), 0.0),
                        },
                        crate::installer::InstallPhase::Extracting => {
                            ("Extracting files…".to_string(), 0.0)
                        }
                        crate::installer::InstallPhase::Installing => {
                            ("Running installer…".to_string(), 0.0)
                        }
                        crate::installer::InstallPhase::Ready => ("Ready".to_string(), 1.0),
                    }
                } else {
                    match state.create.progress {
                        Some((done, Some(total))) if total > 0 => (
                            format!(
                                "Downloading build… {} / {}",
                                bytes_label(done),
                                bytes_label(total)
                            ),
                            done as f32 / total as f32,
                        ),
                        Some((done, _)) => {
                            (format!("Downloading build… {}", bytes_label(done)), 0.0)
                        }
                        None => ("Provisioning…".to_string(), 0.0),
                    }
                };
                ui.add(egui::ProgressBar::new(fraction).animate(true).text(text));
                // Keep the pulse animating for the whole job.
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(16));
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_create = !busy && runtime_ready && state.create.eula;
                    let disabled_hint = if !state.create.eula {
                        "Accept the Minecraft EULA to create this server".to_string()
                    } else if busy {
                        "Creating server…".to_string()
                    } else if !state.create.runtimes_scanned {
                        "Checking installed Java…".to_string()
                    } else {
                        format!("Install Java {required} first")
                    };
                    let create = ui
                        .add_enabled(
                            can_create,
                            egui::Button::new(
                                RichText::new("Create & Open Server").size(13.0).strong(),
                            )
                            .fill(if can_create {
                                EMERALD
                            } else {
                                EMERALD.gamma_multiply(0.35)
                            })
                            .corner_radius(CornerRadius::same(10)),
                        )
                        .on_disabled_hover_text(disabled_hint);
                    super::theme::hover_polish(ui, "hub-create-submit", &create, 10);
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
                    super::theme::hover_polish(ui, "hub-create-cancel", &cancel, 8);
                    if cancel.clicked() {
                        close = true;
                    }
                });
            });
        });

    if let Some(engine) = fetch_versions {
        actions.push(Action::FetchVersions(engine));
    }
    if let Some((engine, mc)) = fetch_builds {
        actions.push(Action::FetchBuilds { engine, mc });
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
        state.create.icon_picker_open = false;
        actions.push(Action::Refresh);
    }
}

/// One rounded sub-panel grouping a section of the Create form.
fn create_section(
    ui: &mut egui::Ui,
    width: f32,
    pad: i8,
    title: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    Frame::new()
        .fill(WELL)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(pad))
        .show(ui, |ui| {
            ui.set_width((width - 2.0 * f32::from(pad) - 2.0).max(120.0));
            ui.label(RichText::new(title).size(11.0).strong().color(TEAL));
            ui.add_space(8.0);
            body(ui);
        });
}

/// One labeled cell of the Gameplay & Network grid.
fn gameplay_field(ui: &mut egui::Ui, width: f32, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.label(RichText::new(label).size(11.5).color(TEXT_MUTED));
        ui.add_space(3.0);
        add(ui);
    });
}

/// A tight settings row: title + subtitle stacked on the left with an animated
/// toggle pill right-aligned.
fn toggle_row(
    ui: &mut egui::Ui,
    enabled: bool,
    id_salt: &'static str,
    value: &mut bool,
    title: &str,
    subtitle: &str,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let toggle_w = 110.0;
        let text_w = (ui.available_width() - toggle_w - 12.0).max(120.0);
        ui.vertical(|ui| {
            ui.set_width(text_w);
            ui.label(RichText::new(title).size(12.5).strong().color(if enabled {
                TEXT
            } else {
                TEXT_DIM
            }));
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(subtitle).size(11.0).color(TEXT_DIM)).wrap());
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let response = ui
                .add_enabled_ui(enabled, |ui| {
                    super::theme::toggle_switch(ui, ("hub-create-toggle", id_salt), *value)
                })
                .inner;
            if response.clicked() {
                *value = !*value;
            }
        });
    });
}

/// The card grid, followed by the subtle create/import strip below it.
fn grid(ui: &mut egui::Ui, state: &mut HubState, actions: &mut Vec<Action>) {
    let cards: Vec<Card> = state.filtered().into_iter().cloned().collect();

    if cards.is_empty() {
        empty_state(ui, state, actions);
        return;
    }

    // Every server is a full-width horizontal list row: icon on the left,
    // name/metadata in the middle and actions on the right.
    for (idx, card) in cards.iter().enumerate() {
        if idx > 0 {
            ui.add_space(12.0);
        }
        server_row(ui, card, state, actions);
    }
    ui.add_space(18.0);

    create_import_card(ui, state, actions);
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
                    super::theme::hover_polish(ui, "hub-empty-create", &create, 10);
                    if cap {
                        create.on_hover_text(cap_hint());
                    } else if create.clicked() {
                        actions.push(Action::OpenCreate);
                    }
                    ui.add_space(8.0);
                    let import = ui.add_enabled(
                        !cap,
                        egui::Button::new(
                            RichText::new("Import Existing Folder…")
                                .size(13.0)
                                .color(if cap { TEXT_DIM } else { TEXT }),
                        )
                        .fill(CARD_HOVER)
                        .stroke(Stroke::new(1.0, Color32::from_rgb(47, 61, 82)))
                        .corner_radius(CornerRadius::same(10)),
                    );
                    super::theme::hover_polish(ui, "hub-empty-import", &import, 10);
                    if cap {
                        import.on_hover_text(cap_hint());
                    } else if import.clicked() {
                        actions.push(Action::OpenImport);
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
                    let clear_search = ui.add(
                        egui::Button::new(RichText::new("Clear search").size(13.0))
                            .fill(CARD_HOVER)
                            .corner_radius(CornerRadius::same(10)),
                    );
                    super::theme::hover_polish(ui, "hub-clear-search", &clear_search, 10);
                    if clear_search.clicked() {
                        state.search.clear();
                    }
                }
            });
        });
}

/// Active create/import strip under a populated server list, matching the
/// empty-state call-to-action styling.
fn create_import_card(ui: &mut egui::Ui, state: &HubState, actions: &mut Vec<Action>) {
    let enabled = !state.at_cap();
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new("Add another server")
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let import = ui.add_enabled(
                        enabled,
                        egui::Button::new(
                            RichText::new("Import Existing Folder…")
                                .size(12.0)
                                .strong()
                                .color(if enabled { TEXT } else { TEXT_DIM }),
                        )
                        .fill(if enabled { CARD_HOVER } else { CARD.gamma_multiply(0.6) })
                        .stroke(Stroke::new(
                            1.0,
                            if enabled {
                                Color32::from_rgb(47, 61, 82)
                            } else {
                                CARD_BORDER.gamma_multiply(0.7)
                            },
                        ))
                        .corner_radius(CornerRadius::same(8)),
                    );
                    super::theme::hover_polish(ui, "hub-bottom-import", &import, 8);
                    if enabled && import.clicked() {
                        actions.push(Action::OpenImport);
                    } else if !enabled {
                        import.on_hover_text(cap_hint());
                    }
                    let create = ui.add_enabled(
                        enabled,
                        egui::Button::new(
                            RichText::new("+ Create Server")
                                .size(12.0)
                                .strong()
                                .color(if enabled { CANVAS } else { TEXT_DIM }),
                        )
                        .fill(if enabled {
                            EMERALD
                        } else {
                            EMERALD.gamma_multiply(0.35)
                        })
                        .stroke(Stroke::new(1.0, if enabled { EMERALD } else { CARD_BORDER }))
                        .corner_radius(CornerRadius::same(8)),
                    );
                    super::theme::hover_polish(ui, "hub-bottom-create", &create, 8);
                    if enabled && create.clicked() {
                        actions.push(Action::OpenCreate);
                    } else if !enabled {
                        create.on_hover_text(cap_hint());
                    }
                });
            });
        });
}

/// Legacy tall project card, retained for focused card layout tests.
#[cfg(test)]
fn server_card(ui: &mut egui::Ui, card: &Card, state: &mut HubState, actions: &mut Vec<Action>) {
    let online = card.online();
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), CARD_HEIGHT),
        egui::Sense::hover(),
    );
    let hovered = response.hovered();
    let stroke = Stroke::new(
        1.0,
        if hovered {
            CARD_BORDER_HOVER
        } else {
            CARD_BORDER
        },
    );
    let fill = if hovered { CARD_HOVER } else { CARD };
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

    // Row 1: icon alone; the status pill now sits beside the server name.
    ui.horizontal(|ui| {
        icons::tile(ui, &card.icon, 44.0);
    });

    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(
            egui::Label::new(RichText::new(&card.name).size(17.0).strong().color(TEXT)).truncate(),
        );
        card_status_badge(ui, card);
    });
    let kind_tag = if card.managed() { "Managed" } else { "Linked" };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        super::software_icon::icon(ui, &card.engine, 15.0);
        ui.add(
            egui::Label::new(
                RichText::new(format!("{} · {kind_tag}", card.version_line()))
                    .size(12.5)
                    .color(TEXT_MUTED),
            )
            .truncate(),
        );
    });

    ui.add_space(12.0);
    tunnel_line(ui, card, state);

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

    // Inline quick controls in the open space above the footer.
    let controls_h = CARD_CONTROL_HEIGHT;
    let controls_rect = egui::Rect::from_min_max(
        egui::pos2(rect.min.x + 20.0, rect.max.y - 52.0 - 10.0 - controls_h),
        egui::pos2(rect.max.x - 20.0, rect.max.y - 52.0 - 10.0),
    );
    let mut controls_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(controls_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    card_power_controls(&mut controls_ui, card, state, actions);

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
    super::theme::hover_polish(ui, ("hub-open-dashboard", &card.slug), &open, 10);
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
    super::theme::hover_polish(ui, ("hub-card-menu", &card.slug), &menu, 10);
    card_menu(ui, &menu, card, state, actions);
}

/// Tunnel address line with its one-click Copy button, or the plain network
/// line when the server publishes no tunnel.
fn tunnel_line(ui: &mut egui::Ui, card: &Card, state: &mut HubState) {
    let network = card.network_line();
    if let Some(addr) = network.strip_prefix("Tunnel: ") {
        let addr = addr.to_string();
        let full = format!("Tunnel: {addr}");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let now = std::time::Instant::now();
            let copied = state
                .tunnel_copied
                .as_ref()
                .is_some_and(|(slug, until)| slug == &card.slug && now < *until);
            let copy_w = if copied { 68.0 } else { 48.0 };
            let max_label_w = (ui.available_width() - copy_w - 8.0).max(0.0);
            if max_label_w >= 12.0 {
                let full_w =
                    super::sidebar::text_width(ui, &full, egui::FontId::proportional(12.0));
                let label_w = (full_w + 1.0).min(max_label_w);
                let truncated = full_w > max_label_w;
                let label = ui.add_sized(
                    [label_w, 18.0],
                    egui::Label::new(RichText::new(full.clone()).size(12.0).color(EMERALD))
                        .truncate(),
                );
                if truncated {
                    label.on_hover_text(full);
                }
            }
            if copied {
                ui.add_enabled(
                    false,
                    egui::Button::new(
                        RichText::new("✓ Copied")
                            .size(11.0)
                            .strong()
                            .color(Color32::from_rgb(110, 231, 183)),
                    )
                    .fill(Color32::from_rgb(6, 46, 34))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(16, 110, 78)))
                    .corner_radius(CornerRadius::same(8)),
                );
                if let Some((_, until)) = &state.tunnel_copied {
                    ui.ctx().request_repaint_after(*until - now);
                }
            } else {
                let copy = ui.add(
                    egui::Button::new(RichText::new("Copy").size(11.0).color(TEXT_MUTED))
                        .fill(CARD_HOVER)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(CornerRadius::same(8)),
                );
                super::theme::hover_polish(ui, ("card-tunnel-copy", &card.slug), &copy, 8);
                if copy.clicked() {
                    ui.ctx().copy_text(addr.clone());
                    state.tunnel_copied = Some((card.slug.clone(), now + TUNNEL_COPY_FEEDBACK));
                }
            }
        });
    } else {
        ui.add(egui::Label::new(RichText::new(network).size(12.0).color(TEXT_MUTED)).truncate());
    }
}

/// Full-width horizontal server card for a single-server workspace: icon and
/// name/metadata/tunnel on the left, status pill + Open + `•••`
/// on the right, matching the Java Runtimes and Published Server Tunnels rows.
fn server_row(ui: &mut egui::Ui, card: &Card, state: &mut HubState, actions: &mut Vec<Action>) {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), SERVER_ROW_HEIGHT),
        egui::Sense::hover(),
    );
    let hovered = response.hovered();
    let stroke = Stroke::new(
        1.0,
        if hovered {
            CARD_BORDER_HOVER
        } else {
            CARD_BORDER
        },
    );
    let fill = if hovered { CARD_HOVER } else { CARD };
    ui.painter().rect_filled(rect, CornerRadius::same(14), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(14),
        stroke,
        egui::StrokeKind::Inside,
    );

    let narrow = rect.width() < 420.0;
    let pad_x = if narrow { 12.0 } else { 20.0 };
    let icon_gap = if narrow { 8.0 } else { 12.0 };
    let content = egui::Rect::from_min_max(
        rect.min + egui::vec2(pad_x, 14.0),
        rect.max - egui::vec2(pad_x, 14.0),
    );
    let mut body = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(content)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );

    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(content.left(), content.center().y - 22.0),
        egui::vec2(44.0, 44.0),
    );
    let mut icon_ui = body.new_child(
        egui::UiBuilder::new()
            .max_rect(icon_rect)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    icons::tile(&mut icon_ui, &card.icon, 44.0);

    let info_left = icon_rect.right() + icon_gap;
    let info_full_w = (content.right() - info_left).max(0.0);
    let controls_full_w = card_controls_width(&body, card);
    let right_full = ROW_MENU_WIDTH
        + ROW_ACTION_GAP
        + ROW_OPEN_WIDTH
        + ROW_ACTION_GAP
        + controls_full_w;
    let collapse_power = info_full_w - ROW_INFO_GAP - right_full < ROW_INFO_COMFORT;
    let collapse_t = super::theme::anim_bool(
        &body,
        ("hub-row-power-collapse", &card.slug),
        collapse_power,
        CARD_RESPONSIVE_ANIM,
    );
    let power_w = lerp_f32(controls_full_w, ROW_POWER_ICON_WIDTH, collapse_t);
    let right_w = ROW_MENU_WIDTH + ROW_ACTION_GAP + ROW_OPEN_WIDTH + ROW_ACTION_GAP + power_w;

    // Reserve the right-side action cluster first; the info column only gets
    // the width that remains to its left.
    let actions_left = content.right() - right_w;
    let info_rect = egui::Rect::from_min_max(
        egui::pos2(info_left, content.top()),
        egui::pos2(
            (actions_left - ROW_INFO_GAP).max(info_left),
            content.bottom(),
        ),
    );
    let info_w = info_rect.width();
    let mut info_ui = body.new_child(
        egui::UiBuilder::new()
            .max_rect(info_rect)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    info_ui.set_max_width(info_w);
    info_ui.spacing_mut().item_spacing.y = 2.0;
    {
        let ui = &mut info_ui;
        let row_gap = 6.0;
        let show_badge = info_w >= ROW_BADGE_MIN_INFO;
        let badge_w = if show_badge {
            card_status_badge_width(ui, card)
        } else {
            0.0
        };
        let name_w = (info_w
            - 16.0
            - row_gap
            - if show_badge {
                row_gap + badge_w
            } else {
                0.0
            })
        .max(0.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = row_gap;
            super::software_icon::tile(ui, &card.engine, 16.0);
            if name_w >= 12.0 {
                ui.scope(|ui| {
                    ui.set_max_width(name_w);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&card.name).size(17.0).strong().color(TEXT),
                        )
                        .truncate(),
                    );
                });
            }
            if show_badge {
                card_status_badge(ui, card);
            }
        });
        let kind_tag = if card.managed() { "Managed" } else { "Linked" };
        ui.add(
            egui::Label::new(
                RichText::new(format!("{} · {kind_tag}", card.version_line()))
                    .size(12.5)
                    .color(TEXT_MUTED),
            )
            .truncate(),
        );
        let last = relative_time(card.last_active);
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "Port: {} • Directory: {} • Last Active: {last}",
                    card.port, card.directory
                ))
                .size(11.5)
                .color(TEXT_DIM),
            )
            .truncate(),
        );
        if card.online() && card.playit && !card.tunnel.is_empty() {
            tunnel_line(ui, card, state);
        }
    }

    let actions_rect = egui::Rect::from_min_max(
        egui::pos2(actions_left, content.top()),
        egui::pos2(content.right(), content.bottom()),
    );
    let mut actions_ui = body.new_child(
        egui::UiBuilder::new()
            .max_rect(actions_rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let ui = &mut actions_ui;
    ui.spacing_mut().item_spacing.x = ROW_ACTION_GAP;
    let menu = ui
        .add_sized(
            [ROW_MENU_WIDTH, ROW_ACTION_HEIGHT],
            egui::Button::new(RichText::new("•••").size(13.0).color(TEXT_MUTED))
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, Color32::from_rgb(43, 55, 73)))
                .corner_radius(CornerRadius::same(10)),
        )
        .on_hover_text("Server actions");
    super::theme::hover_polish(ui, ("hub-row-card-menu", &card.slug), &menu, 10);
    if menu.clicked() {
        state.power_menu = None;
    }
    card_menu(ui, &menu, card, state, actions);

    let open = server_row_open_button(ui, card);
    if open.clicked() {
        actions.push(Action::Open(card.slug.clone()));
    }

    let power_result = server_row_power_controls(
        ui,
        card,
        state,
        actions,
        collapse_t,
        collapse_power,
        power_w,
    );
    if collapse_power {
        if let Some(button) = power_result {
            card_power_menu(ui, &button, card, state, actions);
        }
    } else if state.power_menu.as_deref() == Some(card.slug.as_str()) {
        state.power_menu = None;
    }
}

/// Height of the inline quick-control strip on legacy server cards.
#[cfg(test)]
const CARD_CONTROL_HEIGHT: f32 = 30.0;

/// Responsive collapse/expand transition on the server row and tunnel rows.
const CARD_RESPONSIVE_ANIM: f32 = 0.20;

/// Width reserved by a card's inline quick controls.
fn card_controls_width(ui: &egui::Ui, card: &Card) -> f32 {
    if card.state == ServerState::Offline {
        row_start_width(ui)
    } else {
        3.0 * ROW_POWER_ICON_WIDTH + 2.0 * ROW_POWER_GAP
    }
}

/// Width of the compact Start button: icon + gap + label + reduced padding.
fn row_start_width(ui: &egui::Ui) -> f32 {
    let text_w = super::sidebar::text_width(ui, "Start", egui::FontId::proportional(12.5));
    (ROW_START_ICON + ROW_START_ICON_GAP + text_w + 2.0 * ROW_START_PAD_X).max(ROW_START_MIN_WIDTH)
}

#[cfg(test)]
fn card_icon_button(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    icon: icons::PowerIcon,
    tooltip: &str,
    enabled: bool,
    danger: bool,
) -> bool {
    let mut clicked = false;
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(34.0, CARD_CONTROL_HEIGHT), egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tooltip));
        let red = Color32::from_rgb(248, 113, 113);
        let (fill, stroke, fg) = if danger {
            (red.gamma_multiply(0.12), red.gamma_multiply(0.35), red)
        } else {
            (CARD_HOVER, Color32::from_rgb(43, 55, 73), TEXT)
        };
        let (fill, stroke, fg) = if enabled {
            (fill, stroke, fg)
        } else {
            (
                fill.gamma_multiply(0.55),
                stroke.gamma_multiply(0.45),
                fg.gamma_multiply(0.45),
            )
        };
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(8), fill);
        painter.rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.0, stroke),
            egui::StrokeKind::Inside,
        );
        let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0));
        icons::power(&painter, icon_rect, icon, fg);
        super::theme::hover_polish(ui, ("hub-card-power", &id), &response, 8);
        clicked = response.on_hover_text(tooltip).clicked();
    });
    clicked
}

#[cfg(test)]
fn card_start_button(
    ui: &mut egui::Ui,
    slug: &str,
    enabled: bool,
    blocked_hint: Option<&str>,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(108.0, CARD_CONTROL_HEIGHT),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, "Start"));
    let (fill, fg) = if enabled {
        (EMERALD, CANVAS)
    } else {
        (EMERALD.gamma_multiply(0.4), CANVAS.gamma_multiply(0.5))
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, fill),
        egui::StrokeKind::Inside,
    );
    let icon_size = 13.0;
    let gap = 5.0;
    let galley =
        painter.layout_no_wrap("Start".to_string(), egui::FontId::proportional(12.5), fg);
    let content_w = icon_size + gap + galley.size().x;
    let x0 = rect.center().x - content_w * 0.5;
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(x0 + icon_size * 0.5, rect.center().y),
        egui::vec2(icon_size, icon_size),
    );
    icons::power(&painter, icon_rect, icons::PowerIcon::Start, fg);
    painter.galley(
        egui::pos2(
            x0 + icon_size + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );
    super::theme::hover_polish(ui, ("hub-card-start", slug), &response, 8);
    if enabled {
        response.clicked()
    } else {
        if let Some(hint) = blocked_hint {
            response.on_hover_text(hint);
        }
        false
    }
}

/// Quick server controls on a card: labelled Start when offline, otherwise
/// compact icon buttons for Restart, Pause/Resume and Stop.
#[cfg(test)]
fn card_power_controls(
    ui: &mut egui::Ui,
    card: &Card,
    state: &HubState,
    actions: &mut Vec<Action>,
) {
    let controls = controls_for(card.state);
    if card.state == ServerState::Offline {
        let blocked = state.start_blocked(card);
        let enabled = controls.start && !blocked;
        let blocked_hint = blocked.then(cap_hint);
        if card_start_button(ui, &card.slug, enabled, blocked_hint) {
            actions.push(Action::Start(card.slug.clone()));
        }
        return;
    }
    if card_icon_button(
        ui,
        (&card.slug, "restart"),
        icons::PowerIcon::Restart,
        "Restart server",
        controls.restart,
        false,
    ) {
        actions.push(Action::Restart(card.slug.clone()));
    }
    if card.state == ServerState::Paused {
        if card_icon_button(
            ui,
            (&card.slug, "resume"),
            icons::PowerIcon::Resume,
            "Resume server",
            controls.resume,
            false,
        ) {
            actions.push(Action::Resume(card.slug.clone()));
        }
    } else if card_icon_button(
        ui,
        (&card.slug, "pause"),
        icons::PowerIcon::Pause,
        "Pause server",
        controls.pause,
        false,
    ) {
        actions.push(Action::Pause(card.slug.clone()));
    }
    if card_icon_button(
        ui,
        (&card.slug, "stop"),
        icons::PowerIcon::Stop,
        "Stop server",
        controls.stop,
        true,
    ) {
        actions.push(Action::Stop(card.slug.clone()));
    }
}

/// Compact rounded `Open` button for the single server row.
fn server_row_open_button(ui: &mut egui::Ui, card: &Card) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ROW_OPEN_WIDTH, ROW_ACTION_HEIGHT),
        egui::Sense::hover(),
    );
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("hub-row-open-dashboard", &card.slug)),
        egui::Sense::click(),
    );
    let online = card.online();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Open"));
    let fill = if online {
        EMERALD.gamma_multiply(0.14)
    } else {
        CARD_HOVER
    };
    let stroke = Stroke::new(
        1.0,
        if online {
            EMERALD.gamma_multiply(0.5)
        } else {
            Color32::from_rgb(43, 55, 73)
        },
    );
    let fg = if online {
        Color32::from_rgb(167, 243, 208)
    } else {
        TEXT
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(10), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "Open",
        egui::FontId::proportional(13.0),
        fg,
    );
    super::theme::hover_polish(ui, ("hub-row-open-dashboard", &card.slug), &response, 10);
    response.on_hover_text("Open server dashboard")
}

fn paint_row_power_icon_button(
    painter: &egui::Painter,
    rect: egui::Rect,
    icon: icons::PowerIcon,
    enabled: bool,
    danger: bool,
    opacity: f32,
) {
    let red = Color32::from_rgb(248, 113, 113);
    let (fill, stroke, fg) = if danger {
        (red.gamma_multiply(0.12), red.gamma_multiply(0.35), red)
    } else {
        (CARD_HOVER, Color32::from_rgb(43, 55, 73), TEXT)
    };
    let (fill, stroke, fg) = if enabled {
        (fill, stroke, fg)
    } else {
        (
            fill.gamma_multiply(0.55),
            stroke.gamma_multiply(0.45),
            fg.gamma_multiply(0.45),
        )
    };
    let corner = CornerRadius::same(8);
    painter.rect_filled(rect, corner, fill.gamma_multiply(opacity));
    painter.rect_stroke(
        rect,
        corner,
        Stroke::new(1.0, stroke.gamma_multiply(opacity)),
        egui::StrokeKind::Inside,
    );
    let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0));
    icons::power(painter, icon_rect, icon, fg.gamma_multiply(opacity));
}

fn paint_row_power_menu_button(
    painter: &egui::Painter,
    rect: egui::Rect,
    open: bool,
    opacity: f32,
) {
    let fill = if open {
        CARD.gamma_multiply(1.4)
    } else {
        CARD_HOVER
    };
    let stroke = if open {
        EMERALD.gamma_multiply(0.55)
    } else {
        Color32::from_rgb(43, 55, 73)
    };
    let fg = if open { EMERALD } else { TEXT };
    let fill = fill.gamma_multiply(opacity);
    let stroke = stroke.gamma_multiply(opacity);
    let fg = fg.gamma_multiply(opacity);
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    let c = rect.center();
    for (dy, knob_dx) in [(-4.0, -2.2), (0.0, 2.4), (4.0, -0.8)] {
        let y = c.y + dy;
        painter.line_segment(
            [egui::pos2(c.x - 5.5, y), egui::pos2(c.x + 5.5, y)],
            Stroke::new(1.3, fg),
        );
        painter.circle_filled(egui::pos2(c.x + knob_dx, y), 2.1, fill);
        painter.circle_stroke(egui::pos2(c.x + knob_dx, y), 2.1, Stroke::new(1.3, fg));
    }
}

/// Responsive power controls for the single server row: the three quick
/// buttons slide/fade into the collapsed controls icon (and back), with an
/// animated Start button for offline servers. Returns the collapsed menu
/// button response while the collapsed controls are active.
fn server_row_power_controls(
    ui: &mut egui::Ui,
    card: &Card,
    state: &mut HubState,
    actions: &mut Vec<Action>,
    collapse_t: f32,
    collapse_target: bool,
    slot_w: f32,
) -> Option<egui::Response> {
    let (slot, _) = ui.allocate_exact_size(
        egui::vec2(slot_w, ROW_ACTION_HEIGHT),
        egui::Sense::hover(),
    );
    let controls = controls_for(card.state);
    let painter = ui.painter_at(slot);

    if card.state == ServerState::Offline {
        let blocked = state.start_blocked(card);
        let enabled = controls.start && !blocked;
        let response = ui.interact(
            slot,
            ui.make_persistent_id(("hub-row-start", &card.slug)),
            if enabled {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, "Start"));
        let (fill, fg) = if enabled {
            (EMERALD, CANVAS)
        } else {
            (EMERALD.gamma_multiply(0.4), CANVAS.gamma_multiply(0.5))
        };
        painter.rect_filled(slot, CornerRadius::same(8), fill);
        painter.rect_stroke(
            slot,
            CornerRadius::same(8),
            Stroke::new(1.0, fill),
            egui::StrokeKind::Inside,
        );
        if collapse_t < 0.999 {
            let fg = fg.gamma_multiply(1.0 - collapse_t);
            let icon_size = ROW_START_ICON;
            let gap = ROW_START_ICON_GAP;
            let galley =
                painter.layout_no_wrap("Start".to_string(), egui::FontId::proportional(12.5), fg);
            let content_w = icon_size + gap + galley.size().x;
            let x0 = slot.center().x - content_w * 0.5;
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(x0 + icon_size * 0.5, slot.center().y),
                egui::vec2(icon_size, icon_size),
            );
            icons::power(&painter, icon_rect, icons::PowerIcon::Start, fg);
            painter.galley(
                egui::pos2(
                    x0 + icon_size + gap,
                    slot.center().y - galley.size().y * 0.5,
                ),
                galley,
                fg,
            );
        }
        if collapse_t > 0.001 {
            let fg = fg.gamma_multiply(collapse_t);
            let icon_rect = egui::Rect::from_center_size(slot.center(), egui::vec2(14.0, 14.0));
            icons::power(&painter, icon_rect, icons::PowerIcon::Start, fg);
        }
        super::theme::hover_polish(ui, ("hub-row-start", &card.slug), &response, 8);
        let response = if collapse_t > 0.5 {
            response.on_hover_text(if blocked { cap_hint() } else { "Start server" })
        } else {
            response
        };
        if enabled && response.clicked() {
            actions.push(Action::Start(card.slug.clone()));
        }
        return None;
    }

    let slide = 1.0 - collapse_t;
    if collapse_t < 0.999 {
        let alpha = 1.0 - collapse_t;
        let paused = card.state == ServerState::Paused;
        let items = [
            (
                "restart",
                icons::PowerIcon::Restart,
                "Restart server",
                controls.restart,
                false,
            ),
            (
                if paused { "resume" } else { "pause" },
                if paused {
                    icons::PowerIcon::Resume
                } else {
                    icons::PowerIcon::Pause
                },
                if paused {
                    "Resume server"
                } else {
                    "Pause server"
                },
                if paused {
                    controls.resume
                } else {
                    controls.pause
                },
                false,
            ),
            (
                "stop",
                icons::PowerIcon::Stop,
                "Stop server",
                controls.stop,
                true,
            ),
        ];
        for (i, (kind, icon, tooltip, enabled, danger)) in items.into_iter().enumerate() {
            let x = slot.left() + i as f32 * (ROW_POWER_ICON_WIDTH + ROW_POWER_GAP) * slide;
            let rect = egui::Rect::from_min_size(
                egui::pos2(x, slot.top()),
                egui::vec2(ROW_POWER_ICON_WIDTH, ROW_ACTION_HEIGHT),
            );
            let response = if !collapse_target {
                let response = ui.interact(
                    rect,
                    ui.make_persistent_id(("hub-row-power", &card.slug, kind)),
                    if enabled {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    },
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, enabled, tooltip)
                });
                Some(response.on_hover_text(tooltip))
            } else {
                None
            };
            paint_row_power_icon_button(&painter, rect, icon, enabled, danger, alpha);
            if let Some(response) = response {
                super::theme::hover_polish(ui, ("hub-row-power", &card.slug, kind), &response, 8);
                if enabled && response.clicked() {
                    match kind {
                        "restart" => actions.push(Action::Restart(card.slug.clone())),
                        "resume" => actions.push(Action::Resume(card.slug.clone())),
                        "pause" => actions.push(Action::Pause(card.slug.clone())),
                        "stop" => actions.push(Action::Stop(card.slug.clone())),
                        _ => {}
                    }
                }
            }
        }
    }

    let collapsed_rect = egui::Rect::from_min_size(
        egui::pos2(slot.right() - ROW_POWER_ICON_WIDTH, slot.top()),
        egui::vec2(ROW_POWER_ICON_WIDTH, ROW_ACTION_HEIGHT),
    );
    let mut menu_response = None;
    if collapse_t > 0.001 {
        if collapse_target {
            let response = ui.interact(
                collapsed_rect,
                ui.make_persistent_id(("hub-row-power-menu-btn", &card.slug)),
                egui::Sense::click(),
            );
            if response.clicked() || response.secondary_clicked() {
                let was_open = state.power_menu.as_deref() == Some(card.slug.as_str());
                state.power_menu = if was_open {
                    None
                } else {
                    Some(card.slug.clone())
                };
                state.card_menu = None;
            }
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, "Power controls")
            });
            let open = state.power_menu.as_deref() == Some(card.slug.as_str());
            paint_row_power_menu_button(&painter, collapsed_rect, open, collapse_t);
            super::theme::hover_polish(ui, ("hub-row-power-menu", &card.slug), &response, 8);
            menu_response = Some(response.on_hover_text("Power controls"));
        } else {
            let open = state.power_menu.as_deref() == Some(card.slug.as_str());
            paint_row_power_menu_button(&painter, collapsed_rect, open, collapse_t);
        }
    }
    menu_response
}

/// Compact popup opened from the collapsed power-controls button, listing
/// Restart, Pause/Resume and Stop with the same state-aware enabled rules as
/// the inline quick controls.
fn card_power_menu(
    ui: &mut egui::Ui,
    button: &egui::Response,
    card: &Card,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    let open = state.power_menu.as_deref() == Some(card.slug.as_str());
    let t = super::theme::anim_bool(
        ui,
        ("power-menu-anim", &card.slug),
        open,
        super::theme::ANIM_POPUP,
    );
    if t <= 0.0 && !open {
        return;
    }

    let slug = card.slug.clone();
    let controls = controls_for(card.state);
    let pause_is_resume = card.state == ServerState::Paused;
    let mut done: Option<&'static str> = None;
    let anchor = egui::pos2(button.rect.right(), button.rect.bottom() + 6.0);
    let shown_rect = super::theme::animated_popup(
        ui.ctx(),
        ("power-menu", slug.clone()),
        t,
        anchor,
        egui::Align2::RIGHT_TOP,
        open,
        0.94,
        egui::vec2(0.0, -4.0),
        |ui| {
            Frame::new()
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, Color32::from_rgb(49, 64, 86)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(POWER_MENU_MARGIN_X, POWER_MENU_MARGIN_Y))
                .show(ui, |ui| {
                    ui.set_width(POWER_MENU_WIDTH - 2.0 * f32::from(POWER_MENU_MARGIN_X) - 2.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    power_menu_item(
                        ui,
                        "Restart",
                        icons::PowerIcon::Restart,
                        controls.restart,
                        false,
                        &mut done,
                    );
                    if pause_is_resume {
                        power_menu_item(
                            ui,
                            "Resume",
                            icons::PowerIcon::Resume,
                            controls.resume,
                            false,
                            &mut done,
                        );
                    } else {
                        power_menu_item(
                            ui,
                            "Pause",
                            icons::PowerIcon::Pause,
                            controls.pause,
                            false,
                            &mut done,
                        );
                    }
                    power_menu_item(
                        ui,
                        "Stop",
                        icons::PowerIcon::Stop,
                        controls.stop,
                        true,
                        &mut done,
                    );
                });
        },
    );

    match done {
        Some("Restart") => actions.push(Action::Restart(slug.clone())),
        Some("Pause") => actions.push(Action::Pause(slug.clone())),
        Some("Resume") => actions.push(Action::Resume(slug.clone())),
        Some("Stop") => actions.push(Action::Stop(slug.clone())),
        _ => {}
    }
    if done.is_some() {
        state.power_menu = None;
        return;
    }

    if open {
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let inside = pointer.is_some_and(|p| button.rect.contains(p) || shown_rect.contains(p));
        let clicked_outside = ui.input(|i| i.pointer.any_click()) && !inside;
        if clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.power_menu = None;
        }
    }
}

fn power_menu_item(
    ui: &mut egui::Ui,
    label: &'static str,
    icon: icons::PowerIcon,
    enabled: bool,
    danger: bool,
    out: &mut Option<&'static str>,
) {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), CARD_MENU_ROW_HEIGHT),
        sense,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let mut color = if danger {
        Color32::from_rgb(248, 113, 113)
    } else {
        TEXT
    };
    if !enabled {
        color = color.gamma_multiply(0.4);
    }
    if enabled && response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), CARD.gamma_multiply(1.4));
    }
    let icon_rect = egui::Rect::from_center_size(
        rect.left_center() + egui::vec2(15.0, 0.0),
        egui::vec2(12.0, 12.0),
    );
    icons::power(ui.painter(), icon_rect, icon, color);
    ui.painter().text(
        rect.left_center() + egui::vec2(28.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.5),
        color,
    );
    if enabled && response.clicked() {
        *out = Some(label);
    }
}

/// Status pill shown beside a server's name: live dot + state when online,
/// muted `○ OFFLINE` when not.
fn card_status_badge(ui: &mut egui::Ui, card: &Card) {
    let online = card.online();
    if online {
        tunnel_status_badge(
            ui,
            card.state.as_str(),
            EMERALD,
            EMERALD.gamma_multiply(0.12),
            EMERALD.gamma_multiply(0.35),
            matches!(card.state, ServerState::Starting | ServerState::Online),
        );
    } else {
        tunnel_status_badge(
            ui,
            "○ OFFLINE",
            TEXT_MUTED,
            CARD_HOVER,
            Color32::from_rgb(43, 55, 73),
            false,
        );
    }
}

/// Width the status pill painted beside a server name will occupy.
fn card_status_badge_width(ui: &egui::Ui, card: &Card) -> f32 {
    let (text, dot_w) = if card.online() {
        (
            card.state.as_str(),
            if matches!(card.state, ServerState::Starting | ServerState::Online) {
                12.0
            } else {
                0.0
            },
        )
    } else {
        ("○ OFFLINE", 0.0)
    };
    super::sidebar::text_width(ui, text, egui::FontId::proportional(10.5)) + dot_w + 20.0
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
    let was_open = state.card_menu.as_deref() == Some(card.slug.as_str());
    let mut open = was_open;
    if button.clicked() || button.secondary_clicked() {
        state.card_menu = if was_open {
            None
        } else {
            Some(card.slug.clone())
        };
        open = !was_open;
        if open {
            state.power_menu = None;
        }
    }
    let t = super::theme::anim_bool(
        ui,
        ("card-menu-anim", &card.slug),
        open,
        super::theme::ANIM_POPUP,
    );
    if t <= 0.0 && !open {
        return;
    }

    let slug = card.slug.clone();
    let mut done: Option<&'static str> = None;
    let anchor = egui::pos2(button.rect.right(), button.rect.bottom() + 6.0);
    let shown_rect = super::theme::animated_popup(
        ui.ctx(),
        ("card-menu", slug.clone()),
        t,
        anchor,
        egui::Align2::RIGHT_TOP,
        open,
        0.94,
        egui::vec2(0.0, -4.0),
        |ui| {
            Frame::new()
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, Color32::from_rgb(49, 64, 86)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(CARD_MENU_MARGIN_X, CARD_MENU_MARGIN_Y))
                .show(ui, |ui| {
                    // The frame's 1px stroke expands its outer rect by 1px per
                    // side; keep the outer menu exactly CARD_MENU_WIDTH wide.
                    ui.set_width(CARD_MENU_WIDTH - 2.0 * f32::from(CARD_MENU_MARGIN_X) - 2.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    menu_item(ui, "Open Server Folder", false, &mut done);
                    menu_item(ui, "Copy Folder Path", false, &mut done);
                    menu_divider(ui);
                    menu_item(ui, "Unlink Server", false, &mut done);
                    menu_item(ui, "Delete Server…", true, &mut done);
                });
        },
    );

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
    if open {
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let inside = pointer.is_some_and(|p| button.rect.contains(p) || shown_rect.contains(p));
        let clicked_outside = ui.input(|i| i.pointer.any_click()) && !inside;
        if clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.card_menu = None;
        }
    }
}

fn menu_divider(ui: &mut egui::Ui) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 5.0), egui::Sense::hover());
    let y = rect.center().y;
    ui.painter().line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        Stroke::new(1.0, Color32::from_rgb(43, 55, 73)),
    );
}

fn menu_item(ui: &mut egui::Ui, label: &'static str, danger: bool, out: &mut Option<&'static str>) {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), CARD_MENU_ROW_HEIGHT),
        egui::Sense::click(),
    );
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

/// Standard hub Refresh/Scan toolbar button: refresh glyph, hub card surface,
/// hairline border, radius 10, pointer cursor and hover polish.
fn hub_refresh_button(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(format!("⟳ {label}")).size(12.5).color(TEXT))
            .fill(CARD)
            .stroke(Stroke::new(1.0, CARD_BORDER))
            .corner_radius(CornerRadius::same(10))
            .min_size(egui::vec2(0.0, 34.0)),
    );
    let response = if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    super::theme::hover_polish(ui, id, &response, 10);
    response
}

/// Consistent hub empty-state card: accent glyph, strong title, muted
/// subtitle, centered in a 14px card with shared CARD_PAD padding.
fn hub_empty_state(
    ui: &mut egui::Ui,
    width: f32,
    icon: icons::NavIcon,
    title: &str,
    subtitle: &str,
) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(CARD_PAD))
        .show(ui, |ui| {
            ui.set_width(card_inner_width(width));
            ui.set_min_height(160.0);
            ui.vertical_centered(|ui| {
                ui.add_space(28.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                icons::nav(ui.painter(), rect, icon, TEAL);
                ui.add_space(10.0);
                ui.label(RichText::new(title).size(14.0).strong().color(TEXT));
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(RichText::new(subtitle).size(12.0).color(TEXT_MUTED)).wrap(),
                );
            });
        });
}

/// Width left inside a card after its padding and 1px hairline.
fn card_inner_width(width: f32) -> f32 {
    (width - 2.0 * f32::from(CARD_PAD) - 2.0).max(120.0)
}

/// Lay a pane out across the full width of the scrollable area, matching the
/// Server Dashboard's edge-to-edge cards and padding. The scroll area decides
/// the usable width (reserving a solid scroll bar gutter only when shown).
fn pane_column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(add);
}

/// A titled pane section card (the Migration pane's numbered steps, the
/// Settings pane's blocks). `width` is the shared outer column width, so
/// every card in every pane ends on the same right-hand edge.
fn section(ui: &mut egui::Ui, width: f32, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(CARD_PAD))
        .show(ui, |ui| {
            ui.set_width(card_inner_width(width));
            ui.label(RichText::new(title).size(13.0).strong().color(TEXT));
            ui.add_space(10.0);
            body(ui);
        });
    ui.add_space(CARD_GAP);
}

/// Active drag-over state for step 1: the picker card becomes a dashed,
/// accent-tinted drop target with a folder glyph and a centered call to
/// action (amber when the workspace cap gates the import). `tint` fades
/// the highlight in as the drag settles over the window (0..1).
fn drop_zone_section(ui: &mut egui::Ui, width: f32, capped: bool, tint: f32) {
    let accent = if capped { AMBER } else { TEAL };
    let response = Frame::new()
        .fill(CARD.lerp_to_gamma(accent, 0.13 * tint))
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(CARD_PAD))
        .show(ui, |ui| {
            ui.set_width(card_inner_width(width));
            ui.label(
                RichText::new("1. Select or Test an Existing Server Folder")
                    .size(13.0)
                    .strong()
                    .color(accent),
            );
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                icons::nav(
                    ui.painter(),
                    icon_rect,
                    icons::NavIcon::ImportFolder,
                    accent,
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Drop server folder here")
                        .size(18.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(4.0);
                let hint = if capped {
                    "Workspace limit reached — release to test-scan, then unlink or remove the current server to import"
                } else {
                    "Release to scan this folder"
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(hint).size(12.5).color(if capped {
                            Color32::from_rgb(253, 230, 138)
                        } else {
                            TEXT_MUTED
                        }),
                    )
                    .wrap()
                    .halign(egui::Align::Center),
                );
            });
            ui.add_space(8.0);
        })
        .response;

    dashed_border(
        ui.painter(),
        response.rect.shrink(1.0),
        14.0,
        accent.gamma_multiply(0.35 + 0.65 * tint),
        8.0,
        5.0,
    );
    ui.add_space(CARD_GAP);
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

/// Apply a dropped item to the Migration Assistant. A directory scans
/// immediately (even at the cap, so the folder can still be test-scanned;
/// committing the import stays gated by the cap); anything else becomes an
/// inline warning instead of a silent no-op.
fn accept_drop(
    path: Option<PathBuf>,
    migration: &mut MigrationPanel,
    busy: bool,
) -> Option<Action> {
    if busy {
        return None;
    }
    match path {
        Some(path) if path.is_dir() => {
            migration.path = path.to_string_lossy().into_owned();
            migration.scan = None;
            migration.scanning = true;
            migration.error.clear();
            Some(Action::ScanFolder(migration.path.trim().to_string()))
        }
        _ => {
            migration.scan = None;
            migration.scanning = false;
            migration.error = "Please drop a server folder, not an individual file".to_string();
            None
        }
    }
}

/// Step 1 of Migration Assistant: a spacious dashed drop hero with a centered
/// Browse Folder action, plus a collapsible inline manual path + Scan Folder
/// row for people who already know the folder path.
fn migration_picker_section(
    ui: &mut egui::Ui,
    width: f32,
    migration: &mut MigrationPanel,
    capped: bool,
    busy: bool,
    actions: &mut Vec<Action>,
) {
    let input_on = !busy && !capped;
    let cap_why = cap_hint();
    let accent = if capped { AMBER } else { TEAL };

    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(CARD_PAD))
        .show(ui, |ui| {
            ui.set_width(card_inner_width(width));
            ui.label(
                RichText::new("1. Select or Test an Existing Server Folder")
                    .size(13.0)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(10.0);

            let hero = Frame::new()
                .fill(WELL)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        let (icon_rect, _) =
                            ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                        icons::nav(
                            ui.painter(),
                            icon_rect,
                            icons::NavIcon::ImportFolder,
                            accent,
                        );
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Drag & drop an existing Minecraft server folder here",
                                )
                                .size(14.5)
                                .strong()
                                .color(TEXT),
                            )
                            .wrap()
                            .halign(egui::Align::Center),
                        );
                        ui.add_space(3.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "We'll scan it for worlds, plugins, Java and server.properties.",
                                )
                                .size(11.5)
                                .color(TEXT_MUTED),
                            )
                            .wrap()
                            .halign(egui::Align::Center),
                        );
                        ui.add_space(12.0);
                        let browse = ui
                            .add_enabled(
                                input_on,
                                egui::Button::new(
                                    RichText::new("Browse Folder…")
                                        .size(13.0)
                                        .strong()
                                        .color(if input_on { TEXT } else { TEXT_DIM }),
                                )
                                .fill(if input_on { TEAL } else { CARD_HOVER })
                                .stroke(if input_on {
                                    Stroke::NONE
                                } else {
                                    Stroke::new(1.0, CARD_BORDER)
                                })
                                .corner_radius(CornerRadius::same(10)),
                            )
                            .on_hover_text(if capped {
                                cap_why
                            } else {
                                "Pick a server folder to scan"
                            });
                        super::theme::hover_polish(ui, "hub-browse-folder", &browse, 10);
                        if browse.clicked() {
                            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                migration.path = folder.to_string_lossy().into_owned();
                                migration.scan = None;
                                migration.error.clear();
                                migration.scanning = true;
                                actions.push(Action::ScanFolder(
                                    migration.path.trim().to_string(),
                                ));
                            }
                        }
                    });
                });
            dashed_border(
                ui.painter(),
                hero.response.rect.shrink(1.0),
                12.0,
                accent.gamma_multiply(0.55),
                7.0,
                5.0,
            );

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    if migration.manual_open { "▾" } else { "▸" },
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::new(11.5, egui::FontFamily::Monospace),
                        color: TEXT_MUTED,
                        valign: egui::Align::Center,
                        ..Default::default()
                    },
                );
                job.append(
                    if migration.manual_open {
                        " Hide manual path"
                    } else {
                        " Enter path manually"
                    },
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(11.5),
                        color: TEXT,
                        valign: egui::Align::Center,
                        ..Default::default()
                    },
                );
                let toggle = ui
                    .add(
                        egui::Button::new(job)
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                super::theme::hover_polish(ui, "hub-migration-toggle", &toggle, 8);
                if toggle.clicked() {
                    migration.manual_open = !migration.manual_open;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    super::theme::refresh_indicator(ui, migration.scanning, "Scanning folder…");
                });
            });
            super::theme::accordion(
                ui,
                "hub-migration-manual",
                migration.manual_open,
                super::theme::ANIM_ACCORDION,
                |ui| {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let field_w = (ui.available_width() - 108.0).max(140.0);
                        let input = ui.add_enabled_ui(input_on, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut migration.path)
                                    .hint_text("C:\\Servers\\MyOldServer")
                                    .desired_width(field_w),
                            )
                        });
                        if capped {
                            input.response.on_hover_text(cap_why);
                        }
                        ui.add_space(8.0);
                        let scan_ready = input_on && !migration.path.trim().is_empty();
                        let scan = ui
                            .add_enabled(
                                scan_ready,
                                egui::Button::new(RichText::new("Scan Folder").size(12.0))
                                    .corner_radius(CornerRadius::same(10)),
                            )
                            .on_hover_text(if capped {
                                cap_why
                            } else {
                                "Fingerprint the folder's server artifacts"
                            });
                        super::theme::hover_polish(ui, "hub-migration-scan", &scan, 10);
                        if scan.clicked() {
                            migration.scanning = true;
                            migration.error.clear();
                            actions.push(Action::ScanFolder(migration.path.trim().to_string()));
                        }
                    });
                },
            );
        });
    ui.add_space(CARD_GAP);
}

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
            pane_column(ui, |ui| {
                pane_title(ui, HubTab::Migration);
                let card_w = ui.available_width();
                let capped = state.at_cap();
                let cap_why = cap_hint();
                // The cap notice leads the pane until step 3 puts the commit
                // buttons on screen — then it moves down to stand over them, so
                // the same banner is never painted twice.
                if capped && state.migration.scan.is_none() {
                    limit_banner(ui, state);
                    ui.add_space(12.0);
                }

                let busy = state.migration.busy || state.migration.scanning;

                // Dragging a folder from Explorer over the window turns the
                // picker card into an explicit drop zone; keep repainting while
                // the drag hovers so entering/leaving swaps the card at once.
                let drag_hover = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
                if drag_hover {
                    ui.ctx().request_repaint();
                }
                // The card swap stays instant (the picker must yield at once)
                // but its highlight tint fades in over `ANIM_SLIDE`; the ramp
                // ticks every frame either way so it is mid-flight when the
                // drag starts.
                let drop_tint = super::theme::anim_bool(
                    ui,
                    "hub-drop-tint",
                    drag_hover,
                    super::theme::ANIM_SLIDE,
                );

                // A dropped folder is scanned right away; a dropped file gets an
                // inline warning instead of silently doing nothing.
                let dropped = ui.input(|i| i.raw.dropped_files.clone());
                if !dropped.is_empty() {
                    let dropped_path = dropped
                        .iter()
                        .map(|f| f.path().to_path_buf())
                        .find(|p| !p.as_os_str().is_empty());
                    if let Some(action) = accept_drop(dropped_path, &mut state.migration, busy) {
                        actions.push(action);
                    }
                }

                if drag_hover {
                    drop_zone_section(ui, card_w, capped, drop_tint);
                } else {
                    migration_picker_section(
                        ui,
                        card_w,
                        &mut state.migration,
                        capped,
                        busy,
                        &mut actions,
                    );
                }

                // A failed scan renders as a visible inline error box right
                // below the input card.
                if state.migration.scan.is_none() && !state.migration.error.is_empty() {
                    ui.add_space(8.0);
                    error_box(ui, &state.migration.error);
                }

                if state.migration.scan.is_some() {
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
                                    artifact(
                                        ui,
                                        col_w,
                                        "Playit.gg Agent",
                                        playit_value,
                                        &playit_sub,
                                    );
                                    ui.end_row();
                                });
                        });
                    }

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
                            super::theme::hover_polish(ui, "hub-migration-import", &import, 10);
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
                            super::theme::hover_polish(ui, "hub-migration-link", &link, 10);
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
        });
    actions
}

// ---------------------------------------------------------------------------
// Java Runtimes
// ---------------------------------------------------------------------------

/// The workspace's Temurin JDKs (a matching system JDK satisfies its row):
/// download or remove 8/17/21/25.
pub fn runtimes(ui: &mut egui::Ui, state: &mut HubState) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("hub-pane-runtimes")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            pane_column(ui, |ui| {
                pane_title(ui, HubTab::Runtimes);

                // Every runtime card shares the full pane width.
                let card_w = ui.available_width();

                // Managed runtimes live under `<workspace>/runtimes/`; anything
                // else in `detected` is a system-wide JDK.
                let managed_root = state.workspace.runtimes_dir();
                let has_ws = !state.workspace.path.as_os_str().is_empty();
                let scanning = state.runtimes.loading || state.runtimes.scanning_java;

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Managed Runtimes (downloaded by this app)")
                            .size(13.0)
                            .strong()
                            .color(TEXT),
                    );
                    if scanning {
                        ui.add_space(8.0);
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.add_space(4.0);
                        ui.label(RichText::new("Scanning...").size(11.5).color(TEXT_MUTED));
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(16));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if hub_refresh_button(
                    ui,
                    "hub-scan-temurin",
                    "Scan System",
                    !scanning,
                )
                .on_hover_text(
                    "Scan JAVA_HOME, PATH, common Java install folders, and workspace runtimes",
                )
                .clicked()
                {
                    actions.push(Action::ScanTemurin);
                }
                        let browse_temurin = ui
                            .add_enabled(
                                !scanning,
                                egui::Button::new(RichText::new("Browse…").size(12.0))
                                    .corner_radius(CornerRadius::same(10)),
                            )
                            .on_hover_text("Locate a Java executable manually (JDK bin\\java.exe)");
                        super::theme::hover_polish(ui, "hub-browse-temurin", &browse_temurin, 10);
                        if browse_temurin.clicked() {
                            actions.push(Action::BrowseTemurin);
                        }
                    });
                });
                ui.add_space(8.0);

                for row in state.runtimes.rows.iter() {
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
                        .max_by_key(|r| (java::is_temurin(r, &managed_root), r.java_exe.clone()))
                        .cloned();
                    Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(CARD_PAD))
                        .show(ui, |ui| {
                            ui.set_width(card_inner_width(card_w));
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

                                // Left column: title + inline status pill, then the
                                // resolved java path, given the width the action
                                // column leaves free.
                                // 68 Cancel + 8 + 186 progress cluster, fixed.
                                let busy_here = state.runtimes.busy_major == Some(row.major);
                                let status = if row.installed {
                                    (
                                        format!("✓ Installed • {}", bytes_label(row.bytes)),
                                        EMERALD,
                                        Color32::from_rgb(6, 46, 34),
                                        Color32::from_rgb(16, 110, 78),
                                    )
                                } else if busy_here {
                                    ("Downloading…".to_string(), TEAL, WELL, CARD_BORDER)
                                } else if system_rt.is_some() {
                                    ("Installed on system".to_string(), TEAL, WELL, CARD_BORDER)
                                } else {
                                    ("Not Installed".to_string(), TEXT_MUTED, WELL, CARD_BORDER)
                                };
                                let action_width = 270.0;
                                let text_width =
                                    (ui.available_width() - action_width - 8.0).max(120.0);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(text_width, 40.0),
                                    egui::Layout::top_down(egui::Align::LEFT),
                                    |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "Eclipse Temurin {}",
                                                    row.major
                                                ))
                                                .size(14.0)
                                                .strong()
                                                .color(TEXT),
                                            );
                                            ui.add_space(8.0);
                                            pill(ui, &status.0, status.1, status.2, status.3);
                                        });
                                        let resolved_exe = row
                                            .java_exe
                                            .clone()
                                            .or_else(|| {
                                                system_rt.as_ref().map(|r| r.java_exe.clone())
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

                                // Right-hand action column: only actions live here.
                                // While downloading, Cancel + the progress cluster
                                // replace the single action button in place.
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if busy_here {
                                            // Fixed-width Cancel so the whole
                                            // progress cluster never shifts.
                                            let cancel = ui.add_sized(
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
                                            );
                                            super::theme::hover_polish(
                                                ui,
                                                ("hub-jdk-cancel", row.major),
                                                &cancel,
                                                10,
                                            );
                                            if cancel.clicked() {
                                                actions.push(Action::CancelJdk(row.major));
                                            }
                                            ui.add_space(8.0);
                                            let (done, total) = state.runtimes.progress;
                                            let fraction = match total {
                                                Some(t) if t > 0 => {
                                                    (done as f32 / t as f32).clamp(0.0, 1.0)
                                                }
                                                _ => 0.0,
                                            };
                                            let shown = super::theme::anim_f32(
                                                ui,
                                                ("hub-temurin-bar", row.major),
                                                fraction,
                                                super::theme::ANIM_SLIDE,
                                            );
                                            let pct = (fraction * 100.0).round() as u32;
                                            let readout = match total {
                                                Some(t) => format!(
                                                    "{}%  ·  {} MB / {} MB",
                                                    pct,
                                                    done >> 20,
                                                    t >> 20
                                                ),
                                                None => format!("{} MB", done >> 20),
                                            };
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(186.0, 30.0),
                                                egui::Layout::top_down(egui::Align::Max),
                                                |ui| {
                                                    ui.set_width(186.0);
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(readout)
                                                                .monospace()
                                                                .size(10.5)
                                                                .color(TEXT_MUTED),
                                                        )
                                                        .truncate(),
                                                    );
                                                    ui.add_space(4.0);
                                                    let (bar_rect, _) = ui.allocate_exact_size(
                                                        egui::vec2(186.0, 9.0),
                                                        egui::Sense::hover(),
                                                    );
                                                    let painter = ui.painter();
                                                    painter.rect_filled(
                                                        bar_rect,
                                                        CornerRadius::same(5),
                                                        WELL,
                                                    );
                                                    let fill_w =
                                                        bar_rect.width() * shown.clamp(0.0, 1.0);
                                                    if fill_w > 0.0 {
                                                        painter.rect_filled(
                                                            egui::Rect::from_min_size(
                                                                bar_rect.min,
                                                                egui::vec2(
                                                                    fill_w,
                                                                    bar_rect.height(),
                                                                ),
                                                            ),
                                                            CornerRadius::same(5),
                                                            TEAL,
                                                        );
                                                    }
                                                    painter.rect_stroke(
                                                        bar_rect,
                                                        CornerRadius::same(5),
                                                        Stroke::new(1.0, CARD_BORDER),
                                                        egui::StrokeKind::Inside,
                                                    );
                                                },
                                            );
                                            // Keep the pulse animating while
                                            // the download runs.
                                            ui.ctx().request_repaint_after(
                                                std::time::Duration::from_millis(16),
                                            );
                                        } else if row.installed {
                                            let remove = ui.add(
                                                egui::Button::new(
                                                    RichText::new("Remove").size(12.0),
                                                )
                                                .corner_radius(CornerRadius::same(10)),
                                            );
                                            super::theme::hover_polish(
                                                ui,
                                                ("hub-jdk-remove", row.major),
                                                &remove,
                                                10,
                                            );
                                            if remove.clicked() {
                                                actions.push(Action::RemoveJdk(row.major));
                                            }
                                        } else if system_rt.is_some() {
                                            // Satisfied by a system JDK: the inline
                                            // badge carries the state, right side
                                            // stays clean with no Download action.
                                        } else {
                                            let free = state.runtimes.busy_major.is_none();
                                            let download = ui.add_enabled(
                                                free,
                                                egui::Button::new(
                                                    RichText::new("Download Temurin")
                                                        .size(12.0)
                                                        .strong(),
                                                )
                                                .fill(TEAL)
                                                .corner_radius(CornerRadius::same(10)),
                                            );
                                            super::theme::hover_polish(
                                                ui,
                                                ("hub-jdk-download", row.major),
                                                &download,
                                                10,
                                            );
                                            if download.clicked() {
                                                actions.push(Action::DownloadJdk(row.major));
                                            }
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(CARD_GAP);
                }

                if !state.runtimes.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &state.runtimes.error);
                }
            });
        });
    actions
}

// ---------------------------------------------------------------------------
// Playit Tunnels
// ---------------------------------------------------------------------------

const PLAYIT_AGENT_DOWNLOAD_URL: &str =
    "https://github.com/playit-cloud/playit-agent/releases/latest/download/playit-windows-x86_64.exe";
const PLAYIT_TUNNELS_URL: &str = "https://playit.gg/account/tunnels";
/// How long a tunnel Copy button shows its "Copied" confirmation.
const TUNNEL_COPY_FEEDBACK: std::time::Duration = std::time::Duration::from_millis(1600);

/// The shared playit agent and one row per server's tunnel.
pub fn tunnels(ui: &mut egui::Ui, state: &mut HubState) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("hub-pane-tunnels")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            pane_column(ui, |ui| {
                pane_title(ui, HubTab::Tunnels);
                let card_w = ui.available_width();

                agent_status_card(ui, card_w, state, &mut actions);
                ui.add_space(CARD_GAP);

                // A card already publishing a tunnel hostname proves the link
                // across sessions; `playit.linked` keeps the confirmation up
                // while the agent reports the link directly.
                let tunnel_published = state.cards.iter().any(|c| !c.tunnel.is_empty());
                let linked = state.playit.linked || tunnel_published;
                playit_setup_section(ui, card_w, state, linked, tunnel_published, &mut actions);
                published_tunnels(ui, card_w, state, &mut actions);
            });
        });
    actions
}

/// Compact Playit agent card: the resolved binary path, health badge, the
/// single next required step as a teal primary button, and quiet maintenance
/// actions.
fn agent_status_card(ui: &mut egui::Ui, width: f32, state: &HubState, actions: &mut Vec<Action>) {
    let installed = state.playit_installed;
    let linked = state.playit.linked || state.cards.iter().any(|c| !c.tunnel.is_empty());
    let tools_dir = win_path(&state.workspace.tools_dir().display().to_string());
    let agent_path = win_path(
        &state
            .workspace
            .tools_dir()
            .join("playit.exe")
            .display()
            .to_string(),
    );

    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(CARD_PAD))
        .show(ui, |ui| {
            ui.set_width(card_inner_width(width));

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Agent Status")
                        .size(13.0)
                        .strong()
                        .color(TEXT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if hub_refresh_button(ui, "hub-tunnels-refresh", "Refresh", !state.refreshing)
                        .on_hover_text("Re-check the playit agent and tunnels")
                        .clicked()
                    {
                        actions.push(Action::Refresh);
                    }
                    super::theme::refresh_indicator(ui, state.refreshing, "Refreshing…");
                    if installed {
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
                });
            });
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(&agent_path)
                        .monospace()
                        .size(11.0)
                        .color(if installed { TEXT_MUTED } else { TEXT_DIM }),
                )
                .truncate(),
            )
            .on_hover_text(if installed {
                "The Playit agent binary in use"
            } else {
                "Where the Playit agent will live once imported"
            });
            ui.add_space(12.0);

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // Exactly one primary action: whatever the setup needs next.
                if !installed {
                    if playit_primary_button(ui, "download-agent", "Download playit Agent (exe)")
                        .on_hover_text("Get the console agent from GitHub")
                        .clicked()
                    {
                        actions.push(Action::OpenUrl(PLAYIT_AGENT_DOWNLOAD_URL.to_string()));
                    }
                } else if !linked {
                    if playit_primary_button(ui, "link-account", "Link Playit Account")
                        .on_hover_text("Claim this agent for your Playit.gg account")
                        .clicked()
                    {
                        actions.push(Action::ClaimPlayit);
                    }
                }
                if playit_secondary_button(ui, "open-tools", "Open tools folder")
                    .on_hover_text("Show the folder that holds the shared agent")
                    .clicked()
                {
                    actions.push(Action::RevealPath(tools_dir));
                }
                if playit_secondary_button(ui, "scan-import", "Scan & Import")
                    .on_hover_text("Find playit.exe in Downloads and import it here")
                    .clicked()
                {
                    actions.push(Action::ScanImportPlayit);
                }
                if playit_secondary_button(ui, "browse-agent", "Browse...")
                    .on_hover_text("Pick a playit.exe from anywhere on disk")
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("playit agent", &["exe"])
                        .pick_file()
                    {
                        actions.push(Action::ImportPlayit(path.display().to_string()));
                    }
                }
            });

            if state.playit.claiming {
                ui.add_space(8.0);
                pill(
                    ui,
                    "Waiting for browser claim...",
                    AMBER,
                    AMBER.gamma_multiply(0.12),
                    AMBER.gamma_multiply(0.30),
                );
            }
            if let Some(url) = state.playit.claim_url.clone() {
                ui.add_space(8.0);
                if playit_secondary_button(ui, "open-claim", "Open Claim URL in Browser").clicked()
                {
                    actions.push(Action::OpenUrl(url.clone()));
                }
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(url).size(11.0).color(TEXT_DIM)).truncate());
            }
            if !state.playit.error.is_empty() {
                ui.add_space(8.0);
                error_box(ui, &state.playit.error);
            }
        });
}

/// The teal primary button for the one next required setup step.
fn playit_primary_button(ui: &mut egui::Ui, id: &'static str, text: &str) -> egui::Response {
    let response = ui
        .add(
            egui::Button::new(RichText::new(text).size(11.5).strong())
                .fill(TEAL)
                .stroke(Stroke::new(1.0, TEAL.gamma_multiply(0.55)))
                .corner_radius(CornerRadius::same(8)),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    super::theme::hover_polish(ui, ("playit-primary", id), &response, 8);
    response
}

/// Quiet outlined button for secondary Playit actions.
fn playit_secondary_button(ui: &mut egui::Ui, id: &'static str, text: &str) -> egui::Response {
    let response = ui
        .add(
            egui::Button::new(RichText::new(text).size(11.5).color(TEXT))
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, CARD_BORDER))
                .corner_radius(CornerRadius::same(8)),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    super::theme::hover_polish(ui, ("playit-secondary", id), &response, 8);
    response
}

/// Circular step badge: an emerald checkmark once the step is done, its
/// number outlined while it still needs doing, then the step title.
fn step_heading(ui: &mut egui::Ui, number: &str, done: bool, title: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
        let center = rect.center();
        if done {
            ui.painter()
                .circle_filled(center, 9.0, EMERALD.gamma_multiply(0.18));
            ui.painter()
                .circle_stroke(center, 8.5, Stroke::new(1.0, EMERALD.gamma_multiply(0.55)));
            ui.painter().text(
                center + egui::vec2(0.0, 0.5),
                egui::Align2::CENTER_CENTER,
                "✓",
                egui::FontId::proportional(10.5),
                Color32::from_rgb(110, 231, 183),
            );
        } else {
            ui.painter()
                .circle_stroke(center, 8.5, Stroke::new(1.0, CARD_BORDER_HOVER));
            ui.painter().text(
                center,
                egui::Align2::CENTER_CENTER,
                number,
                egui::FontId::proportional(9.5),
                TEXT_MUTED,
            );
        }
        ui.label(RichText::new(title).size(12.0).strong().color(TEXT));
    });
}

/// One-line toggle for the collapsed setup card: chevron + label, with the
/// completion summary pinned right. The whole row is the hit target.
fn setup_section_header(ui: &mut egui::Ui, progress: f32, done_count: usize) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover_t = super::theme::anim_bool(
        ui,
        "playit-setup-header-hover",
        response.hovered(),
        super::theme::ANIM_HOVER,
    );
    if hover_t > 0.0 {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            CARD_HOVER.gamma_multiply(hover_t),
        );
    }
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 6.0;
    let (chev_rect, _) = row.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::hover());
    super::theme::paint_chevron_right(row.painter(), chev_rect.center(), 4.0, TEXT_MUTED, progress);
    row.label(
        RichText::new("Setup & Reconfigure")
            .size(13.0)
            .strong()
            .color(TEXT),
    );
    row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.label(
            RichText::new(format!("{done_count} of 3 steps complete"))
                .size(11.0)
                .color(TEXT_DIM),
        );
    });
    response
}

/// One row per workspace server: its local `127.0.0.1:<port>` address and the
/// public `.ply.gg` / `.joinmc.link` address the agent publishes, with a
/// one-click Copy button. An empty workspace gets the shared empty state.
fn published_tunnels(
    ui: &mut egui::Ui,
    width: f32,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Published Server Tunnels")
                .size(13.0)
                .strong()
                .color(TEXT),
        );
        if !state.cards.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let count = state.cards.len();
                ui.label(
                    RichText::new(format!(
                        "{count} server{}",
                        if count == 1 { "" } else { "s" }
                    ))
                    .size(11.0)
                    .color(TEXT_DIM),
                );
            });
        }
    });
    ui.add_space(8.0);

    if state.cards.is_empty() {
        hub_empty_state(
            ui,
            width,
            icons::NavIcon::Globe,
            "No servers yet",
            "Create or import a server and its public Playit.gg address \
             will appear here.",
        );
        ui.add_space(CARD_GAP);
        return;
    }

    let cards = state.cards.clone();
    for card in &cards {
        let now = std::time::Instant::now();
        let copied = state
            .tunnel_copied
            .as_ref()
            .is_some_and(|(slug, until)| slug == &card.slug && now < *until);
        Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, CARD_BORDER))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(CARD_PAD))
            .show(ui, |ui| {
                let inner_w = card_inner_width(width);
                ui.set_width(inner_w);
                let full_controls_w = tunnel_badge_full_width(ui, card)
                    + tunnel_controls_tail_width(ui, card, copied);
                let info_comfort = 30.0 + 8.0 + 2.0 + 8.0 + 220.0;
                let compact_badge = inner_w < info_comfort + full_controls_w + 12.0;
                let badge_t = super::theme::anim_bool(
                    ui,
                    ("tunnel-badge-collapse", &card.slug),
                    compact_badge,
                    CARD_RESPONSIVE_ANIM,
                );
                let badge_w = lerp_f32(tunnel_badge_full_width(ui, card), 22.0, badge_t);
                let controls_w = badge_w + tunnel_controls_tail_width(ui, card, copied);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    icons::tile(ui, &card.icon, 30.0);
                    ui.add_space(2.0);
                    let info_w = (inner_w - 30.0 - 8.0 - 2.0 - controls_w - 12.0).max(24.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(info_w, 40.0),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            ui.set_width(info_w);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&card.name).size(14.0).strong().color(TEXT),
                                )
                                .truncate(),
                            );
                            ui.add_space(2.0);
                            tunnel_address_line(ui, card);
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        tunnel_playit_button(ui, card, actions);
                        tunnel_copy_button(ui, card, state, copied, now);
                        tunnel_state_badge_animated(ui, card, badge_t, badge_w);
                    });
                });
            });
        ui.add_space(CARD_GAP);
    }
}

fn tunnel_badge_full_width(ui: &egui::Ui, card: &Card) -> f32 {
    let live = card.online() && !card.tunnel.is_empty();
    let badge_text = if live { "Tunnel Active" } else { "○ Standby" };
    super::sidebar::text_width(ui, badge_text, egui::FontId::proportional(10.5))
        + 20.0
        + if live { 12.0 } else { 0.0 }
}

fn tunnel_controls_tail_width(ui: &egui::Ui, card: &Card, copied: bool) -> f32 {
    let playit_text = if card.playit {
        "Playit: on"
    } else {
        "Playit: off"
    };
    let playit_w =
        super::sidebar::text_width(ui, playit_text, egui::FontId::proportional(11.5)) + 20.0;
    let copy_w = if copied { 78.0 } else { 74.0 };
    playit_w + copy_w + 16.0
}

fn tunnel_address_line(ui: &mut egui::Ui, card: &Card) {
    let font = egui::FontId::monospace(11.0);
    let local = format!("127.0.0.1:{}", card.port);
    let arrow = "→";
    let gap = 6.0;
    let avail = ui.available_width().max(0.0);
    let arrow_w = super::sidebar::text_width(ui, arrow, egui::FontId::proportional(11.0));
    let local_natural = super::sidebar::text_width(ui, &local, font.clone());
    let local_fits_without_url = arrow_w + 2.0 * gap + 16.0;
    if avail <= local_fits_without_url {
        let label = ui.add_sized(
            [avail.max(0.0), 16.0],
            egui::Label::new(
                RichText::new(local.clone())
                    .monospace()
                    .size(11.0)
                    .color(TEXT_MUTED),
            )
            .truncate(),
        );
        if local_natural > avail {
            label.on_hover_text(local);
        }
        return;
    }
    let remaining = avail - arrow_w - 2.0 * gap;
    let local_max = (remaining - 16.0).max(8.0);
    let local_pref = (remaining * 0.58).max(20.0);
    let local_w = local_natural.min(local_max).min(local_pref);
    let url_avail = (remaining - local_w).max(0.0);
    let local_truncated = local_natural > local_w + 0.5;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let local_label = ui.add_sized(
            [local_w, 16.0],
            egui::Label::new(
                RichText::new(local.clone())
                    .monospace()
                    .size(11.0)
                    .color(TEXT_MUTED),
            )
            .truncate(),
        );
        if local_truncated {
            local_label.on_hover_text(local);
        }
        ui.label(RichText::new(arrow).size(11.0).color(TEXT_DIM));
        if card.tunnel.is_empty() {
            let empty = "No public address configured";
            let natural = super::sidebar::text_width(ui, empty, egui::FontId::proportional(11.0));
            let w = (natural + 1.0).min(url_avail);
            if w >= 8.0 {
                ui.add_sized(
                    [w, 16.0],
                    egui::Label::new(RichText::new(empty).size(11.0).color(TEXT_DIM)).truncate(),
                )
                .on_hover_text(empty);
            }
        } else {
            let url = card.tunnel.clone();
            let url_natural = super::sidebar::text_width(ui, &url, font.clone());
            let url_w = (url_natural + 1.0).min(url_avail);
            if url_w >= 8.0 {
                ui.add_sized(
                    [url_w, 16.0],
                    egui::Label::new(
                        RichText::new(url.clone())
                            .monospace()
                            .size(11.0)
                            .color(Color32::from_rgb(94, 234, 212)),
                    )
                    .truncate(),
                )
                .on_hover_text(url);
            }
        }
    });
}

fn tunnel_playit_button(ui: &mut egui::Ui, card: &Card, actions: &mut Vec<Action>) {
    let toggle = if card.playit {
        "Playit: on"
    } else {
        "Playit: off"
    };
    let playit = ui.add(
        egui::Button::new(RichText::new(toggle).size(11.5))
            .min_size(egui::vec2(0.0, 24.0))
            .corner_radius(CornerRadius::same(10)),
    );
    let playit = playit.on_hover_text(if card.playit {
        "Turn Playit off — stops publishing this server's public join address"
    } else {
        "Turn Playit on — publishes this server's public join address"
    });
    super::theme::hover_polish(ui, ("tunnel-playit", &card.slug), &playit, 10);
    if playit.clicked() {
        actions.push(Action::SetPlayit(card.slug.clone(), !card.playit));
    }
}

fn tunnel_copy_button(
    ui: &mut egui::Ui,
    card: &Card,
    state: &mut HubState,
    copied: bool,
    now: std::time::Instant,
) {
    if copied {
        ui.add_enabled(
            false,
            egui::Button::new(
                RichText::new("✓ Copied")
                    .size(11.5)
                    .strong()
                    .color(Color32::from_rgb(110, 231, 183)),
            )
            .min_size(egui::vec2(74.0, 24.0))
            .fill(Color32::from_rgb(6, 46, 34))
            .stroke(Stroke::new(1.0, Color32::from_rgb(16, 110, 78)))
            .corner_radius(CornerRadius::same(10)),
        );
        if let Some((_, until)) = &state.tunnel_copied {
            ui.ctx().request_repaint_after(*until - now);
        }
    } else {
        let copy = ui
            .add_enabled(
                !card.tunnel.is_empty(),
                egui::Button::new(RichText::new("Copy").size(11.5))
                    .min_size(egui::vec2(74.0, 24.0))
                    .corner_radius(CornerRadius::same(10)),
            )
            .on_hover_text(if card.tunnel.is_empty() {
                "No public address configured yet"
            } else {
                "Copy the public join address"
            });
        super::theme::hover_polish(ui, ("tunnel-copy", &card.slug), &copy, 10);
        if copy.clicked() {
            ui.ctx().copy_text(card.tunnel.clone());
            state.tunnel_copied = Some((card.slug.clone(), now + TUNNEL_COPY_FEEDBACK));
        }
    }
}

/// Status badge for the Published Server Tunnels row, animated between the
/// full labelled pill and the compact dot-only pill. Width and label opacity
/// glide with `compact_t`, keeping the dot anchored cleanly inside the pill.
fn tunnel_state_badge_animated(ui: &mut egui::Ui, card: &Card, compact_t: f32, width: f32) {
    let live = card.online() && !card.tunnel.is_empty();
    let (fg, fill, border, label) = if live {
        (
            EMERALD,
            Color32::from_rgb(6, 46, 34),
            Color32::from_rgb(16, 110, 78),
            "Tunnel Active",
        )
    } else {
        (TEXT_MUTED, WELL, CARD_BORDER, "○ Standby")
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(12), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    if live {
        let center = egui::pos2(
            rect.left() + lerp_f32(14.0, 11.0, compact_t),
            rect.center().y,
        );
        painter.circle_filled(center, lerp_f32(2.6, 3.0, compact_t), fg);
        if compact_t < 0.999 {
            let phase = ui.input(|i| i.time) * std::f64::consts::TAU / 2.2;
            let breath = (0.5 + 0.5 * phase.sin()) as f32;
            let ring_fade = 1.0 - compact_t;
            painter.circle_stroke(
                center,
                4.6 + breath * 2.4,
                Stroke::new(1.1, fg.gamma_multiply((0.34 - breath * 0.22) * ring_fade)),
            );
            if compact_t <= 0.001 {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        if compact_t < 0.999 {
            let alpha = 1.0 - compact_t;
            let galley = painter.layout_no_wrap(
                label.to_string(),
                egui::FontId::proportional(10.5),
                fg.gamma_multiply(alpha),
            );
            let text_x = rect.left() + lerp_f32(22.0, 11.0, compact_t);
            painter.galley(
                egui::pos2(text_x, rect.center().y - galley.size().y * 0.5),
                galley,
                fg.gamma_multiply(alpha),
            );
        }
    } else {
        if compact_t < 0.999 {
            let alpha = 1.0 - compact_t;
            let galley = painter.layout_no_wrap(
                label.to_string(),
                egui::FontId::proportional(10.5),
                fg.gamma_multiply(alpha),
            );
            let text_x = rect.left() + lerp_f32(10.0, 11.0, compact_t);
            painter.galley(
                egui::pos2(text_x, rect.center().y - galley.size().y * 0.5),
                galley,
                fg.gamma_multiply(alpha),
            );
        }
        if compact_t > 0.001 {
            let center = egui::pos2(rect.left() + 11.0, rect.center().y);
            painter.circle_stroke(center, 2.5, Stroke::new(1.3, fg.gamma_multiply(compact_t)));
        }
    }
    if compact_t > 0.5 {
        response.on_hover_text(if live { "Tunnel Active" } else { "Standby" });
    }
}

/// Painted status badge with a fixed 24px height, matching the height of the
/// row's Copy / Playit buttons. Unlike a Frame it cannot stretch to the row's
/// height, so it never turns into a tall oval beside the two-line server info.
fn tunnel_status_badge(
    ui: &mut egui::Ui,
    text: &str,
    fg: Color32,
    fill: Color32,
    border: Color32,
    live_dot: bool,
) {
    let font = egui::FontId::proportional(10.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let dot_w = if live_dot { 12.0 } else { 0.0 };
    let size = egui::vec2(galley.size().x + dot_w + 20.0, 24.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(12), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let content_w = galley.size().x + dot_w;
    let mut text_x = rect.center().x - content_w * 0.5;
    if live_dot {
        let center = egui::pos2(text_x + 4.0, rect.center().y);
        painter.circle_filled(center, 2.6, fg);
        let phase = ui.input(|i| i.time) * std::f64::consts::TAU / 2.2;
        let breath = (0.5 + 0.5 * phase.sin()) as f32;
        painter.circle_stroke(
            center,
            4.6 + breath * 2.4,
            Stroke::new(1.1, fg.gamma_multiply(0.34 - breath * 0.22)),
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
        text_x += dot_w;
    }
    painter.galley(
        egui::pos2(text_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
}

/// The 3-step guided setup card. While the agent is missing it is the pane's
/// main body; once `playit.exe` is ready it folds into a one-line
/// "Setup & Reconfigure" header with per-step completion badges.
fn playit_setup_section(
    ui: &mut egui::Ui,
    width: f32,
    state: &mut HubState,
    linked: bool,
    tunnel_published: bool,
    actions: &mut Vec<Action>,
) {
    let installed = state.playit_installed;
    let mut expanded = !installed || state.playit.setup_open;
    let done = [installed, linked, tunnel_published];
    let done_count = done.iter().filter(|d| **d).count();

    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(CARD_PAD))
        .show(ui, |ui| {
            ui.set_width(card_inner_width(width));
            let progress = super::theme::anim_bool(
                ui,
                "playit-setup-open",
                expanded,
                super::theme::ANIM_ACCORDION,
            );

            if installed {
                if setup_section_header(ui, progress, done_count).clicked() {
                    state.playit.setup_open = !expanded;
                    expanded = !expanded;
                }
            } else {
                ui.label(
                    RichText::new("Set up Playit.gg tunnels")
                        .size(13.0)
                        .strong()
                        .color(TEXT),
                );
            }

            super::theme::accordion(
                ui,
                "playit-setup-body",
                expanded,
                super::theme::ANIM_ACCORDION,
                |ui| {
                    ui.add_space(10.0);

                    // Step 1 — Get playit.exe (Windows x64)
                    step_heading(ui, "1", done[0], "Step 1 — Get playit.exe (Windows x64)");
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Playit.gg lets friends join your server over the internet \
                             without router port forwarding. Download the console agent \
                             (playit.exe) above — not the Playit desktop app or the .msi \
                             installer — then import it here.",
                        )
                        .size(11.5)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(12.0);

                    // Step 2 — Link Your Playit Account (One-Click Claim)
                    step_heading(
                        ui,
                        "2",
                        done[1],
                        "Step 2 — Link Your Playit Account (One-Click Claim)",
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Link Playit Account opens a browser page that claims this \
                             agent for your Playit.gg account. Once claimed, it reconnects \
                             automatically and can publish tunnels.",
                        )
                        .size(11.5)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(12.0);

                    // Step 3 — Create Tunnel & Paste Your Join Address
                    step_heading(
                        ui,
                        "3",
                        done[2],
                        "Step 3 — Create Tunnel & Paste Your Join Address",
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "In the Playit dashboard: Add Tunnel → Minecraft Java → keep \
                             the default local address (127.0.0.1:25565) and click \
                             Continue. Then copy the public .ply.gg / .joinmc.link \
                             address from the next step and paste it into your server's \
                             Overview page.",
                        )
                        .size(11.5)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(8.0);
                    if playit_secondary_button(ui, "open-tunnels-page", "Open Playit Tunnels Page")
                        .clicked()
                    {
                        actions.push(Action::OpenUrl(PLAYIT_TUNNELS_URL.to_string()));
                    }
                },
            );
        });
    ui.add_space(CARD_GAP);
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
            pane_column(ui, |ui| {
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
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let refresh =
                            hub_refresh_button(ui, "hub-backups-refresh", "Refresh", !loading)
                                .on_hover_text("Re-walk every server's backup snapshots");
                        if refresh.clicked() {
                            actions.push(Action::RescanBackups);
                        }
                        super::theme::refresh_indicator(ui, loading, "Refreshing…");
                    },
                );
                ui.add_space(CARD_GAP);

                let rows = state.backups.clone().unwrap_or_default();
                if rows.is_empty() {
                    if loading {
                        Frame::new()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0, CARD_BORDER))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::same(CARD_PAD))
                            .show(ui, |ui| {
                                ui.set_width(card_inner_width(card_w));
                                ui.set_min_height(160.0);
                                ui.vertical_centered(|ui| {
                                    ui.add_space(36.0);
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
                                    ui.ctx().request_repaint_after(
                                        std::time::Duration::from_millis(16),
                                    );
                                });
                            });
                    } else {
                        hub_empty_state(
                            ui,
                            card_w,
                            icons::NavIcon::SnapshotClock,
                            "No snapshots yet",
                            "World snapshots taken before version switches and \
                         restores land here, one folder per server.",
                        );
                    }
                    return;
                }

                for row in rows.iter() {
                    Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(CARD_PAD))
                        .show(ui, |ui| {
                            ui.set_width(card_inner_width(card_w));
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&row.name)
                                                .size(14.0)
                                                .strong()
                                                .color(TEXT),
                                        );
                                        ui.add_space(8.0);
                                        Frame::new()
                                            .fill(WELL)
                                            .stroke(Stroke::new(1.0, CARD_BORDER))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(8, 2))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(&row.id).size(10.5).color(TEAL),
                                                );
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
                    ui.add_space(CARD_GAP);
                }
            });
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
            pane_column(ui, |ui| {
                pane_title(ui, HubTab::Settings);
                // All three cards share this column width, so their right-hand
                // edges align exactly.
                let card_w = ui.available_width();

                section(ui, card_w, "Active Workspace Root", |ui| {
                    ui.label(
                        RichText::new("servers/ · tools/ · runtimes/ · cache/jars/ · backups/")
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let field_w = (ui.available_width() - 316.0).max(160.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut state.settings.root_edit)
                                .hint_text("D:\\Minecraft\\workspace")
                                .desired_width(field_w),
                        );
                        ui.add_space(8.0);
                        let has_root = !state.workspace.path.as_os_str().is_empty();
                        let open = ui
                            .add_enabled(
                                has_root,
                                egui::Button::new(RichText::new("Open Folder").size(12.0))
                                    .fill(CARD_HOVER)
                                    .stroke(Stroke::new(1.0, CARD_BORDER))
                                    .corner_radius(CornerRadius::same(10)),
                            )
                            .on_hover_text("Open the active workspace folder in Explorer");
                        super::theme::hover_polish(ui, "hub-settings-open", &open, 10);
                        if open.clicked() {
                            actions.push(Action::RevealPath(win_path(
                                &state.workspace.path.display().to_string(),
                            )));
                        }
                        ui.add_space(8.0);
                        // Browse… fills the input with a picked folder.
                        let browse = ui.add(
                            egui::Button::new(RichText::new("Browse…").size(12.0))
                                .fill(CARD_HOVER)
                                .stroke(Stroke::new(1.0, CARD_BORDER))
                                .corner_radius(CornerRadius::same(10)),
                        );
                        super::theme::hover_polish(ui, "hub-settings-browse", &browse, 10);
                        if browse.clicked() {
                            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                state.settings.root_edit = folder.to_string_lossy().into_owned();
                                state.settings.error.clear();
                            }
                        }
                        ui.add_space(8.0);
                        // Move Root only lights up when the typed path actually
                        // differs from the current root.
                        let changed = win_path(state.settings.root_edit.trim())
                            != win_path(&state.workspace.path.display().to_string());
                        let can_move = changed && !state.settings.root_edit.trim().is_empty();
                        let move_root = ui.add_enabled(
                            can_move,
                            egui::Button::new(RichText::new("Move Root").size(12.0).strong())
                                .fill(if can_move { TEAL } else { CARD_HOVER })
                                .stroke(if can_move {
                                    Stroke::NONE
                                } else {
                                    Stroke::new(1.0, CARD_BORDER)
                                })
                                .corner_radius(CornerRadius::same(10)),
                        );
                        super::theme::hover_polish(ui, "hub-settings-move-root", &move_root, 10);
                        if move_root.clicked() {
                            state.settings.error.clear();
                            actions.push(Action::RelocateWorkspace(
                                state.settings.root_edit.trim().to_string(),
                            ));
                        }
                    });
                    if !state.settings.error.is_empty() {
                        ui.add_space(8.0);
                        ui.colored_label(ui.visuals().error_fg_color, &state.settings.error);
                    }
                });

                let limits = state.limits;
                section(ui, card_w, "Free Edition Limits", |ui| {
                    let inner_w = ui.available_width();
                    let col_w = ((inner_w - 12.0) * 0.5).max(150.0);
                    let row = |ui: &mut egui::Ui, left: (&str, String), right: (&str, String)| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            stat_tile(ui, col_w, left.0, &left.1);
                            stat_tile(ui, col_w, right.0, &right.1);
                        });
                    };
                    row(
                        ui,
                        ("Servers per workspace", "Unlimited".to_string()),
                        (
                            "Running servers at once",
                            format!("{}", limits.max_running_servers),
                        ),
                    );
                    ui.add_space(12.0);
                    row(
                        ui,
                        (
                            "RAM per server",
                            format!("{}–{} MB", limits.min_ram_mb, limits.max_ram_mb),
                        ),
                        ("Max players cap", format!("{}", limits.max_players_cap)),
                    );
                    ui.add_space(12.0);
                    ui.horizontal_top(|ui| {
                        stat_tile(
                            ui,
                            col_w,
                            "Remote servers",
                            if limits.allow_remote_servers {
                                "Allowed"
                            } else {
                                "Local-only"
                            },
                        );
                    });
                });

                section(ui, card_w, "Behavior", |ui| {
                    ui.horizontal(|ui| {
                        let pill_w = 96.0;
                        let text_w = (ui.available_width() - pill_w - 12.0).max(140.0);
                        ui.vertical(|ui| {
                            ui.set_width(text_w);
                            ui.label(
                                RichText::new(
                                    "Keep Servers Running When Returning to Projects Hub",
                                )
                                .size(12.5)
                                .strong()
                                .color(TEXT),
                            );
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(
                                        "Allows switching between dashboards or managing multiple \
                                     servers concurrently.",
                                    )
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                                )
                                .wrap(),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Static read-only badge (matching the Java
                            // Runtimes status pills), not a toggle: keeping
                            // servers alive while navigating is the product
                            // invariant.
                            pill(
                                ui,
                                "Always Active",
                                EMERALD,
                                Color32::from_rgb(6, 46, 34),
                                Color32::from_rgb(16, 110, 78),
                            );
                        });
                    });
                });

                let mut open_remove = false;
                let mut open_delete = false;
                danger_section(ui, card_w, "Danger Zone", |ui| {
                    let count = state.usage.server_count;
                    let plural = if count == 1 { "" } else { "s" };
                    let used = state.usage.used_bytes;
                    let path = win_path(&state.workspace.path.to_string_lossy());
                    let running = state.cards.iter().any(|c| c.online());

                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Removing or deleting this workspace affects every server \
                                 inside its root folder.",
                            )
                            .size(11.5)
                            .color(TEXT_MUTED),
                        )
                        .wrap(),
                    );
                    ui.add_space(10.0);
                    Frame::new()
                        .fill(WELL)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Active workspace root")
                                    .size(10.5)
                                    .strong()
                                    .color(TEXT_DIM),
                            );
                            ui.add_space(3.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&path).monospace().size(11.0).color(TEXT),
                                )
                                .wrap(),
                            );
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.label(
                                    RichText::new(format!("{count} Server{plural}"))
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT),
                                );
                                ui.label(
                                    RichText::new(format!("{} on disk", bytes_label(used)))
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                            });
                        });
                    if running {
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Stop every running server in this workspace before \
                                     removing or deleting it.",
                                )
                                .size(11.5)
                                .strong()
                                .color(AMBER),
                            )
                            .wrap(),
                        );
                    }
                    ui.add_space(12.0);

                    danger_option(
                        ui,
                        "Remove Workspace (Keep Files)",
                        "Unlinks this workspace root from the registry. Server folders and \
                         all files on disk stay untouched.",
                        "Remove Workspace…",
                        "hub-settings-remove-workspace",
                        &mut open_remove,
                    );
                    ui.add_space(10.0);
                    danger_option(
                        ui,
                        "Delete Workspace & Servers (Permanent)",
                        "Permanently deletes the workspace root folder and every server \
                         inside it from disk. This cannot be undone.",
                        "Delete Workspace & Servers…",
                        "hub-settings-delete-workspace",
                        &mut open_delete,
                    );
                });

                if open_remove || open_delete {
                    state.settings.removal = Some(WorkspaceRemovalDialog {
                        delete_files: open_delete,
                        workspace_name: if state.workspace.name.is_empty() {
                            "Workspace".to_string()
                        } else {
                            state.workspace.name.clone()
                        },
                        workspace_path: state.workspace.path.to_string_lossy().into_owned(),
                        server_count: state.usage.server_count,
                        used_bytes: state.usage.used_bytes,
                        confirm: String::new(),
                    });
                }
            });
        });
    workspace_removal_modal(ui.ctx(), state, &mut actions);
    actions
}

/// A red-tinted destructive-option row in the Danger Zone card.
fn danger_option(
    ui: &mut egui::Ui,
    title: &str,
    description: &str,
    button_label: &str,
    id: &str,
    clicked: &mut bool,
) {
    let red = Color32::from_rgb(248, 113, 113);
    Frame::new()
        .fill(WELL)
        .stroke(Stroke::new(1.0, red.gamma_multiply(0.28)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(12.5).strong().color(TEXT));
            ui.add_space(3.0);
            ui.add(
                egui::Label::new(RichText::new(description).size(11.5).color(TEXT_MUTED)).wrap(),
            );
            ui.add_space(9.0);
            let button = ui.add(
                egui::Button::new(RichText::new(button_label).size(12.0).strong().color(TEXT))
                    .fill(Color32::from_rgb(92, 30, 34))
                    .stroke(Stroke::new(1.0, red.gamma_multiply(0.55)))
                    .corner_radius(CornerRadius::same(8)),
            );
            super::theme::hover_polish(ui, id, &button, 8);
            if button.clicked() {
                *clicked = true;
            }
        });
}

/// Danger Zone card frame: subtle red border and header accent on the dark
/// card surface, sharing the same outer width as every other Settings card.
fn danger_section(ui: &mut egui::Ui, width: f32, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    let red = Color32::from_rgb(248, 113, 113);
    Frame::new()
        .fill(CARD.lerp_to_gamma(red, 0.035))
        .stroke(Stroke::new(1.0, red.gamma_multiply(0.38)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(CARD_PAD))
        .show(ui, |ui| {
            ui.set_width(card_inner_width(width));
            ui.horizontal(|ui| {
                ui.label(RichText::new("⚠").size(12.5).strong().color(red));
                ui.label(
                    RichText::new(title)
                        .size(13.0)
                        .strong()
                        .color(Color32::from_rgb(252, 165, 165)),
                );
            });
            ui.add_space(10.0);
            body(ui);
        });
    ui.add_space(CARD_GAP);
}

/// Confirmation modal for removing or permanently deleting the workspace.
fn workspace_removal_modal(ctx: &egui::Context, state: &mut HubState, actions: &mut Vec<Action>) {
    let Some(mut dialog) = state.settings.removal.take() else {
        return;
    };
    let running = state.cards.iter().any(|c| c.online());
    let folder = Path::new(&dialog.workspace_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| dialog.workspace_name.clone());
    let typed_ok = !dialog.delete_files || {
        let typed = dialog.confirm.trim();
        !typed.is_empty()
            && (typed.eq_ignore_ascii_case(&folder) || typed.eq_ignore_ascii_case("DELETE"))
    };
    let can_confirm = !running && typed_ok;

    let mut confirmed = false;
    let mut dismissed = false;
    const WIDTH: f32 = 440.0;
    let response = if super::theme::modal_backdrop(ctx) {
        Some(
            egui::Modal::new(egui::Id::unique("hub-workspace-removal"))
                .backdrop_color(Color32::TRANSPARENT)
                .frame(super::theme::modal_frame())
                .show(ctx, |ui| {
                    ui.set_width(WIDTH - 2.0 * super::theme::MODAL_PADDING as f32);
                    let title = if dialog.delete_files {
                        format!("Delete Workspace \"{}\"?", dialog.workspace_name)
                    } else {
                        format!("Remove Workspace \"{}\"?", dialog.workspace_name)
                    };
                    super::theme::modal_title(ui, &title);
                    ui.add_space(8.0);
                    let body = if dialog.delete_files {
                        "This permanently deletes the workspace root folder and every \
                         server inside it from disk. This cannot be undone."
                    } else {
                        "This unlinks the workspace root from the registry. Server folders \
                         and all files on disk stay untouched."
                    };
                    super::theme::modal_body(ui, body);
                    ui.add_space(14.0);

                    let count = dialog.server_count;
                    let plural = if count == 1 { "" } else { "s" };
                    Frame::new()
                        .fill(WELL)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Workspace root")
                                    .size(10.5)
                                    .strong()
                                    .color(TEXT_DIM),
                            );
                            ui.add_space(3.0);
                            let path = win_path(&dialog.workspace_path);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(path).monospace().size(11.0).color(TEXT),
                                )
                                .wrap(),
                            );
                            ui.add_space(8.0);
                            if dialog.delete_files {
                                ui.label(
                                    RichText::new(format!(
                                        "{count} server{plural} will be permanently deleted"
                                    ))
                                    .size(11.5)
                                    .strong()
                                    .color(Color32::from_rgb(252, 165, 165)),
                                );
                            } else {
                                ui.label(
                                    RichText::new(format!(
                                        "{count} server{plural} will be unlinked (files stay on disk)"
                                    ))
                                    .size(11.5)
                                    .strong()
                                    .color(TEXT),
                                );
                            }
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} on disk",
                                    bytes_label(dialog.used_bytes)
                                ))
                                .size(11.0)
                                .color(TEXT_MUTED),
                            );
                        });

                    if running {
                        ui.add_space(12.0);
                        Frame::new()
                            .fill(Color32::from_rgb(42, 28, 22))
                            .stroke(Stroke::new(1.0, AMBER.gamma_multiply(0.45)))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "Cannot continue while servers are running. \
                                             Stop every running server in this workspace first.",
                                        )
                                        .size(11.5)
                                        .strong()
                                        .color(AMBER),
                                    )
                                    .wrap(),
                                );
                            });
                    }

                    if dialog.delete_files && !running {
                        ui.add_space(12.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "Type the workspace folder name \"{folder}\" or DELETE to confirm."
                                ))
                                .size(11.5)
                                .color(TEXT_MUTED),
                            )
                            .wrap(),
                        );
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut dialog.confirm)
                                .hint_text(format!("{folder} or DELETE"))
                                .desired_width(f32::INFINITY),
                        );
                    }

                    let delete_files = dialog.delete_files;
                    super::theme::modal_actions(ui, |ui| {
                        let label = if delete_files {
                            "Delete Workspace & Servers"
                        } else {
                            "Remove Workspace"
                        };
                        let kind = if delete_files {
                            super::theme::ModalButtonKind::Danger
                        } else {
                            super::theme::ModalButtonKind::Primary
                        };
                        let confirm = super::theme::modal_button(
                            ui,
                            "hub-workspace-removal-ok",
                            label,
                            kind,
                            can_confirm,
                        );
                        if confirm.clicked() {
                            confirmed = true;
                        }
                        let cancel = super::theme::modal_button(
                            ui,
                            "hub-workspace-removal-cancel",
                            "Cancel",
                            super::theme::ModalButtonKind::Ghost,
                            true,
                        );
                        if cancel.clicked() {
                            dismissed = true;
                        }
                    });
                }),
        )
    } else {
        None
    };

    if confirmed {
        actions.push(Action::RemoveWorkspace {
            path: dialog.workspace_path.clone(),
            delete_files: dialog.delete_files,
        });
    } else if !(dismissed || response.as_ref().is_some_and(|r| r.should_close())) {
        state.settings.removal = Some(dialog);
    }
}

/// One static stat tile in the Free Edition Limits 2×2 grid.
fn stat_tile(ui: &mut egui::Ui, width: f32, label: &str, value: &str) {
    Frame::new()
        .fill(WELL)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width((width - 30.0).max(80.0));
            ui.label(RichText::new(label).size(11.0).color(TEXT_MUTED));
            ui.add_space(4.0);
            ui.label(RichText::new(value).size(15.0).strong().color(TEXT));
        });
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Outer edge of the single Create Server icon picker button.
const ICON_PICKER_SIZE: f32 = 64.0;
/// Tile edge inside the icon picker popover grid.
const ICON_PRESET_TILE_SIZE: f32 = 52.0;
/// Width of the icon picker popover card.
const ICON_POPUP_WIDTH: f32 = 220.0;

/// Cap any create-form dropdown popup to a compact, scrollable height.
fn dropdown_cap(ui: &egui::Ui) -> f32 {
    (ui.ctx().content_rect().height() * 0.4).clamp(200.0, 320.0)
}

/// Minecraft `-rc` / `-pre` builds are prereleases hidden by `Stable only`.
fn is_prerelease_version(version: &str) -> bool {
    let lower = version.to_ascii_lowercase();
    lower.contains("-rc") || lower.contains("-pre")
}

/// Single square server-icon picker button with its preset + Custom... popover.
fn icon_picker(
    ui: &mut egui::Ui,
    panel: &mut CreatePanel,
    busy: bool,
    picked_custom: &mut bool,
) -> egui::Response {
    let id = egui::Id::unique("hub-create-icon-picker");
    let sense = if busy {
        egui::Sense::hover()
    } else {
        egui::Sense::click()
    };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ICON_PICKER_SIZE, ICON_PICKER_SIZE), sense);
    if !busy && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let mut open = panel.icon_picker_open && !busy;
    if !busy && response.clicked() {
        open = !open;
    }
    if open && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        open = false;
    }
    paint_icon_picker(ui, rect, panel, response.hovered() || open);
    let response = response.on_hover_text(
        "Choose a server icon — presets or a local PNG/JPG saved as 64×64 server-icon.png",
    );
    let t = super::theme::anim_bool(
        ui,
        ("hub-icon-picker-open", &id),
        open,
        super::theme::ANIM_POPUP,
    );
    let mut popup_rect = None;
    let mut choose_preset: Option<String> = None;
    let mut pick_custom = false;
    if t > 0.0 {
        let ctx = ui.ctx().clone();
        let popup_w = ICON_POPUP_WIDTH;
        let popup_inner = popup_w - 20.0;
        let screen = ctx.content_rect();
        let margin = 8.0;
        let desired_h = 220.0;
        let below_y = rect.bottom() + 6.0;
        let above_y = rect.top() - 6.0;
        let below_space = (screen.bottom() - margin - below_y).max(0.0);
        let above_space = (above_y - (screen.top() + margin)).max(0.0);
        let place_above = desired_h > below_space && above_space > below_space;
        let anchor_x = rect
            .left()
            .min(screen.right() - margin - popup_w)
            .max(screen.left() + margin);
        let (anchor, pivot, slide) = if place_above {
            (
                egui::pos2(anchor_x, above_y),
                egui::Align2::LEFT_BOTTOM,
                egui::vec2(0.0, 4.0),
            )
        } else {
            (
                egui::pos2(anchor_x, below_y),
                egui::Align2::LEFT_TOP,
                egui::vec2(0.0, -4.0),
            )
        };
        let selected_key = panel.icon.clone();
        let custom_ready = panel.icon == "custom" && panel.custom_preview.is_some();
        let custom_name = panel.custom_icon_name.clone();
        let shown = super::theme::animated_popup(
            &ctx,
            "hub-create-icon-popover",
            t,
            anchor,
            pivot,
            open,
            0.96,
            slide,
            |ui| {
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(49, 61, 80)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(popup_inner);
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        ui.label(
                            RichText::new("Server Icon").size(11.0).strong().color(TEXT_MUTED),
                        );
                        ui.add_space(8.0);
                        for chunk in icons::PRESETS.chunks(3) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                for key in chunk {
                                    let selected = selected_key == *key;
                                    if picker_preset_tile(ui, key, selected).clicked() && !busy {
                                        choose_preset = Some((*key).to_string());
                                    }
                                }
                            });
                            ui.add_space(8.0);
                        }
                        let custom = ui.add_enabled(
                            !busy,
                            egui::Button::new(RichText::new("Custom...").size(12.0).color(TEXT))
                                .fill(CARD_HOVER)
                                .stroke(Stroke::new(1.0, CARD_BORDER_HOVER))
                                .corner_radius(CornerRadius::same(8))
                                .min_size(egui::vec2(popup_inner, 28.0)),
                        );
                        super::theme::hover_polish(ui, "hub-create-icon-custom", &custom, 8);
                        if custom.clicked() && !busy {
                            pick_custom = true;
                        }
                        ui.add_space(6.0);
                        let caption = if custom_ready {
                            format!(
                                "{} · saved as 64×64 server-icon.png",
                                truncate_icon_filename(&custom_name, 18)
                            )
                        } else {
                            "Saved as 64×64 server-icon.png".to_string()
                        };
                        ui.add(
                            egui::Label::new(RichText::new(caption).size(10.5).color(TEXT_DIM))
                                .truncate(),
                        );
                    });
            },
        );
        popup_rect = Some(shown);
    }
    if let Some(key) = choose_preset {
        panel.select_preset(&key);
        open = false;
    }
    if pick_custom {
        open = false;
        *picked_custom = true;
    }
    if open {
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let inside = pointer
            .is_some_and(|p| rect.contains(p) || popup_rect.is_some_and(|r| r.contains(p)));
        let clicked_outside = ui.input(|i| i.pointer.any_click()) && !inside;
        if clicked_outside {
            open = false;
        }
    }
    panel.icon_picker_open = open;
    response
}

/// Paint the picker button surface: selected icon, or a dashed square with `+`.
fn paint_icon_picker(ui: &egui::Ui, rect: egui::Rect, panel: &CreatePanel, active: bool) {
    let radius = CornerRadius::same(10);
    let painter = ui.painter_at(rect);
    let custom_ready = panel.icon == "custom" && panel.custom_preview.is_some();
    let has_icon = custom_ready || icons::is_preset(&panel.icon);
    if has_icon {
        painter.rect(
            rect,
            radius,
            CARD,
            Stroke::new(1.0, if active { TEAL } else { CARD_BORDER_HOVER }),
            egui::StrokeKind::Inside,
        );
        let inner = rect.shrink(4.0);
        if custom_ready {
            if let Some(preview) = panel.custom_preview.as_deref() {
                icons::paint_custom(ui, preview, inner);
            }
        } else {
            icons::paint_preset(ui, &panel.icon, inner);
        }
    } else {
        painter.rect_filled(rect, radius, WELL);
        dashed_border(
            &painter,
            rect.shrink(1.0),
            9.0,
            if active { TEAL } else { CARD_BORDER_HOVER },
            5.0,
            4.0,
        );
        let center = rect.center();
        let arm = 9.0;
        let stroke = Stroke::new(2.0, if active { TEAL } else { TEXT_MUTED });
        painter.line_segment(
            [center - egui::vec2(arm, 0.0), center + egui::vec2(arm, 0.0)],
            stroke,
        );
        painter.line_segment(
            [center - egui::vec2(0.0, arm), center + egui::vec2(0.0, arm)],
            stroke,
        );
    }
}

/// One clickable preset tile in the icon picker popover grid.
fn picker_preset_tile(ui: &mut egui::Ui, key: &str, selected: bool) -> egui::Response {
    let size = ICON_PRESET_TILE_SIZE;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let radius = CornerRadius::same(8);
    let painter = ui.painter_at(rect);
    let stroke = if selected {
        Stroke::new(1.5, TEAL)
    } else if response.hovered() {
        Stroke::new(1.0, CARD_BORDER_HOVER)
    } else {
        Stroke::new(1.0, CARD_BORDER)
    };
    painter.rect(rect, radius, WELL, stroke, egui::StrokeKind::Inside);
    icons::paint_preset(ui, key, rect.shrink(4.0));
    response.on_hover_text(key)
}

/// Full-width Java runtime status bar under the Identity & Engine columns.
fn java_status_bar(
    ui: &mut egui::Ui,
    required: u32,
    runtime_label: Option<&str>,
    runtimes_scanned: bool,
    busy: bool,
    actions: &mut Vec<Action>,
) {
    let (dot, text, color, missing) = if !runtimes_scanned {
        (
            AMBER,
            format!("Java {required} · checking installed JDKs…"),
            TEXT_MUTED,
            false,
        )
    } else if let Some(label) = runtime_label {
        (
            EMERALD,
            format!("Java {required} · ✓ Ready — {label}"),
            TEXT,
            false,
        )
    } else {
        (
            super::theme::RED,
            format!("Java {required} · ✗ not installed — Java {required} required"),
            TEXT,
            true,
        )
    };
    let bar_w = ui.available_width();
    Frame::new()
        .fill(WELL)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width((bar_w - 24.0 - 2.0).max(80.0));
            let inner_w = ui.available_width();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (dot_rect, _) =
                    ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
                ui.painter().circle_filled(
                    egui::pos2(dot_rect.left() + 5.0, dot_rect.center().y),
                    3.5,
                    dot,
                );
                let reserve = if missing { 106.0 } else { 56.0 };
                let text_w = (inner_w - 10.0 - 8.0 - reserve - 8.0).max(40.0);
                let label = ui.add_sized(
                    [text_w, 18.0],
                    egui::Label::new(RichText::new(&text).size(11.5).color(color)).truncate(),
                );
                label.on_hover_text(&text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if missing {
                        let install =
                            link_action(ui, "Install", super::theme::ACCENT_SOFT, !busy);
                        if install.clicked() {
                            actions.push(Action::DownloadJdk(required));
                        }
                        let manage = link_action(ui, "Manage", TEXT_MUTED, !busy);
                        if manage.clicked() {
                            actions.push(Action::SetTab(HubTab::Runtimes));
                        }
                    } else {
                        let manage = link_action(ui, "Manage", TEXT_MUTED, !busy);
                        if manage.clicked() {
                            actions.push(Action::SetTab(HubTab::Runtimes));
                        }
                    }
                });
            });
        });
}

/// Compact frameless action link for the Java status bar.
fn link_action(ui: &mut egui::Ui, label: &str, color: Color32, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(11.5).color(if enabled {
            color
        } else {
            color.gamma_multiply(0.5)
        }))
        .frame(false)
        .min_size(egui::vec2(0.0, 18.0)),
    );
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Keep a picked icon's extension while squeezing a long stem to `max_stem`
/// characters (including the ellipsis), e.g. `Gemini_Generated_Im….png`.
fn truncate_icon_filename(name: &str, max_stem: usize) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 6 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    if stem.chars().count() <= max_stem {
        return name.to_string();
    }
    let kept: String = stem.chars().take(max_stem.saturating_sub(1)).collect();
    format!("{kept}…{ext}")
}

/// Rounded pill used for status, players and the Managed/Linked badge.
fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, fill: Color32, border: Color32) {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(128))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            // Extend keeps a pill one line tall in any layout; truncate lets a
            // narrow row squash it into a tall oval.
            ui.add(egui::Label::new(RichText::new(text).size(10.5).strong().color(fg)).extend());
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
    fn the_search_box_spans_full_width_with_refresh_below() {
        let ctx = egui::Context::default();
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 1)],
        ));

        crate::gui::theme::apply(&ctx);
        for width in [900.0, 1200.0, 1500.0] {
            let mut search_rect = None;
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
                        let mut actions = Vec::new();
                        search_rect = Some(filter_row(ui, &mut state, &mut actions).rect);
                    });
                },
            );
            let search = search_rect.expect("the filter row renders");
            assert!(
                (search.height() - 36.0).abs() < 0.01,
                "search box is 36px tall at {width}px window, got {}",
                search.height()
            );
            assert!(
                search.width() >= width - 80.0,
                "search spans nearly the full pane at {width}px, got {}",
                search.width()
            );
            let texts = painted_texts(&output);
            let refresh = texts
                .iter()
                .find(|(_, _, t)| t.contains("Refresh"))
                .expect("Refresh label");
            assert!(
                refresh.0.y > search.bottom(),
                "Refresh sits below the search row at {width}px"
            );
            assert!(
                refresh.0.x < width * 0.3,
                "Refresh is left-aligned under the search box at {width}px"
            );
            let stats = texts
                .iter()
                .find(|(_, _, t)| t == "1 · 1 · 1 · 0")
                .expect("compact stats pill label");
            assert!(
                (stats.0.y - refresh.0.y).abs() < 12.0,
                "stats pill shares the Refresh row at {width}px"
            );
            assert!(
                stats.0.x > width * 0.5,
                "stats pill sits at the far right of the row at {width}px"
            );
            assert!(
                texts.iter().any(|(_, _, t)| t == "◂"),
                "collapsed pill shows the expand arrow at {width}px"
            );
            output.drop_without_applying_deltas();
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
    /// setup steps, leads with the download as the single primary action,
    /// and shows the empty published-tunnels state.
    #[test]
    fn tunnels_show_the_guided_setup_card_with_every_step() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1200.0));
        let mut at = 0.0f64;
        let mut render = |state: &mut HubState| {
            at += 0.5;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(at),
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
            "Agent Status",
            "Agent not installed",
            "Download playit Agent (exe)",
            "Open tools folder",
            "Scan & Import",
            "Browse...",
            "Published Server Tunnels",
            "No servers yet",
            "Set up Playit.gg tunnels",
            "Step 1 — Get playit.exe (Windows x64)",
            "Playit.gg lets friends join your server over the internet",
            "not the Playit desktop app",
            "Step 2 — Link Your Playit Account (One-Click Claim)",
            "Step 3 — Create Tunnel & Paste Your Join Address",
            "keep the default local address (127.0.0.1:25565) and click Continue",
            "paste it into your server's Overview page",
            "Open Playit Tunnels Page",
        ] {
            assert!(
                joined.contains(expected),
                "missing {expected:?} in:\n{joined}"
            );
        }
        assert!(
            !joined.contains("<workspace>"),
            "the pane blurb speaks human, not placeholder paths:\n{joined}"
        );
        assert!(
            !joined.lines().any(|line| line == "Link Playit Account"),
            "Link is not proposed before the agent exists:\n{joined}"
        );

        // Claim in flight: the agent card surfaces the live status and the
        // claim link, while the steps fold into the reconfigurable header.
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
        assert!(
            joined.lines().any(|line| line == "Link Playit Account"),
            "linking is the single primary next action:\n{joined}"
        );
        assert!(
            joined.contains("Setup & Reconfigure") && !joined.contains("Step 1 —"),
            "the setup steps start collapsed once the agent is ready:\n{joined}"
        );
        assert!(
            joined.contains("1 of 3 steps complete"),
            "only Step 1 is complete:\n{joined}"
        );

        // Expanding shows the emerald checkmark badge on Step 1 only.
        state.playit.setup_open = true;
        let joined = render(&mut state);
        assert!(joined.contains("Step 1 — Get playit.exe (Windows x64)"));
        assert_eq!(
            joined.lines().filter(|line| *line == "✓").count(),
            1,
            "exactly Step 1 carries the completion check:\n{joined}"
        );

        // Account linked: the status stays in one place, so the extra linked
        // pill is gone and the next-step button retires.
        state.playit.claiming = false;
        state.playit.linked = true;
        let joined = render(&mut state);
        assert!(
            !joined.contains("Agent Linked & Connected"),
            "no duplicate linked badge below the buttons:\n{joined}"
        );
        assert!(
            !joined.lines().any(|line| line == "Link Playit Account"),
            "linking is done, so no primary step remains:\n{joined}"
        );
        assert!(
            joined.contains("2 of 3 steps complete"),
            "Steps 1 and 2 are complete:\n{joined}"
        );
    }

    /// Once the agent is ready, the 3-step setup folds into a one-line
    /// "Setup & Reconfigure" header that expands on click; the per-step
    /// completion badges stay intact inside.
    #[test]
    fn ready_agent_collapses_setup_into_setup_and_reconfigure() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1200.0));
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.playit_installed = true;
        state.cards[0].tunnel = "cool-name.joinmc.link".to_string();
        let mut at = 0.0f64;

        let mut frame = |state: &mut HubState, events: Vec<egui::Event>| {
            at += 0.5;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(at),
                    events,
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
        let joined_of = |texts: &[(egui::Pos2, egui::Vec2, String)]| -> String {
            texts
                .iter()
                .map(|(_, _, t)| t.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };

        let texts = frame(&mut state, Vec::new());
        let joined = joined_of(&texts);
        assert!(joined.contains("● Agent Ready"), "agent badge:\n{joined}");
        assert!(
            joined.contains("Setup & Reconfigure"),
            "the collapsed setup toggle is shown:\n{joined}"
        );
        assert!(
            joined.contains("3 of 3 steps complete"),
            "the summary reports every completed step:\n{joined}"
        );
        for hidden in ["Step 1 —", "Step 2 —", "Step 3 —"] {
            assert!(
                !joined.contains(hidden),
                "the setup steps start collapsed ({hidden} painted):\n{joined}"
            );
        }
        assert!(joined.contains("Published Server Tunnels"));
        assert!(
            joined.contains("127.0.0.1:25565"),
            "local address shown:\n{joined}"
        );
        assert!(
            joined.contains("cool-name.joinmc.link"),
            "the per-server row still shows the tunnel:\n{joined}"
        );
        assert!(joined.contains("Tunnel Active"));

        // Clicking the header expands the steps again.
        let (pos, size, _) = texts
            .iter()
            .find(|(_, _, t)| t == "Setup & Reconfigure")
            .expect("setup header painted");
        let at = *pos + *size * 0.5;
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
            frame(&mut state, events);
        }
        assert!(
            state.playit.setup_open,
            "clicking the header expands the setup"
        );
        let joined = joined_of(&frame(&mut state, Vec::new()));
        assert!(joined.contains("Step 1 — Get playit.exe (Windows x64)"));
        assert!(joined.contains("Step 2 — Link Your Playit Account (One-Click Claim)"));
        assert!(joined.contains("Step 3 — Create Tunnel & Paste Your Join Address"));
        assert_eq!(
            joined.lines().filter(|line| *line == "✓").count(),
            3,
            "every finished step carries a check badge:\n{joined}"
        );
    }

    #[test]
    fn playit_setup_accordion_slides_fades_and_rotates_the_chevron_both_ways() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1200.0));
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.playit_installed = true;
        state.cards[0].tunnel = "cool-name.joinmc.link".to_string();
        let mut at = 0.0f64;
        let mut frame = |state: &mut HubState, events: Vec<egui::Event>| -> egui::FullOutput {
            at += 0.03;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(at),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = tunnels(ui, state);
                    });
                },
            )
        };
        fn click_at<F>(state: &mut HubState, frame: &mut F, pos: egui::Pos2)
        where
            F: FnMut(&mut HubState, Vec<egui::Event>) -> egui::FullOutput,
        {
            for events in [
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ] {
                let output = frame(state, events);
                output.drop_without_applying_deltas();
            }
        }

        let closed = frame(&mut state, Vec::new());
        let closed_texts = painted_texts(&closed);
        let closed_y = y_of(&closed_texts, "Published Server Tunnels");
        let closed_axis = chevron_axis(&closed).expect("collapsed chevron painted");
        closed.drop_without_applying_deltas();
        assert!(
            closed_axis.x > 3.0 && closed_axis.y.abs() < 0.5,
            "collapsed chevron points right: {closed_axis:?}"
        );
        let (hpos, hsize, _) = closed_texts
            .iter()
            .find(|(_, _, t)| t == "Setup & Reconfigure")
            .expect("setup header painted")
            .clone();
        let header_center = hpos + hsize * 0.5;

        click_at(&mut state, &mut frame, header_center);
        assert!(state.playit.setup_open, "clicking the header expands");

        let mut saw_mid_fade = false;
        let mut mid_clip: Option<egui::Rect> = None;
        let mut mid_published_y: Option<f32> = None;
        let mut saw_mid_rotation = false;
        let mut final_details: Option<(egui::Rect, f32)> = None;
        let mut final_published_y = closed_y;
        let mut final_axis = closed_axis;
        let mut last_texts = Vec::new();
        for _ in 0..15 {
            let output = frame(&mut state, Vec::new());
            let texts = painted_texts(&output);
            let published_y = texts
                .iter()
                .find(|(_, _, t)| t == "Published Server Tunnels")
                .map(|(p, _, _)| p.y);
            if let Some((_, clip, alpha)) =
                painted_text_details(&output, "Step 1 — Get playit.exe (Windows x64)")
            {
                if alpha > 0.0 && alpha < 0.999 {
                    saw_mid_fade = true;
                    mid_clip.get_or_insert(clip);
                    if let Some(py) = published_y {
                        if py > closed_y + 2.0 {
                            mid_published_y.get_or_insert(py);
                        }
                    }
                }
                final_details = Some((clip, alpha));
            }
            if let Some(axis) = chevron_axis(&output) {
                if axis.x > 0.5 && axis.y > 0.5 {
                    saw_mid_rotation = true;
                }
                final_axis = axis;
            }
            if let Some(py) = published_y {
                final_published_y = py;
            }
            last_texts = texts;
            output.drop_without_applying_deltas();
        }

        assert!(saw_mid_fade, "expanding body fades in");
        let (final_clip, final_alpha) =
            final_details.expect("expanded setup body paints its steps");
        assert!(
            (final_alpha - 1.0).abs() < 0.01,
            "expanded body reaches full opacity, got {final_alpha}"
        );
        let mid_clip = mid_clip.expect("mid-expand clip rect");
        assert!(
            mid_clip.height() < final_clip.height() - 20.0,
            "body is clipped while sliding open ({}px vs {}px)",
            mid_clip.height(),
            final_clip.height()
        );
        let mid_y = mid_published_y.expect("sections below slide down");
        assert!(
            final_published_y > mid_y + 5.0,
            "sections below move down as the body expands ({mid_y} → {final_published_y})"
        );
        assert!(saw_mid_rotation, "chevron rotates through a mid angle");
        assert!(
            final_axis.x.abs() < 0.5 && final_axis.y > 3.0,
            "expanded chevron points down: {final_axis:?}"
        );

        let (hpos, hsize, _) = last_texts
            .iter()
            .find(|(_, _, t)| t == "Setup & Reconfigure")
            .expect("setup header still painted")
            .clone();
        click_at(&mut state, &mut frame, hpos + hsize * 0.5);
        assert!(!state.playit.setup_open, "second click collapses");

        let mut closing_painted = false;
        let mut closing_fade = false;
        let mut gone = false;
        let mut closing_axis = final_axis;
        for _ in 0..20 {
            let output = frame(&mut state, Vec::new());
            let step = painted_text_details(&output, "Step 1 — Get playit.exe (Windows x64)");
            if let Some((_, _, alpha)) = step {
                closing_painted = true;
                closing_fade |= alpha > 0.0 && alpha < 0.999;
            }
            if let Some(axis) = chevron_axis(&output) {
                closing_axis = axis;
            }
            let gone_now = step.is_none();
            output.drop_without_applying_deltas();
            if gone_now {
                gone = true;
                break;
            }
        }
        assert!(
            closing_painted,
            "closing body keeps painting while it shrinks"
        );
        assert!(closing_fade, "closing body fades out");
        assert!(gone, "collapsed body unmounts after the animation");
        assert!(
            closing_axis.x > 3.0 && closing_axis.y.abs() < 0.5,
            "chevron rotates back to pointing right: {closing_axis:?}"
        );
    }

    /// The Agent Status actions commit exactly the actions the app wires to
    /// the worker (import, claim, reveal) and the browser (download, tunnels).
    #[test]
    fn the_setup_buttons_commit_their_actions() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1200.0));
        let workspace = Workspace {
            name: "Default".to_string(),
            path: PathBuf::from("C:/ws"),
        };
        let mut missing = HubState {
            workspace: workspace.clone(),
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

        // Missing agent: Download is the primary next action; the utility
        // actions and the tunnels page stay reachable.
        let texts = render(&mut missing);
        assert!(
            !texts.iter().any(|(_, _, t)| t == "Link Playit Account"),
            "Link is not offered before the agent exists"
        );
        let out = click(
            &mut missing,
            button_at(&texts, "Download playit Agent (exe)"),
        );
        assert_eq!(
            out,
            vec![Action::OpenUrl(PLAYIT_AGENT_DOWNLOAD_URL.to_string())],
            "console agent download wiring"
        );

        let texts = render(&mut missing);
        let out = click(&mut missing, button_at(&texts, "Scan & Import"));
        assert_eq!(out, vec![Action::ScanImportPlayit], "scan button wiring");

        let out = click(&mut missing, button_at(&texts, "Open tools folder"));
        assert_eq!(
            out,
            vec![Action::RevealPath("C:\\ws\\tools".to_string())],
            "tools folder wiring"
        );

        let out = click(&mut missing, button_at(&texts, "Open Playit Tunnels Page"));
        assert_eq!(
            out,
            vec![Action::OpenUrl(PLAYIT_TUNNELS_URL.to_string())],
            "tunnels page wiring"
        );

        // Agent ready, account not claimed yet: Link becomes the primary.
        let mut ready = HubState {
            playit_installed: true,
            workspace,
            ..HubState::default()
        };
        let texts = render(&mut ready);
        assert!(
            !texts
                .iter()
                .any(|(_, _, t)| t == "Download playit Agent (exe)"),
            "the download step stands down once the agent is ready"
        );
        let out = click(&mut ready, button_at(&texts, "Link Playit Account"));
        assert_eq!(out, vec![Action::ClaimPlayit], "claim button wiring");
    }

    /// The tunnel-row status badge is a fixed 24px pill that lines up with
    /// the Copy / Playit buttons instead of stretching to the row height.
    #[test]
    fn standby_badge_stays_compact_and_aligned_in_tunnel_rows() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1200.0));
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha",
            ServerKind::Managed,
            ServerState::Offline,
        )]);
        state.playit_installed = true;
        state.cards[0].playit = true;
        state.cards[0].tunnel = "cool-name.joinmc.link".to_string();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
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
        fn rects(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
            match shape {
                egui::Shape::Rect(r) => out.push(r.rect),
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        rects(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut painted_rects = Vec::new();
        for clipped in &output.shapes {
            rects(&clipped.shape, &mut painted_rects);
        }
        output.drop_without_applying_deltas();

        let center_of = |needle: &str| -> egui::Pos2 {
            texts
                .iter()
                .find(|(_, _, t)| t == needle)
                .map(|(pos, size, _)| *pos + *size * 0.5)
                .unwrap_or_else(|| panic!("label not painted: {needle:?}"))
        };
        let badge_center = center_of("○ Standby");
        let smallest_badge_rect = painted_rects
            .iter()
            .filter(|r| r.contains(badge_center))
            .min_by(|a, b| a.height().partial_cmp(&b.height()).unwrap())
            .expect("badge background painted");
        assert!(
            (22.0..=25.0).contains(&smallest_badge_rect.height()),
            "badge stays compact, got {}px tall",
            smallest_badge_rect.height()
        );
        for button in ["Copy", "Playit: on"] {
            let dy = (center_of(button).y - badge_center.y).abs();
            assert!(
                dy <= 2.0,
                "{button} and the badge share a baseline, off by {dy}px"
            );
        }
    }

    /// Each tunnel row's Copy button puts its public address on the clipboard;
    /// Copy stays inert without a public address.
    #[test]
    fn tunnel_copy_controls_copy_the_right_address() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1200.0));
        let render = |state: &mut HubState, events: Vec<egui::Event>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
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
            let copied: Vec<String> = output
                .platform_output
                .commands
                .iter()
                .filter_map(|c| match c {
                    egui::OutputCommand::CopyText(text) => Some(text.clone()),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            (texts, copied)
        };
        let copy_at = |state: &mut HubState, at: egui::Pos2| -> Vec<String> {
            let mut copied = Vec::new();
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
                copied.extend(render(state, events).1);
            }
            copied
        };
        let text_at = |texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str| -> egui::Pos2 {
            let (pos, size) = texts
                .iter()
                .find(|(_, _, t)| t.as_str() == needle)
                .map(|(p, s, _)| (*p, *s))
                .unwrap_or_else(|| panic!("clickable label not painted: {needle:?}"));
            pos + size * 0.5
        };

        // A published tunnel row's Copy button copies the public address.
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.playit_installed = true;
        state.cards[0].tunnel = "cool-name.joinmc.link".to_string();
        let (texts, _) = render(&mut state, Vec::new());
        let copied = copy_at(&mut state, text_at(&texts, "Copy"));
        assert_eq!(copied, vec!["cool-name.joinmc.link".to_string()]);

        // The button confirms with a green ✓ Copied and stays inert while
        // the confirmation is up.
        let (texts, _) = render(&mut state, Vec::new());
        assert!(
            texts.iter().any(|(_, _, t)| t == "✓ Copied"),
            "Copy button confirms with ✓ Copied"
        );
        assert!(!texts.iter().any(|(_, _, t)| t == "Copy"));
        let copied = copy_at(&mut state, text_at(&texts, "✓ Copied"));
        assert!(copied.is_empty(), "Copied button is inert during cooldown");

        // Once the cooldown lapses it reverts to Copy.
        state.tunnel_copied = Some((
            "alpha".to_string(),
            std::time::Instant::now() - std::time::Duration::from_millis(1),
        ));
        let (texts, _) = render(&mut state, Vec::new());
        assert!(texts.iter().any(|(_, _, t)| t == "Copy"));
        assert!(!texts.iter().any(|(_, _, t)| t == "✓ Copied"));

        // No public address yet: Copy is present but stays inert.
        state.tunnel_copied = None;
        state.cards[0].tunnel.clear();
        let (texts, _) = render(&mut state, Vec::new());
        let copied = copy_at(&mut state, text_at(&texts, "Copy"));
        assert!(copied.is_empty(), "disabled Copy must not copy anything");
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
    fn clicking_the_card_body_does_nothing_and_open_dashboard_is_dedicated() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Offline, 0)],
        ));
        let card = state.cards[0].clone();
        let mut actions = Vec::new();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let mut at = 0.0f64;

        let frame = |ctx: &egui::Context,
                     state: &mut HubState,
                     actions: &mut Vec<Action>,
                     events: Vec<egui::Event>,
                     at: &mut f64,
                     texts_out: &mut Vec<(egui::Pos2, egui::Vec2, String)>| {
            *at += 0.5;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(*at),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        server_card(ui, &card, state, actions);
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            *texts_out = texts;
        };

        let mut texts = Vec::new();
        frame(
            &ctx,
            &mut state,
            &mut actions,
            Vec::new(),
            &mut at,
            &mut texts,
        );
        actions.clear();

        // Clicking the card's empty body (the icon area) does nothing.
        let empty = egui::pos2(screen.center().x - 400.0, 120.0);
        for events in [
            vec![
                egui::Event::PointerMoved(empty),
                egui::Event::PointerButton {
                    pos: empty,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerButton {
                pos: empty,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            frame(&ctx, &mut state, &mut actions, events, &mut at, &mut texts);
        }
        assert!(
            actions.is_empty(),
            "empty card space is inert, got {actions:?}"
        );

        // Open Dashboard remains the dedicated way into the dashboard.
        let click_text = |ctx: &egui::Context,
                          state: &mut HubState,
                          actions: &mut Vec<Action>,
                          at: &mut f64,
                          texts: &mut Vec<(egui::Pos2, egui::Vec2, String)>,
                          needle: &str| {
            let (pos, size, _) = texts
                .iter()
                .find(|(_, _, t)| t == needle)
                .unwrap_or_else(|| panic!("missing button label {needle:?}"))
                .clone();
            let click = pos + size * 0.5;
            for events in [
                vec![
                    egui::Event::PointerMoved(click),
                    egui::Event::PointerButton {
                        pos: click,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos: click,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ] {
                frame(ctx, state, actions, events, at, texts);
            }
        };
        click_text(
            &ctx,
            &mut state,
            &mut actions,
            &mut at,
            &mut texts,
            "Open Dashboard",
        );
        assert_eq!(actions, vec![Action::Open("alpha".to_string())]);
        assert_eq!(state.tab, HubTab::Projects);

        // The ••• menu toggles on its own click.
        actions.clear();
        click_text(&ctx, &mut state, &mut actions, &mut at, &mut texts, "•••");
        assert_eq!(state.card_menu.as_deref(), Some("alpha"));
    }

    #[test]
    fn a_focused_snapshot_never_outlines_the_card_in_teal() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = HubState::default();
        let mut snap = snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 1)],
        );
        snap.focused = Some("alpha".to_string());
        state.apply(snap);
        assert_eq!(state.focused.as_deref(), Some("alpha"));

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
                    let card = state.cards[0].clone();
                    server_card(ui, &card, &mut state, &mut Vec::new());
                });
            },
        );
        let styles = painted_rect_styles(&output);
        output.drop_without_applying_deltas();

        let (_, _, fill, _) = styles
            .iter()
            .find(|(r, rad, _, _)| *rad == 14 && (r.height() - CARD_HEIGHT).abs() < 0.5)
            .cloned()
            .expect("server card plate");
        let (_, _, _, stroke) = styles
            .iter()
            .find(|(r, rad, _, stroke)| {
                *rad == 14
                    && (r.height() - CARD_HEIGHT).abs() < 0.5
                    && stroke.color != Color32::TRANSPARENT
            })
            .cloned()
            .expect("server card outline");
        assert_eq!(fill, CARD, "resting card fill stays neutral");
        assert_eq!(
            stroke.color, CARD_BORDER,
            "a focused snapshot must not paint a persistent teal outline"
        );
        assert_eq!(stroke.width, 1.0);
    }

    #[test]
    fn card_hover_border_appears_and_clears_immediately() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha",
            ServerKind::Managed,
            ServerState::Offline,
        )]);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let card = state.cards[0].clone();
        let mut render = |events: Vec<egui::Event>| -> Vec<(egui::Rect, u8, Color32, Stroke)> {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        server_card(ui, &card, &mut state, &mut Vec::new());
                    });
                },
            );
            let styles = painted_rect_styles(&output);
            output.drop_without_applying_deltas();
            styles
        };
        let card_plate = |styles: &[(egui::Rect, u8, Color32, Stroke)]| {
            styles
                .iter()
                .find(|(r, rad, _, _)| *rad == 14 && (r.height() - CARD_HEIGHT).abs() < 0.5)
                .cloned()
                .expect("server card plate")
        };
        let card_outline = |styles: &[(egui::Rect, u8, Color32, Stroke)]| {
            styles
                .iter()
                .find(|(r, rad, _, stroke)| {
                    *rad == 14
                        && (r.height() - CARD_HEIGHT).abs() < 0.5
                        && stroke.color != Color32::TRANSPARENT
                })
                .cloned()
                .expect("server card outline")
        };

        let initial = render(Vec::new());
        let (rect, _, fill, _) = card_plate(&initial);
        let (_, _, _, stroke) = card_outline(&initial);
        assert_eq!(fill, CARD);
        assert_eq!(stroke.color, CARD_BORDER);

        let inside = rect.min + egui::vec2(10.0, 10.0);
        let hovered = render(vec![egui::Event::PointerMoved(inside)]);
        let (_, _, fill, _) = card_plate(&hovered);
        let (_, _, _, stroke) = card_outline(&hovered);
        assert_eq!(fill, CARD_HOVER, "hovered card fill");
        assert_eq!(stroke.color, CARD_BORDER_HOVER, "subtle hover border");

        let outside = egui::pos2(screen.max.x - 4.0, screen.max.y - 4.0);
        let cleared = render(vec![egui::Event::PointerMoved(outside)]);
        let (_, _, fill, _) = card_plate(&cleared);
        let (_, _, _, stroke) = card_outline(&cleared);
        assert_eq!(fill, CARD, "hover fill clears when the cursor leaves");
        assert_eq!(
            stroke.color, CARD_BORDER,
            "hover border clears immediately when the cursor leaves"
        );
    }

    #[test]
    fn card_menu_is_compact_and_right_aligned_under_the_dots_button() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha",
            ServerKind::Managed,
            ServerState::Offline,
        )]);
        state.card_menu = Some("alpha".to_string());
        let card = state.cards[0].clone();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let mut at = 10.0f64;
        let mut frame = || {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(at),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        server_card(ui, &card, &mut state, &mut Vec::new());
                    });
                },
            );
            at += 1.0;
            let styles = painted_rect_styles(&output);
            let rects = painted_rects(&output);
            let texts = painted_texts(&output);
            let lines = painted_line_segments(&output);
            output.drop_without_applying_deltas();
            (styles, rects, texts, lines)
        };
        // The first frame sizes the floating Area; it paints on the next pass.
        let _ = frame();
        let (styles, rects, texts, lines) = frame();

        let (card_rect, _, _, _) = styles
            .iter()
            .find(|(r, rad, _, _)| *rad == 14 && (r.height() - CARD_HEIGHT).abs() < 0.5)
            .cloned()
            .expect("card plate");
        let (menu_rect, _, _, _menu_stroke) = styles
            .iter()
            .find(|(_, rad, _, stroke)| *rad == 12 && stroke.color == Color32::from_rgb(49, 64, 86))
            .cloned()
            .unwrap_or_else(|| panic!("card menu frame; styles: {styles:#?}; texts: {texts:#?}"));

        let buttons: Vec<egui::Rect> = rects
            .iter()
            .filter(|(r, rad, fill)| {
                *rad == 10 && (r.height() - 34.0).abs() < 0.5 && *fill != Color32::TRANSPARENT
            })
            .map(|(r, _, _)| *r)
            .collect();
        assert_eq!(buttons.len(), 2, "Open Dashboard + •••");
        let menu_button = buttons
            .iter()
            .max_by(|a, b| a.min.x.total_cmp(&b.min.x))
            .copied()
            .expect("••• button");

        assert!(
            (170.0..=200.0).contains(&menu_rect.width()),
            "menu stays compact, got {}px",
            menu_rect.width()
        );
        assert!(
            (menu_rect.width() - CARD_MENU_WIDTH).abs() <= 0.5,
            "menu width matches the fit-to-content constant, got {}px",
            menu_rect.width()
        );
        assert!(
            (menu_rect.height() - 119.0).abs() <= 1.0,
            "menu rows stay compact, got {}px tall",
            menu_rect.height()
        );
        assert!(
            (menu_rect.right() - menu_button.right()).abs() <= 0.5,
            "menu right edge {} must be flush with ••• right edge {}",
            menu_rect.right(),
            menu_button.right()
        );
        assert!(
            menu_rect.right() <= card_rect.right(),
            "menu never spills past the card border"
        );
        assert!(
            (menu_rect.top() - (menu_button.bottom() + 6.0)).abs() <= 0.5,
            "menu hangs just below the ••• button"
        );

        let center_y = |label: &str| -> f32 {
            texts
                .iter()
                .find(|(_, _, t)| t == label)
                .map(|(p, s, _)| p.y + s.y * 0.5)
                .unwrap_or_else(|| panic!("menu label painted: {label}"))
        };
        let copy_y = center_y("Copy Folder Path");
        let unlink_y = center_y("Unlink Server");
        let divider_y = lines
            .iter()
            .find_map(|points| {
                let mid = egui::pos2(
                    (points[0].x + points[1].x) * 0.5,
                    (points[0].y + points[1].y) * 0.5,
                );
                ((points[0].y - points[1].y).abs() < 0.01 && menu_rect.contains(mid))
                    .then_some(mid.y)
            })
            .expect("menu divider line");
        let above = divider_y - copy_y;
        let below = unlink_y - divider_y;
        assert!(
            (above - below).abs() <= 0.75,
            "divider has consistent padding above/below ({above}px vs {below}px)"
        );
        assert!(
            (unlink_y - copy_y - 33.0).abs() <= 1.0,
            "tight rows around the divider, got {}px",
            unlink_y - copy_y
        );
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
    fn workspace_popup_animates_open_and_closes_on_outside_click() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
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
        let mut actions = Vec::new();
        let mut at = 0.0f64;
        let mut frame = |state: &mut HubState,
                         actions: &mut Vec<Action>,
                         events: Vec<egui::Event>|
         -> egui::FullOutput {
            at += 0.03;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(at),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        header(ui, state, actions);
                    });
                },
            )
        };

        let closed = frame(&mut state, &mut actions, Vec::new());
        assert!(
            painted_text_details(&closed, "WORKSPACES").is_none(),
            "closed workspace menu paints nothing"
        );
        closed.drop_without_applying_deltas();

        state.ws_menu_open = true;
        let mut saw_scale = false;
        let mut saw_fade = false;
        let mut settled = false;
        for _ in 0..20 {
            let output = frame(&mut state, &mut actions, Vec::new());
            if let Some((xf, _clip, alpha)) = painted_text_details(&output, "WORKSPACES") {
                if xf.scaling > 0.92 && xf.scaling < 0.999 {
                    saw_scale = true;
                    saw_fade |= alpha > 0.0 && alpha < 0.999;
                }
                if xf == egui::emath::TSTransform::IDENTITY && (alpha - 1.0).abs() < 0.01 {
                    settled = true;
                    output.drop_without_applying_deltas();
                    break;
                }
            }
            output.drop_without_applying_deltas();
        }
        assert!(saw_scale, "workspace popup grows from 0.92→1.0");
        assert!(saw_fade, "workspace popup fades in");
        assert!(settled, "workspace popup settles at full size");

        let away = egui::pos2(20.0, 820.0);
        for events in [
            vec![
                egui::Event::PointerMoved(away),
                egui::Event::PointerButton {
                    pos: away,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerButton {
                pos: away,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let output = frame(&mut state, &mut actions, events);
            output.drop_without_applying_deltas();
        }
        assert!(
            !state.ws_menu_open,
            "outside click closes the workspace menu"
        );

        let mut still_painted = false;
        let mut saw_shrink = false;
        let mut saw_fade_out = false;
        let mut unmounted = false;
        for _ in 0..20 {
            let output = frame(&mut state, &mut actions, Vec::new());
            match painted_text_details(&output, "WORKSPACES") {
                Some((xf, _clip, alpha)) => {
                    still_painted = true;
                    if xf.scaling > 0.91 && xf.scaling < 0.999 {
                        saw_shrink = true;
                        saw_fade_out |= alpha > 0.0 && alpha < 0.999;
                    }
                }
                None => {
                    unmounted = true;
                    output.drop_without_applying_deltas();
                    break;
                }
            }
            output.drop_without_applying_deltas();
        }
        assert!(still_painted, "closing popup paints while shrinking back");
        assert!(saw_shrink, "closing popup scales back toward 0.92");
        assert!(saw_fade_out, "closing popup fades out");
        assert!(unmounted, "closing popup unmounts after the animation");
    }

    #[test]
    fn workspace_popup_is_compact_and_right_aligned_under_the_button() {
        for width in [1400.0f32, 900.0] {
            let ctx = egui::Context::default();
            crate::gui::theme::apply(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0));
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
            let mut actions = Vec::new();
            let mut at = 0.0f64;
            let render = |state: &mut HubState,
                          actions: &mut Vec<Action>,
                          at: &mut f64|
             -> (
                Vec<(egui::Rect, u8, Color32, egui::Stroke)>,
                Vec<(egui::Pos2, egui::Vec2, String)>,
            ) {
                *at += 1.0;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(*at),
                        ..Default::default()
                    },
                    |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        egui::CentralPanel::default().show(ui, |ui| {
                            header(ui, state, actions);
                        });
                    },
                );
                let styles = painted_rect_styles(&output);
                let texts = painted_texts(&output);
                output.drop_without_applying_deltas();
                (styles, texts)
            };
            // The first frame sizes the floating Area; it paints on the next.
            let _ = render(&mut state, &mut actions, &mut at);
            let (styles, texts) = render(&mut state, &mut actions, &mut at);

            let (tpos, tsize, _) = texts
                .iter()
                .find(|(_, _, t)| t.contains("Workspace: Default"))
                .expect("workspace trigger label painted")
                .clone();
            let trigger_center = tpos + tsize * 0.5;
            let (button, _, _, _) = styles
                .iter()
                .find(|(r, rad, _, _)| *rad == 10 && r.contains(trigger_center))
                .cloned()
                .expect("workspace trigger button");
            let (menu, _, _, _) = styles
                .iter()
                .find(|(_, rad, _, stroke)| {
                    *rad == 12 && stroke.color == Color32::from_rgb(49, 64, 86)
                })
                .cloned()
                .expect("workspace popup frame");

            assert!(
                (280.0..=320.0).contains(&menu.width())
                    && (menu.width() - WORKSPACE_MENU_WIDTH).abs() <= 0.75,
                "popup stays compact at {width}px window, got {}px",
                menu.width()
            );
            assert!(
                (menu.right() - button.right()).abs() <= 0.75,
                "popup right edge {} is flush with trigger right edge {}",
                menu.right(),
                button.right()
            );
            assert!(
                (menu.top() - (button.bottom() + 6.0)).abs() <= 0.75,
                "popup hangs just below the trigger"
            );
            assert!(
                menu.left() >= screen.left() && menu.right() <= screen.right(),
                "popup stays inside the window at {width}px: {menu:?}"
            );

            for label in ["New workspace name", "Create"] {
                let (pos, size, _) = texts
                    .iter()
                    .find(|(_, _, t)| t == label)
                    .unwrap_or_else(|| panic!("{label:?} missing from create row"));
                let text_rect = egui::Rect::from_min_size(*pos, *size);
                assert!(
                    menu.contains_rect(text_rect),
                    "{label:?} stays inside the compact popup ({text_rect:?} in {menu:?})"
                );
            }
        }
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
                        action = sidebar(
                            ui,
                            &mut state,
                            1,
                            crate::gui::sidebar::SidebarLayout::full(),
                        );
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
    fn re_clicking_the_active_sidebar_tab_is_a_no_op() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 900.0));
        let mut state = HubState::default();

        let render = |state: &mut HubState,
                      events: Vec<egui::Event>|
         -> (Option<Action>, Vec<(egui::Pos2, egui::Vec2, String)>) {
            let mut action = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        action = sidebar(ui, state, 0, crate::gui::sidebar::SidebarLayout::full());
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            (action, texts)
        };

        let (action, texts) = render(&mut state, Vec::new());
        assert!(action.is_none(), "rendering alone never picks a tab");
        let pos = {
            let (p, size, _) = texts
                .iter()
                .find(|(_, _, t)| t == "Java Runtimes")
                .expect("sidebar paints the Java Runtimes item");
            *p + *size * 0.5
        };

        let click = |state: &mut HubState| -> Option<Action> {
            let mut action = None;
            for events in [
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ] {
                let (picked, _) = render(state, events);
                if picked.is_some() {
                    action = picked;
                }
            }
            action
        };

        assert_eq!(
            click(&mut state),
            Some(Action::SetTab(HubTab::Runtimes)),
            "clicking Java Runtimes from another tab requests the switch"
        );
        state.tab = HubTab::Runtimes;
        assert_eq!(
            click(&mut state),
            None,
            "clicking the already-active Java Runtimes tab is a no-op"
        );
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
        assert!(!state.running_at_cap(), "nothing is running yet");

        state.apply(snapshot(
            vec![
                entry("alpha", "Alpha", ServerKind::Managed),
                entry("beta", "Beta", ServerKind::Managed),
            ],
            vec![status("alpha", ServerState::Online, 0)],
        ));
        assert!(!state.at_cap(), "server folders are unlimited");
        assert!(state.running_at_cap(), "one running server fills the slot");
        assert!(!state.start_blocked(&state.cards[0]), "online card stays active");
        assert!(
            state.start_blocked(&state.cards[1]),
            "the other offline server's Start stands down while one is running"
        );
        assert_eq!(
            state.cap_banner(),
            "Free Edition allows 1 running server at a time — stop the active server \
             before starting another."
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

        // Empty workspace: the centered empty-state card owns both buttons.
        let label_centers = |ctx: &egui::Context,
                             state: &mut HubState,
                             actions: &mut Vec<Action>|
         -> Vec<(egui::Pos2, String)> {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        *actions = projects(ui, state);
                    });
                },
            );
            let found = painted_texts(&output)
                .into_iter()
                .map(|(p, s, t)| (p + s * 0.5, t))
                .collect();
            output.drop_without_applying_deltas();
            found
        };
        let labels = label_centers(&ctx, &mut state, &mut actions);
        let create_at = labels
            .iter()
            .find(|(_, t)| t == "+ Create Server")
            .map(|(p, _)| *p)
            .expect("+ Create Server is clickable below the cap");
        let import_at = labels
            .iter()
            .find(|(_, t)| t == "Import Existing Folder…")
            .map(|(p, _)| *p)
            .expect("Import Existing Folder… is clickable below the cap");
        assert_eq!(
            click(&ctx, &mut state, &mut actions, create_at),
            vec![Action::OpenCreate]
        );
        assert_eq!(
            click(&ctx, &mut state, &mut actions, import_at),
            vec![Action::OpenImport]
        );

        // One existing server no longer caps creation: the bottom strip keeps
        // both actions enabled so more servers can be created or imported.
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![],
        ));
        let labels = label_centers(&ctx, &mut state, &mut actions);
        let more_create = labels
            .iter()
            .find(|(_, t)| t == "+ Create Server")
            .map(|(p, _)| *p)
            .expect("+ Create Server stays in the bottom strip");
        let more_import = labels
            .iter()
            .find(|(_, t)| t == "Import Existing Folder…")
            .map(|(p, _)| *p)
            .expect("Import Existing Folder… stays in the bottom strip");
        assert_eq!(
            click(&ctx, &mut state, &mut actions, more_create),
            vec![Action::OpenCreate],
            "server creation stays available alongside an existing server"
        );
        assert_eq!(
            click(&ctx, &mut state, &mut actions, more_import),
            vec![Action::OpenImport],
            "import stays available alongside an existing server"
        );
    }

    /// With a running server the Projects screen still lists its card, folds
    /// its kind into the meta line and shows the running-server notice, while
    /// an empty workspace keeps its centered CTA.
    #[test]
    fn the_capped_projects_screen_drops_the_create_tile_and_tidies_copy() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let render = |state: &mut HubState| -> Vec<String> {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = projects(ui, state);
                    });
                },
            );
            let texts: Vec<String> = painted_texts(&output)
                .into_iter()
                .map(|(_, _, t)| t)
                .collect();
            output.drop_without_applying_deltas();
            texts
        };

        // Empty workspace: the centered empty-state CTA stays.
        let mut empty = HubState::default();
        let texts = render(&mut empty);
        assert!(texts
            .iter()
            .any(|t| t == "No servers in this workspace yet"));
        assert!(texts.iter().any(|t| t == "+ Create Server"));

        // One running server shows the concurrency notice, not a creation cap.
        let mut state = state_with(vec![card(
            "creative",
            "creative",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        let texts = render(&mut state);
        assert!(!state.at_cap(), "creating more servers remains allowed");
        assert!(state.running_at_cap());
        let joined = texts.join("\n");
        for gone in ["Start Setup", "Auto-Java 8-25", "Create Server"] {
            assert!(
                !texts.iter().any(|t| t == gone),
                "no extra create tile beside the server row (found {gone:?}):\n{joined}"
            );
        }
        assert!(texts.iter().any(|t| t == "creative"), "server card painted");
        assert!(
            joined.contains("Paper 1.21.11 (build 132) • Java 21 · Managed"),
            "kind folded into the metadata line:\n{joined}"
        );
        assert!(
            !joined.contains("Managed Workspace Server"),
            "the standalone managed pill is gone:\n{joined}"
        );
        assert!(
            joined.contains("1 · 1 · 1 · 0"),
            "compact stats pill shows the workspace counts:\n{joined}"
        );
        assert!(
            texts.iter().any(|t| t == "+ Create Server")
                && texts.iter().any(|t| t == "Import Existing Folder…"),
            "bottom create/import actions stay available"
        );
        assert!(
            joined.contains("Free Edition allows 1 running server at a time"),
            "amber running-server notice shown"
        );
    }

    /// Every server is a full-width horizontal row that tracks the pane width
    /// as the window is dragged wider, instead of a fixed-width square card.
    #[test]
    fn resizing_wider_never_shrinks_a_server_card() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = state_with(vec![
            card(
                "creative",
                "creative",
                ServerKind::Managed,
                ServerState::Online,
            ),
            card(
                "survival",
                "survival",
                ServerKind::Managed,
                ServerState::Offline,
            ),
        ]);
        let rows_at = |state: &mut HubState, width: f32| -> Vec<f32> {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = projects(ui, state);
                    });
                },
            );
            let widths: Vec<f32> = painted_rects(&output)
                .iter()
                .filter(|(r, rad, fill)| {
                    *rad == 14 && (r.height() - SERVER_ROW_HEIGHT).abs() < 0.5 && *fill == CARD
                })
                .map(|(r, _, _)| r.width())
                .collect();
            output.drop_without_applying_deltas();
            widths
        };

        let mut prev_w = 0.0f32;
        for step in 0..=40 {
            let width = 700.0 + step as f32 * 25.0;
            let rows = rows_at(&mut state, width);
            assert_eq!(rows.len(), 2, "both servers paint as rows at {width}px");
            for row_w in &rows {
                assert!(
                    *row_w <= width + 0.5,
                    "row fits the pane at {width}px, got {row_w}px"
                );
                assert!(
                    (*row_w - rows[0]).abs() < 0.5,
                    "rows share the full pane width at {width}px: {rows:?}"
                );
            }
            assert!(
                rows[0] + 0.5 >= prev_w,
                "row shrank from {prev_w}px to {}px when the window widened to {width}px",
                rows[0]
            );
            prev_w = rows[0];
        }
        assert!(
            (prev_w - (700.0 + 40.0 * 25.0)).abs() < 24.0,
            "wide rows fill the pane instead of capping at a square card width, got {prev_w}px"
        );
    }

    /// A lone server at the edition cap spans the full pane width as one
    /// horizontal row instead of a narrow vertical card on the left half.
    #[test]
    fn a_single_server_spans_the_full_hub_width() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let mut state = state_with(vec![card(
            "creative",
            "creative",
            ServerKind::Managed,
            ServerState::Offline,
        )]);
        let mut pane_w = 0.0f32;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    pane_w = ui.available_width();
                    let _ = projects(ui, &mut state);
                });
            },
        );
        let texts = painted_texts(&output);
        let rects = painted_rects(&output);
        output.drop_without_applying_deltas();

        let title_x = texts
            .iter()
            .find(|(_, _, t)| t == "Projects")
            .map(|(p, _, _)| p.x)
            .expect("Projects title painted");
        let row = rects
            .iter()
            .find(|(r, rad, fill)| {
                *rad == 14 && (r.height() - SERVER_ROW_HEIGHT).abs() < 0.5 && *fill == CARD
            })
            .map(|(r, _, _)| *r)
            .expect("single server paints a horizontal row");
        assert!(
            (row.left() - title_x).abs() <= 1.0,
            "the row starts on the column axis: row {} vs title {title_x}",
            row.left()
        );
        assert!(
            (row.width() - pane_w).abs() <= 1.0,
            "the row spans the full pane width ({pane_w}px), got {}px",
            row.width()
        );
        assert!(
            !rects.iter().any(|(r, rad, fill)| {
                *rad == 14 && (r.height() - CARD_HEIGHT).abs() < 0.5 && *fill == CARD
            }),
            "no narrow vertical server card is stranded beside the row"
        );
    }

    /// All six Hub tabs stretch edge-to-edge across the full pane width at
    /// both default and maximized sizes: every title lands on the same X, and
    /// the amber running-server banner spans that same full width where shown.
    #[test]
    fn every_hub_tab_fills_the_full_pane_width() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = state_with(vec![card(
            "creative",
            "creative",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.migration.path = "C:\\Old".to_string();

        for width in [1100.0f32, 1920.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1000.0));
            let mut title_x = Vec::new();
            let mut banner_rects = Vec::new();
            for tab in [
                HubTab::Projects,
                HubTab::Migration,
                HubTab::Runtimes,
                HubTab::Tunnels,
                HubTab::Backups,
                HubTab::Settings,
            ] {
                state.tab = tab;
                let mut pane_left = 0.0f32;
                let mut pane_w = 0.0f32;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            let rect = ui.available_rect_before_wrap();
                            pane_left = rect.left();
                            pane_w = ui.available_width();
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
                let rects = painted_rects(&output);
                output.drop_without_applying_deltas();
                let x = texts
                    .iter()
                    .find(|(_, _, t)| {
                        t == match tab {
                            HubTab::Projects => "Projects",
                            _ => tab.label(),
                        }
                    })
                    .map(|(p, _, _)| p.x)
                    .unwrap_or_else(|| panic!("{tab:?} title painted at {width}px"));
                assert!(
                    (x - pane_left).abs() <= 1.0,
                    "{tab:?} title x={x} should hug the full-width pane left {pane_left} at {width}px"
                );
                assert!(
                    pane_w > 900.0,
                    "pane keeps its usable width at {width}px, got {pane_w}px"
                );
                title_x.push((tab, x));
                if let Some(rect) = rects
                    .iter()
                    .find(|(r, rad, fill)| {
                        *rad == 10 && *fill == AMBER.gamma_multiply(0.12) && r.width() > 400.0
                    })
                    .map(|(r, _, _)| *r)
                {
                    banner_rects.push((tab, rect, pane_w));
                }
            }
            let (_, first_x) = title_x[0];
            for (tab, x) in &title_x {
                assert!(
                    (x - first_x).abs() <= 0.5,
                    "{tab:?} title x={x} drifted from Projects x={first_x} at {width}px"
                );
            }
            assert_eq!(
                banner_rects.len(),
                1,
                "Projects shows the running-server banner at {width}px"
            );
            for (tab, rect, pane_w) in &banner_rects {
                assert!(
                    (rect.left() - first_x).abs() <= 1.0,
                    "{tab:?} banner left={} drifts from the title axis {first_x} at {width}px",
                    rect.left()
                );
                assert!(
                    rect.width() >= pane_w - 11.0,
                    "{tab:?} banner spans the full pane ({pane_w}px; up to 10px may go to the solid scroll bar gutter), got {}px at {width}px",
                    rect.width()
                );
            }
        }
    }

    /// The status pill now sits beside the server name, and the right edge of
    /// the card keeps only Open Dashboard and the ••• menu.
    #[test]
    fn status_sits_beside_the_name_with_only_actions_on_the_right() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let mut state = state_with(vec![card(
            "creative",
            "creative",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = projects(ui, &mut state);
                });
            },
        );
        let texts = painted_texts(&output);
        let rects = painted_rects(&output);
        output.drop_without_applying_deltas();

        let center = |needle: &str| -> egui::Pos2 {
            texts
                .iter()
                .find(|(_, _, t)| t == needle)
                .map(|(p, s, _)| *p + *s * 0.5)
                .unwrap_or_else(|| panic!("painted label: {needle:?}"))
        };
        let name = center("creative");
        let online = center("ONLINE");
        assert!(
            online.x > name.x && (online.y - name.y).abs() <= 14.0,
            "status pill sits right beside the server name: name={name:?} status={online:?}"
        );
        assert!(
            !texts.iter().any(|(_, _, t)| t.contains("Players")),
            "players badge is no longer on the card"
        );
        assert!(
            texts.iter().any(|(_, _, t)| t == "Open"),
            "compact Open action remains on the right"
        );
        assert!(
            !texts.iter().any(|(_, _, t)| t == "Open Dashboard"),
            "Open Dashboard label is gone"
        );
        assert!(
            texts.iter().any(|(_, _, t)| t.contains('•')),
            "the ••• menu remains on the right"
        );
        let h = rects
            .iter()
            .filter(|(r, rad, fill)| {
                *rad == 12 && *fill != egui::Color32::TRANSPARENT && r.contains(online)
            })
            .map(|(r, _, _)| r.height())
            .fold(f32::INFINITY, f32::min);
        assert!(
            (22.0..=25.0).contains(&h),
            "status pill stays compact, got {h}px tall"
        );
    }

    /// The server card's tunnel row has a one-click Copy button that copies
    /// the join address and confirms with ✓ Copied.
    #[test]
    fn the_server_card_copies_its_tunnel_address() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let mut state = state_with(vec![card(
            "creative",
            "creative",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.cards[0].playit = true;
        state.cards[0].tunnel = "mcgraw-peru.tun.ply.gg".to_string();
        let render = |state: &mut HubState, events: Vec<egui::Event>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = projects(ui, state);
                    });
                },
            );
            let texts = painted_texts(&output);
            let copied: Vec<String> = output
                .platform_output
                .commands
                .iter()
                .filter_map(|c| match c {
                    egui::OutputCommand::CopyText(t) => Some(t.clone()),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            (texts, copied)
        };

        let (texts, _) = render(&mut state, Vec::new());
        assert!(
            texts
                .iter()
                .any(|(_, _, t)| t == "Tunnel: mcgraw-peru.tun.ply.gg"),
            "tunnel row painted"
        );
        let (pos, size, _) = texts
            .iter()
            .find(|(_, _, t)| t == "Copy")
            .cloned()
            .expect("Copy button painted next to the tunnel address");
        let at = pos + size * 0.5;
        let mut copied = Vec::new();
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
            copied.extend(render(&mut state, events).1);
        }
        assert_eq!(copied, vec!["mcgraw-peru.tun.ply.gg".to_string()]);

        let (texts, _) = render(&mut state, Vec::new());
        assert!(
            texts.iter().any(|(_, _, t)| t == "✓ Copied"),
            "the card Copy confirms with ✓ Copied"
        );
    }

    /// The sidebar Workspace Root card keeps the usage and server count on
    /// tidy lines so `Server` is never orphaned on its own line.
    #[test]
    fn the_sidebar_usage_line_keeps_the_server_count_together() {
        let ctx = egui::Context::default();
        let mut state = HubState::default();
        state.usage = WorkspaceUsage {
            used_bytes: 560 << 20,
            total_volume_bytes: 475_900_000_000,
            server_count: 1,
        };
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(198.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    footer_block(ui, &state, 0, 1.0);
                });
            },
        );
        let texts: Vec<String> = painted_texts(&output)
            .into_iter()
            .map(|(_, _, t)| t)
            .collect();
        output.drop_without_applying_deltas();
        assert!(
            texts
                .iter()
                .any(|t| *t == format!("560 MB / {} used", bytes_label(475_900_000_000))),
            "usage line stays whole: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "1 Server"),
            "server count stays one unit: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.trim() == "Server"),
            "never an orphaned Server label: {texts:?}"
        );
    }

    #[test]
    fn collapsed_sidebar_shows_stacked_server_and_disk_indicators() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let total = (475.9 * (1u64 << 30) as f64) as u64;
        let used = 733 * (1u64 << 20);
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws/MyWorkspace"),
            },
            usage: WorkspaceUsage {
                used_bytes: used,
                total_volume_bytes: total,
                server_count: 1,
            },
            ..Default::default()
        };
        let layout = crate::gui::sidebar::SidebarLayout::from_width(64.0);
        assert!(layout.compact, "64px is the icon-only rail");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(64.0, 600.0));
        let render = |state: &mut HubState, events: Vec<egui::Event>, time: f64| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::Panel::left("test-compact-hub-nav")
                        .resizable(false)
                        .exact_size(64.0)
                        .show_separator_line(false)
                        .frame(
                            egui::Frame::new()
                                .fill(crate::gui::theme::SHELL)
                                .inner_margin(egui::Margin::symmetric(12, 12)),
                        )
                        .show(ui, |ui| {
                            let action = sidebar(ui, state, 0, layout);
                            assert!(action.is_none());
                        });
                },
            );
            let texts = painted_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();
            (texts, rects)
        };

        let (texts, rects) = render(&mut state, Vec::new(), 0.0);
        let all: Vec<&str> = texts.iter().map(|(_, _, t)| t.as_str()).collect();
        assert!(all.contains(&"1"), "compact server count painted: {all:?}");
        assert!(
            !all.iter()
                .any(|t| *t == "Workspace Root" || t.contains("MB /")),
            "the expanded workspace card is replaced, not duplicated: {all:?}"
        );
        let accent_bar = rects
            .iter()
            .find(|(r, _, fill)| {
                *fill == crate::gui::theme::ACCENT
                    && (r.height() - 4.0).abs() < 0.5
                    && r.width() > 1.0
            })
            .expect("compact disk usage paints a mini accent progress bar");
        let count = texts
            .iter()
            .find(|(_, _, t)| t == "1")
            .expect("server count text");
        assert!(
            count.0.x >= 0.0 && count.0.x + count.1.x <= 64.0,
            "server count stays inside the narrow rail: {count:?}"
        );
        assert!(
            count.0.y > 450.0,
            "server count is pinned at the bottom of the rail: {count:?}"
        );
        assert!(
            accent_bar.0.right() <= 64.0 && accent_bar.0.left() >= 0.0,
            "disk bar stays inside the narrow rail: {:?}",
            accent_bar.0
        );

        // Hover tooltips carry the exact count and exact disk math + root path.
        assert_eq!(server_count_tooltip(1), "1 Server");
        assert_eq!(server_count_tooltip(3), "3 Servers");
        let shown_path = win_path("C:/ws/MyWorkspace");
        let expected_disk = format!(
            "{} / {} used (0.2%)\n{}",
            bytes_label(used),
            bytes_label(total),
            shown_path
        );
        assert_eq!(disk_usage_tooltip(used, total, &shown_path), expected_disk);
        assert!(expected_disk.contains("733 MB / 475.9 GB used (0.2%)"));
        assert_eq!(
            disk_usage_tooltip(0, 0, "C:\\ws"),
            "0 B / 0 B used (0.0%)\nC:\\ws"
        );

        // Hovering the server indicator shows the exact count tooltip. egui
        // only opens a tooltip after the pointer rests in place, so move once
        // and then advance time with no further input events.
        let server_center = egui::pos2(32.0, count.0.y + count.1.y * 0.5);
        let mut hovered_texts = Vec::new();
        let _ = render(
            &mut state,
            vec![egui::Event::PointerMoved(server_center)],
            0.1,
        );
        for step in 1..=8 {
            let (texts, _) = render(&mut state, Vec::new(), 0.1 + step as f64 * 0.15);
            hovered_texts = texts;
        }
        let joined = hovered_texts
            .iter()
            .map(|(_, _, t)| t.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            joined.contains("1 Server"),
            "hovering the count shows the exact server tooltip, got {joined}"
        );

        // Hovering the disk indicator shows percentage, capacity and root path.
        let disk_center = egui::pos2(32.0, accent_bar.0.center().y - 8.0);
        let _ = render(
            &mut state,
            vec![egui::Event::PointerMoved(disk_center)],
            1.5,
        );
        for step in 1..=8 {
            let (texts, _) = render(&mut state, Vec::new(), 1.5 + step as f64 * 0.15);
            hovered_texts = texts;
        }
        let joined = hovered_texts
            .iter()
            .map(|(_, _, t)| t.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            joined.contains("used (0.2%)") && joined.contains(&shown_path),
            "hovering the disk mini bar shows usage, capacity and path, got {joined}"
        );
    }

    #[test]
    fn narrow_sidebar_truncates_long_labels_with_ellipsis() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = HubState::default();
        let width = crate::gui::sidebar::MIN_WIDTH;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0));
        let layout = crate::gui::sidebar::SidebarLayout::from_width(width);
        let render = |state: &mut HubState| -> Vec<String> {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::Panel::left("test-narrow-hub-nav")
                        .resizable(false)
                        .exact_size(width)
                        .show_separator_line(false)
                        .frame(
                            egui::Frame::new()
                                .fill(crate::gui::theme::SHELL)
                                .inner_margin(egui::Margin::symmetric(12, 12)),
                        )
                        .show(ui, |ui| {
                            let action = sidebar(ui, state, 0, layout);
                            assert!(action.is_none());
                        });
                },
            );
            let texts = painted_row_texts(&output);
            output.drop_without_applying_deltas();
            texts
        };

        let labels = render(&mut state);
        let migration = labels
            .iter()
            .find(|t| t.starts_with("Migration As"))
            .unwrap_or_else(|| panic!("Migration Assistant label disappeared: {labels:?}"));
        assert!(
            migration.ends_with('…'),
            "Migration Assistant truncates with an ellipsis: {migration:?}"
        );
        assert!(
            migration.len() < "Migration Assistant".len(),
            "label is shortened, not overflowing: {migration:?}"
        );
        let backups = labels
            .iter()
            .find(|t| t.starts_with("Workspace B"))
            .unwrap_or_else(|| panic!("Workspace Backups label disappeared: {labels:?}"));
        assert!(
            backups.ends_with('…'),
            "Workspace Backups truncates with an ellipsis: {backups:?}"
        );
        assert!(
            labels.iter().any(|t| t == "Playit Tunnels"),
            "short labels stay intact: {labels:?}"
        );
    }

    #[test]
    fn expanded_sidebar_splits_workspace_and_disk_cards() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let total = (475.9 * (1u64 << 30) as f64) as u64;
        let used = 733 * (1u64 << 20);
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws/MyWorkspace"),
            },
            usage: WorkspaceUsage {
                used_bytes: used,
                total_volume_bytes: total,
                server_count: 1,
            },
            ..Default::default()
        };
        let width = crate::gui::sidebar::DEFAULT_WIDTH;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0));
        let render = |state: &mut HubState, layout: crate::gui::sidebar::SidebarLayout| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::Panel::left("test-expanded-hub-nav")
                        .resizable(false)
                        .exact_size(width)
                        .show_separator_line(false)
                        .frame(
                            egui::Frame::new()
                                .fill(crate::gui::theme::SHELL)
                                .inner_margin(egui::Margin::symmetric(12, 12)),
                        )
                        .show(ui, |ui| {
                            let _ = sidebar(ui, state, 0, layout);
                        });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts.into_iter().map(|(_, _, t)| t).collect::<Vec<_>>()
        };

        let labels = render(&mut state, crate::gui::sidebar::SidebarLayout::full());
        for needle in [
            "Servers",
            "Default",
            "1 Server",
            "Disk Usage",
            &format!("{} / {} used", bytes_label(used), bytes_label(total)),
            "0.2%",
        ] {
            assert!(
                labels.iter().any(|t| t == needle),
                "expanded footer missing {needle:?}: {labels:?}"
            );
        }
        let shown_path = win_path("C:/ws/MyWorkspace");
        assert!(
            labels.iter().any(|t| t == &shown_path),
            "servers/workspace card shows the root path: {labels:?}"
        );
        assert_eq!(
            server_workspace_tooltip(1, "Default", &shown_path),
            format!(
                "1 Server
Default · {shown_path}"
            )
        );

        // Mid-animation both the compact indicators and the card content are
        // present, so the swap is a morph rather than an abrupt branch flip.
        let mid = render(
            &mut state,
            crate::gui::sidebar::SidebarLayout {
                width: 120.0,
                label_t: 0.5,
                compact: false,
            },
        );
        assert!(
            mid.iter().any(|t| t == "1"),
            "compact count still fades: {mid:?}"
        );
        assert!(
            mid.iter().any(|t| t == "Disk Usage"),
            "expanded disk card starts revealing: {mid:?}"
        );
        assert!(
            mid.iter().any(|t| t == "Servers"),
            "expanded server card starts revealing: {mid:?}"
        );
    }

    fn shape_text_alpha(shape: &egui::Shape, needle: &str) -> Option<f32> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == needle => {
                Some(t.fallback_color.a() as f32 / 255.0)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| shape_text_alpha(s, needle)),
            _ => None,
        }
    }

    /// `(layer transform, clip rect, opacity)` of the first painted `needle`.
    fn painted_text_details(
        output: &egui::FullOutput,
        needle: &str,
    ) -> Option<(egui::emath::TSTransform, egui::Rect, f32)> {
        output.shapes.iter().find_map(|clipped| {
            shape_text_alpha(&clipped.shape, needle).map(|alpha| {
                (
                    clipped.transform_after_tessellation,
                    clipped.clip_rect,
                    alpha,
                )
            })
        })
    }

    /// Direction from the tip midpoint to the apex of the setup header's
    /// 4px chevron, used to verify its smooth rotation.
    fn chevron_axis(output: &egui::FullOutput) -> Option<egui::Vec2> {
        fn walk(shape: &egui::Shape, out: &mut Vec<[egui::Pos2; 2]>) {
            match shape {
                egui::Shape::LineSegment { points, stroke } => {
                    let len = (points[1] - points[0]).length();
                    if (stroke.width - 1.5).abs() < 0.01
                        && (len - 5.657).abs() < 0.25
                        && stroke.color == TEXT_MUTED
                    {
                        out.push(*points);
                    }
                }
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut segs = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut segs);
        }
        for (i, a) in segs.iter().enumerate() {
            for b in &segs[i + 1..] {
                let shared = a
                    .iter()
                    .copied()
                    .find(|p| b.iter().any(|q| (*q - *p).length() < 0.05));
                let Some(apex) = shared else { continue };
                let tip_a = if (a[0] - apex).length() < 0.05 {
                    a[1]
                } else {
                    a[0]
                };
                let tip_b = if (b[0] - apex).length() < 0.05 {
                    b[1]
                } else {
                    b[0]
                };
                let mid = egui::pos2((tip_a.x + tip_b.x) * 0.5, (tip_a.y + tip_b.y) * 0.5);
                return Some(apex - mid);
            }
        }
        None
    }

    fn painted_rect_records(
        output: &egui::FullOutput,
    ) -> Vec<(egui::Rect, Color32, egui::Stroke, CornerRadius)> {
        fn walk(
            shape: &egui::Shape,
            out: &mut Vec<(egui::Rect, Color32, egui::Stroke, CornerRadius)>,
        ) {
            match shape {
                egui::Shape::Rect(rs) => {
                    out.push((rs.rect, rs.fill, rs.stroke, rs.corner_radius))
                }
                egui::Shape::Vec(v) => {
                    for s in v {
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

    fn painted_circles(output: &egui::FullOutput) -> Vec<(egui::Pos2, f32, Color32)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, f32, Color32)>) {
            match shape {
                egui::Shape::Circle(c) => out.push((c.center, c.radius, c.fill)),
                egui::Shape::Vec(v) => {
                    for s in v {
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

    fn create_frame(
        ctx: &egui::Context,
        screen: egui::Rect,
        state: &mut HubState,
        actions: &mut Vec<Action>,
        time: &mut f64,
        dt: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        *time += dt;
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(*time),
                events,
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    create_panel(ui, state, actions);
                });
            },
        )
    }

    fn create_click(
        ctx: &egui::Context,
        screen: egui::Rect,
        state: &mut HubState,
        actions: &mut Vec<Action>,
        time: &mut f64,
        at: egui::Pos2,
    ) {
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
            let out = create_frame(ctx, screen, state, actions, time, 0.03, events);
            out.drop_without_applying_deltas();
        }
        for _ in 0..10 {
            let out = create_frame(ctx, screen, state, actions, time, 0.04, Vec::new());
            out.drop_without_applying_deltas();
        }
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

    /// Text actually on screen after LayoutJob elision (`Galley::text` keeps the
    /// full input string even when the final row was shortened with `…`).
    fn painted_row_texts(output: &egui::FullOutput) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => {
                    let text: String = t.galley.rows.iter().map(|row| row.row.text()).collect();
                    out.push(text);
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
            texts.iter().any(|t| t.2 == "Scanning..."),
            "the runtimes pane spins beside the section header while the catalog is walked, \
             got {:?}",
            texts.iter().map(|t| &t.2).collect::<Vec<_>>()
        );
        assert!(
            !texts.iter().any(|t| t.2.contains("Scanning installed Java")
                || t.2.contains("Scanning Eclipse Temurin")),
            "the old full-width scan bars are gone"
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

    /// Adding servers is unlimited in Free Edition, so existing servers never
    /// gate the Migration Assistant's commit buttons.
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

        // One running server still leaves migration available: server count is
        // unlimited and only launching another running server is limited.
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 0)],
        ));
        assert!(!state.at_cap(), "existing servers never gate creation");
        assert!(state.running_at_cap());
        let texts = render(&ctx, &mut state);
        assert!(
            !texts
                .iter()
                .any(|(_, _, t)| t.contains("Free Edition allows")),
            "no creation-cap notice is painted next to the commit buttons"
        );
        for needle in ["Import into Workspace", "Link In-Place"] {
            let out = click(&ctx, &mut state, button_at(&texts, needle));
            assert!(
                out.iter().any(|a| matches!(a, Action::Migrate(_))),
                "{needle} commits with an existing server, got {out:?}"
            );
            state.migration.busy = false;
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
            version: id.to_string(),
        }
    }

    #[test]
    fn the_create_form_resolves_and_validates_a_request() {
        let mut panel = CreatePanel::default();
        let fetch = panel.on_versions("paper".to_string(), vec![group(&["1.21.11", "1.21.10"])]);
        assert_eq!(
            fetch,
            Some(("paper".to_string(), "1.21.11".to_string())),
            "the newest version is preselected and needs its build list"
        );
        panel.on_builds("paper", "1.21.11", vec![build(132), build(131)]);
        panel.name = "CreativeBuilders".to_string();
        panel.seed = "  -123456789  ".to_string();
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
        assert_eq!(request.seed, "-123456789", "seed is trimmed and passed through");
        assert_eq!(request.port, 25565);
        assert_eq!(request.gamemode, "survival");
        assert_eq!(request.max_players, 20);
        assert!(request.online_mode);
    }

    #[test]
    fn switching_software_clears_the_form_and_refetches_for_the_new_engine() {
        let mut panel = CreatePanel::default();
        panel.on_versions("paper".to_string(), vec![group(&["1.21.11"])]);
        panel.on_builds("paper", "1.21.11", vec![build(132)]);
        assert_eq!(panel.project, "paper");

        assert!(panel.set_engine("fabric"), "engine changes");
        assert_eq!(panel.engine, "fabric");
        assert_eq!(panel.project, "fabric");
        assert!(
            panel.versions.is_empty() && panel.mc.is_empty() && panel.builds.is_empty(),
            "stale paper versions/builds are cleared while loading"
        );
        assert!(panel.versions_loading, "versions pane shows its skeleton");
        assert_eq!(
            panel.request(0, &PlanLimits::free()).unwrap_err(),
            "the Minecraft version list is still loading",
            "no stale Paper selection can leak into a Fabric server"
        );
        assert_eq!(
            panel.on_versions("paper".to_string(), vec![group(&["1.21.11"])]),
            None,
            "a late Paper answer is ignored"
        );
        assert_eq!(
            panel.on_versions("fabric".to_string(), vec![group(&["1.21.11"])]),
            Some(("fabric".to_string(), "1.21.11".to_string())),
            "Fabric versions resolve and request Fabric builds"
        );
        panel.on_builds("fabric", "1.21.11", vec![build(1)]);
        panel.name = "Modded".to_string();
        panel.eula = true;
        let request = panel.request(0, &PlanLimits::free()).expect("valid Fabric form");
        assert_eq!(request.target.project, "fabric");
        assert_eq!(request.target.build, 1);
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

        assert_eq!(
            panel.request_builds(),
            Some(("paper".to_string(), "1.21.11".to_string()))
        );
        panel.on_builds("paper", "1.21.11", vec![build(132)]);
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
        assert!(
            panel.request(1, &PlanLimits::free()).is_ok(),
            "free tier allows unlimited servers now that only one can run at a time"
        );
    }

    #[test]
    fn stale_build_answers_never_label_the_wrong_version() {
        let mut panel = CreatePanel::default();
        panel.on_versions("paper".to_string(), vec![group(&["1.21.11", "1.21.10"])]);
        // The user moves on before the first build list lands.
        panel.mc = "1.21.10".to_string();
        assert_eq!(
            panel.request_builds(),
            Some(("paper".to_string(), "1.21.10".to_string()))
        );

        panel.on_builds("paper", "1.21.11", vec![build(132)]);
        assert!(panel.builds.is_empty(), "the stale answer is dropped");
        panel.on_builds("paper", "1.21.10", vec![build(7)]);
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
        state.create.on_builds("paper", "1.21.11", vec![build(132)]);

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
    fn the_create_panel_fills_the_projects_column_and_shows_the_target_caption() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        state.create.name = "Creative Builders".to_string();
        state
            .create
            .on_versions("paper".to_string(), vec![group(&["1.21.11"])]);
        state.create.on_builds("paper", "1.21.11", vec![build(132)]);

        let render = |state: &mut HubState, width: f32| {
            let mut avail = 0.0f32;
            let mut avail_right = 0.0f32;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        avail = ui.available_width();
                        avail_right = ui.max_rect().right();
                        create_panel(ui, state, &mut Vec::new());
                    });
                },
            );
            let texts = painted_texts(&output);
            let panel: Vec<egui::Rect> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(shape) if shape.fill == CARD => Some(shape.rect),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            (texts, panel, avail, avail_right)
        };

        let (texts, panels, avail, avail_right) = render(&mut state, 1400.0);
        let panel = panels
            .iter()
            .copied()
            .max_by(|a, b| a.width().total_cmp(&b.width()))
            .expect("create panel must paint its outer card");
        assert!(
            (panel.width() - avail).abs() <= 2.0,
            "create panel must use the full available width ({panel:?} vs {avail}px)"
        );
        assert!(
            (panel.right() - avail_right).abs() <= 2.0,
            "create panel's right border must sit flush with the Projects column ({panel:?} vs {avail_right})"
        );
        assert!(
            panel.width() > 1200.0,
            "panel expands on a wide window, got {}px",
            panel.width()
        );
        assert!(
            texts
                .iter()
                .any(|t| t.2 == "Target: C:\\ws\\servers\\creative-builders"),
            "the live target path sits under the name field, got {:?}",
            texts
                .iter()
                .filter(|t| t.2.contains("Target:"))
                .map(|t| &t.2)
                .collect::<Vec<_>>()
        );
        assert!(texts.iter().any(|t| t.2 == "Server Name"));
        assert!(texts.iter().any(|t| t.2 == "Server Software"));
        assert!(
            texts
                .iter()
                .any(|t| t.2 == "Minecraft Version & Engine")
        );
        assert!(
            !texts.iter().any(|t| t.2 == "Server Icon"),
            "the icon picker popover stays closed until the square is clicked"
        );
        assert!(!texts.iter().any(|t| t.2 == "Custom..."));
        assert!(texts.iter().any(|t| t.2 == "Gameplay & Network"));
        assert!(texts.iter().any(|t| t.2 == "Connectivity & Legal"));
        assert!(!texts.iter().any(|t| t.2 == "Managed Workspace Directory"));

        let (_, narrow_panels, narrow_avail, _) = render(&mut state, 1000.0);
        let narrow = narrow_panels
            .iter()
            .copied()
            .max_by(|a, b| a.width().total_cmp(&b.width()))
            .expect("narrow create panel paints");
        assert!(
            (narrow.width() - narrow_avail).abs() <= 2.0 && narrow.width() < panel.width(),
            "panel shrinks with the column ({narrow:?} vs {narrow_avail}px)"
        );

        state.create.name.clear();
        let (texts, _, _, _) = render(&mut state, 1400.0);
        assert!(
            texts
                .iter()
                .any(|t| t.2 == "Target: C:\\ws\\servers\\server"),
            "an empty name falls back to the server slug"
        );
    }

    #[test]
    fn custom_icon_selection_previews_and_presets_clear_it() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("avatar.png");
        let pixels = [
            255u8, 0, 0, 255, 0, 255, 0, 255, // red, green
            0, 0, 255, 255, 255, 255, 0, 255, // blue, yellow
        ];
        std::fs::write(&src, crate::png::encode_rgba_8(2, 2, &pixels)).unwrap();
        let bad = dir.path().join("broken.png");
        std::fs::write(&bad, b"not an image").unwrap();

        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        state.create.name = "Custom".to_string();
        state
            .create
            .on_versions("paper".to_string(), vec![group(&["1.21.11"])]);
        state.create.on_builds("paper", "1.21.11", vec![build(132)]);

        state
            .create
            .set_custom_icon(&src)
            .expect("valid PNG accepted");
        assert_eq!(state.create.icon, "custom");
        assert_eq!(state.create.custom_icon_name, "avatar.png");
        assert_eq!(
            state.create.custom_preview.as_ref().map(Vec::len),
            Some(64 * 64 * 4),
            "a 64x64 RGBA preview is decoded immediately"
        );
        assert!(state
            .create
            .custom_icon
            .as_ref()
            .is_some_and(|png| !png.is_empty()));

        let mut time = 0.0f64;
        let mut render = |state: &mut HubState| {
            let mut output = None;
            for _ in 0..2 {
                time += 0.25;
                let frame = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1400.0, 1000.0),
                        )),
                        time: Some(time),
                        ..Default::default()
                    },
                    |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        egui::CentralPanel::default().show(ui, |ui| {
                            create_panel(ui, state, &mut Vec::new());
                        });
                    },
                );
                if let Some(previous) = output.replace(frame) {
                    previous.drop_without_applying_deltas();
                }
            }
            let output = output.unwrap();
            let texts = painted_texts(&output);
            fn walk(
                shape: &egui::Shape,
                picker: &mut Vec<(egui::Rect, egui::Stroke)>,
                preset: &mut Vec<(egui::Rect, egui::Stroke)>,
            ) {
                match shape {
                    egui::Shape::Rect(rs) => {
                        let size = rs.rect.width();
                        if (size - ICON_PICKER_SIZE).abs() < 0.01
                            && (rs.rect.height() - ICON_PICKER_SIZE).abs() < 0.01
                            && rs.fill == CARD
                        {
                            picker.push((rs.rect, rs.stroke));
                        }
                        if (size - ICON_PRESET_TILE_SIZE).abs() < 0.01
                            && (rs.rect.height() - ICON_PRESET_TILE_SIZE).abs() < 0.01
                            && rs.fill == WELL
                        {
                            preset.push((rs.rect, rs.stroke));
                        }
                    }
                    egui::Shape::Vec(v) => {
                        for s in v {
                            walk(s, picker, preset);
                        }
                    }
                    _ => {}
                }
            }
            let mut picker_tiles = Vec::new();
            let mut preset_tiles = Vec::new();
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut picker_tiles, &mut preset_tiles);
            }
            preset_tiles.sort_by(|a, b| {
                a.0.min
                    .y
                    .total_cmp(&b.0.min.y)
                    .then(a.0.min.x.total_cmp(&b.0.min.x))
            });
            output.drop_without_applying_deltas();
            (texts, picker_tiles, preset_tiles)
        };

        // Closed by default: one 64×64 picker square with the custom preview,
        // and the popover contents are not painted yet.
        let (texts, picker_tiles, preset_tiles) = render(&mut state);
        assert_eq!(picker_tiles.len(), 1, "one square picker button");
        assert!(
            (picker_tiles[0].0.width() - 64.0).abs() < 0.01
                && (picker_tiles[0].0.height() - 64.0).abs() < 0.01,
            "the picker button is a 64×64 square"
        );
        assert!(preset_tiles.is_empty(), "popover grid stays hidden");
        assert!(!texts.iter().any(|t| t.2 == "Custom..."));
        assert!(!texts.iter().any(|t| t.2 == "Server Icon"));
        assert!(!texts
            .iter()
            .any(|t| t.2.contains("saved as 64×64 server-icon.png")));

        // Open popover: six preset tiles, Custom... and the custom caption.
        state.create.icon_picker_open = true;
        let (texts, picker_tiles, preset_tiles) = render(&mut state);
        assert_eq!(picker_tiles.len(), 1);
        assert_eq!(
            preset_tiles.len(),
            6,
            "all six built-in presets sit in the compact popover grid"
        );
        assert!(texts.iter().any(|t| t.2 == "Server Icon"));
        assert!(texts.iter().any(|t| t.2 == "Custom..."));
        assert!(
            texts
                .iter()
                .any(|t| t.2 == "avatar.png · saved as 64×64 server-icon.png"),
            "custom caption confirms the preview, got {:?}",
            texts
                .iter()
                .filter(|t| t.2.contains("saved as"))
                .map(|t| &t.2)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            preset_tiles
                .iter()
                .filter(|(_, stroke)| stroke.color == TEAL)
                .count(),
            0,
            "with a custom icon no preset tile is highlighted"
        );
        assert_eq!(
            truncate_icon_filename("Gemini_Generated_Image.png", 20),
            "Gemini_Generated_Im….png",
            "long filenames keep their extension while the stem is ellipsized"
        );
        state.create.custom_icon_name = "Gemini_Generated_Image.png".to_string();
        let (texts, _, _) = render(&mut state);
        let expected = format!(
            "{} · saved as 64×64 server-icon.png",
            truncate_icon_filename("Gemini_Generated_Image.png", 18)
        );
        assert!(
            texts.iter().any(|t| t.2 == expected),
            "the caption truncates long filenames, got {:?}",
            texts
                .iter()
                .filter(|t| t.2.contains("saved as"))
                .map(|t| &t.2)
                .collect::<Vec<_>>()
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.2.contains("Gemini_Generated_Image.png")),
            "the untruncated long filename is never painted"
        );
        state.create.custom_icon_name = "avatar.png".to_string();

        // A broken replacement keeps the last good selection and surfaces
        // the decode failure inline.
        assert!(state.create.set_custom_icon(&bad).is_err());
        assert_eq!(state.create.icon, "custom");
        assert_eq!(state.create.custom_icon_name, "avatar.png");
        assert!(!state.create.custom_icon_error.is_empty());
        state.create.icon_picker_open = false;
        let (texts, _, _) = render(&mut state);
        assert!(
            texts.iter().any(|t| t.2.starts_with("Custom icon failed:")),
            "decode failure is shown inline"
        );

        // Picking a preset clears the custom bytes, preview and caption.
        state.create.select_preset("grass");
        assert_eq!(state.create.icon, "grass");
        assert!(state.create.custom_icon.is_none());
        assert!(state.create.custom_preview.is_none());
        assert!(state.create.custom_icon_name.is_empty());
        assert!(state.create.custom_icon_error.is_empty());
        state.create.eula = true;
        let request = state.create.request(0, &PlanLimits::free()).unwrap();
        assert_eq!(request.icon, "grass");
        assert!(request.icon_png.is_none());
        state.create.icon_picker_open = true;
        let (texts, picker_tiles, preset_tiles) = render(&mut state);
        assert_eq!(picker_tiles.len(), 1);
        assert_eq!(
            picker_tiles[0].1.color, TEAL,
            "open picker shows the active border"
        );
        assert_eq!(preset_tiles.len(), 6);
        let teal: Vec<_> = preset_tiles
            .iter()
            .filter(|(_, stroke)| stroke.color == TEAL)
            .collect();
        assert_eq!(
            teal.len(),
            1,
            "only the picked preset is highlighted in the popover"
        );
        assert!(
            (teal[0].0.center().x - preset_tiles[0].0.center().x).abs() < 0.01,
            "the grass preset is the first tile and carries the selection"
        );
        assert!(preset_tiles
            .iter()
            .filter(|(_, s)| s.color != TEAL)
            .all(|(_, s)| s.color == CARD_BORDER || s.color == CARD_BORDER_HOVER));
        assert!(texts
            .iter()
            .any(|t| t.2 == "Saved as 64×64 server-icon.png"));
        assert!(!texts.iter().any(|t| t.2.contains("avatar.png")));
    }

    #[test]
    fn identity_and_engine_use_compact_aligned_rows() {
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        state.create.name = "Creative Builders".to_string();
        state
            .create
            .on_versions("paper".to_string(), vec![group(&["1.21.11"])]);
        state.create.on_builds("paper", "1.21.11", vec![build(132)]);
        let required = crate::engines::required_java(&state.create.engine, &state.create.mc);
        state.create.runtimes_scanned = true;
        state.create.runtimes = vec![java::Runtime {
            java_exe: PathBuf::from(format!("C:/ws/runtimes/jdk-{required}/bin/java.exe")),
            major: required,
        }];
        let summary = crate::engines::info("paper").summary;

        for pane_w in [1200.0, 660.0] {
            let ctx = egui::Context::default();
            crate::gui::theme::apply(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(pane_w, 950.0));
            let mut time = 0.0;
            let mut actions = Vec::new();
            let out = create_frame(
                &ctx,
                screen,
                &mut state,
                &mut actions,
                &mut time,
                0.0,
                Vec::new(),
            );
            let texts = painted_texts(&out);
            let rects = painted_rect_records(&out);
            let circles = painted_circles(&out);
            let find_text = |needle: &str| -> (egui::Pos2, egui::Vec2) {
                texts
                    .iter()
                    .find(|(_, _, t)| t == needle)
                    .map(|(p, sz, _)| (*p, *sz))
                    .unwrap_or_else(|| panic!("missing painted text {needle:?}"))
            };

            // Row 1: one 64×64 picker on the left, name + target on the right.
            let pickers: Vec<egui::Rect> = rects
                .iter()
                .filter(|(r, fill, _, _)| {
                    *fill == CARD
                        && (r.width() - 64.0).abs() < 0.01
                        && (r.height() - 64.0).abs() < 0.01
                })
                .map(|(r, _, _, _)| *r)
                .collect();
            assert_eq!(pickers.len(), 1, "one square icon picker at {pane_w}px");
            let picker = pickers[0];
            let name = find_text("Server Name");
            let target = find_text("Target: C:\\ws\\servers\\creative-builders");
            assert!(
                picker.right() <= name.0.x,
                "the icon picker sits left of Server Name at {pane_w}px ({picker:?} vs {name:?})"
            );
            assert!(
                (picker.top() - name.0.y).abs() < 18.0,
                "picker and Server Name label share the top row"
            );
            assert!(
                (target.0.x - name.0.x).abs() < 2.0,
                "the Target caption sits directly beneath the name input"
            );
            assert!(
                target.0.y > name.0.y + 20.0,
                "the Target caption sits beneath the name field"
            );
            assert!(
                target.0.x > picker.max.x,
                "the Target caption stays in the right column"
            );

            // Row 2: Server Software (left) and Minecraft Version & Engine
            // (right) share one baseline and split the width evenly.
            let software_label = find_text("Server Software");
            let version_label = find_text("Minecraft Version & Engine");
            assert!(
                (software_label.0.y - version_label.0.y).abs() < 0.5,
                "both column labels share a baseline"
            );
            assert!(
                version_label.0.x > software_label.0.x + pane_w * 0.25,
                "version dropdown sits in the right column"
            );
            let mut triggers: Vec<egui::Rect> = rects
                .iter()
                .filter(|(r, fill, _, _)| {
                    *fill == crate::gui::theme::SURFACE
                        && r.width() > 100.0
                        && (r.height() - 28.0).abs() < 0.5
                        && r.top() > software_label.0.y
                        && r.top() < software_label.0.y + 60.0
                })
                .map(|(r, _, _, _)| *r)
                .collect();
            triggers.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
            assert_eq!(
                triggers.len(),
                2,
                "both Row 2 dropdown triggers paint at {pane_w}px"
            );
            let (software_dd, version_dd) = (triggers[0], triggers[1]);
            assert!(
                (software_dd.top() - version_dd.top()).abs() < 0.5,
                "the two dropdowns align on the same baseline"
            );
            assert!(
                version_dd.min.x > software_dd.max.x,
                "columns do not overlap"
            );
            assert!(
                ((version_dd.width() - software_dd.width()) - 36.0).abs() <= 2.0,
                "columns split evenly; the software column spends 36px on its icon"
            );
            let summary_pos = find_text(summary);
            assert!(
                summary_pos.0.y > software_dd.bottom(),
                "the subtle software description sits underneath its dropdown"
            );

            // Row 3: full-width Java status bar under both columns.
            let status_text = format!("Java {required} · ✓ Ready — Eclipse Temurin {required}");
            let status = find_text(&status_text);
            let status_center = status.0 + status.1 * 0.5;
            let bar = rects
                .iter()
                .find(|(r, fill, stroke, radius)| {
                    *fill == WELL
                        && *radius == CornerRadius::same(8)
                        && stroke.width == 1.0
                        && r.height() < 70.0
                        && r.contains(status_center)
                        && r.width() > version_dd.width() * 1.8
                })
                .map(|(r, _, _, _)| *r)
                .unwrap_or_else(|| panic!("full-width Java bar missing at {pane_w}px"));
            assert!(
                bar.top() > version_dd.bottom() + 8.0,
                "the Java bar sits under both Row 2 columns"
            );
            assert!(
                bar.width() >= version_dd.width() * 1.9,
                "the Java bar spans both columns ({:.1} vs {:.1})",
                bar.width(),
                version_dd.width()
            );
            assert!(
                circles.iter().any(|(c, radius, fill)| *fill == EMERALD
                    && *radius > 3.0
                    && bar.contains(*c)
                    && c.x < bar.left() + 30.0),
                "the Java bar carries a green ready dot on the left"
            );
            out.drop_without_applying_deltas();
        }
    }

    #[test]
    fn clicking_icon_picker_opens_the_popover_and_presets_select() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 900.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        state.create.name = "Picker".to_string();
        state.create.icon = "diamond".to_string();
        let mut actions = Vec::new();
        let mut time = 0.0;

        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.0,
            Vec::new(),
        );
        let picker_center = painted_rect_records(&out)
            .into_iter()
            .find(|(r, fill, _, _)| {
                *fill == CARD
                    && (r.width() - 64.0).abs() < 0.01
                    && (r.height() - 64.0).abs() < 0.01
            })
            .map(|(r, _, _, _)| r.center())
            .expect("64×64 icon picker painted");
        out.drop_without_applying_deltas();
        assert!(!state.create.icon_picker_open);

        create_click(&ctx, screen, &mut state, &mut actions, &mut time, picker_center);
        assert!(state.create.icon_picker_open, "clicking the square opens the popover");

        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.05,
            Vec::new(),
        );
        let texts = painted_texts(&out);
        assert!(texts.iter().any(|t| t.2 == "Server Icon"));
        let mut presets: Vec<egui::Rect> = painted_rect_records(&out)
            .into_iter()
            .filter(|(r, fill, _, _)| {
                *fill == WELL
                    && (r.width() - ICON_PRESET_TILE_SIZE).abs() < 0.01
                    && (r.height() - ICON_PRESET_TILE_SIZE).abs() < 0.01
            })
            .map(|(r, _, _, _)| r)
            .collect();
        presets.sort_by(|a, b| {
            a.min
                .y
                .total_cmp(&b.min.y)
                .then(a.min.x.total_cmp(&b.min.x))
        });
        assert_eq!(presets.len(), 6, "six presets in the picker grid");
        // Clicking a preset picks it and closes the popover.
        let second = presets[1].center();
        out.drop_without_applying_deltas();
        create_click(&ctx, screen, &mut state, &mut actions, &mut time, second);
        assert_eq!(state.create.icon, icons::PRESETS[1]);
        assert!(!state.create.icon_picker_open, "picking a preset closes the popover");
        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.05,
            Vec::new(),
        );
        assert!(!painted_texts(&out).iter().any(|t| t.2 == "Server Icon"));
        out.drop_without_applying_deltas();
    }

    #[test]
    fn version_dropdown_popup_stays_in_window_filters_and_hides_prereleases() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 620.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        state.create.name = "Filtered".to_string();
        let mut versions = vec![
            "1.21.11".to_string(),
            "1.21.11-rc1".to_string(),
            "1.20.6-pre2".to_string(),
            "1.20.4".to_string(),
        ];
        for i in 0..30 {
            versions.push(format!("1.18.{i}"));
        }
        state.create.on_versions(
            "paper".to_string(),
            vec![VersionGroup {
                major: "1.21".to_string(),
                versions,
            }],
        );
        state.create.on_builds("paper", "1.21.11", vec![build(132)]);
        let mut actions = Vec::new();
        let mut time = 0.0;

        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.0,
            Vec::new(),
        );
        let trigger_center = painted_texts(&out)
            .into_iter()
            .find(|(_, _, t)| t == "Paper 1.21.11")
            .map(|(p, sz, _)| p + sz * 0.5)
            .expect("version trigger label");
        out.drop_without_applying_deltas();
        create_click(&ctx, screen, &mut state, &mut actions, &mut time, trigger_center);

        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.05,
            Vec::new(),
        );
        let texts = painted_texts(&out);
        let rects = painted_rect_records(&out);
        let popup = rects
            .iter()
            .filter(|(r, fill, _, radius)| {
                *fill == crate::gui::theme::CARD
                    && *radius == CornerRadius::same(8)
                    && r.width() > 200.0
                    && r.height() > 100.0
            })
            .map(|(r, _, _, _)| *r)
            .max_by(|a, b| a.height().total_cmp(&b.height()))
            .expect("version dropdown popup surface");
        let cap = (screen.height() * 0.4).clamp(200.0, 320.0);
        assert!(
            popup.min.y >= screen.top() + 8.0
                && popup.max.y <= screen.bottom() - 8.0
                && popup.min.x >= screen.left() + 8.0
                && popup.max.x <= screen.right() - 8.0,
            "popup stays strictly inside the window: {popup:?} in {screen:?}"
        );
        assert!(
            popup.height() <= cap + 70.0,
            "popup height is capped by the scroll area ({:.1} vs cap {cap})",
            popup.height()
        );
        assert!(
            texts.iter().any(|t| t.2 == "Filter versions..."),
            "the search field is at the top of the popup"
        );
        assert!(texts.iter().any(|t| t.2 == "Stable only"));
        let option_count = |label: &str| texts.iter().filter(|t| t.2 == label).count();
        assert_eq!(option_count("Paper 1.20.4"), 1, "stable version listed");
        assert_eq!(option_count("Paper 1.21.11"), 2, "selected version + trigger");
        assert_eq!(
            option_count("Paper 1.21.11-rc1"),
            0,
            "prereleases hidden by default"
        );
        assert_eq!(
            option_count("Paper 1.20.6-pre2"),
            0,
            "pre builds hidden by default"
        );
        let _ = popup;
        out.drop_without_applying_deltas();

        // Disable Stable only: prerelease builds appear.
        let stable_center = {
            let out = create_frame(
                &ctx,
                screen,
                &mut state,
                &mut actions,
                &mut time,
                0.02,
                Vec::new(),
            );
            let c = painted_texts(&out)
                .into_iter()
                .find(|(_, _, t)| t == "Stable only")
                .map(|(p, sz, _)| p + sz * 0.5)
                .expect("stable toggle row");
            out.drop_without_applying_deltas();
            c
        };
        create_click(&ctx, screen, &mut state, &mut actions, &mut time, stable_center);
        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.05,
            Vec::new(),
        );
        let texts = painted_texts(&out);
        assert!(
            texts.iter().any(|t| t.2 == "Paper 1.21.11-rc1"),
            "rc builds appear when Stable only is off"
        );
        assert!(
            texts.iter().any(|t| t.2 == "Paper 1.20.6-pre2"),
            "pre builds appear when Stable only is off"
        );

        // Type a filter query: only matching versions remain.
        let search_center = texts
            .iter()
            .find(|(_, _, t)| t == "Filter versions...")
            .map(|(p, sz, _)| *p + *sz * 0.5)
            .expect("search field hint");
        out.drop_without_applying_deltas();
        create_click(&ctx, screen, &mut state, &mut actions, &mut time, search_center);
        // Release frame may have focused the field; send the query text.
        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.03,
            vec![egui::Event::Text("1.20".to_string())],
        );
        out.drop_without_applying_deltas();
        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.05,
            Vec::new(),
        );
        let texts = painted_texts(&out);
        assert_eq!(
            texts.iter().filter(|t| t.2 == "Paper 1.20.4").count(),
            1,
            "matching version stays visible, got {:?}",
            texts
                .iter()
                .filter(|t| t.2.starts_with("Paper 1."))
                .map(|t| &t.2)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            texts
                .iter()
                .filter(|t| t.2 == "Paper 1.20.6-pre2")
                .count(),
            1,
            "matching prerelease stays visible"
        );
        assert_eq!(
            texts.iter().filter(|t| t.2 == "Paper 1.21.11").count(),
            1,
            "trigger label only — the 1.21.11 option is filtered out"
        );
        assert!(!texts.iter().any(|t| t.2 == "Paper 1.18.0"));

        // Pick the filtered version.
        let option_center = texts
            .iter()
            .find(|(_, _, t)| t == "Paper 1.20.4")
            .map(|(p, sz, _)| *p + *sz * 0.5)
            .expect("filtered option");
        out.drop_without_applying_deltas();
        create_click(&ctx, screen, &mut state, &mut actions, &mut time, option_center);
        assert_eq!(state.create.mc, "1.20.4");
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, Action::FetchBuilds { engine, mc } if engine == "paper" && mc == "1.20.4")),
            "picking a version refetches its builds, got {actions:?}"
        );

        // The Server Software dropdown shares the same capped in-window popup.
        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.05,
            Vec::new(),
        );
        let engine_trigger = painted_texts(&out)
            .into_iter()
            .find(|(_, _, t)| t == "Paper")
            .map(|(p, sz, _)| p + sz * 0.5)
            .expect("engine trigger");
        out.drop_without_applying_deltas();
        create_click(&ctx, screen, &mut state, &mut actions, &mut time, engine_trigger);
        let out = create_frame(
            &ctx,
            screen,
            &mut state,
            &mut actions,
            &mut time,
            0.05,
            Vec::new(),
        );
        let engine_popup = painted_rect_records(&out)
            .into_iter()
            .filter(|(r, fill, _, radius)| {
                *fill == crate::gui::theme::CARD
                    && *radius == CornerRadius::same(8)
                    && r.height() > 80.0
            })
            .map(|(r, _, _, _)| r)
            .max_by(|a, b| a.height().total_cmp(&b.height()))
            .expect("engine dropdown popup surface");
        assert!(
            engine_popup.min.y >= screen.top() + 8.0
                && engine_popup.max.y <= screen.bottom() - 8.0
                && engine_popup.min.x >= screen.left() + 8.0
                && engine_popup.max.x <= screen.right() - 8.0,
            "engine popup stays inside the window: {engine_popup:?}"
        );
        out.drop_without_applying_deltas();
    }

    #[test]
    fn create_stays_disabled_until_the_eula_is_accepted() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 1800.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.create.open = true;
        state.create.name = "Gated".to_string();
        state
            .create
            .on_versions("paper".to_string(), vec![group(&["1.21.11"])]);
        state.create.on_builds("paper", "1.21.11", vec![build(132)]);
        let required = java::required_java("1.21.11");
        state.create.runtimes_scanned = true;
        state.create.runtimes = vec![java::Runtime {
            java_exe: PathBuf::from(format!("C:/ws/runtimes/jdk-{required}/bin/java.exe")),
            major: required,
        }];

        let run = |state: &mut HubState, actions: &mut Vec<Action>, events: Vec<egui::Event>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        create_panel(ui, state, actions);
                    });
                },
            );
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            texts
        };
        let click = |state: &mut HubState, actions: &mut Vec<Action>, at: egui::Pos2| {
            run(
                state,
                actions,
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
                actions,
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        };

        let mut actions = Vec::new();
        let texts = run(&mut state, &mut actions, Vec::new());
        let create_at = texts
            .iter()
            .find(|(_, _, t)| t == "Create & Open Server")
            .map(|(p, s, _)| *p + *s * 0.5)
            .expect("create button painted");

        assert!(!state.create.eula);
        click(&mut state, &mut actions, create_at);
        assert!(
            actions.is_empty(),
            "Create must stay disabled until the EULA is accepted"
        );

        state.create.eula = true;
        // One frame so the button's hit rect registers as enabled.
        run(&mut state, &mut actions, Vec::new());
        click(&mut state, &mut actions, create_at);
        assert!(
            matches!(actions.as_slice(), [Action::Create(req)] if req.name == "Gated"),
            "accepting the EULA enables Create, got {actions:?}"
        );
    }

    #[test]
    fn a_custom_icon_travels_as_64px_png_bytes() {
        let mut panel = CreatePanel::default();
        panel.on_versions("paper".to_string(), vec![group(&["1.21.11"])]);
        panel.on_builds("paper", "1.21.11", vec![build(132)]);
        panel.name = "Custom".to_string();
        panel.eula = true;
        panel.icon = "custom".to_string();
        let bytes = icons::write_png("gold");
        panel.custom_icon = Some(bytes.clone());

        let request = panel.request(0, &PlanLimits::free()).unwrap();
        assert_eq!(request.icon, "custom");
        assert_eq!(request.icon_png.as_deref(), Some(bytes.as_slice()));

        panel.icon = "grass".to_string();
        assert!(
            panel
                .request(0, &PlanLimits::free())
                .unwrap()
                .icon_png
                .is_none(),
            "a preset ignores stale custom bytes"
        );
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
        state.create.on_builds("paper", "1.19.1", vec![build(106)]);
        state.create.runtimes_scanned = true;
        state.create.runtimes = vec![
            java::Runtime {
                java_exe: PathBuf::from("C:/Program Files/Eclipse Adoptium/jdk-21/bin/java.exe"),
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
            texts.iter().any(|t| t.2 == "Install"),
            "the missing exact JDK is one compact Install link away"
        );
        assert!(
            texts.iter().any(|t| t.2 == "Manage"),
            "the Java bar offers a Manage link"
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
                java_exe: PathBuf::from("C:/Program Files/Eclipse Adoptium/jdk-21/bin/java.exe"),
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
            all.iter().filter(|t| **t == "Eclipse Temurin 21").count() == 1,
            "the system-satisfied row is listed once, got {all:?}"
        );
        assert!(
            all.iter().filter(|t| **t == "Installed on system").count() == 2,
            "both system-satisfied managed rows carry the Installed on system badge, got {all:?}"
        );
        assert!(
            !all.iter().any(|t| *t == "System JDK Active"),
            "the old System JDK Active badge is gone, got {all:?}"
        );
        assert!(
            !all.iter().any(|t| *t == "Detected on this computer"),
            "the duplicate top section is gone, got {all:?}"
        );
        assert!(
            all.iter().any(|t| t.contains("Eclipse Adoptium")),
            "the system Temurin row points at the system install, got {all:?}"
        );
        assert!(
            all.iter().any(|t| t.contains("Microsoft")),
            "the non-Temurin system JDK row points at its system install, got {all:?}"
        );
        assert!(
            !all.iter().any(|t| t.contains("Not Installed")),
            "system-satisfied rows must not read as missing, got {all:?}"
        );
        assert!(
            !all.iter().any(|t| *t == "Download Temurin"),
            "system-satisfied managed rows hide Download Temurin, got {all:?}"
        );
    }

    #[test]
    fn the_runtimes_pane_offers_download_scan_and_browse_in_one_header() {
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
        let header_y = |texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str| -> f32 {
            texts
                .iter()
                .find(|(_, _, t)| t == needle)
                .unwrap_or_else(|| panic!("section header missing: {needle:?}"))
                .0
                .y
        };

        let texts = render(&mut state);
        let all: Vec<&str> = texts.iter().map(|t| t.2.as_str()).collect();
        assert!(
            all.iter()
                .any(|t| *t == "Managed Runtimes (downloaded by this app)"),
            "the single unified section header is shown, got {all:?}"
        );
        assert!(
            !all.iter().any(|t| *t == "Detected on this computer"),
            "the duplicate top section is gone, got {all:?}"
        );
        assert!(
            all.iter().filter(|t| **t == "⟳ Scan System").count() == 1,
            "exactly one Scan System button drives the scan, got {all:?}"
        );
        assert!(
            all.iter().filter(|t| **t == "Browse…").count() == 1,
            "exactly one Browse… button is shown, got {all:?}"
        );
        assert!(
            all.iter().any(|t| *t == "Not Installed"),
            "the missing runtime row reads as Not Installed, got {all:?}"
        );

        let out = click(&mut state, button_at(&texts, "Download Temurin"));
        assert_eq!(out, vec![Action::DownloadJdk(21)]);
        let out = click(&mut state, button_at(&texts, "⟳ Scan System"));
        assert_eq!(out, vec![Action::ScanTemurin]);
        let out = click(&mut state, button_at(&texts, "Browse…"));
        assert_eq!(out, vec![Action::BrowseTemurin]);

        state.runtimes.busy_major = Some(21);
        state.runtimes.progress = (64 << 20, Some(128 << 20));
        let texts = render(&mut state);
        let all: Vec<&str> = texts.iter().map(|t| t.2.as_str()).collect();
        assert!(
            all.iter()
                .any(|t| t.contains("50%") && t.contains("64 MB / 128 MB")),
            "download progress shows percentage and MB / MB readout, got {all:?}"
        );
        assert!(
            all.iter().any(|t| *t == "Cancel"),
            "download progress keeps the Cancel action, got {all:?}"
        );
        state.runtimes.busy_major = None;
        state.runtimes.progress = (0, None);

        let scanning_beside = |texts: &[(egui::Pos2, egui::Vec2, String)], header: &str| -> bool {
            let hy = header_y(texts, header);
            texts
                .iter()
                .any(|(pos, _, t)| t == "Scanning..." && (pos.y - hy).abs() < 12.0)
        };

        state.runtimes.scanning_java = true;
        let texts = render(&mut state);
        let all: Vec<&str> = texts.iter().map(|t| t.2.as_str()).collect();
        assert!(
            scanning_beside(&texts, "Managed Runtimes (downloaded by this app)"),
            "a system scan shows its inline indicator beside the section header, got {all:?}"
        );
        let out = click(&mut state, button_at(&texts, "⟳ Scan System"));
        assert!(
            out.is_empty(),
            "Scan System is disabled while scanning, got {out:?}"
        );

        state.runtimes.scanning_java = false;
        state.runtimes.loading = true;
        let texts = render(&mut state);
        let all: Vec<&str> = texts.iter().map(|t| t.2.as_str()).collect();
        assert!(
            scanning_beside(&texts, "Managed Runtimes (downloaded by this app)"),
            "a managed scan shows its inline indicator beside the section header, got {all:?}"
        );
        let out = click(&mut state, button_at(&texts, "⟳ Scan System"));
        assert!(
            out.is_empty(),
            "Scan System is disabled while scanning, got {out:?}"
        );
        assert!(
            !all.iter()
                .any(|t| t.contains("Scanning installed Java")
                    || t.contains("Scanning Eclipse Temurin")),
            "no old full-width scan bar labels remain, got {all:?}"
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
            "I agree to the Minecraft EULA",
        ] {
            assert!(
                texts.iter().any(|t| t.2 == title),
                "missing stacked option {title:?}"
            );
        }
        assert!(
            texts.iter().any(|t| t.2 == "aka.ms/MinecraftEULA"),
            "the EULA link stays clickable"
        );
        assert!(
            !texts.iter().any(|t| t.2 == "Managed Workspace Directory"),
            "the old separate directory row is gone"
        );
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
        let pos_of = |texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str| -> egui::Pos2 {
            let (pos, size) = texts
                .iter()
                .find(|(_, _, t)| t.as_str() == needle)
                .map(|(p, s, _)| (*p, *s))
                .unwrap_or_else(|| panic!("option title not painted: {needle:?}"));
            pos + size * 0.5
        };
        let toggle_at = |texts: &[(egui::Pos2, egui::Vec2, String)],
                         caption: &str,
                         near_y: f32|
         -> egui::Pos2 {
            let (pos, size) = texts
                .iter()
                .filter(|(_, _, t)| t.as_str() == caption)
                .min_by(|(a, _, _), (b, _, _)| {
                    (a.y - near_y)
                        .abs()
                        .partial_cmp(&(b.y - near_y).abs())
                        .unwrap()
                })
                .map(|(p, s, _)| (*p, *s))
                .unwrap_or_else(|| panic!("toggle caption not painted: {caption:?}"));
            pos + size * 0.5
        };

        let texts = run(&mut state, vec![]);
        let online_y = texts
            .iter()
            .find(|(_, _, t)| t == "Online Mode (Mojang Auth)")
            .expect("online title painted")
            .0
            .y;
        let playit_y = texts
            .iter()
            .find(|(_, _, t)| t == "Auto-Link Playit.gg Tunnel")
            .expect("playit title painted")
            .0
            .y;
        let online = toggle_at(&texts, "Enabled", online_y);
        let playit = toggle_at(&texts, "Disabled", playit_y);
        let eula = pos_of(&texts, "I agree to the Minecraft EULA");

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

        let request = panel
            .request(1, &limits)
            .expect("an existing server no longer gates migration");
        assert!(!request.link);
        assert_eq!(request.name, "Old Factions");
        panel.import = false;
        assert!(panel.request(0, &limits).unwrap().link, "Link is zero copy");
    }

    #[derive(Debug)]
    struct DroppedPath(PathBuf);

    impl egui::DroppedFile for DroppedPath {
        fn path(&self) -> &std::path::Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err("test stub".to_string())
        }
    }

    fn run_migration(
        ctx: &egui::Context,
        state: &mut HubState,
        input: egui::RawInput,
    ) -> (Vec<String>, Vec<Action>) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let mut actions = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..input
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    actions = migration(ui, state);
                });
            },
        );
        let texts = painted_texts(&output)
            .into_iter()
            .map(|(_, _, t)| t)
            .collect();
        output.drop_without_applying_deltas();
        (texts, actions)
    }

    #[test]
    fn dragging_a_folder_over_migration_shows_the_drop_zone() {
        let ctx = egui::Context::default();
        let hovered = || egui::RawInput {
            hovered_files: vec![egui::HoveredFile {
                path: Some(PathBuf::from("C:/Servers/Old")),
                mime: String::new(),
            }],
            ..Default::default()
        };

        let mut state = HubState::default();
        let (texts, actions) = run_migration(&ctx, &mut state, hovered());
        assert!(actions.is_empty());
        assert!(
            texts.iter().any(|t| t == "Drop server folder here"),
            "drag hover shows the primary drop label, got {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Release to scan this folder"),
            "drag hover shows the secondary hint, got {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "Scan Folder"),
            "the picker controls yield to the drop zone while hovering"
        );

        // With a running server the drop zone stays open: importing another
        // server folder is allowed.
        let mut existing = HubState::default();
        existing.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 0)],
        ));
        assert!(!existing.at_cap());
        assert!(existing.running_at_cap());
        let (texts, _) = run_migration(&ctx, &mut existing, hovered());
        assert!(texts.iter().any(|t| t == "Drop server folder here"));
        assert!(
            texts.iter().any(|t| t == "Release to scan this folder"),
            "drop zone invites the scan, got {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("Workspace limit reached")),
            "adding servers is unlimited, got {texts:?}"
        );
    }

    #[test]
    fn dropping_a_folder_scans_it_and_a_file_warns() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("OldServer");
        std::fs::create_dir(&folder).unwrap();

        // Directory drop: path is filled and the scan starts immediately.
        let mut state = HubState::default();
        let (_, actions) = run_migration(
            &ctx,
            &mut state,
            egui::RawInput {
                dropped_files: vec![std::sync::Arc::new(DroppedPath(folder.clone()))],
                ..Default::default()
            },
        );
        let expected = folder.to_string_lossy().into_owned();
        assert_eq!(state.migration.path, expected);
        assert!(state.migration.scanning);
        assert!(state.migration.error.is_empty());
        assert_eq!(actions, vec![Action::ScanFolder(expected.clone())]);

        // With a running server a drop still scans; only running a second
        // server is limited.
        let mut busy = HubState::default();
        busy.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 0)],
        ));
        assert!(!busy.at_cap());
        assert!(busy.running_at_cap());
        let (_, actions) = run_migration(
            &ctx,
            &mut busy,
            egui::RawInput {
                dropped_files: vec![std::sync::Arc::new(DroppedPath(folder.clone()))],
                ..Default::default()
            },
        );
        assert_eq!(actions, vec![Action::ScanFolder(expected)]);
        assert!(busy.migration.scanning);

        // Single-file drop: inline warning, no silent failure, no scan.
        let file = dir.path().join("server.jar");
        std::fs::write(&file, b"stub").unwrap();
        let mut state = HubState::default();
        state.migration.scan = Some(scan("C:\\Old"));
        let (texts, actions) = run_migration(
            &ctx,
            &mut state,
            egui::RawInput {
                dropped_files: vec![std::sync::Arc::new(DroppedPath(file))],
                ..Default::default()
            },
        );
        assert!(actions.is_empty());
        assert_eq!(
            state.migration.error,
            "Please drop a server folder, not an individual file"
        );
        assert!(state.migration.scan.is_none());
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Please drop a server folder")),
            "the warning is painted inline, got {texts:?}"
        );
    }

    #[test]
    fn migration_picker_is_a_drop_hero_with_collapsible_manual_path() {
        let ctx = egui::Context::default();
        let mut state = HubState::default();
        let (texts, _) = run_migration(
            &ctx,
            &mut state,
            egui::RawInput {
                time: Some(1.0),
                ..Default::default()
            },
        );
        for needle in [
            "Drag & drop an existing Minecraft server folder here",
            "Browse Folder…",
            "Scan Folder",
            "▾ Hide manual path",
        ] {
            assert!(
                texts.iter().any(|t| t == needle),
                "missing {needle:?}, got {texts:?}"
            );
        }
        assert!(!texts.iter().any(|t| t == "▸ Enter path manually"));

        state.migration.manual_open = false;
        let (texts, _) = run_migration(
            &ctx,
            &mut state,
            egui::RawInput {
                time: Some(2.0),
                ..Default::default()
            },
        );
        assert!(texts.iter().any(|t| t == "▸ Enter path manually"));
        assert!(
            !texts.iter().any(|t| t == "Scan Folder"),
            "collapsed manual path hides the inline Scan Folder action"
        );
    }

    #[test]
    fn settings_renders_limit_tiles_and_right_aligned_behavior_pill() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1600.0));
        let mut state = HubState {
            workspace: Workspace {
                name: "Default".to_string(),
                path: PathBuf::from("C:/ws"),
            },
            ..Default::default()
        };
        state.settings.root_edit = "C:\\ws".to_string();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let actions = settings(ui, &mut state);
                    assert!(actions.is_empty());
                });
            },
        );
        let texts = painted_texts(&output);
        output.drop_without_applying_deltas();
        let all: Vec<&str> = texts.iter().map(|(_, _, t)| t.as_str()).collect();
        for needle in [
            "servers/ · tools/ · runtimes/ · cache/jars/ · backups/",
            "Open Folder",
            "Browse…",
            "Move Root",
            "Servers per workspace",
            "Running servers at once",
            "RAM per server",
            "1024–4096 MB",
            "Max players cap",
            "Remote servers",
            "Local-only",
            "Behavior",
            "Always Active",
            "Danger Zone",
            "Remove Workspace (Keep Files)",
            "Delete Workspace & Servers (Permanent)",
            "Remove Workspace…",
            "Delete Workspace & Servers…",
        ] {
            assert!(
                all.contains(&needle),
                "settings missing {needle:?}, got {all:?}"
            );
        }
        assert_eq!(
            texts.iter().filter(|(_, _, t)| t == "C:\\ws").count(),
            2,
            "the workspace path appears in the root input and the Danger Zone scope summary"
        );

        let pos = |name: &str| {
            texts
                .iter()
                .find(|(_, _, t)| t == name)
                .map(|(p, _, _)| *p)
                .unwrap_or_else(|| panic!("painted text not found: {name:?}"))
        };
        assert!((pos("Open Folder").y - pos("Browse…").y).abs() < 2.0);
        assert!((pos("Browse…").y - pos("Move Root").y).abs() < 2.0);

        let servers = pos("Servers per workspace");
        let running = pos("Running servers at once");
        let ram = pos("RAM per server");
        let players = pos("Max players cap");
        let remote = pos("Remote servers");
        assert!(
            (servers.y - running.y).abs() < 2.0,
            "first tile row pairs servers and running servers ({servers:?}, {running:?})"
        );
        assert!(
            (ram.y - players.y).abs() < 2.0,
            "second tile row pairs RAM and players ({ram:?}, {players:?})"
        );
        assert!(
            running.x > servers.x + 100.0,
            "the running-servers tile sits in the right column"
        );
        assert!(
            ram.y > servers.y + 20.0,
            "the RAM tile sits in row two"
        );
        assert!(
            remote.y > ram.y + 20.0,
            "the remote tile sits alone in row three"
        );
        assert!(
            (remote.x - servers.x).abs() < 2.0,
            "the remote tile sits in the left column"
        );

        let title = pos("Keep Servers Running When Returning to Projects Hub");
        let enabled = pos("Always Active");
        assert!(
            enabled.x > title.x + 400.0,
            "Always Active badge sits at the far right of the behavior row (title x {}, badge x {})",
            title.x,
            enabled.x
        );
        assert!(
            (enabled.y - title.y).abs() < 40.0,
            "Always Active badge shares the behavior row (title y {}, badge y {})",
            title.y,
            enabled.y
        );
        assert!(
            enabled.x > 1400.0 && enabled.x < 1592.0,
            "Always Active badge stays flush right in the full-width settings pane at 1600px (badge x {})",
            enabled.x
        );
        assert!(
            !all.contains(&"Enabled"),
            "the behavior row uses a static read-only badge, not a toggle label"
        );
    }

    fn settings_frame(
        ctx: &egui::Context,
        state: &mut HubState,
        screen: egui::Rect,
        events: Vec<egui::Event>,
    ) -> (Vec<(egui::Pos2, egui::Vec2, String)>, Vec<Action>) {
        let mut actions = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    actions = settings(ui, state);
                });
            },
        );
        let texts = painted_texts(&output);
        output.drop_without_applying_deltas();
        (texts, actions)
    }

    fn text_center(texts: &[(egui::Pos2, egui::Vec2, String)], needle: &str) -> egui::Pos2 {
        texts
            .iter()
            .find(|(_, _, t)| t == needle)
            .map(|(p, size, _)| *p + *size * 0.5)
            .unwrap_or_else(|| {
                panic!(
                    "painted text not found: {needle:?}, got {:?}",
                    texts.iter().map(|(_, _, t)| t).collect::<Vec<_>>()
                )
            })
    }

    fn click_settings(
        ctx: &egui::Context,
        state: &mut HubState,
        screen: egui::Rect,
        pos: egui::Pos2,
    ) -> Vec<Action> {
        let _ = settings_frame(
            ctx,
            state,
            screen,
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
        settings_frame(
            ctx,
            state,
            screen,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        )
        .1
    }

    fn danger_state(online: bool) -> HubState {
        const WS: &str = "C:/ws/MyWorkspace";
        let total = (475.9 * (1u64 << 30) as f64) as u64;
        let mut state = HubState::default();
        let server_state = if online {
            ServerState::Online
        } else {
            ServerState::Offline
        };
        state.apply(snapshot(
            vec![
                entry("alpha", "Alpha", ServerKind::Managed),
                entry("beta", "Beta", ServerKind::Managed),
            ],
            vec![
                status("alpha", server_state, 0),
                status("beta", ServerState::Offline, 0),
            ],
        ));
        state.workspace = Workspace {
            name: "My Workspace".to_string(),
            path: PathBuf::from(WS),
        };
        state.usage = WorkspaceUsage {
            used_bytes: 733 * (1u64 << 20),
            total_volume_bytes: total,
            server_count: 2,
        };
        state
    }

    /// Danger Zone: lists the exact workspace root, server count and disk
    /// size, and permanent deletion only enables after typing the folder
    /// name (or DELETE) in the confirmation modal.
    #[test]
    fn danger_zone_lists_scope_and_permanent_delete_requires_typing() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1600.0));
        let mut state = danger_state(false);
        let path = state.workspace.path.to_string_lossy().into_owned();
        let shown_path = win_path(&path);

        let (texts, actions) = settings_frame(&ctx, &mut state, screen, Vec::new());
        assert!(actions.is_empty());
        let all: Vec<&str> = texts.iter().map(|(_, _, t)| t.as_str()).collect();
        for needle in [
            "Danger Zone",
            "Remove Workspace (Keep Files)",
            "Delete Workspace & Servers (Permanent)",
            "2 Servers",
            "733 MB on disk",
        ] {
            assert!(
                all.iter().any(|t| t.contains(needle) || *t == needle),
                "danger zone missing {needle:?}, got {all:?}"
            );
        }
        assert!(
            all.contains(&shown_path.as_str()),
            "danger zone shows the workspace root path, got {all:?}"
        );

        let delete_button = text_center(&texts, "Delete Workspace & Servers…");
        let out = click_settings(&ctx, &mut state, screen, delete_button);
        assert!(out.is_empty(), "opening the modal never deletes on click");
        let dialog = state
            .settings
            .removal
            .as_ref()
            .expect("Delete opens a confirmation modal");
        assert!(dialog.delete_files);
        assert_eq!(dialog.workspace_path, path);
        assert_eq!(dialog.server_count, 2);

        let (texts, actions) = settings_frame(&ctx, &mut state, screen, Vec::new());
        assert!(actions.is_empty());
        let all: Vec<&str> = texts.iter().map(|(_, _, t)| t.as_str()).collect();
        for needle in [
            "Delete Workspace \"My Workspace\"?",
            "2 servers will be permanently deleted",
            "733 MB on disk",
        ] {
            assert!(
                all.iter().any(|t| t.contains(needle) || *t == needle),
                "delete modal missing {needle:?}, got {all:?}"
            );
        }
        assert!(
            all.iter()
                .any(|t| t.contains("Type the workspace folder name") && t.contains("DELETE")),
            "delete modal asks for the folder name or DELETE, got {all:?}"
        );
        assert!(
            all.contains(&shown_path.as_str()),
            "delete modal lists the workspace path, got {all:?}"
        );

        // Disabled until the right text is typed: wrong/empty input is inert.
        let confirm = text_center(&texts, "Delete Workspace & Servers");
        for typed in ["", "wrong-name"] {
            state.settings.removal.as_mut().unwrap().confirm = typed.to_string();
            let _ = settings_frame(&ctx, &mut state, screen, Vec::new());
            let out = click_settings(&ctx, &mut state, screen, confirm);
            assert!(
                out.is_empty(),
                "typed {typed:?} must not enable permanent deletion"
            );
            assert!(state.settings.removal.is_some(), "modal stays open");
        }

        // Typing the workspace folder name enables the red confirm button.
        state.settings.removal.as_mut().unwrap().confirm = "MyWorkspace".to_string();
        let _ = settings_frame(&ctx, &mut state, screen, Vec::new());
        let out = click_settings(&ctx, &mut state, screen, confirm);
        assert_eq!(
            out,
            vec![Action::RemoveWorkspace {
                path: path.clone(),
                delete_files: true,
            }]
        );
        assert!(state.settings.removal.is_none(), "confirmed modal closes");

        // DELETE (case-insensitive) is accepted as well.
        state.settings.removal = Some(WorkspaceRemovalDialog {
            delete_files: true,
            workspace_name: "My Workspace".to_string(),
            workspace_path: path.clone(),
            server_count: 2,
            used_bytes: 733 * (1u64 << 20),
            confirm: "delete".to_string(),
        });
        let (texts, _) = settings_frame(&ctx, &mut state, screen, Vec::new());
        let confirm = text_center(&texts, "Delete Workspace & Servers");
        let out = click_settings(&ctx, &mut state, screen, confirm);
        assert_eq!(
            out,
            vec![Action::RemoveWorkspace {
                path: path.clone(),
                delete_files: true,
            }]
        );
    }

    /// Keep-files removal takes effect from its modal, while any running
    /// server hard-blocks both options with a clear message.
    #[test]
    fn workspace_removal_modal_handles_keep_files_and_running_guard() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1600.0));
        let mut state = danger_state(false);
        let path = state.workspace.path.to_string_lossy().into_owned();

        let (texts, _) = settings_frame(&ctx, &mut state, screen, Vec::new());
        let remove_button = text_center(&texts, "Remove Workspace…");
        let out = click_settings(&ctx, &mut state, screen, remove_button);
        assert!(out.is_empty(), "opening the modal never removes on click");
        assert_eq!(
            state.settings.removal.as_ref().map(|d| d.delete_files),
            Some(false)
        );

        let (texts, _) = settings_frame(&ctx, &mut state, screen, Vec::new());
        let all: Vec<&str> = texts.iter().map(|(_, _, t)| t.as_str()).collect();
        assert!(
            all.iter()
                .any(|t| t.contains("Remove Workspace \"My Workspace\"?")),
            "remove modal title names the workspace, got {all:?}"
        );
        assert!(
            all.iter()
                .any(|t| t.contains("2 servers will be unlinked (files stay on disk)")),
            "remove modal explains files stay on disk, got {all:?}"
        );
        assert!(
            !all.iter()
                .any(|t| t.contains("Type the workspace folder name")),
            "keep-files removal does not require typing"
        );

        let confirm = text_center(&texts, "Remove Workspace");
        let out = click_settings(&ctx, &mut state, screen, confirm);
        assert_eq!(
            out,
            vec![Action::RemoveWorkspace {
                path: path.clone(),
                delete_files: false,
            }]
        );
        assert!(state.settings.removal.is_none());

        // A running server blocks the confirmation even with the exact name.
        let mut running = danger_state(true);
        running.settings.removal = Some(WorkspaceRemovalDialog {
            delete_files: true,
            workspace_name: "My Workspace".to_string(),
            workspace_path: path.clone(),
            server_count: 2,
            used_bytes: 733 * (1u64 << 20),
            confirm: "MyWorkspace".to_string(),
        });
        let (texts, actions) = settings_frame(&ctx, &mut running, screen, Vec::new());
        assert!(actions.is_empty());
        let all: Vec<&str> = texts.iter().map(|(_, _, t)| t.as_str()).collect();
        assert!(
            all.iter()
                .any(|t| t.contains("Cannot continue while servers are running")
                    && t.contains("Stop every running server")),
            "running warning explains what to do first, got {all:?}"
        );
        assert!(
            all.iter().any(|t| t.contains(
                "Stop every running server in this workspace before removing or deleting it"
            )),
            "danger zone also warns inline while a server is running, got {all:?}"
        );
        let confirm = text_center(&texts, "Delete Workspace & Servers");
        let out = click_settings(&ctx, &mut running, screen, confirm);
        assert!(
            out.is_empty(),
            "running server blocks permanent deletion even with typed confirmation"
        );
        assert!(running.settings.removal.is_some(), "modal stays open");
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

    /// Every painted rectangle with its stroke: `(rect, radius, fill, stroke)`.
    fn painted_rect_styles(
        output: &egui::FullOutput,
    ) -> Vec<(egui::Rect, u8, egui::Color32, egui::Stroke)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Rect, u8, egui::Color32, egui::Stroke)>) {
            match shape {
                egui::Shape::Rect(r) => out.push((r.rect, r.corner_radius.nw, r.fill, r.stroke)),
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

    /// Paired endpoints of every painted straight line segment.
    fn painted_line_segments(output: &egui::FullOutput) -> Vec<[egui::Pos2; 2]> {
        fn walk(shape: &egui::Shape, out: &mut Vec<[egui::Pos2; 2]>) {
            match shape {
                egui::Shape::LineSegment { points, .. } => out.push(*points),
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
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(320.0, 160.0), egui::Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        egui::CornerRadius::same(16),
                        crate::gui::theme::SURFACE,
                    );
                    dashed_border(
                        ui.painter(),
                        rect,
                        16.0,
                        crate::gui::theme::ACCENT,
                        8.0,
                        5.0,
                    );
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

    /// Every secondary Hub pane (Migration, Runtimes, Tunnels, Backups and
    /// Settings) stretches its cards across the full scrollable pane width,
    /// matching the Server Dashboard's edge-to-edge layout.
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
            match tab {
                HubTab::Migration
                | HubTab::Runtimes
                | HubTab::Tunnels
                | HubTab::Backups
                | HubTab::Settings => assert!(
                    (1550.0..=1586.0).contains(&widest),
                    "{tab:?} cards span the full pane at 1600px (widest {widest}px)"
                ),
                HubTab::Projects => {}
            }
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn hub_toolbar_aligns_refresh_and_stats_pill() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        for width in [560.0f32, 900.0, 1400.0] {
            let mut state = HubState::default();
            state.apply(snapshot(
                vec![entry("alpha", "Alpha", ServerKind::Managed)],
                vec![status("alpha", ServerState::Online, 1)],
            ));
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 760.0));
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
            let refresh = texts
                .iter()
                .find(|(_, _, t)| t.contains("Refresh"))
                .expect("Refresh label painted");
            let stats = texts
                .iter()
                .find(|(_, _, t)| t == "1 \u{b7} 1 \u{b7} 1 \u{b7} 0")
                .expect("stats pill compact label painted");
            let refresh_cy = refresh.0.y + refresh.1.y * 0.5;
            let stats_cy = stats.0.y + stats.1.y * 0.5;
            assert!(
                (refresh_cy - stats_cy).abs() < 1.0,
                "Refresh and stats pill sit on the same horizontal level at {width}px \
                 ({refresh_cy:.1} vs {stats_cy:.1})"
            );
            // Both controls are 34px pills with matching top/bottom edges.
            let mut pills: Vec<egui::Rect> = painted_rects(&output)
                .into_iter()
                .filter(|(r, rad, fill)| {
                    *rad == 10 && *fill == CARD && (r.height() - 34.0).abs() < 0.5
                })
                .map(|(r, _, _)| r)
                .collect();
            pills.dedup_by(|a, b| {
                (a.min.x - b.min.x).abs() < 0.5 && (a.min.y - b.min.y).abs() < 0.5
            });
            let refresh_rect = pills
                .iter()
                .find(|r| (r.center().y - refresh_cy).abs() < 4.0 && r.min.x < width * 0.5)
                .expect("Refresh pill rect");
            let stats_rect = pills
                .iter()
                .find(|r| (r.center().y - stats_cy).abs() < 4.0 && r.max.x > width * 0.5)
                .expect("stats pill rect");
            assert!((refresh_rect.top() - stats_rect.top()).abs() < 0.5);
            assert!((refresh_rect.bottom() - stats_rect.bottom()).abs() < 0.5);
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn hub_card_inline_controls_dispatch_lifecycle_actions() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 800.0));
        let render =
            |state: &mut HubState, events: Vec<egui::Event>| -> (egui::FullOutput, Vec<Action>) {
                let mut actions = Vec::new();
                let out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        egui::CentralPanel::default().show(ui, |ui| {
                            let card = state.cards[0].clone();
                            server_card(ui, &card, state, &mut actions);
                        });
                    },
                );
                (out, actions)
            };
        let click_card = |state: &mut HubState, pos: egui::Pos2| -> Vec<Action> {
            let mut all = Vec::new();
            for events in [
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ] {
                let (out, actions) = render(state, events);
                all.extend(actions);
                out.drop_without_applying_deltas();
            }
            all
        };

        // Offline card: one labelled emerald Start button with a play glyph.
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha",
            ServerKind::Managed,
            ServerState::Offline,
        )]);
        let (out, _) = render(&mut state, Vec::new());
        let texts = painted_texts(&out);
        assert!(texts.iter().any(|(_, _, t)| t == "Start"));
        let start_rect = painted_rects(&out)
            .into_iter()
            .find(|(r, rad, fill)| {
                *rad == 8
                    && *fill != egui::Color32::TRANSPARENT
                    && (r.height() - 30.0).abs() < 0.5
                    && (r.width() - 108.0).abs() < 0.5
            })
            .map(|(r, _, _)| r)
            .expect("offline Start button");
        out.drop_without_applying_deltas();
        let actions = click_card(&mut state, start_rect.center());
        assert!(
            actions.contains(&Action::Start("alpha".into())),
            "offline Start dispatches Start: {actions:?}"
        );

        // Online card: three compact icon-only buttons (Restart, Pause, Stop).
        let enabled_states = [
            (ServerState::Online, Action::Pause("alpha".into())),
            (ServerState::Paused, Action::Resume("alpha".into())),
        ];
        for (server_state, middle_action) in enabled_states {
            let mut state = state_with(vec![card(
                "alpha",
                "Alpha",
                ServerKind::Managed,
                server_state,
            )]);
            let (out, _) = render(&mut state, Vec::new());
            let texts = painted_texts(&out);
            assert!(
                !texts.iter().any(|(_, _, t)| t == "Start"),
                "online/paused card hides labelled Start"
            );
            let card_rect = painted_rects(&out)
                .iter()
                .find(|(r, rad, fill)| {
                    *rad == 14 && (r.height() - CARD_HEIGHT).abs() < 0.5 && *fill == CARD
                })
                .map(|(r, _, _)| *r)
                .expect("card plate");
            let mut controls: Vec<egui::Rect> = painted_rects(&out)
                .into_iter()
                .filter(|(r, rad, fill)| {
                    *rad == 8
                        && *fill != egui::Color32::TRANSPARENT
                        && (r.height() - 30.0).abs() < 0.5
                        && (r.width() - 34.0).abs() < 0.5
                })
                .map(|(r, _, _)| r)
                .collect();
            controls.sort_by(|a, b| a.min.x.partial_cmp(&b.min.x).unwrap());
            controls.dedup_by(|a, b| (a.min.x - b.min.x).abs() < 0.5);
            assert_eq!(
                controls.len(),
                3,
                "{server_state:?} card has three icon controls"
            );
            for c in &controls {
                assert!(
                    card_rect.shrink(8.0).contains_rect(*c),
                    "control {c:?} stays inside the card"
                );
            }
            let footer_top = painted_rects(&out)
                .iter()
                .filter(|(r, rad, fill)| {
                    *rad == 10
                        && (r.height() - 34.0).abs() < 0.5
                        && *fill != egui::Color32::TRANSPARENT
                })
                .map(|(r, _, _)| r.top())
                .fold(f32::INFINITY, f32::min);
            assert!(
                controls.iter().all(|c| c.bottom() < footer_top - 2.0),
                "quick controls sit above the footer"
            );
            out.drop_without_applying_deltas();
            for (i, expected) in [
                Action::Restart("alpha".into()),
                middle_action,
                Action::Stop("alpha".into()),
            ]
            .into_iter()
            .enumerate()
            {
                let actions = click_card(&mut state, controls[i].center());
                assert!(
                    actions.contains(&expected),
                    "{server_state:?} control {i} dispatches {expected:?}: {actions:?}"
                );
            }
        }
    }

    #[test]
    fn stats_pill_expands_and_collapses_on_click() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = HubState::default();
        state.apply(snapshot(
            vec![entry("alpha", "Alpha", ServerKind::Managed)],
            vec![status("alpha", ServerState::Online, 1)],
        ));
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 720.0));
        let mut pill_rect = None;
        let render = |ctx: &egui::Context,
                      state: &mut HubState,
                      events: Vec<egui::Event>,
                      pill_rect: &mut Option<egui::Rect>|
         -> Vec<String> {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let response = stats_pill(ui, state);
                        *pill_rect = Some(response.rect);
                    });
                },
            );
            let texts = painted_texts(&output)
                .into_iter()
                .map(|(_, _, t)| t)
                .collect();
            output.drop_without_applying_deltas();
            texts
        };
        let texts = render(&ctx, &mut state, Vec::new(), &mut pill_rect);
        assert!(texts.iter().any(|t| t == "1 · 1 · 1 · 0"));
        assert!(texts.iter().any(|t| t == "◂"), "expanded arrow prompt");
        assert!(!texts.iter().any(|t| t == "▸"));
        let collapsed_w = pill_rect.unwrap().width();
        let center = pill_rect.unwrap().center();
        // Two frames: down then up.
        render(
            &ctx,
            &mut state,
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut pill_rect,
        );
        render(
            &ctx,
            &mut state,
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut pill_rect,
        );
        assert!(state.stats_expanded, "clicking the pill expands it");
        let texts = render(&ctx, &mut state, Vec::new(), &mut pill_rect);
        assert!(
            texts
                .iter()
                .any(|t| t == "1 Server · 1 Online · 1 Managed · 0 Linked"),
            "expanded pill shows full labelled stats: {texts:?}"
        );
        assert!(
            pill_rect.unwrap().width() > collapsed_w + 1.0,
            "expanded pill is wider than collapsed"
        );
        assert!(texts.iter().any(|t| t == "▸"), "collapse arrow shown");
        assert!(!texts.iter().any(|t| t == "◂"));
    }

    #[test]
    fn empty_state_stacks_create_above_import_dead_center() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        for width in [760.0f32, 1100.0, 1500.0] {
            let mut state = HubState::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = projects(ui, &mut state);
                    });
                },
            );
            let texts = painted_texts(&output);
            let create = texts
                .iter()
                .find(|(_, _, t)| t == "+ Create Server")
                .expect("create action");
            let import = texts
                .iter()
                .find(|(_, _, t)| t == "Import Existing Folder…")
                .expect("import action");
            assert!(create.0.y < import.0.y, "Create sits above Import");
            fn button_rect(
                output: &egui::FullOutput,
                text: &(egui::Pos2, egui::Vec2, String),
            ) -> egui::Rect {
                fn walk(shape: &egui::Shape, center: egui::Pos2, out: &mut Option<egui::Rect>) {
                    match shape {
                        egui::Shape::Rect(r) if r.rect.contains(center) => {
                            let w = r.rect.width();
                            if w > 60.0 && w < 400.0 && r.rect.height() < 60.0 {
                                if out.map_or(true, |b: egui::Rect| w > b.width()) {
                                    *out = Some(r.rect);
                                }
                            }
                        }
                        egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, center, out)),
                        _ => {}
                    }
                }
                let center = text.0 + text.1 * 0.5;
                let mut best = None;
                for c in &output.shapes {
                    walk(&c.shape, center, &mut best);
                }
                best.expect("button rect")
            }
            let create_rect = button_rect(&output, create);
            let import_rect = button_rect(&output, import);
            let gap = import_rect.top() - create_rect.bottom();
            assert!(
                gap >= 6.0 && gap <= 24.0,
                "buttons stack directly at {width}px (gap {gap})"
            );
            let create_cx = create.0.x + create.1.x * 0.5;
            let import_cx = import.0.x + import.1.x * 0.5;
            assert!(
                (create_cx - import_cx).abs() < 1.0,
                "both buttons share the centered axis"
            );
            assert!(
                (create_cx - width * 0.5).abs() < 12.0,
                "stack centered in the pane at {width}px (center {create_cx})"
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn hub_sidebar_footer_shows_beta_badge_with_status_clear_at_all_widths() {
        for (width, online, status_label) in [
            (
                crate::gui::sidebar::DEFAULT_WIDTH,
                0usize,
                "Idle".to_string(),
            ),
            (
                crate::gui::sidebar::DEFAULT_WIDTH,
                1,
                "● 1 Online".to_string(),
            ),
            (crate::gui::sidebar::MIN_WIDTH, 0usize, "Idle".to_string()),
            (crate::gui::sidebar::MIN_WIDTH, 1, "● 1 Online".to_string()),
        ] {
            let ctx = egui::Context::default();
            crate::gui::theme::apply(&ctx);
            let mut state = HubState::default();
            let layout = crate::gui::sidebar::SidebarLayout::from_width(width);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0));
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::Panel::left("test-beta-hub-nav")
                        .resizable(false)
                        .exact_size(width)
                        .show_separator_line(false)
                        .frame(
                            egui::Frame::new()
                                .fill(crate::gui::theme::SHELL)
                                .inner_margin(egui::Margin::symmetric(12, 12)),
                        )
                        .show(ui, |ui| {
                            let _ = sidebar(ui, &mut state, online, layout);
                        });
                },
            );
            let texts = painted_texts(&output);
            let visible = painted_row_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();

            let find = |needle: &str| {
                texts
                    .iter()
                    .find(|(_, _, t)| t == needle)
                    .cloned()
                    .unwrap_or_else(|| {
                        panic!("expected {needle:?} in hub footer at {width}px; got {texts:?}")
                    })
            };
            let version = find(crate::gui::hub::display_version());
            let beta = find(RELEASE_CHANNEL);
            let status = find(&status_label);
            assert!(
                visible.iter().any(|t| t == &status_label),
                "status {status_label:?} must not be truncated at {width}px"
            );
            let version_cy = version.0.y + version.1.y * 0.5;
            let beta_cy = beta.0.y + beta.1.y * 0.5;
            let status_cy = status.0.y + status.1.y * 0.5;
            assert!(
                (version_cy - beta_cy).abs() < 1.0,
                "beta badge is vertically centered with the version at {width}px"
            );
            assert!(
                beta.0.x > version.0.x + version.1.x,
                "beta badge sits right beside the version at {width}px"
            );
            assert!(
                (beta_cy - status_cy).abs() < 2.0,
                "footer row shares one baseline at {width}px"
            );
            let beta_center = egui::pos2(beta.0.x + beta.1.x * 0.5, beta_cy);
            let pill = rects
                .iter()
                .find(|(r, _, _)| {
                    (r.height() - 13.0).abs() < 0.75
                        && r.contains(beta_center)
                        && r.width() > beta.1.x
                })
                .map(|(r, _, _)| *r)
                .expect("beta pill painted behind its label");
            assert!(
                pill.right() + 1.0 <= status.0.x,
                "beta badge does not crowd status at {width}px: pill right {}, status left {}",
                pill.right(),
                status.0.x
            );
            assert!(
                (screen.right() - 12.0 - (status.0.x + status.1.x)).abs() < 0.75,
                "status stays right-aligned in the footer at {width}px"
            );
        }
    }

    #[test]
    fn hub_sidebar_anchors_settings_and_uses_neutral_active_white() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = HubState::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 640.0));
        let mut render = |label_t: f32| {
            let layout = crate::gui::sidebar::SidebarLayout {
                width: 240.0,
                label_t,
                compact: false,
            };
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = sidebar(ui, &mut state, 1, layout);
                    });
                },
            );
            let texts = painted_texts(&output);
            let selected_color = {
                fn find_color(shape: &egui::Shape, target: &str) -> Option<egui::Color32> {
                    match shape {
                        egui::Shape::Text(t) if t.galley.text() == target => {
                            Some(t.override_text_color.unwrap_or(t.fallback_color))
                        }
                        egui::Shape::Vec(v) => v.iter().find_map(|s| find_color(s, target)),
                        _ => None,
                    }
                }
                output
                    .shapes
                    .iter()
                    .find_map(|c| find_color(&c.shape, "Home & Projects"))
            };
            output.drop_without_applying_deltas();
            (texts, selected_color)
        };
        let (texts, color) = render(1.0);
        assert_eq!(color, Some(TEXT), "active Hub item is clean white");
        let settings = texts
            .iter()
            .find(|(_, _, t)| t == "App Settings")
            .expect("App Settings row");
        let version = texts
            .iter()
            .find(|(_, _, t)| t == crate::gui::hub::display_version())
            .expect("version without v prefix");
        assert!(
            settings.0.y > 300.0,
            "App Settings anchored toward the bottom"
        );
        assert!(
            version.0.y - settings.0.y < 220.0,
            "App Settings sits right above the footer cards"
        );
        // Collapsing scales and slides the version toward bottom-left.
        let (mid_texts, _) = render(0.5);
        let mid_version = mid_texts
            .iter()
            .find(|(_, _, t)| t == crate::gui::hub::display_version())
            .expect("mid version painted");
        assert!(
            mid_version.0.y > version.0.y,
            "version slides up from bottom"
        );
        assert!(mid_version.1.y < version.1.y, "version scales up on expand");
    }

    #[test]
    fn server_row_progressively_collapses_power_and_open_controls() {
        let long = "a-very-long-tunnel-hostname-that-needs-eliding.joinmc.link";
        let overlaps = |a: egui::Rect, b: egui::Rect| {
            let i = a.intersect(b);
            i.width() > 0.5 && i.height() > 0.5
        };
        for (width, full_power) in [
            (900.0f32, true),
            (650.0, true),
            (560.0, false),
            (360.0, false),
            (320.0, false),
        ] {
            let ctx = egui::Context::default();
            crate::gui::theme::apply(&ctx);
            let mut state = state_with(vec![card(
                "alpha",
                "Alpha SMP",
                ServerKind::Managed,
                ServerState::Online,
            )]);
            state.cards[0].tunnel = long.to_string();
            state.cards[0].port = 25565;
            state.cards[0].playit = true;
            let mut actions = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 700.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.set_width(width);
                                grid(ui, &mut state, &mut actions);
                            },
                        );
                    });
                },
            );
            let texts = painted_texts(&output);
            let rendered = painted_row_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();

            let plate = rects
                .iter()
                .find(|(r, rad, fill)| {
                    *rad == 14 && (r.height() - SERVER_ROW_HEIGHT).abs() < 0.5 && *fill == CARD
                })
                .map(|(r, _, _)| *r)
                .unwrap_or_else(|| panic!("expected single horizontal row at {width}px"));
            assert!(
                !rects.iter().any(|(r, rad, fill)| {
                    *rad == 14 && (r.height() - CARD_HEIGHT).abs() < 0.5 && *fill == CARD
                }),
                "narrow row must not fall back to the tall stacked card at {width}px"
            );

            assert!(
                texts.iter().any(|(_, _, t)| t == "Open"),
                "expected compact Open action at {width}px"
            );
            assert!(
                !texts.iter().any(|(_, _, t)| t == "Open Dashboard"),
                "row uses the compact Open label at every width ({width}px)"
            );

            let tunnel = texts
                .iter()
                .find(|(_, _, t)| t.starts_with("Tunnel:"))
                .map(|(p, s, _)| egui::Rect::from_min_size(*p, *s))
                .unwrap_or_else(|| panic!("tunnel line painted at {width}px"));
            let copy_text = texts
                .iter()
                .find(|(_, _, t)| t == "Copy")
                .map(|(p, s, _)| *p + *s * 0.5)
                .unwrap_or_else(|| panic!("Copy button painted at {width}px"));
            let copy_rect = rects
                .iter()
                .filter(|(r, _, _)| r.contains(copy_text))
                .min_by(|a, b| a.0.area().partial_cmp(&b.0.area()).unwrap())
                .map(|(r, _, _)| *r)
                .expect("Copy button background painted");
            let controls: Vec<egui::Rect> = rects
                .iter()
                .filter(|(r, rad, fill)| {
                    *rad == 8
                        && (r.height() - ROW_ACTION_HEIGHT).abs() < 0.5
                        && plate.contains_rect(*r)
                        && *fill != egui::Color32::TRANSPARENT
                })
                .map(|(r, _, _)| *r)
                .collect();
            let expected_controls = if full_power { 3 } else { 1 };
            assert_eq!(
                controls.len(),
                expected_controls,
                "expected {expected_controls} power control(s) at {width}px: {controls:?}"
            );
            for button in std::iter::once(copy_rect).chain(controls.iter().copied()) {
                assert!(
                    plate.shrink(4.0).contains_rect(button),
                    "button {button:?} escaped the row {plate:?} at {width}px"
                );
            }
            assert!(
                !overlaps(tunnel, copy_rect),
                "tunnel text sits under Copy at {width}px: {tunnel:?} vs {copy_rect:?}"
            );
            for (i, a) in controls.iter().enumerate() {
                assert!(
                    !overlaps(*a, copy_rect),
                    "power control overlaps Copy at {width}px: {a:?} vs {copy_rect:?}"
                );
                for b in controls.iter().skip(i + 1) {
                    assert!(
                        !overlaps(*a, *b),
                        "power controls overlap at {width}px: {a:?} vs {b:?}"
                    );
                }
            }
            if width <= 320.0 {
                let full_tunnel = format!("Tunnel: {long}");
                let tunnel_label_elided = rendered.iter().any(|t| {
                    t.ends_with('…')
                        && full_tunnel.starts_with(t.trim_end_matches('…'))
                });
                assert!(
                    tunnel_label_elided,
                    "narrow row keeps an ellipsized tunnel label: {rendered:?}"
                );
                assert!(
                    !rendered.iter().any(|t| t.starts_with("Tunnel:") && !t.ends_with('…')),
                    "truncated tunnel label ends with an ellipsis: {rendered:?}"
                );
            }
        }
    }

    #[test]
    fn server_row_info_text_never_runs_under_action_buttons() {
        let long_name = "Creative Fabricatory Survival Network Server";
        let long_dir = "servers\\fabricatory-survival-network-with-a-very-long-directory-name";
        let long_tunnel = "a-very-long-tunnel-hostname-that-needs-eliding.joinmc.link";
        let overlaps = |a: egui::Rect, b: egui::Rect| {
            let i = a.intersect(b);
            i.width() > 0.5 && i.height() > 0.5
        };
        for state_kind in [
            ServerState::Offline,
            ServerState::Starting,
            ServerState::Online,
        ] {
            for width in [552.0f32, 674.0, 900.0] {
                let ctx = egui::Context::default();
                crate::gui::theme::apply(&ctx);
                let mut state = state_with(vec![card(
                    "alpha",
                    long_name,
                    ServerKind::Managed,
                    state_kind,
                )]);
                state.cards[0].engine = "forge".to_string();
                state.cards[0].mc = "26.3".to_string();
                state.cards[0].build = u64::MAX;
                state.cards[0].port = 25565;
                state.cards[0].playit = true;
                state.cards[0].tunnel = long_tunnel.to_string();
                state.cards[0].directory = long_dir.to_string();
                let mut actions = Vec::new();
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1000.0, 700.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        egui::CentralPanel::default().show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, 700.0),
                                egui::Layout::top_down(egui::Align::LEFT),
                                |ui| {
                                    ui.set_width(width);
                                    grid(ui, &mut state, &mut actions);
                                },
                            );
                        });
                    },
                );
                let texts = painted_texts(&output);
                let rendered = painted_row_texts(&output);
                let rects = painted_rects(&output);
                output.drop_without_applying_deltas();

                let plate = rects
                    .iter()
                    .find(|(r, rad, fill)| {
                        *rad == 14 && (r.height() - SERVER_ROW_HEIGHT).abs() < 0.5 && *fill == CARD
                    })
                    .map(|(r, _, _)| *r)
                    .unwrap_or_else(|| panic!("expected row plate at {width}px"));
                let action_rects: Vec<egui::Rect> = rects
                    .iter()
                    .filter(|(r, rad, _)| {
                        (*rad == 8 || *rad == 10)
                            && (r.height() - ROW_ACTION_HEIGHT).abs() < 0.5
                            && plate.contains_rect(*r)
                    })
                    .map(|(r, _, _)| *r)
                    .collect();
                assert!(
                    action_rects.len() >= 3,
                    "expected menu + Open + power controls at {width}px: {action_rects:?}"
                );

                for (pos, size, text) in &texts {
                    let text_rect = egui::Rect::from_min_size(*pos, *size);
                    if !plate.contains_rect(text_rect.shrink(0.5)) {
                        continue;
                    }
                    let inside_button = action_rects
                        .iter()
                        .any(|button| button.contains_rect(text_rect.shrink(0.5)));
                    if inside_button {
                        continue;
                    }
                    for button in &action_rects {
                        assert!(
                            !overlaps(text_rect, *button),
                            "text {text:?} overlaps a button at {width}px ({state_kind:?}): \
                             {text_rect:?} vs {button:?}"
                        );
                    }
                }

                assert!(
                    texts.iter().any(|(_, _, t)| t == "Open"),
                    "compact Open button painted at {width}px ({state_kind:?})"
                );
                assert!(
                    !texts.iter().any(|(_, _, t)| t == "Open Dashboard"),
                    "Open Dashboard label is gone at {width}px ({state_kind:?})"
                );
                let open_rect = text_rect_of(&texts, "Open")
                    .and_then(|center| action_rects.iter().find(|r| r.contains(center)))
                    .copied()
                    .expect("Open button rect");
                assert!(
                    (open_rect.width() - ROW_OPEN_WIDTH).abs() < 0.5,
                    "Open button stays compact at {width}px"
                );
                let port_lines = texts
                    .iter()
                    .filter(|(_, _, t)| t.contains("Port:"))
                    .count();
                assert_eq!(
                    port_lines, 1,
                    "Port appears once on the row at {width}px ({state_kind:?})"
                );
                if width <= 552.0 {
                    assert!(
                        rendered.iter().any(|t| t.ends_with('…')),
                        "long metadata is truncated with an ellipsis at {width}px \
                         ({state_kind:?}): {rendered:?}"
                    );
                    assert!(
                        rendered
                            .iter()
                            .any(|t| t.starts_with("Forge") && t.ends_with('…')),
                        "engine/build line is elided at {width}px ({state_kind:?}): {rendered:?}"
                    );
                    assert!(
                        rendered
                            .iter()
                            .any(|t| t.starts_with("Port:") && t.ends_with('…')),
                        "port/directory line is elided at {width}px ({state_kind:?}): {rendered:?}"
                    );
                    assert!(
                        !rendered
                            .iter()
                            .any(|t| t.contains("fabricatory-survival-network-with-a-very-long")),
                        "full directory never paints untruncated at {width}px \
                         ({state_kind:?})"
                    );
                }
            }
        }
    }

    fn text_rect_of(
        texts: &[(egui::Pos2, egui::Vec2, String)],
        needle: &str,
    ) -> Option<egui::Pos2> {
        texts
            .iter()
            .find(|(_, _, t)| t == needle)
            .map(|(p, s, _)| *p + *s * 0.5)
    }

    #[test]
    fn collapsed_power_menu_lists_actions_and_dispatches() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 700.0));
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha SMP",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.cards[0].tunnel = "mcgraw-peru.tun.ply.gg".to_string();
        state.cards[0].port = 25565;
        state.cards[0].playit = true;
        let mut actions: Vec<Action> = Vec::new();
        let run = |ctx: &egui::Context,
                   state: &mut HubState,
                   actions: &mut Vec<Action>,
                   events: Vec<egui::Event>,
                   time: f64|
         -> (Vec<egui::Rect>, Vec<(egui::Pos2, egui::Vec2, String)>) {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(500.0, 700.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.set_width(500.0);
                                grid(ui, state, actions);
                            },
                        );
                    });
                },
            );
            let rects = painted_rects(&output)
                .into_iter()
                .filter(|(r, rad, fill)| {
                    *rad == 8
                        && (r.height() - ROW_ACTION_HEIGHT).abs() < 0.5
                        && *fill != egui::Color32::TRANSPARENT
                })
                .map(|(r, _, _)| r)
                .collect();
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            (rects, texts)
        };

        let (controls, _) = run(&ctx, &mut state, &mut actions, Vec::new(), 0.0);
        assert_eq!(controls.len(), 1, "power controls collapsed to one button");
        let center = controls[0].center();
        let _ = run(
            &ctx,
            &mut state,
            &mut actions,
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            0.02,
        );
        let _ = run(
            &ctx,
            &mut state,
            &mut actions,
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            0.04,
        );
        assert_eq!(state.power_menu.as_deref(), Some("alpha"));
        let mut texts = Vec::new();
        for step in 1..=10 {
            let (_, t) = run(
                &ctx,
                &mut state,
                &mut actions,
                Vec::new(),
                0.04 + step as f64 * 0.05,
            );
            texts = t;
        }
        for label in ["Restart", "Pause", "Stop"] {
            assert!(
                texts.iter().any(|(_, _, t)| t == label),
                "collapsed power menu shows {label:?}"
            );
        }
        let click_label = |ctx: &egui::Context,
                           state: &mut HubState,
                           actions: &mut Vec<Action>,
                           texts: &[(egui::Pos2, egui::Vec2, String)],
                           label: &str,
                           time: f64| {
            let (pos, size, _) = texts
                .iter()
                .find(|(_, _, t)| t == label)
                .unwrap_or_else(|| panic!("missing menu item {label:?}"))
                .clone();
            let click = pos + size * 0.5;
            let _ = run(
                ctx,
                state,
                actions,
                vec![
                    egui::Event::PointerMoved(click),
                    egui::Event::PointerButton {
                        pos: click,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                time,
            );
            let _ = run(
                ctx,
                state,
                actions,
                vec![egui::Event::PointerButton {
                    pos: click,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                time + 0.02,
            );
        };
        click_label(&ctx, &mut state, &mut actions, &texts, "Restart", 0.7);
        assert!(
            actions.contains(&Action::Restart("alpha".into())),
            "Restart menu item dispatches: {actions:?}"
        );
        assert_eq!(state.power_menu, None);

        // Paused servers show Resume instead of Pause and dispatch it.
        actions.clear();
        state.cards[0].state = ServerState::Paused;
        let (controls, _) = run(&ctx, &mut state, &mut actions, Vec::new(), 0.8);
        let center = controls[0].center();
        let _ = run(
            &ctx,
            &mut state,
            &mut actions,
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            0.82,
        );
        let _ = run(
            &ctx,
            &mut state,
            &mut actions,
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            0.84,
        );
        assert_eq!(state.power_menu.as_deref(), Some("alpha"));
        let mut texts = Vec::new();
        for step in 1..=10 {
            let (_, t) = run(
                &ctx,
                &mut state,
                &mut actions,
                Vec::new(),
                0.84 + step as f64 * 0.05,
            );
            texts = t;
        }
        assert!(texts.iter().any(|(_, _, t)| t == "Resume"));
        assert!(!texts.iter().any(|(_, _, t)| t == "Pause"));
        click_label(&ctx, &mut state, &mut actions, &texts, "Resume", 1.4);
        assert!(
            actions.contains(&Action::Resume("alpha".into())),
            "Resume menu item dispatches: {actions:?}"
        );
        assert_eq!(state.power_menu, None);
    }

    #[test]
    fn offline_server_row_stays_horizontal_at_tight_widths() {
        for (width, labelled_start) in [(900.0f32, true), (360.0, false)] {
            let ctx = egui::Context::default();
            crate::gui::theme::apply(&ctx);
            let mut state = state_with(vec![card(
                "alpha",
                "Alpha SMP",
                ServerKind::Managed,
                ServerState::Offline,
            )]);
            let mut actions = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 700.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.set_width(width);
                                grid(ui, &mut state, &mut actions);
                            },
                        );
                    });
                },
            );
            let texts = painted_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();
            let plate = rects
                .iter()
                .find(|(r, rad, fill)| {
                    *rad == 14 && (r.height() - SERVER_ROW_HEIGHT).abs() < 0.5 && *fill == CARD
                })
                .map(|(r, _, _)| *r)
                .unwrap_or_else(|| panic!("expected horizontal offline row at {width}px"));
            assert!(!rects.iter().any(|(r, rad, fill)| {
                *rad == 14 && (r.height() - CARD_HEIGHT).abs() < 0.5 && *fill == CARD
            }));
            if labelled_start {
                assert!(texts.iter().any(|(_, _, t)| t == "Start"));
            } else {
                assert!(!texts.iter().any(|(_, _, t)| t == "Start"));
            }
            assert!(texts.iter().any(|(_, _, t)| t == "Open"));
            assert!(!texts.iter().any(|(_, _, t)| t == "Open Dashboard"));
            let controls: Vec<egui::Rect> = rects
                .iter()
                .filter(|(r, rad, fill)| {
                    *rad == 8
                        && (r.height() - ROW_ACTION_HEIGHT).abs() < 0.5
                        && plate.contains_rect(*r)
                        && *fill != egui::Color32::TRANSPARENT
                })
                .map(|(r, _, _)| *r)
                .collect();
            assert_eq!(controls.len(), 1, "one Start control at {width}px");
            assert!(plate.shrink(4.0).contains_rect(controls[0]));
            if labelled_start {
                assert!(
                    controls[0].width() <= 80.0,
                    "Start button stays compact at {width}px: {:?}",
                    controls[0]
                );
            }
        }
    }

    #[test]
    fn published_tunnel_rows_stay_on_one_row_with_compact_status_dot() {
        let long = "a-very-long-tunnel-hostname-that-needs-eliding.joinmc.link";
        let overlaps = |a: egui::Rect, b: egui::Rect| {
            let i = a.intersect(b);
            i.width() > 0.5 && i.height() > 0.5
        };
        for (width, compact_badge) in [
            (1400.0f32, false),
            (560.0, true),
            (460.0, true),
            (360.0, true),
            (320.0, true),
        ] {
            let ctx = egui::Context::default();
            crate::gui::theme::apply(&ctx);
            let mut state = state_with(vec![card(
                "alpha",
                "Alpha SMP",
                ServerKind::Managed,
                ServerState::Online,
            )]);
            state.cards[0].tunnel = long.to_string();
            state.cards[0].port = 25565;
            state.cards[0].playit = true;
            let mut actions = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let pane_w = ui.available_width();
                        published_tunnels(ui, pane_w, &mut state, &mut actions);
                    });
                },
            );
            let texts = painted_texts(&output);
            let rendered = painted_row_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();

            let plate = rects
                .iter()
                .filter(|(r, rad, fill)| *rad == 14 && *fill == CARD && r.width() > 200.0)
                .max_by(|a, b| a.0.area().partial_cmp(&b.0.area()).unwrap())
                .map(|(r, _, _)| *r)
                .unwrap_or_else(|| panic!("published tunnel card painted at {width}px"));
            let smallest_rect = |at: egui::Pos2| -> egui::Rect {
                rects
                    .iter()
                    .filter(|(r, _, _)| r.contains(at))
                    .min_by(|a, b| a.0.area().partial_cmp(&b.0.area()).unwrap())
                    .map(|(r, _, _)| *r)
                    .expect("control background painted")
            };
            let copy_center = texts
                .iter()
                .find(|(_, _, t)| t == "Copy")
                .map(|(p, s, _)| *p + *s * 0.5)
                .unwrap_or_else(|| panic!("Copy button painted at {width}px"));
            let playit_center = texts
                .iter()
                .find(|(_, _, t)| t == "Playit: on")
                .map(|(p, s, _)| *p + *s * 0.5)
                .unwrap_or_else(|| panic!("Playit button painted at {width}px"));
            let copy_rect = smallest_rect(copy_center);
            let playit_rect = smallest_rect(playit_center);
            let badge_rect = if compact_badge {
                assert!(
                    !texts.iter().any(|(_, _, t)| t == "Tunnel Active"),
                    "tight row collapses the status pill to a dot at {width}px"
                );
                rects
                    .iter()
                    .find(|(r, rad, fill)| {
                        *rad == 12
                            && (r.height() - 24.0).abs() < 0.5
                            && r.width() < 40.0
                            && *fill == Color32::from_rgb(6, 46, 34)
                    })
                    .map(|(r, _, _)| *r)
                    .unwrap_or_else(|| panic!("compact status dot painted at {width}px"))
            } else {
                let center = texts
                    .iter()
                    .find(|(_, _, t)| t == "Tunnel Active")
                    .map(|(p, s, _)| *p + *s * 0.5)
                    .unwrap_or_else(|| panic!("Tunnel Active pill painted at {width}px"));
                smallest_rect(center)
            };
            let controls = [badge_rect, copy_rect, playit_rect];
            for a in controls {
                assert!(
                    plate.shrink(4.0).contains_rect(a),
                    "control {a:?} escaped the card {plate:?} at {width}px"
                );
            }
            for (i, a) in controls.iter().enumerate() {
                for b in controls.iter().skip(i + 1) {
                    assert!(
                        !overlaps(*a, *b),
                        "tunnel controls overlap at {width}px: {a:?} vs {b:?}"
                    );
                }
            }
            let align_y = controls[0].center().y;
            assert!(
                (controls[1].center().y - align_y).abs() <= 2.0
                    && (controls[2].center().y - align_y).abs() <= 2.0,
                "tunnel controls share one horizontal line at {width}px: {controls:?}"
            );
            let local_text = texts
                .iter()
                .find(|(_, _, t)| t.starts_with("127.0.0.1:"))
                .map(|(p, s, _)| egui::Rect::from_min_size(*p, *s))
                .unwrap_or_else(|| panic!("local address painted at {width}px"));
            let url_text = texts
                .iter()
                .find(|(_, _, t)| t.starts_with('a') && t.contains('-'))
                .map(|(p, s, _)| egui::Rect::from_min_size(*p, *s))
                .unwrap_or_else(|| panic!("public address painted at {width}px"));
            let controls_top = controls
                .iter()
                .map(|r| r.min.y)
                .fold(f32::INFINITY, f32::min);
            assert!(
                controls_top < local_text.min.y,
                "controls stay on the right side of the card instead of wrapping \
                 below the addresses at {width}px ({controls_top} vs {})",
                local_text.min.y
            );
            for control in controls {
                assert!(
                    !overlaps(control, local_text) && !overlaps(control, url_text),
                    "control overlaps address text at {width}px: {control:?} vs {local_text:?}/{url_text:?}"
                );
            }
            if compact_badge {
                let arrow_idx = rendered
                    .iter()
                    .position(|t| t == "→")
                    .unwrap_or_else(|| panic!("address arrow painted at {width}px: {rendered:?}"));
                assert!(
                    rendered[..arrow_idx]
                        .iter()
                        .any(|t| t == "…" || t.starts_with("127")),
                    "tight row keeps the local address: {rendered:?}"
                );
                assert!(
                    rendered[arrow_idx + 1..].iter().any(|t| t.ends_with('…')),
                    "tight row truncates the long public URL with an ellipsis: {rendered:?}"
                );
            } else {
                assert!(
                    rendered.iter().any(|t| t == long),
                    "wide row shows the full public URL without eliding"
                );
                let controls_left = controls
                    .iter()
                    .map(|r| r.min.x)
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    url_text.max.x <= controls_left + 1.0,
                    "wide row keeps the full address clear of the controls at {width}px"
                );
            }
        }
    }

    #[test]
    fn compact_tunnel_status_dot_shows_full_tooltip_on_hover() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 700.0));
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha SMP",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.cards[0].tunnel = "alpha.joinmc.link".to_string();
        state.cards[0].port = 25565;
        state.cards[0].playit = true;
        let mut actions = Vec::new();
        let render = |ctx: &egui::Context,
                      state: &mut HubState,
                      actions: &mut Vec<Action>,
                      events: Vec<egui::Event>,
                      time: f64|
         -> (Vec<egui::Rect>, Vec<(egui::Pos2, egui::Vec2, String)>) {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let pane_w = ui.available_width();
                        published_tunnels(ui, pane_w, state, actions);
                    });
                },
            );
            let rects = painted_rects(&output)
                .into_iter()
                .map(|(r, _, _)| r)
                .collect();
            let texts = painted_texts(&output);
            output.drop_without_applying_deltas();
            (rects, texts)
        };
        let (rects, texts) = render(&ctx, &mut state, &mut actions, Vec::new(), 0.0);
        assert!(!texts.iter().any(|(_, _, t)| t == "Tunnel Active"));
        let dot = rects
            .into_iter()
            .find(|r| (r.height() - 24.0).abs() < 0.5 && r.width() < 36.0 && r.width() > 12.0)
            .expect("compact status dot");
        let center = dot.center();
        let _ = render(
            &ctx,
            &mut state,
            &mut actions,
            vec![egui::Event::PointerMoved(center)],
            0.1,
        );
        let mut shown = Vec::new();
        for step in 1..=8 {
            let (_, t) = render(
                &ctx,
                &mut state,
                &mut actions,
                Vec::new(),
                0.1 + step as f64 * 0.15,
            );
            shown = t;
        }
        let joined = shown
            .iter()
            .map(|(_, _, t)| t.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            shown.iter().any(|(_, _, t)| t == "Tunnel Active"),
            "hovering the compact status dot shows the full status tooltip: {joined}"
        );
    }

    #[test]
    fn wide_server_card_keeps_tunnel_and_copy_grouped_left() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let host = "mcgraw-peru.tun.ply.gg";
        for width in [900.0f32, 1400.0] {
            let mut state = state_with(vec![card(
                "alpha",
                "Alpha SMP",
                ServerKind::Managed,
                ServerState::Online,
            )]);
            state.cards[0].tunnel = host.to_string();
            state.cards[0].port = 25565;
            state.cards[0].playit = true;
            let mut actions = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 700.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.set_width(width);
                                grid(ui, &mut state, &mut actions);
                            },
                        );
                    });
                },
            );
            let texts = painted_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();

            let plate = rects
                .iter()
                .find(|(r, rad, fill)| {
                    *rad == 14 && (r.height() - SERVER_ROW_HEIGHT).abs() < 0.5 && *fill == CARD
                })
                .map(|(r, _, _)| *r)
                .unwrap_or_else(|| panic!("expected full-width server row at {width}px"));
            let tunnel = texts
                .iter()
                .find(|(_, _, t)| t.starts_with("Tunnel:"))
                .map(|(p, s, t)| {
                    (*t == format!("Tunnel: {host}")).then_some(egui::Rect::from_min_size(*p, *s))
                })
                .flatten()
                .unwrap_or_else(|| panic!("full tunnel line painted at {width}px"));
            let copy_center = texts
                .iter()
                .find(|(_, _, t)| t == "Copy")
                .map(|(p, s, _)| *p + *s * 0.5)
                .unwrap_or_else(|| panic!("Copy button painted at {width}px"));
            let copy_rect = rects
                .iter()
                .filter(|(r, _, _)| r.contains(copy_center))
                .min_by(|a, b| a.0.area().partial_cmp(&b.0.area()).unwrap())
                .map(|(r, _, _)| *r)
                .expect("Copy button background painted");
            let gap = copy_rect.min.x - tunnel.max.x;
            assert!(
                (0.0..=16.0).contains(&gap),
                "tunnel address and Copy stay tightly grouped at {width}px (gap {gap:.1})"
            );
            assert!(
                (tunnel.center().y - copy_rect.center().y).abs() <= 4.0,
                "Copy sits on the tunnel address row at {width}px"
            );
            let controls: Vec<egui::Rect> = rects
                .iter()
                .filter(|(r, rad, fill)| {
                    *rad == 8
                        && (r.height() - ROW_ACTION_HEIGHT).abs() < 0.5
                        && plate.contains_rect(*r)
                        && *fill != egui::Color32::TRANSPARENT
                })
                .map(|(r, _, _)| *r)
                .collect();
            assert!(!controls.is_empty(), "power controls painted at {width}px");
            let controls_left = controls
                .iter()
                .map(|r| r.min.x)
                .fold(f32::INFINITY, f32::min);
            let empty_space = controls_left - copy_rect.max.x;
            assert!(
                empty_space >= 80.0,
                "extra width sits between the tunnel/Copy group and controls at \
                 {width}px (only {empty_space:.1}px)"
            );
        }
    }

    #[test]
    fn wide_published_tunnel_row_keeps_addresses_grouped_left() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let host = "mcgraw-peru.tun.ply.gg";
        for width in [900.0f32, 1400.0] {
            let mut state = state_with(vec![card(
                "creative",
                "creative",
                ServerKind::Managed,
                ServerState::Online,
            )]);
            state.cards[0].tunnel = host.to_string();
            state.cards[0].port = 25565;
            state.cards[0].playit = true;
            let mut actions = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let pane_w = ui.available_width();
                        published_tunnels(ui, pane_w, &mut state, &mut actions);
                    });
                },
            );
            let texts = painted_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();

            let find_text = |label: &str| -> egui::Rect {
                texts
                    .iter()
                    .find(|(_, _, t)| t == label)
                    .map(|(p, s, _)| egui::Rect::from_min_size(*p, *s))
                    .unwrap_or_else(|| panic!("{label:?} painted at {width}px"))
            };
            let smallest_rect = |at: egui::Pos2| -> egui::Rect {
                rects
                    .iter()
                    .filter(|(r, _, _)| r.contains(at))
                    .min_by(|a, b| a.0.area().partial_cmp(&b.0.area()).unwrap())
                    .map(|(r, _, _)| *r)
                    .expect("control background painted")
            };
            let local = find_text("127.0.0.1:25565");
            let arrow = find_text("→");
            let url = find_text(host);
            let first_gap = arrow.min.x - local.max.x;
            let second_gap = url.min.x - arrow.max.x;
            assert!(
                (0.0..=12.0).contains(&first_gap) && (0.0..=12.0).contains(&second_gap),
                "local → public address stay tightly grouped at {width}px \
                 ({first_gap:.1}, {second_gap:.1})"
            );
            let badge_rect = smallest_rect(find_text("Tunnel Active").center());
            let copy_rect = smallest_rect(find_text("Copy").center());
            let playit_rect = smallest_rect(find_text("Playit: on").center());
            let controls_left = [badge_rect, copy_rect, playit_rect]
                .iter()
                .map(|r| r.min.x)
                .fold(f32::INFINITY, f32::min);
            let empty_space = controls_left - url.max.x;
            assert!(
                empty_space >= 80.0,
                "extra width sits between the address group and right-side controls \
                 at {width}px (only {empty_space:.1}px)"
            );
            let control_y = badge_rect.center().y;
            assert!(
                (copy_rect.center().y - control_y).abs() <= 2.0
                    && (playit_rect.center().y - control_y).abs() <= 2.0,
                "right-side controls share one row at {width}px"
            );
        }
    }

    #[test]
    fn server_row_transitions_glide_with_ease_out() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 700.0));
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha SMP",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.cards[0].tunnel = "alpha.joinmc.link".to_string();
        state.cards[0].port = 25565;
        state.cards[0].playit = true;
        let mut actions = Vec::new();
        let mut render = |width: f32,
                          time: f64|
         -> (
            Vec<(egui::Pos2, egui::Vec2, String)>,
            Vec<(egui::Rect, u8, egui::Color32)>,
        ) {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 700.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.set_width(width);
                                grid(ui, &mut state, &mut actions);
                            },
                        );
                    });
                },
            );
            let texts = painted_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();
            (texts, rects)
        };
        let open_rect = |texts: &[(egui::Pos2, egui::Vec2, String)],
                         rects: &[(egui::Rect, u8, egui::Color32)]|
         -> egui::Rect {
            let _ = texts;
            rects
                .iter()
                .filter(|(r, rad, _)| {
                    *rad == 10
                        && (r.height() - 34.0).abs() < 0.5
                        && r.width() > 50.0
                        && r.width() < 170.0
                })
                .map(|(r, _, _)| *r)
                .max_by(|a, b| a.width().partial_cmp(&b.width()).unwrap())
                .expect("open button background")
        };
        let power_rects =
            |rects: &[(egui::Rect, u8, egui::Color32)]| -> Vec<(egui::Rect, egui::Color32)> {
                rects
                    .iter()
                    .filter(|(r, rad, fill)| {
                        *rad == 8
                            && (r.height() - ROW_ACTION_HEIGHT).abs() < 0.5
                            && *fill != egui::Color32::TRANSPARENT
                    })
                    .map(|(r, _, fill)| (*r, *fill))
                    .collect()
            };

        let (texts0, rects0) = render(900.0, 0.0);
        let open0 = open_rect(&texts0, &rects0);
        assert!(
            (open0.width() - ROW_OPEN_WIDTH).abs() < 0.5,
            "Open button keeps one compact width at wide sizes"
        );
        assert_eq!(power_rects(&rects0).len(), 3);
        assert!(texts0.iter().any(|(_, _, t)| t == "Open"));
        assert!(!texts0.iter().any(|(_, _, t)| t == "Open Dashboard"));

        // Collapse to the tight row: power controls fade into the single
        // controls icon while the Open button keeps its fixed width/label.
        let mut saw_fading_control = false;
        let mut saw_crossfade_controls = false;
        let mut final_texts = Vec::new();
        for step in 1..=8 {
            let time = step as f64 * 0.04;
            let (texts, rects) = render(360.0, time);
            let open = open_rect(&texts, &rects);
            assert!(
                (open.width() - ROW_OPEN_WIDTH).abs() < 0.5,
                "Open width stays constant while collapsing (step {step})"
            );
            let has_open = texts.iter().any(|(_, _, t)| t == "Open");
            assert!(has_open, "Open label stays visible (step {step})");
            assert!(
                !texts.iter().any(|(_, _, t)| t == "Open Dashboard"),
                "Open Dashboard never appears (step {step})"
            );
            let controls = power_rects(&rects);
            if controls.len() > 1 {
                saw_crossfade_controls = true;
            }
            saw_fading_control |= controls
                .iter()
                .any(|(_, fill)| fill.a() > 0 && fill.a() < 255);
            if step == 8 {
                final_texts = texts;
                assert_eq!(controls.len(), 1, "collapsed power icon settled");
            }
        }
        assert!(
            saw_fading_control,
            "power controls fade opacity while collapsing"
        );
        assert!(
            saw_crossfade_controls,
            "three power buttons cross-fade with the single controls icon"
        );
        assert!(!final_texts.iter().any(|(_, _, t)| t == "Open Dashboard"));

        let _ = render(360.0, 0.36);
        let _ = render(360.0, 0.42);
        assert!(
            !ctx.requested_repaint_last_pass(),
            "settled compact server row requests no repaints"
        );

        // Expand back: power controls slide back in while Open stays fixed.
        let mut expand_texts = Vec::new();
        for step in 1..=8 {
            let time = 0.42 + step as f64 * 0.04;
            let (texts, rects) = render(900.0, time);
            let open = open_rect(&texts, &rects);
            assert!(
                (open.width() - ROW_OPEN_WIDTH).abs() < 0.5,
                "Open width stays constant while expanding (step {step})"
            );
            assert!(texts.iter().any(|(_, _, t)| t == "Open"));
            assert!(!texts.iter().any(|(_, _, t)| t == "Open Dashboard"));
            if step == 8 {
                expand_texts = texts;
                assert_eq!(power_rects(&rects).len(), 3);
            }
        }
        assert!(expand_texts.iter().any(|(_, _, t)| t == "Open"));
        assert!(!expand_texts.iter().any(|(_, _, t)| t == "Open Dashboard"));
    }

    #[test]
    fn published_tunnel_badge_collapses_to_dot_with_animation_and_idle_quiet() {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        let mut state = state_with(vec![card(
            "alpha",
            "Alpha SMP",
            ServerKind::Managed,
            ServerState::Online,
        )]);
        state.cards[0].tunnel = "alpha.joinmc.link".to_string();
        state.cards[0].port = 25565;
        state.cards[0].playit = true;
        let mut actions = Vec::new();
        let mut render = |width: f32,
                          time: f64|
         -> (
            Vec<(egui::Pos2, egui::Vec2, String)>,
            Vec<(egui::Rect, u8, egui::Color32)>,
        ) {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        let pane_w = ui.available_width();
                        published_tunnels(ui, pane_w, &mut state, &mut actions);
                    });
                },
            );
            let texts = painted_texts(&output);
            let rects = painted_rects(&output);
            output.drop_without_applying_deltas();
            (texts, rects)
        };
        let badge_rect = |rects: &[(egui::Rect, u8, egui::Color32)]| -> egui::Rect {
            rects
                .iter()
                .find(|(r, rad, fill)| {
                    *rad == 12
                        && (r.height() - 24.0).abs() < 0.5
                        && *fill == Color32::from_rgb(6, 46, 34)
                        && r.width() > 10.0
                        && r.width() < 200.0
                })
                .map(|(r, _, _)| *r)
                .expect("status pill painted")
        };

        let (wide_texts, wide_rects) = render(1400.0, 0.0);
        let wide_badge = badge_rect(&wide_rects);
        assert!(
            wide_badge.width() > 60.0,
            "wide row shows the labelled status pill"
        );
        assert!(wide_texts.iter().any(|(_, _, t)| t == "Tunnel Active"));

        let mut widths = Vec::new();
        let mut saw_label_fading = false;
        let mut final_texts = Vec::new();
        for step in 1..=8 {
            let time = step as f64 * 0.04;
            let (texts, rects) = render(360.0, time);
            let badge = badge_rect(&rects);
            widths.push(badge.width());
            if texts.iter().any(|(_, _, t)| t == "Tunnel Active") {
                saw_label_fading = true;
            }
            if step == 8 {
                assert!((badge.width() - 22.0).abs() < 0.5);
                assert!(
                    !texts.iter().any(|(_, _, t)| t == "Tunnel Active"),
                    "compact row hides the status label"
                );
                final_texts = texts;
            }
        }
        assert!(
            widths.windows(2).all(|w| w[1] <= w[0] + 0.01),
            "status pill width collapses monotonically: {widths:?}"
        );
        assert!(
            widths
                .iter()
                .any(|w| *w > 22.0 + 2.0 && *w < wide_badge.width() - 2.0),
            "status pill passes through intermediate widths: {widths:?}"
        );
        assert!(
            saw_label_fading,
            "the Tunnel Active label remains visible while fading out"
        );
        assert!(!final_texts.iter().any(|(_, _, t)| t == "Tunnel Active"));

        let _ = render(360.0, 0.36);
        let _ = render(360.0, 0.42);
        assert!(
            !ctx.requested_repaint_last_pass(),
            "settled compact tunnel row requests no repaints"
        );

        let mut expand_widths = Vec::new();
        let mut expand_texts = Vec::new();
        for step in 1..=8 {
            let time = 0.42 + step as f64 * 0.04;
            let (texts, rects) = render(1400.0, time);
            let badge = badge_rect(&rects);
            expand_widths.push(badge.width());
            if step == 8 {
                expand_texts = texts;
                assert!((badge.width() - wide_badge.width()).abs() < 0.5);
            }
        }
        assert!(
            expand_widths.windows(2).all(|w| w[1] >= w[0] - 0.01),
            "status pill width expands monotonically: {expand_widths:?}"
        );
        assert!(
            expand_widths
                .iter()
                .any(|w| *w > 22.0 + 2.0 && *w < wide_badge.width() - 2.0),
            "expanding status pill passes through intermediate widths: {expand_widths:?}"
        );
        assert!(expand_texts.iter().any(|(_, _, t)| t == "Tunnel Active"));
    }
}
