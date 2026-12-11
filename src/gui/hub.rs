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
    slugify, CreateRequest, PlanLimits, ServerEntry, ServerKind, Workspace, WorkspaceUsage,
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
/// wrapping, so one number keeps the grid's rows aligned.
const CARD_HEIGHT: f32 = 280.0;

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
            HubTab::Runtimes => "Global Java Runtimes",
            HubTab::Tunnels => "Playit Tunnels",
            HubTab::Backups => "Workspace Backups",
            HubTab::Settings => "App Settings",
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
                "Shared JDKs in <workspace>/runtimes. Every server in the \
                 workspace resolves Java from here."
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
            tunnel: playit.address.unwrap_or_default(),
            directory,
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
    /// Re-read usage and entries (`EngineCmd::RefreshHub`).
    Refresh,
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

/// Everything the hub renders between two snapshots.
#[derive(Debug, Clone, PartialEq)]
pub struct HubState {
    pub tab: HubTab,
    pub search: String,
    pub workspace: Workspace,
    pub workspaces: Vec<Workspace>,
    pub usage: WorkspaceUsage,
    pub cards: Vec<Card>,
    /// Card-menu choice awaiting a yes/no confirmation.
    pub pending: Option<Pending>,
    /// The inline Create Server panel (fields, fetches, job state).
    pub create: CreatePanel,
    /// Edition limits; the free build caps the workspace at one server.
    pub limits: PlanLimits,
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
            create: CreatePanel::default(),
            limits: PlanLimits::free(),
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

        // A workspace switch invalidates any in-flight confirmation.
        if let Some(pending) = &self.pending {
            let slug = match pending {
                Pending::Unlink(s) | Pending::Delete(s) => s,
            };
            if !self.cards.iter().any(|c| &c.slug == slug) {
                self.pending = None;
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
    ui.horizontal(|ui| {
        brand_mark(ui, 30.0);
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.label(
                RichText::new("mc-supervisor")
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
        ui.painter().text(
            rect.left_center() + egui::vec2(12.0, 0.0),
            egui::Align2::LEFT_CENTER,
            tab.label(),
            egui::FontId::proportional(13.0),
            color,
        );
        if response.clicked() {
            action = Some(Action::SetTab(tab));
        }
    }

    // Push the pinned card to the bottom of the rail.
    ui.add_space(ui.available_height().max(8.0));

    workspace_root_card(ui, state);

    ui.horizontal(|ui| {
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
    let path = state.workspace.path.to_string_lossy().into_owned();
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

/// The two-tone diamond mark the prototype uses as the app logo.
fn brand_mark(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(8), CARD);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, CARD_BORDER),
        egui::StrokeKind::Middle,
    );

    let c = rect.center();
    let r = size * 0.30;
    let diamond = |p: egui::Pos2, half: f32| {
        vec![
            p + egui::vec2(0.0, -half),
            p + egui::vec2(half, 0.0),
            p + egui::vec2(0.0, half),
            p + egui::vec2(-half, 0.0),
        ]
    };
    painter.add(egui::Shape::convex_polygon(
        diamond(c, r),
        Color32::TRANSPARENT,
        Stroke::new(1.6, TEAL),
    ));
    painter.add(egui::Shape::convex_polygon(
        diamond(c, r * 0.55),
        Color32::TRANSPARENT,
        Stroke::new(1.4, SKY.gamma_multiply(0.85)),
    ));
    painter.circle_filled(c, size * 0.075, EMERALD);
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
            filter_row(ui, state);
            ui.add_space(18.0);

            if let Some(pending) = state.pending.clone() {
                confirm_card(ui, &pending, state, &mut actions);
                ui.add_space(14.0);
            }

            if state.create.open {
                create_panel(ui, state, &mut actions);
                ui.add_space(14.0);
            }

            grid(ui, state, &mut actions);
            ui.add_space(16.0);
        });

    actions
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
                            .color(TEXT),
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

            let create = ui.add_enabled(
                !cap,
                egui::Button::new(RichText::new("+ Create Server").size(13.0).strong())
                    .fill(EMERALD)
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
                            ws.path.to_string_lossy().into_owned(),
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

fn filter_row(ui: &mut egui::Ui, state: &mut HubState) {
    let counts = state.counts();

    ui.horizontal(|ui| {
        let search = egui::TextEdit::singleline(&mut state.search)
            .hint_text("Search servers…")
            .desired_width(300.0)
            .margin(Margin::symmetric(12, 7));
        let _ = ui.add(search);

        ui.add_space(10.0);

        // `N Servers • X Online • Y Managed • Z Linked`
        Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, CARD_BORDER))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(14, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} Servers", counts.servers))
                            .size(12.0)
                            .color(TEXT),
                    );
                    dot(ui, TEXT_DIM);
                    if counts.online > 0 {
                        ui.label(
                            RichText::new(format!("{} Online", counts.online))
                                .size(12.0)
                                .strong()
                                .color(EMERALD),
                        );
                    } else {
                        ui.label(RichText::new("0 Online").size(12.0).color(TEXT_MUTED));
                    }
                    dot(ui, TEXT_DIM);
                    ui.label(
                        RichText::new(format!("{} Managed", counts.managed))
                            .size(12.0)
                            .color(TEXT),
                    );
                    dot(ui, TEXT_DIM);
                    ui.label(
                        RichText::new(format!("{} Linked", counts.linked))
                            .size(12.0)
                            .color(TEXT),
                    );
                });
            });
    });
}

fn dot(ui: &mut egui::Ui, color: Color32) {
    ui.label(RichText::new("•").size(12.0).color(color));
}

/// Yes/no confirmation for Unlink / Delete, shown above the grid.
fn confirm_card(
    ui: &mut egui::Ui,
    pending: &Pending,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    let (title, body, confirm_label) = match pending {
        Pending::Unlink(slug) => (
            "Unlink this folder?",
            format!(
                "'{slug}' stops being tracked by this workspace. \
                 Its files are untouched and it can be linked again later."
            ),
            "Unlink",
        ),
        Pending::Delete(slug) => (
            "Delete this server?",
            format!(
                "The '{slug}' entry and its managed folder are removed from the workspace. \
                 This cannot be undone."
            ),
            "Delete",
        ),
    };

    let mut confirmed = false;
    let mut cancelled = false;

    Frame::new()
        .fill(CARD.gamma_multiply(1.1))
        .stroke(Stroke::new(1.0, AMBER.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.label(RichText::new(title).size(15.0).strong().color(TEXT));
            ui.add_space(4.0);
            ui.label(RichText::new(body).size(12.5).color(TEXT_MUTED));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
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
                if ui
                    .add(
                        egui::Button::new(RichText::new("Cancel").size(12.5))
                            .fill(CARD_HOVER)
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    cancelled = true;
                }
            });
        });

    if confirmed {
        match pending {
            Pending::Unlink(slug) => actions.push(Action::Unlink(slug.clone())),
            Pending::Delete(slug) => actions.push(Action::Delete(slug.clone())),
        }
        state.pending = None;
    } else if cancelled {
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
                        RichText::new(dir.display().to_string())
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
                    let required = java::required_java(&state.create.mc);
                    let (verdict, color) = if !state.create.runtimes_scanned {
                        ("checking installed JDKs…".to_string(), TEXT_MUTED)
                    } else if java::pick(required, &state.create.runtimes).is_some() {
                        ("✓ Ready".to_string(), EMERALD)
                    } else {
                        (
                            "✗ not found — install it from Global Java Runtimes".to_string(),
                            AMBER,
                        )
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Java {required}"))
                                .size(12.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(RichText::new(verdict).size(12.0).color(color));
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

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled(
                    !busy,
                    egui::Checkbox::new(
                        &mut state.create.online_mode,
                        RichText::new("Online Mode (Mojang Auth)").size(12.0),
                    ),
                );
                ui.add_space(16.0);
                ui.add_enabled(
                    !busy,
                    egui::Checkbox::new(
                        &mut state.create.playit,
                        RichText::new("Auto-Link Playit.gg Tunnel").size(12.0),
                    ),
                );
            });
            ui.label(
                RichText::new(
                    "Disable online mode for AuthMe / offline accounts. Playit uses the \
                     shared <workspace>\\tools\\playit.exe.",
                )
                .size(11.0)
                .color(TEXT_DIM),
            );
            ui.add_space(4.0);
            ui.add_enabled(
                !busy,
                egui::Checkbox::new(
                    &mut state.create.eula,
                    RichText::new(
                        "I agree to the Minecraft EULA (aka.ms/MinecraftEULA) and \
                         authorize eula=true generation.",
                    )
                    .size(12.0),
                ),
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
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let create = ui.add_enabled(
                        !busy,
                        egui::Button::new(
                            RichText::new("Create & Open Server").size(13.0).strong(),
                        )
                        .fill(EMERALD)
                        .corner_radius(CornerRadius::same(10)),
                    );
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

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                chip(ui, "Auto-Java 8-25");
                chip(ui, "Direct Playit.gg Setup");
                chip(ui, "1–4 GB heap");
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
                    let create = ui.add_enabled(
                        !state.at_cap(),
                        egui::Button::new(RichText::new("+ Create Server").size(13.0).strong())
                            .fill(EMERALD)
                            .corner_radius(CornerRadius::same(10)),
                    );
                    if state.at_cap() {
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
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 268.0),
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
    // Dashed border: four sides of short segments.
    dashed_border(&painter, rect, border, 7.0, 5.0);

    let mut body = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(20.0))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    body.add_space(18.0);

    // The glowing "+" disc.
    let disc = egui::vec2(56.0, 56.0);
    let (disc_rect, _) = body.allocate_exact_size(disc, egui::Sense::hover());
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

    body.add_space(14.0);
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
    body.add_space(14.0);

    body.horizontal_wrapped(|ui| {
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                chip(ui, "Auto-Java 8-25");
                chip(ui, "Direct Playit.gg Setup");
            });
        });
    });

    body.add_space(18.0);
    let button = body.add_enabled(
        enabled,
        egui::Button::new(
            RichText::new("+ Start Setup")
                .size(13.0)
                .strong()
                .color(TEXT),
        )
        .fill(CARD_HOVER)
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
            .max_rect(rect.shrink(20.0))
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
    ui.label(
        RichText::new(card.version_line())
            .size(12.5)
            .color(TEXT_MUTED),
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
    ui.label(RichText::new(network).size(12.0).color(tint));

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
    ui.label(
        RichText::new(format!("Last Active: {last}"))
            .size(12.0)
            .color(if online {
                Color32::from_rgb(167, 243, 208)
            } else {
                TEXT_MUTED
            }),
    );

    ui.add_space(16.0);

    // Footer: Open Dashboard + overflow menu.
    ui.horizontal(|ui| {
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
        let open = ui.add_sized(
            [ui.available_width() - 44.0, 34.0],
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
    });

    // A click anywhere on the card body focuses that server; the footer
    // buttons above claimed their own clicks, so this only fires on the
    // card's empty space (and never navigates away from the hub).
    if response.clicked() {
        actions.push(Action::Focus(card.slug.clone()));
    }
}

/// The `•••` popup: quick start/stop, icon, unlink/delete.
fn card_menu(
    ui: &mut egui::Ui,
    button: &egui::Response,
    card: &Card,
    state: &mut HubState,
    actions: &mut Vec<Action>,
) {
    if !button.clicked() && !button.secondary_clicked() {
        return;
    }
    let slug = card.slug.clone();
    let online = card.online();
    let managed = card.managed();

    egui::Area::new(egui::Id::unique(("card-menu", slug.clone())))
        .order(egui::Order::Foreground)
        .fixed_pos(button.rect.left_top() - egui::vec2(0.0, 4.0))
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(CARD_HOVER)
                .stroke(Stroke::new(1.0, Color32::from_rgb(49, 64, 86)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_min_width(210.0);
                    let mut done = None;
                    menu_item(
                        ui,
                        if online {
                            "Stop Server"
                        } else {
                            "Quick Start Server"
                        },
                        false,
                        &mut done,
                    );
                    menu_item(ui, "Open Folder", false, &mut done);
                    menu_item(
                        ui,
                        if managed {
                            "Delete Server"
                        } else {
                            "Unlink Folder"
                        },
                        true,
                        &mut done,
                    );
                    ui.separator();
                    menu_item(ui, "Cancel", false, &mut done);

                    match done.as_deref() {
                        Some("Stop Server") => actions.push(Action::Stop(slug.clone())),
                        Some("Quick Start Server") => actions.push(Action::Start(slug.clone())),
                        Some("Open Folder") => actions.push(Action::Reveal(slug.clone())),
                        Some("Delete Server") if managed => {
                            state.pending = Some(Pending::Delete(slug.clone()));
                            actions.push(Action::Refresh);
                        }
                        Some("Unlink Folder") => {
                            state.pending = Some(Pending::Unlink(slug.clone()));
                            actions.push(Action::Refresh);
                        }
                        _ => {}
                    }
                });
        });
}

fn menu_item(ui: &mut egui::Ui, label: &str, danger: bool, out: &mut Option<String>) {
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
        *out = Some(label.to_string());
    }
}

// ---------------------------------------------------------------------------
// Placeholder panes (real navigation, honest empty states)
// ---------------------------------------------------------------------------

/// A hub tab with no implementation yet: name, description, and where it
/// lands in the delivery plan.
pub fn placeholder(ui: &mut egui::Ui, tab: HubTab) {
    egui::ScrollArea::vertical()
        .id_salt(("hub-pane", tab.label()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(tab.label()).size(26.0).strong().color(TEXT));
            ui.add_space(4.0);
            ui.label(RichText::new(tab.blurb()).size(13.5).color(TEXT_MUTED));
            ui.add_space(20.0);

            Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0, CARD_BORDER))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(24))
                .show(ui, |ui| {
                    ui.set_min_height(200.0);
                    ui.vertical_centered(|ui| {
                        ui.add_space(46.0);
                        ui.label(
                            RichText::new("Not wired up yet")
                                .size(16.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "This pane is a real destination with an honest empty state. \
                                 Its implementation lands with the matching slice.",
                            )
                            .size(12.5)
                            .color(TEXT_MUTED),
                        );
                    });
                });
        });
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
            ui.label(RichText::new(text).size(10.5).strong().color(fg));
        });
}

/// Four dashed edges around `rect`.
fn dashed_border(painter: &egui::Painter, rect: egui::Rect, color: Color32, dash: f32, gap: f32) {
    let stroke = Stroke::new(1.6, color);
    let h = |y: f32| {
        let mut x = rect.left() + 2.0;
        let right = rect.right() - 2.0;
        while x < right {
            let end = (x + dash).min(right);
            painter.line_segment([egui::pos2(x, y), egui::pos2(end, y)], stroke);
            x = end + gap;
        }
    };
    let v = |x: f32| {
        let mut y = rect.top() + 2.0;
        let bottom = rect.bottom() - 2.0;
        while y < bottom {
            let end = (y + dash).min(bottom);
            painter.line_segment([egui::pos2(x, y), egui::pos2(x, end)], stroke);
            y = end + gap;
        }
    };
    h(rect.top());
    h(rect.bottom());
    v(rect.left());
    v(rect.right());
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
                    if tab == HubTab::Projects {
                        projects(ui, &mut state);
                    } else {
                        placeholder(ui, tab);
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
}
