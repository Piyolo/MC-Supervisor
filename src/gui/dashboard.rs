//! Dashboard screen: Overview hero/control center, dedicated console tab,
//! sidebar navigation, confirm dialogs, and the close-while-running flow.
//!
//! [`overview_tab`] and [`console_tab`] are pure functions of
//! [`DashboardState`] plus the engine snapshot: they render, return the
//! occasional [`Action`], and let [`super::app`] own every side effect
//! (dispatching engine commands, routing screens). Everything that doesn't
//! need a window — the confirm-kind mapping, the command-box key logic, the
//! close-flow state machine, uptime formatting, log draining — lives here as
//! plain functions so it is unit-testable headlessly.
//!
//! The layout stays honest for Task 9: content is drawn inside the central
//! panel only, so a `SidePanel::right` can be reserved later without
//! fighting this column for width.

pub use super::backups::backups_tab;
use super::backups::BackupsState;
pub use super::content::content_tab;
use super::content::ContentState;
pub use super::files::files_tab;
use super::files::FilesState;
use super::icons;
use super::skeleton;
pub use super::software::{software_tab, SoftwareState};
use super::theme;
use super::ui_state::{
    controls_for, is_playit, log_level, playit_body, CommandHistory, LogBuffer, LogFilter,
    LogLevel, PlayitInfo,
};
pub use super::versions::versions_tab;
use super::versions::VersionsState;
use super::worker::{EngineCmd, Lifecycle};
pub use super::worlds::worlds_tab;
use super::worlds::WorldsState;
use crate::gui::sidebar::SidebarLayout;
use crate::players::PlayerEntry;
use crate::process::{LogLine, ServerState, Telemetry};

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use egui::{Color32, RichText};
use tokio::sync::broadcast;

/// Console capacity: the newest 2000 lines survive, the oldest drop first
/// (ruling: `LogBuffer` handles the cap, this is just the number).
pub const CONSOLE_CAP: usize = 2000;

/// Bytes per GiB (RAM is shown in GiB, like the CLI's `status`).
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

// State-light palette (ruling 10): grey = inactive (not an error), amber =
// transitioning, green = healthy, orange = maintenance hold, purple = drain.
const OFFLINE: Color32 = Color32::from_gray(128);
const STARTING: Color32 = Color32::from_rgb(232, 178, 60);
const ONLINE: Color32 = Color32::from_rgb(96, 187, 96);
const PAUSED: Color32 = Color32::from_rgb(235, 130, 60);
const DRAINING: Color32 = Color32::from_rgb(160, 110, 220);

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// The three lifecycle actions that ask for confirmation first (ruling 2).
/// Pause/Resume/Start are instant; only these open the modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmKind {
    Stop,
    Restart,
    DrainRestart,
}

impl ConfirmKind {
    /// The question the confirm modal asks.
    fn question(self) -> &'static str {
        match self {
            ConfirmKind::Stop => {
                "Stop the server now? The world is saved first; players will be disconnected."
            }
            ConfirmKind::Restart => {
                "Restart the server? It stops, applies staged updates, then boots again."
            }
            ConfirmKind::DrainRestart => {
                "Drain and restart? Players are warned, the world saves, updates are applied, and the server reboots."
            }
        }
    }

    /// The lifecycle command dispatched once the user confirms.
    fn lifecycle(self) -> Lifecycle {
        match self {
            ConfirmKind::Stop => Lifecycle::Stop,
            ConfirmKind::Restart => Lifecycle::Restart,
            ConfirmKind::DrainRestart => Lifecycle::DrainRestart,
        }
    }
}

/// Whitelist / bans data for the Players & Access cards. The shell fills it
/// when `WorkerMsg::Lists` arrives; the online player list lives in
/// `Telemetry::players` (live join/leave tracking).
#[derive(Debug, Default)]
pub struct ListsState {
    pub on: Option<bool>,
    pub whitelist: Vec<String>,
    pub banned: Vec<String>,
}

/// Sidebar tabs: a dedicated Overview (hero + power controls + info cards)
/// and a dedicated Console (full-viewport terminal) on top of the existing
/// management tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Overview,
    Console,
    Players,
    Software,
    Versions,
    Content,
    Worlds,
    Files,
    Backups,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 10] = [
        Tab::Overview,
        Tab::Console,
        Tab::Players,
        Tab::Software,
        Tab::Versions,
        Tab::Content,
        Tab::Worlds,
        Tab::Files,
        Tab::Backups,
        Tab::Settings,
    ];

    /// The sidebar's grouped sections, in order: `(header, tabs)`.
    pub const GROUPS: [(&str, &[Tab]); 3] = [
        ("OPERATE", &[Tab::Overview, Tab::Console, Tab::Players]),
        (
            "CONFIGURE",
            &[
                Tab::Software,
                Tab::Versions,
                Tab::Content,
                Tab::Worlds,
                Tab::Files,
            ],
        ),
        ("SYSTEM", &[Tab::Backups, Tab::Settings]),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Console => "Console",
            Tab::Players => "Players",
            Tab::Software => "Software",
            Tab::Versions => "Versions",
            Tab::Content => "Content",
            Tab::Worlds => "Worlds",
            Tab::Files => "Files",
            Tab::Backups => "Backups",
            Tab::Settings => "Settings",
        }
    }

    /// The 14×14 sidebar glyph for the tab.
    pub fn icon(self) -> icons::NavIcon {
        match self {
            Tab::Overview => icons::NavIcon::Grid,
            Tab::Console => icons::NavIcon::Terminal,
            Tab::Players => icons::NavIcon::Shield,
            Tab::Software => icons::NavIcon::Chip,
            Tab::Versions => icons::NavIcon::Layers,
            Tab::Content => icons::NavIcon::Package,
            Tab::Worlds => icons::NavIcon::Globe,
            Tab::Files => icons::NavIcon::Folder,
            Tab::Backups => icons::NavIcon::SnapshotClock,
            Tab::Settings => icons::NavIcon::Gear,
        }
    }
}

/// Mutable state of the dashboard screen.
pub struct DashboardState {
    pub console: LogBuffer,
    pub history: CommandHistory,
    pub input: String,
    pub auto_scroll: bool,
    /// Selected player row — the per-player actions act on it.
    pub selected_player: Option<String>,
    /// Player lists for the access cards.
    pub lists: ListsState,
    /// Known/joined players from the server files and log history.
    pub known_players: Vec<PlayerEntry>,
    /// A `WorkerMsg::Lists` reply has landed for the focused server.
    pub lists_synced: bool,
    /// Last live online list seen on the Players tab (change trigger).
    pub last_live_players: Vec<String>,
    /// Decoded 64×64 RGBA head rasters keyed by [`crate::players::skin_key`].
    pub skins: HashMap<String, Vec<u8>>,
    /// Skin keys with a fetch in flight.
    pub skins_requested: HashSet<String>,
    /// Skin keys whose remote fetch failed (fallback head is shown).
    pub skins_failed: HashSet<String>,
    /// Whitelist add-by-name field.
    pub whitelist_input: String,
    /// Ban add-by-name field.
    pub ban_input: String,
    pub pending_confirm: Option<ConfirmKind>,
    /// Active sidebar tab.
    pub tab: Tab,
    /// Console filter pill.
    pub log_filter: LogFilter,
    /// Console search query (case-insensitive substring).
    pub log_search: String,
    /// Playit status folded from console lines.
    pub playit: PlayitInfo,
    /// Operator override for the Join Address, carried by `Attached`.
    pub playit_domain: Option<String>,
    /// Frame time of the last copy; drives the "✓ Copied" indicator.
    pub join_copied_at: Option<f64>,
    /// The inline Join Address editor is open.
    pub join_editing: bool,
    /// Focus the editor on its next frame (set the moment✎ is pressed).
    pub join_edit_focus: bool,
    /// Draft text in the inline Join Address editor.
    pub join_edit_input: String,
    /// Header card metadata (filled by the shell).
    pub server_name: String,
    /// `ServerEntry.icon` preset key for the hero card's 64×64 tile.
    pub server_icon: String,
    pub server_dir: String,
    pub max_players: u32,
    pub minecraft_version: String,
    /// Java runtime label for the hero info card ("Java 21 (auto)", …).
    pub java_label: String,
    /// Allocated heap (MB) for the hero info card.
    pub ram_mb: u64,
    /// `online-mode` from server.properties (cracked-aware).
    pub online_mode: bool,
    /// Per-server console buffers kept across Hub navigation, keyed by
    /// workspace slug ([`DashboardState::switch_console`]).
    pub consoles: HashMap<String, LogBuffer>,
    /// Slug that owns [`Self::console`]; `None` before the first attach.
    pub console_slug: Option<String>,
    /// Software tab state (engine catalog + Java override).
    pub software: SoftwareState,
    /// Versions tab state (selection, targets, gating).
    pub versions: VersionsState,
    /// Backups tab state (snapshot index, two-step delete, toasts).
    pub backups: BackupsState,
    /// Content tab state (plugin index, two-step delete, toasts).
    pub content: ContentState,
    /// Worlds tab state (world index, two-step reset, toasts).
    pub worlds: WorldsState,
    /// Files tab state (properties form draft, raw editor drafts).
    pub files: FilesState,
    /// A `FetchLists` round-trip is in flight (Players tab Refresh).
    pub lists_loading: bool,
    /// First attach metadata has not landed yet (Overview shows skeletons).
    pub initial_loading: bool,
    /// Live server state mirrored for the sidebar footer indicator.
    pub engine_state: ServerState,
}

impl DashboardState {
    /// Move the console to `slug`'s buffer. Switching away stashes the
    /// current history under its own slug; switching back restores it, so
    /// `← Home & Projects` → re-open never loses output. Re-attaching the
    /// same slug is a no-op, and the pre-attach scratch buffer becomes the
    /// first owner's history (its lines were already drained into it).
    pub fn switch_console(&mut self, slug: &str) {
        if self.console_slug.as_deref() == Some(slug) {
            return;
        }
        if let Some(previous) = self.console_slug.take() {
            let next = self
                .consoles
                .remove(slug)
                .unwrap_or_else(|| LogBuffer::new(CONSOLE_CAP));
            let stashed = std::mem::replace(&mut self.console, next);
            self.consoles.insert(previous, stashed);
        }
        self.console_slug = Some(slug.to_string());
    }
}

impl Default for DashboardState {
    fn default() -> Self {
        DashboardState {
            console: LogBuffer::new(CONSOLE_CAP),
            history: CommandHistory::new(),
            input: String::new(),
            auto_scroll: true,
            selected_player: None,
            lists: ListsState::default(),
            known_players: Vec::new(),
            lists_synced: false,
            last_live_players: Vec::new(),
            skins: HashMap::new(),
            skins_requested: HashSet::new(),
            skins_failed: HashSet::new(),
            whitelist_input: String::new(),
            ban_input: String::new(),
            pending_confirm: None,
            tab: Tab::Overview,
            log_filter: LogFilter::All,
            log_search: String::new(),
            playit: PlayitInfo::default(),
            playit_domain: None,
            join_copied_at: None,
            join_editing: false,
            join_edit_focus: false,
            join_edit_input: String::new(),
            server_name: String::new(),
            server_icon: String::new(),
            server_dir: String::new(),
            max_players: 20,
            minecraft_version: String::new(),
            java_label: String::new(),
            ram_mb: crate::workspace::default_ram_mb(),
            online_mode: true,
            consoles: HashMap::new(),
            console_slug: None,
            software: SoftwareState::default(),
            versions: VersionsState::default(),
            backups: BackupsState::default(),
            content: ContentState::default(),
            worlds: WorldsState::default(),
            files: FilesState::default(),
            lists_loading: false,
            initial_loading: false,
            engine_state: ServerState::Offline,
        }
    }
}

/// Side effects the shell performs when the dashboard asks for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Dispatch an engine command (lifecycle or raw console line).
    Send(EngineCmd),
    /// Reveal the focused server's folder in the OS file manager.
    OpenFolder,
    /// Persist (or clear, with `None`) the focused server's custom Join
    /// Address hostname in `workspace.json`.
    SetPlayitDomain { domain: Option<String> },
}

// ---------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------

/// Overview tab: the Aternos-style control center — hero card (identity,
/// Join Address, telemetry chips), the primary action bar, and the two
/// info cards. No log terminal here; that is [`console_tab`]'s job.
///
/// `suppress_confirm` hides the Stop/Restart/Drain confirm modal while the
/// close-while-running dialog (or its stopping wait) is active, so the two
/// modals can never stack (review fix).
pub fn overview_tab(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    last_info: Option<&str>,
    engine_state: ServerState,
    tel: &Telemetry,
    action: &mut Option<Action>,
    suppress_confirm: bool,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if state.initial_loading {
                let w = ui.available_width().max(160.0);
                skeleton::caption(ui, "Loading server overview…");
                ui.add_space(8.0);
                team_card_skeleton(ui, w * 0.42, w * 0.7);
                ui.add_space(10.0);
                skeleton::lines(ui, 2, w, 12.0);
                ui.add_space(12.0);
                skeleton::card(ui, (w - 14.0) * 0.5);
                return;
            }
            header_card(ui, state, engine_state, tel, action);
            ui.add_space(8.0);
            control_bar(ui, state, engine_state, action);

            // Last `WorkerMsg::Info`, kept until replaced (ruling 6 — no
            // timer), rendered as a small status line under the controls.
            if let Some(info) = last_info {
                ui.label(RichText::new(info).small().weak());
            }

            ui.add_space(10.0);
            overview_info_cards(ui, state);
            ui.add_space(4.0);
            overview_bottom_actions(ui, state, action);
        });

    if !suppress_confirm {
        confirm_modal(ui, state, action);
    }
}

/// Console tab: a compact single-line top bar (identity, status, Join
/// Address, quick Start/Restart/Stop), then a full-height log terminal
/// with its filter bar and the bottom command box.
pub fn console_tab(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    action: &mut Option<Action>,
    suppress_confirm: bool,
) {
    ui.horizontal(|ui| {
        let name = if state.server_name.trim().is_empty() {
            "Minecraft Server"
        } else {
            state.server_name.as_str()
        };
        ui.label(RichText::new(name).size(15.0).strong());
        ui.add_space(8.0);
        join_address_row(ui, state, action);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            status_pill(ui, engine_state);
        });
    });
    ui.add_space(8.0);

    if !suppress_confirm {
        confirm_modal(ui, state, action);
    }

    // Pin the command bar to the bottom edge of the tab first, then hand the
    // rest of the height to the console. Laying the console out first made it
    // overflow by its own frame margin, pushing the command bar past the
    // window edge.
    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
        command_box(ui, state, action);
        ui.add_space(8.0);
        console_action_bar(ui, state, engine_state, action);
        ui.add_space(8.0);

        let body_rect = ui.available_rect_before_wrap();
        let mut body = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        console_panel(&mut body, state);
    });
}

/// Slim dedicated strip above the console command bar holding the quick
/// Start / Restart / Stop controls, keeping the header focused on identity.
fn console_action_bar(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    action: &mut Option<Action>,
) {
    egui::Frame::new()
        .fill(theme::SURFACE.gamma_multiply(0.55))
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("SERVER CONTROLS")
                        .size(9.5)
                        .strong()
                        .color(theme::MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    compact_controls(ui, state, engine_state, action);
                });
            });
        });
}

/// Hero card: 64×64 server icon, the workspace's `ServerEntry.name`, the
/// status pill, the folder path, the Join Address row (badge + copy + ✎)
/// and the telemetry chips.
fn header_card(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    tel: &Telemetry,
    action: &mut Option<Action>,
) {
    theme::card_full(ui, |ui| {
        let row_w = ui.available_width();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            icons::tile(ui, &state.server_icon, 64.0);
            ui.add_space(12.0);
            ui.allocate_ui_with_layout(
                egui::vec2((row_w - 64.0 - 12.0 - 8.0 - 116.0).max(80.0), 64.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    let name = if state.server_name.trim().is_empty() {
                        "Minecraft Server"
                    } else {
                        state.server_name.as_str()
                    };
                    ui.add(egui::Label::new(RichText::new(name).size(20.0).strong()).truncate());
                    ui.add_space(2.0);
                    let path = if state.server_dir.is_empty() {
                        "No server folder selected".to_string()
                    } else {
                        state.server_dir.clone()
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(path)
                                .monospace()
                                .size(11.0)
                                .color(theme::MUTED),
                        )
                        .truncate(),
                    );
                },
            );
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                status_pill(ui, engine_state);
            });
        });

        ui.add_space(12.0);
        join_address_row(ui, state, action);
        ui.add_space(12.0);
        metric_pills(ui, state, tel);
    });
}

/// Six equal aligned telemetry pills (PID, UPTIME, PLAYERS, CPU, RAM, PLAYIT)
/// laid out in a responsive 6 / 3 / 2 column grid.
fn metric_pills(ui: &mut egui::Ui, state: &DashboardState, tel: &Telemetry) {
    let (playit_color, playit_full) = playit_status(&state.playit);
    let playit_value = if playit_full.chars().count() > 34 {
        format!("{}…", playit_full.chars().take(33).collect::<String>())
    } else {
        playit_full.clone()
    };
    let playit_hover = if let Some(err) = &state.playit.error {
        Some(err.clone())
    } else if playit_full != playit_value {
        Some(playit_full)
    } else {
        None
    };
    let items: [(&str, String, Option<Color32>, Option<String>); 6] = [
        (
            "PID",
            tel.pid.map(|p| p.to_string()).unwrap_or_else(|| "—".into()),
            None,
            None,
        ),
        (
            "UPTIME",
            tel.uptime_secs
                .map(fmt_uptime)
                .unwrap_or_else(|| "—".into()),
            None,
            None,
        ),
        (
            "PLAYERS",
            format!("{}/{}", tel.players.len(), state.max_players.max(1)),
            None,
            None,
        ),
        (
            "CPU",
            if tel.pid.is_some() {
                format!("{:.1}%", tel.cpu_percent)
            } else {
                "—".into()
            },
            None,
            None,
        ),
        (
            "RAM",
            if tel.pid.is_some() {
                format!("{:.2} GiB", tel.mem_bytes as f64 / GIB)
            } else {
                "—".into()
            },
            None,
            None,
        ),
        ("PLAYIT", playit_value, Some(playit_color), playit_hover),
    ];
    let gap = 8.0;
    let avail = ui.available_width();
    let cols = if avail >= 760.0 {
        6
    } else if avail >= 430.0 {
        3
    } else {
        2
    };
    let pill_w =
        ((avail - gap * (cols as f32 - 1.0) - 2.0 * cols as f32 - 2.0) / cols as f32).max(96.0);
    for (index, row) in items.chunks(cols).enumerate() {
        if index > 0 {
            ui.add_space(gap);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (label, value, color, hover) in row {
                let response = metric_pill(ui, label, value.as_str(), *color, pill_w);
                if let Some(text) = hover.as_deref() {
                    response.on_hover_text(text);
                }
            }
        });
    }
}

fn metric_pill(
    ui: &mut egui::Ui,
    label: &str,
    value: &str,
    accent: Option<Color32>,
    width: f32,
) -> egui::Response {
    let label_color = accent.unwrap_or(theme::MUTED);
    let value_color = theme::TEXT;
    egui::Frame::new()
        .fill(theme::CARD.gamma_multiply(0.65))
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2((width - 20.0).max(24.0), 20.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new(label).size(9.5).strong().color(label_color));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(value)
                                    .monospace()
                                    .size(12.0)
                                    .color(value_color),
                            )
                            .truncate(),
                        );
                    });
                },
            );
        })
        .response
}

/// High-contrast status pill (spec: OFFLINE gray, STARTING amber, ONLINE green).
fn status_pill(ui: &mut egui::Ui, state: ServerState) {
    let color = state_light(state);
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.50)))
        .corner_radius(egui::CornerRadius::same(18))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let dot = ui.label(RichText::new("●").size(8.0).color(color));
                theme::pulse_halo(
                    ui,
                    &dot,
                    color,
                    matches!(state, ServerState::Starting | ServerState::Online),
                );
                ui.label(
                    RichText::new(state.as_str())
                        .size(10.0)
                        .strong()
                        .color(color),
                );
            });
        });
}

/// The LAN endpoint the server listens on — the join address of last
/// resort, and the secondary line shown while a tunnel is pending.
fn lan_address(state: &DashboardState) -> String {
    let port = if state.server_dir.is_empty() {
        25565
    } else {
        crate::server_files::port(std::path::Path::new(&state.server_dir)).unwrap_or(25565)
    };
    format!("localhost:{port}")
}

/// The Join Address shown in the header: the operator's custom hostname,
/// else the tunnel's best endpoint (domain preferred, raw connect endpoint
/// as fallback), else the local endpoint the server listens on.
fn join_address(state: &DashboardState) -> String {
    if let Some(addr) = crate::tunnel::preferred_join_address(
        state.playit_domain.as_deref(),
        state.playit.best_address(),
    ) {
        return addr;
    }
    lan_address(state)
}

/// True while Playit is on for this server (the agent resolves — the
/// PLAYIT flag and `tools/playit.exe` are both in place) but no public
/// endpoint has been captured yet: no saved domain, nothing the agent has
/// printed. The badge then previews what the next boot publishes instead
/// of presenting `localhost:25565` as if it were the public address.
fn playit_pending(state: &DashboardState) -> bool {
    state.playit.configured
        && state
            .playit_domain
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
        && state.playit.best_address().is_none()
}

/// Copy for the pending-tunnel chip. Before the agent reports the tunnel up
/// it previews the next boot; once connected without a captured address it
/// asks for the playit.gg address via ✎ — the agent's logs never print it,
/// so pasting is the only way the badge can learn it.
fn pending_copy(state: &DashboardState) -> (&'static str, &'static str) {
    if state.playit.connected {
        (
            "Set tunnel domain (click ✎)",
            "Tunnel connected — click ✎ and paste the public address from playit.gg",
        )
    } else {
        (
            "Playit tunnel (starts on boot)",
            "The public join address appears here once the tunnel connects",
        )
    }
}

/// How long the "✓ Copied" indicator stays up after a copy click.
const COPIED_SECS: f64 = 2.0;

/// Join Address row: the badge (or the pending-tunnel chip), a copy icon
/// button and the ✎ editor toggle. The badge itself is display-only —
/// copying is the copy button's one job.
fn join_address_row(ui: &mut egui::Ui, state: &mut DashboardState, action: &mut Option<Action>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.allocate_ui_with_layout(
            egui::vec2(104.0, 22.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.label(
                    RichText::new("JOIN ADDRESS")
                        .size(10.0)
                        .strong()
                        .color(theme::MUTED),
                );
            },
        );

        if state.join_editing {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut state.join_edit_input)
                    .id(egui::Id::unique("join-address-edit"))
                    .hint_text("your-name.joinmc.link")
                    .desired_width(260.0),
            );
            if state.join_edit_focus {
                edit.request_focus();
                state.join_edit_focus = false;
            }
            let save_response = ui
                .add(
                    egui::Button::new(RichText::new("Save").strong().color(theme::BG))
                        .fill(theme::GREEN),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            super::theme::hover_polish(ui, "join-edit-save", &save_response, 8);
            let save = save_response.clicked();
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if save || enter {
                let text = state
                    .join_edit_input
                    .trim()
                    .trim_end_matches(['/', '.'])
                    .to_string();
                let domain = if text.is_empty() { None } else { Some(text) };
                state.join_editing = false;
                *action = Some(Action::SetPlayitDomain { domain });
            }
            let cancel = ui.small_button("Cancel");
            theme::hover_polish(ui, "join-edit-cancel", &cancel, 7);
            if cancel.clicked() {
                state.join_editing = false;
            }
            return;
        }

        let address = join_address(state);
        let now = ui.ctx().input(|i| i.time);
        if playit_pending(state) {
            // No public endpoint yet: preview the tunnel instead of
            // presenting the LAN endpoint as the public join address.
            let (label, hover) = pending_copy(state);
            egui::Frame::new()
                .fill(theme::AMBER.gamma_multiply(0.10))
                .stroke(egui::Stroke::new(1.0, theme::AMBER.gamma_multiply(0.45)))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.label(RichText::new(label).size(12.0).color(theme::TEXT));
                })
                .response
                .on_hover_text(hover);
            ui.label(
                RichText::new(format!("LAN {address}"))
                    .monospace()
                    .size(11.0)
                    .color(theme::MUTED),
            );
        } else {
            let copied = state.join_copied_at.is_some_and(|t| now - t < COPIED_SECS);
            let tint = if copied { theme::GREEN } else { theme::ACCENT };
            egui::Frame::new()
                .fill(tint.gamma_multiply(0.10))
                .stroke(egui::Stroke::new(1.0, tint.gamma_multiply(0.45)))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(&address)
                            .monospace()
                            .size(12.0)
                            .color(theme::TEXT),
                    )
                });
            if copied {
                theme::badge(ui, "✓ Copied", theme::GREEN);
                // Self-schedule the expiry so the indicator clears even when
                // the rolling ticker is parked (server OFFLINE).
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
            // The one place a join address gets copied.
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
            let icon_tint = if response.hovered() {
                theme::TEXT
            } else {
                theme::MUTED
            };
            icons::copy_squares(ui.painter(), rect.shrink(4.0), icon_tint);
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            theme::hover_polish(ui, "join-copy-icon", &response, 6);
            let response = response.on_hover_text("Copy join address");
            if response.clicked() {
                ui.ctx().copy_text(address.clone());
                state.join_copied_at = Some(now);
            }
        }
        let edit = ui
            .add(
                egui::Button::new(RichText::new("✎").size(14.0).color(theme::MUTED))
                    .frame(false)
                    .min_size(egui::vec2(22.0, 22.0)),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Set custom .ply.gg / .joinmc.link domain");
        theme::hover_polish(ui, "join-edit-icon", &edit, 6);
        if edit.clicked() {
            state.join_editing = true;
            state.join_edit_focus = true;
            // A pending tunnel prefills blank: `localhost` is not what the
            // operator is about to type.
            state.join_edit_input = if playit_pending(state) {
                String::new()
            } else {
                address
            };
        }
    });
}

/// Tunnel status as `(colour, text)`: shared by the PLAYIT chip and the
/// Network info card so the two can never disagree.
fn playit_status(playit: &PlayitInfo) -> (Color32, String) {
    if playit.error.is_some() {
        (theme::RED, "error".to_string())
    } else if playit.running {
        (
            theme::GREEN,
            playit.address.clone().unwrap_or_else(|| {
                if playit.connected {
                    "connected".into()
                } else {
                    "connecting".into()
                }
            }),
        )
    } else if playit.configured {
        (theme::MUTED, "ready".to_string())
    } else {
        (theme::MUTED, "not configured".to_string())
    }
}

/// Six buttons. Enable flags come **only** from [`controls_for`] (ruling 3),
/// via [`controls_table`] — there is no hand-rolled per-button condition.
/// Visual order puts the primary pair first; Stop is last and muted red.
fn control_bar(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    action: &mut Option<Action>,
) {
    let table = controls_table(engine_state);
    let dispatch = |state: &mut DashboardState,
                    action: &mut Option<Action>,
                    click: ControlClick| match click {
        ControlClick::Lifecycle(l) => *action = Some(Action::Send(EngineCmd::Lifecycle(l))),
        ControlClick::Confirm(kind) => state.pending_confirm = Some(kind),
    };

    if engine_state == ServerState::Offline {
        let (label, enabled, click) = table[0];
        ui.vertical_centered(|ui| {
            if power_button(ui, "overview", label, enabled, 220.0, 44.0, 14.5, 8) {
                dispatch(state, action, click);
            }
        });
        return;
    }

    // Running states: hide Start and place Restart, Drain-restart, the
    // Pause/Resume toggle and Stop on one centered row of identical size.
    let (restart_label, restart_on, restart_click) = table[2];
    let (drain_label, drain_on, drain_click) = table[5];
    let (pause_label, pause_on, pause_click) = if engine_state == ServerState::Paused {
        ("Resume", table[4].1, table[4].2)
    } else {
        ("Pause", table[3].1, table[3].2)
    };
    let (stop_label, stop_on, stop_click) = table[1];

    let gap = 8.0;
    let button_w = ((ui.available_width() - gap * 3.0) / 4.0).clamp(108.0, 156.0);
    let row_w = button_w * 4.0 + gap * 3.0;
    let buttons = [
        (restart_label, restart_on, restart_click),
        (drain_label, drain_on, drain_click),
        (pause_label, pause_on, pause_click),
        (stop_label, stop_on, stop_click),
    ];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
        if pad > 0.0 {
            ui.add_space(pad);
        }
        for (label, enabled, click) in buttons {
            if power_button(ui, "overview", label, enabled, button_w, 38.0, 12.5, 8) {
                dispatch(state, action, click);
            }
        }
    });
}

/// Painted server-control button with a power glyph and label. Start is
/// emerald, Stop muted red and the rest surface buttons; the hover gloss
/// fades over [`theme::ANIM_HOVER`].
fn power_button(
    ui: &mut egui::Ui,
    id: &'static str,
    label: &'static str,
    enabled: bool,
    width: f32,
    height: f32,
    font: f32,
    radius: u8,
) -> bool {
    let mut clicked = false;
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));

        let (base_fill, base_stroke, base_fg) = if label == "Start" {
            (
                theme::GREEN,
                egui::Stroke::new(1.0, theme::GREEN),
                theme::BG,
            )
        } else if label == "Stop" {
            (
                theme::RED.gamma_multiply(0.16),
                egui::Stroke::new(1.0, theme::RED.gamma_multiply(0.35)),
                theme::RED,
            )
        } else {
            (
                theme::SURFACE,
                egui::Stroke::new(1.0, theme::BORDER),
                theme::TEXT,
            )
        };
        let (fill, stroke, fg) = if enabled {
            (base_fill, base_stroke, base_fg)
        } else {
            (
                base_fill.gamma_multiply(0.5),
                egui::Stroke::new(1.0, base_stroke.color.gamma_multiply(0.45)),
                base_fg.gamma_multiply(0.5),
            )
        };

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, egui::CornerRadius::same(radius), fill);
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(radius),
            stroke,
            egui::StrokeKind::Inside,
        );

        let icon = icons::PowerIcon::for_label(label);
        let icon_size = (height * 0.38).clamp(12.0, 15.0);
        let gap = if width < 96.0 { 4.0 } else { 6.0 };
        let mut font_size = font;
        let mut galley =
            painter.layout_no_wrap(label.to_string(), egui::FontId::proportional(font_size), fg);
        let max_content = (width - 8.0).max(10.0);
        while icon_size + gap + galley.size().x > max_content && font_size > 8.0 {
            font_size -= 0.5;
            galley = painter.layout_no_wrap(
                label.to_string(),
                egui::FontId::proportional(font_size),
                fg,
            );
        }
        let content_w = icon_size + gap + galley.size().x;
        let x0 = rect.center().x - content_w * 0.5;
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(x0 + icon_size * 0.5, rect.center().y),
            egui::vec2(icon_size, icon_size),
        );
        icons::power(&painter, icon_rect, icon, fg);
        painter.galley(
            egui::pos2(
                x0 + icon_size + gap,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            fg,
        );

        theme::hover_polish(ui, ("power", id, label), &response, radius);
        clicked = response.clicked();
    });
    clicked
}

/// What a control-bar click does: dispatch immediately, or ask first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlClick {
    Lifecycle(Lifecycle),
    Confirm(ConfirmKind),
}

/// The control bar's six buttons for `state`: `(label, enabled, click)`.
/// Built exclusively from [`controls_for`]'s matrix — the single source of
/// truth for what is clickable (ruling 3).
fn controls_table(state: ServerState) -> [(&'static str, bool, ControlClick); 6] {
    let c = controls_for(state);
    [
        ("Start", c.start, ControlClick::Lifecycle(Lifecycle::Start)),
        ("Stop", c.stop, ControlClick::Confirm(ConfirmKind::Stop)),
        (
            "Restart",
            c.restart,
            ControlClick::Confirm(ConfirmKind::Restart),
        ),
        ("Pause", c.pause, ControlClick::Lifecycle(Lifecycle::Pause)),
        (
            "Resume",
            c.resume,
            ControlClick::Lifecycle(Lifecycle::Resume),
        ),
        (
            "Drain-restart",
            c.drain,
            ControlClick::Confirm(ConfirmKind::DrainRestart),
        ),
    ]
}

/// Console controls strip: Start alone when offline; running states hide
/// Start and show Restart, Drain-restart, a Pause/Resume toggle and Stop
/// anchored on the far right.
fn compact_controls(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    action: &mut Option<Action>,
) {
    let table = controls_table(engine_state);
    let gap = 6.0;
    let button_w = ((ui.available_width() - gap * 3.0) / 4.0).clamp(78.0, 104.0);
    ui.spacing_mut().item_spacing.x = gap;
    let paint = |ui: &mut egui::Ui,
                 state: &mut DashboardState,
                 action: &mut Option<Action>,
                 label: &'static str,
                 enabled: bool,
                 click: ControlClick| {
        if power_button(ui, "console", label, enabled, button_w, 30.0, 11.0, 7) {
            match click {
                ControlClick::Lifecycle(l) => {
                    *action = Some(Action::Send(EngineCmd::Lifecycle(l)));
                }
                ControlClick::Confirm(kind) => state.pending_confirm = Some(kind),
            }
        }
    };
    if engine_state == ServerState::Offline {
        let (label, enabled, click) = table[0];
        paint(ui, state, action, label, enabled, click);
        return;
    }
    // right_to_left: add Stop first so it sits on the far right.
    let (stop_label, stop_on, stop_click) = table[1];
    paint(ui, state, action, stop_label, stop_on, stop_click);
    let (pause_label, pause_on, pause_click) = if engine_state == ServerState::Paused {
        ("Resume", table[4].1, table[4].2)
    } else {
        ("Pause", table[3].1, table[3].2)
    };
    paint(ui, state, action, pause_label, pause_on, pause_click);
    let (drain_label, drain_on, drain_click) = table[5];
    paint(ui, state, action, drain_label, drain_on, drain_click);
    let (restart_label, restart_on, restart_click) = table[2];
    paint(ui, state, action, restart_label, restart_on, restart_click);
}

/// The Overview tab's two info cards, stacked full width so neither stops
/// at the window's midway line: Software & Runtime, then Network.
fn overview_info_cards(ui: &mut egui::Ui, state: &DashboardState) {
    theme::card_full(ui, |ui| {
        ui.label(RichText::new("Software & Runtime").size(13.0).strong());
        ui.add_space(8.0);
        software_info_row(ui, state);
        info_row(ui, "Java runtime", &state.java_label);
        info_row(ui, "Allocated RAM", &format!("{} MB", state.ram_mb));
        info_row(
            ui,
            "Online Mode",
            if state.online_mode {
                "Enabled"
            } else {
                "Offline (Cracked)"
            },
        );
    });
    ui.add_space(8.0);
    theme::card_full(ui, |ui| {
        ui.label(RichText::new("Network & Quick Actions").size(13.0).strong());
        ui.add_space(8.0);
        let (color, tunnel) = playit_status(&state.playit);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Playit tunnel")
                    .size(11.5)
                    .color(theme::MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(tunnel).size(12.0).monospace().color(color));
            });
        });
        let port = if state.server_dir.is_empty() {
            25565
        } else {
            crate::server_files::port(std::path::Path::new(&state.server_dir)).unwrap_or(25565)
        };
        info_row(ui, "Server port", &port.to_string());
    });
}

/// Quick action footer pinned below the two info cards at the very bottom
/// of the Overview tab.
fn overview_bottom_actions(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    action: &mut Option<Action>,
) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if theme::action_button(ui, "overview-open-console", "Open Console →", true).clicked() {
            state.tab = Tab::Console;
        }
        if theme::action_button(ui, "overview-open-folder", "Open Server Folder", true).clicked() {
            *action = Some(Action::OpenFolder);
        }
    });
}

/// Label / value row of an info card: label left in muted, value right.
fn info_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(11.5).color(theme::MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value).size(12.0).color(theme::TEXT));
        });
    });
}

/// The active server software line: the installed target when the Versions
/// tab knows one, else the configured Minecraft version.
fn software_engine(state: &DashboardState) -> String {
    let key = state
        .versions
        .installed
        .as_ref()
        .map(|t| t.project.as_str())
        .filter(|p| !p.trim().is_empty())
        .unwrap_or(if state.versions.project.trim().is_empty() {
            "paper"
        } else {
            state.versions.project.as_str()
        });
    crate::engines::normalize(key)
}

fn software_info_row(ui: &mut egui::Ui, state: &DashboardState) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Server software")
                .size(11.5)
                .color(theme::MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            super::software_icon::tile(ui, &software_engine(state), 16.0);
            ui.label(
                RichText::new(software_line(state))
                    .size(12.0)
                    .color(theme::TEXT),
            );
        });
    });
}

fn software_line(state: &DashboardState) -> String {
    if let Some(target) = &state.versions.installed {
        format!(
            "{} {} (build {})",
            crate::engines::label(&target.project),
            target.mc,
            target.build
        )
    } else if !state.minecraft_version.trim().is_empty() {
        format!("Minecraft {}", state.minecraft_version)
    } else {
        "—".to_string()
    }
}

/// The confirm modal for Stop / Restart / Drain-restart (ruling 2): a small
/// centered [`egui::Modal`] with Confirm/Cancel; backdrop click or Esc
/// cancels. Pause/Resume/Start never reach here.
fn confirm_modal(ui: &mut egui::Ui, state: &mut DashboardState, action: &mut Option<Action>) {
    let Some(kind) = state.pending_confirm else {
        return;
    };
    let mut confirmed = false;
    let mut dismissed = false;
    let response = if theme::modal_backdrop(ui.ctx()) {
        Some(
            egui::Modal::new(egui::Id::unique("dashboard-confirm"))
                .backdrop_color(egui::Color32::TRANSPARENT)
                .frame(theme::modal_frame())
                .show(ui.ctx(), |ui| {
                    ui.set_min_width(360.0);
                    theme::modal_title(ui, "Confirm");
                    ui.add_space(8.0);
                    theme::modal_body(ui, kind.question());
                    theme::modal_actions(ui, |ui| {
                        let kind_style = if kind == ConfirmKind::Stop {
                            theme::ModalButtonKind::Danger
                        } else {
                            theme::ModalButtonKind::Primary
                        };
                        let confirm = theme::modal_button(
                            ui,
                            "confirm-modal-ok",
                            "Confirm",
                            kind_style,
                            true,
                        );
                        if confirm.clicked() {
                            confirmed = true;
                        }
                        let cancel = theme::modal_button(
                            ui,
                            "confirm-modal-cancel",
                            "Cancel",
                            theme::ModalButtonKind::Ghost,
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
    if confirmed || dismissed || response.as_ref().is_some_and(|r| r.should_close()) {
        state.pending_confirm = None;
        if confirmed {
            *action = Some(Action::Send(EngineCmd::Lifecycle(kind.lifecycle())));
        }
    }
}

/// Drain the log broadcast into the console buffer: skip `Lagged` (dropped
/// lines) and keep draining until empty/closed — non-blocking, called once
/// per frame by the shell (every screen, so nothing logged while the wizard
/// is open is lost).
/// Drain the log broadcast into the console buffer: skip `Lagged` (dropped
/// lines) and keep draining until empty/closed — non-blocking. Test seam;
/// the shell uses [`drain_logs_observed`].
#[cfg(test)]
pub(crate) fn drain_logs(console: &mut LogBuffer, logs: &mut broadcast::Receiver<LogLine>) {
    loop {
        match logs.try_recv() {
            Ok(line) => console.push(line),
            Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(broadcast::error::TryRecvError::Empty) => break,
            Err(broadcast::error::TryRecvError::Closed) => break,
        }
    }
}

/// Drain the console while folding playit lifecycle/address lines into
/// `state.playit`. The shell calls this every frame on every screen so the
/// tunnel chip is correct even before the dashboard is first drawn.
pub(crate) fn drain_logs_observed(
    state: &mut DashboardState,
    logs: &mut broadcast::Receiver<LogLine>,
) {
    loop {
        match logs.try_recv() {
            Ok(line) => {
                state.playit.observe(&line.text);
                state.console.push(line);
            }
            Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(broadcast::error::TryRecvError::Empty) => break,
            Err(broadcast::error::TryRecvError::Closed) => break,
        }
    }
}

const SECTION_HEADER_HEIGHT: f32 = 26.0;

/// Fixed-height hierarchy slot whose words morph into the centered separator
/// on the same sidebar progress curve as the collapse/expand animation. At
/// `sidebar_progress == 1` it shows the label (when it fits); at `0` the line.
fn section_header(ui: &mut egui::Ui, header: &str, sidebar_progress: f32) {
    const WORD_SIZE: f32 = 9.5;
    const COLLAPSED_WORD_SIZE: f32 = 7.4;

    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), SECTION_HEADER_HEIGHT),
        egui::Sense::hover(),
    );
    let progress = sidebar_progress.clamp(0.0, 1.0);
    let full_font = egui::FontId::proportional(WORD_SIZE);
    let full_w = ui
        .fonts_mut(|f| f.layout_no_wrap(header.to_string(), full_font, theme::MUTED))
        .size()
        .x;
    let words_fit = full_w + 2.0 <= rect.width() || progress < 0.999;
    let line_t = if words_fit { 1.0 - progress } else { 1.0 };
    if line_t > 0.001 {
        let inset = (rect.width() * 0.2).min(10.0);
        let half = ((rect.width() * 0.5) - inset).max(0.0) * line_t;
        let y = rect.center().y.round() + 0.5;
        ui.painter().line_segment(
            [
                egui::pos2(rect.center().x - half, y),
                egui::pos2(rect.center().x + half, y),
            ],
            egui::Stroke::new(1.0, theme::BORDER.gamma_multiply(line_t)),
        );
    }
    if progress > 0.001 && words_fit {
        // Slight vertical compression on collapse (and expansion on expand)
        // alongside the opacity fade, clipped to the fixed header slot.
        let font = egui::FontId::proportional(
            COLLAPSED_WORD_SIZE + (WORD_SIZE - COLLAPSED_WORD_SIZE) * progress,
        );
        let galley = ui.fonts_mut(|f| f.layout_no_wrap(header.to_string(), font, theme::MUTED));
        let clip = rect.intersect(ui.clip_rect());
        ui.painter()
            .with_clip_rect(clip)
            .galley_with_override_text_color(
                egui::pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
                galley,
                theme::MUTED.gamma_multiply(progress),
            );
    }
}

/// Left navigation rail (spec: a home for upcoming features).
///
/// Returns `true` when the user asked to go back to Home & Projects; the
/// shell turns that into a screen change without touching the engine.
pub fn nav(ui: &mut egui::Ui, state: &mut DashboardState, layout: SidebarLayout) -> bool {
    let mut go_home = false;
    let label_t = layout.label_t.clamp(0.0, 1.0);

    ui.add_space(4.0);

    // Home & Projects: the rail's way back to the hub. Servers keep
    // running while the dashboard is away - this only moves the focus.
    let (home_rect, home) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
    home.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, false, "Home & Projects")
    });
    let home_hover = theme::anim_bool(ui, "nav-home-hover", home.hovered(), theme::ANIM_HOVER);
    if home_hover > 0.0 {
        ui.painter().rect_filled(
            home_rect,
            egui::CornerRadius::same(7),
            theme::SURFACE.gamma_multiply(0.45 * home_hover),
        );
    }
    let home_color = theme::MUTED.lerp_to_gamma(theme::TEXT, home_hover);
    let home_icon_x = home_rect.center().x * (1.0 - label_t) + (home_rect.left() + 14.0) * label_t;
    ui.painter().text(
        egui::pos2(home_icon_x, home_rect.center().y),
        egui::Align2::CENTER_CENTER,
        "\u{2190}",
        egui::FontId::proportional(13.5 + 2.5 * (1.0 - label_t)),
        home_color,
    );
    let home_font = egui::FontId::proportional(12.5);
    let home_x = (home_icon_x + 6.0) + ((home_rect.left() + 26.0) - (home_icon_x + 6.0)) * label_t;
    let home_max_w = (home_rect.right() - 8.0 - home_x).max(1.0);
    let mut home_truncated = false;
    if label_t > 0.001 {
        let full_w = super::sidebar::text_width(ui, "Home & Projects", home_font.clone());
        home_truncated = full_w > home_max_w + 0.5;
        let galley = super::sidebar::truncated_galley(
            ui,
            "Home & Projects",
            home_font,
            home_color,
            home_max_w,
        );
        ui.painter().galley_with_override_text_color(
            egui::pos2(home_x, home_rect.center().y - galley.size().y * 0.5),
            galley,
            home_color.gamma_multiply(label_t),
        );
    }
    if home.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let home = if layout.compact || label_t < 0.99 || home_truncated {
        home.on_hover_text("Home & Projects")
    } else {
        home
    };
    if home.clicked() {
        go_home = true;
    }
    ui.add_space(6.0);

    // Top navigation groups.
    for (header, tabs) in Tab::GROUPS {
        if header == "SYSTEM" {
            continue;
        }
        section_header(ui, header, label_t);
        for tab in tabs.iter().copied() {
            nav_tab_row(ui, state, tab, label_t, layout.compact);
        }
    }

    // Anchor the SYSTEM group and the version/status footer to the bottom
    // of the rail, leaving a flexible spacer above SYSTEM.
    let remaining = ui.available_rect_before_wrap();
    let mut bottom = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(remaining)
            .layout(egui::Layout::bottom_up(egui::Align::LEFT)),
    );
    let w = bottom.available_width();
    bottom.allocate_ui_with_layout(
        egui::vec2(w, 16.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            sidebar_footer_row(ui, state.engine_state, label_t, layout.compact);
        },
    );
    bottom.add_space(14.0);
    let sys_tabs: &[Tab] = Tab::GROUPS
        .iter()
        .find(|(name, _)| *name == "SYSTEM")
        .map(|(_, tabs)| *tabs)
        .unwrap_or(&[]);
    let sys_h = SECTION_HEADER_HEIGHT + sys_tabs.len() as f32 * 34.0;
    bottom.allocate_ui_with_layout(
        egui::vec2(w, sys_h),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            section_header(ui, "SYSTEM", label_t);
            for tab in sys_tabs.iter().copied() {
                nav_tab_row(ui, state, tab, label_t, layout.compact);
            }
        },
    );

    go_home
}

fn nav_tab_row(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    tab: Tab,
    label_t: f32,
    compact: bool,
) {
    let selected = state.tab == tab;
    let label = tab.label();
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 33.0), egui::Sense::click());
    // These rows are painted by hand, so declare the widget for
    // accessibility tools (and UI automation) explicitly.
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));

    let hovered = response.hovered();
    let hover_t = theme::anim_bool(ui, ("nav-hover", label), hovered, theme::ANIM_HOVER);
    let sel_t = theme::anim_bool(ui, ("nav-selected", label), selected, theme::ANIM_SLIDE);
    if hover_t > 0.0 || sel_t > 0.0 {
        let fill = theme::SURFACE
            .gamma_multiply(0.45 * hover_t)
            .lerp_to_gamma(theme::NAV_ACTIVE_BG, sel_t);
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(7), fill);
    }

    let color = theme::MUTED
        .lerp_to_gamma(theme::TEXT, hover_t)
        .lerp_to_gamma(theme::TEXT, sel_t);
    let icon_x = rect.center().x * (1.0 - label_t) + (rect.left() + 19.0) * label_t;
    let icon_rect =
        egui::Rect::from_center_size(egui::pos2(icon_x, rect.center().y), egui::vec2(14.0, 14.0));
    icons::nav(ui.painter(), icon_rect, tab.icon(), color);
    let label_font = egui::FontId::proportional(12.5);
    let label_x = (icon_x + 4.0) + ((rect.left() + 34.0) - (icon_x + 4.0)) * label_t;
    let label_max_w = (rect.right() - 8.0 - label_x).max(1.0);
    let mut truncated = false;
    if label_t > 0.001 {
        let full_w = super::sidebar::text_width(ui, label, label_font.clone());
        truncated = full_w > label_max_w + 0.5;
        let galley = super::sidebar::truncated_galley(ui, label, label_font, color, label_max_w);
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
        response.on_hover_text(label)
    } else {
        response
    };
    if response.clicked() {
        state.tab = tab;
    }
    ui.add_space(1.0);
}

/// Version on the left and live status on the right of one row, matching
/// the Server Hub footer. Collapsing scales/slides the version out from the
/// bottom-left, leaving just the coloured status dot with its tooltip.
fn sidebar_footer_row(ui: &mut egui::Ui, engine_state: ServerState, label_t: f32, compact: bool) {
    let t = label_t.clamp(0.0, 1.0);
    let label = sidebar_status_label(engine_state);
    let status_color = state_light(engine_state);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
    let collapsed = compact || t < 0.5;

    if collapsed {
        let dot_center = egui::pos2(rect.center().x, rect.center().y);
        ui.painter().circle_filled(dot_center, 3.6, status_color);
    } else {
        let status_text = format!("● {label}");
        let alpha = (t.clamp(0.0, 1.0) * 255.0) as u8;
        let color = Color32::from_rgba_unmultiplied(
            status_color.r(),
            status_color.g(),
            status_color.b(),
            alpha,
        );
        let status_font = egui::FontId::monospace(11.0);
        let natural_status =
            ui.fonts_mut(|f| f.layout_no_wrap(status_text.clone(), status_font.clone(), color));
        let scale = 0.6 + 0.4 * t;
        let badge = super::hub::beta_badge_size(ui, scale);
        let badge_gap = super::hub::FOOTER_BETA_GAP * scale;
        let version = if t > 0.001 {
            let version_color = crate::gui::hub::TEXT_DIM;
            let vcol = Color32::from_rgba_unmultiplied(
                version_color.r(),
                version_color.g(),
                version_color.b(),
                alpha,
            );
            let version_font = egui::FontId::monospace(11.0 * scale);
            Some(ui.fonts_mut(|f| {
                f.layout_no_wrap(super::hub::display_version().to_string(), version_font, vcol)
            }))
        } else {
            None
        };
        let version_w = version.as_ref().map(|g| g.size().x).unwrap_or(0.0);
        let left_w = if version.is_some() {
            version_w + badge_gap + badge.x
        } else {
            0.0
        };
        let status_max = (rect.width() - left_w - super::hub::FOOTER_STATUS_GAP).max(1.0);
        let status = if natural_status.size().x <= status_max {
            natural_status
        } else {
            super::sidebar::truncated_galley(ui, &status_text, status_font, color, status_max)
        };
        let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let sx = rect.right() - status.size().x;
        let sy = rect.center().y - status.size().y * 0.5;
        clip.galley(egui::pos2(sx, sy), status, color);

        if let Some(version) = version {
            let version_color = crate::gui::hub::TEXT_DIM;
            let vcol = Color32::from_rgba_unmultiplied(
                version_color.r(),
                version_color.g(),
                version_color.b(),
                alpha,
            );
            let final_y = rect.center().y - version.size().y * 0.5;
            let start_y = rect.bottom() - version.size().y;
            let vy = start_y + (final_y - start_y) * t;
            clip.galley(egui::pos2(rect.left(), vy), version.clone(), vcol);
            super::hub::paint_beta_badge(
                &clip,
                rect.left() + version.size().x + badge_gap,
                vy + version.size().y * 0.5,
                scale,
                t,
            );
        }
    }
    response.on_hover_text(format!("Server status: {label}"));
}

fn sidebar_status_label(state: ServerState) -> &'static str {
    match state {
        ServerState::Offline => "Offline",
        ServerState::Starting => "Starting",
        ServerState::Online => "Online",
        ServerState::Paused => "Paused",
        ServerState::Draining => "Restarting",
    }
}

/// Non-clickable live server status indicator in the sidebar footer. Shows a
/// coloured dot plus label when expanded and just the dot with a hover
/// tooltip when the rail is compressed to icons.
#[allow(dead_code)]
fn sidebar_status(ui: &mut egui::Ui, engine_state: ServerState, label_t: f32, compact: bool) {
    let label = sidebar_status_label(engine_state);
    let color = state_light(engine_state);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
    let collapsed = compact || label_t < 0.5;
    let dot_x = if collapsed {
        rect.center().x
    } else {
        rect.left() + 10.0
    };
    let dot_center = egui::pos2(dot_x, rect.center().y);
    ui.painter().circle_filled(dot_center, 3.6, color);
    if !collapsed {
        ui.painter().text(
            egui::pos2(rect.left() + 20.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(11.5),
            theme::MUTED.lerp_to_gamma(theme::TEXT, label_t),
        );
    }
    response.on_hover_text(format!("Server status: {label}"));
}

/// Players & Access tab: online players, whitelist and bans as distinct cards.
pub fn players_tab(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    players: &[String],
    commands: &mut Vec<EngineCmd>,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Players").size(18.0).strong());
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Manage online players, whitelist access, and bans")
                            .size(12.5)
                            .color(theme::MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if theme::refresh_button(ui, "players-refresh", "Refresh", !state.lists_loading)
                        .on_hover_text("Re-read online players, whitelist and bans")
                        .clicked()
                    {
                        state.lists_loading = true;
                        state.skins_failed.clear();
                        commands.push(EngineCmd::FetchLists);
                    }
                    theme::refresh_indicator(ui, state.lists_loading, "Refreshing…");
                });
            });
            ui.add_space(12.0);
            let lists_initial = state.lists_loading && !state.lists_synced;
            if lists_initial {
                skeleton::caption(ui, "Loading players, whitelist and bans…");
                ui.add_space(10.0);
                for _ in 0..3 {
                    let w = ui.available_width().max(160.0);
                    skeleton::card(ui, w);
                    ui.add_space(10.0);
                }
            } else {
                super::rail::view(ui, state, engine_state, players, commands);
            }
        });
}

/// Rounded skeleton blocks matching the overview hero card proportions.
fn team_card_skeleton(ui: &mut egui::Ui, title_w: f32, sub_w: f32) {
    let width = ui.available_width().max(160.0);
    egui::Frame::new()
        .fill(theme::SURFACE.gamma_multiply(0.45))
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(14))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width((width - 34.0).max(120.0));
            skeleton::block(ui, (title_w * 0.25).clamp(70.0, 120.0), 11.0);
            ui.add_space(8.0);
            skeleton::block(ui, title_w.max(60.0), 22.0);
            ui.add_space(8.0);
            skeleton::block(ui, sub_w.max(60.0), 12.0);
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                skeleton::block(ui, 96.0, 26.0);
                skeleton::block(ui, 96.0, 26.0);
                skeleton::block(ui, 96.0, 26.0);
            });
        });
}

/// Console toolbar (filter pills, search, auto-scroll, clear) and the
/// scrolling log well. ANSI is stripped by the engine; this layer only
/// colours and filters.
fn dash_text_width(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    super::sidebar::text_width(ui, text, egui::FontId::proportional(size))
}

fn console_panel(ui: &mut egui::Ui, state: &mut DashboardState) {
    let avail = ui.available_width();
    let pad_x = ui.spacing().button_padding.x;
    let filter_buttons_w: f32 = LogFilter::ALL
        .iter()
        .map(|f| dash_text_width(ui, f.label(), 12.0) + pad_x * 2.0 + 1.0)
        .sum::<f32>()
        + 8.0 * (LogFilter::ALL.len().saturating_sub(1) as f32);
    // trailing add_space(2) plus the surrounding item spacing.
    let filters_w = filter_buttons_w + 10.0;
    let lines_text = format!("{} lines", state.console.len());
    let lines_w = dash_text_width(ui, &lines_text, 10.5);
    let auto_label_w = dash_text_width(ui, "Auto-scroll", 12.0);
    // toggle switch track 36 + gap 7 + widest caption ("Disabled"/"Enabled")
    let toggle_caption_w =
        dash_text_width(ui, "Disabled", 10.5).max(dash_text_width(ui, "Enabled", 10.5));
    let toggle_w = 36.0 + 7.0 + toggle_caption_w + 2.0;
    let clear_w = dash_text_width(ui, "Clear", 12.0) + pad_x * 2.0 + 4.0;
    let right_w = lines_w + auto_label_w + toggle_w + clear_w + 3.0 * 8.0 + 4.0;
    let gap_between = 12.0;
    let search_w = avail - filters_w - right_w - gap_between;

    if search_w >= 120.0 {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for filter in LogFilter::ALL {
                let response = ui.selectable_label(
                    state.log_filter == filter,
                    RichText::new(filter.label()).size(12.0),
                );
                theme::hover_polish(ui, ("console-filter", filter.label()), &response, 7);
                if response.clicked() {
                    state.log_filter = filter;
                }
            }
            ui.add_space(2.0);
            ui.add(
                egui::TextEdit::singleline(&mut state.log_search)
                    .hint_text("Search logs…")
                    .desired_width(search_w),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if theme::action_button(ui, "console-clear", "Clear", true).clicked() {
                    state.console.clear();
                }
                let toggle = theme::toggle_switch(ui, "console-auto-scroll", state.auto_scroll);
                if toggle.clicked() {
                    state.auto_scroll = !state.auto_scroll;
                }
                ui.label(RichText::new("Auto-scroll").size(12.0).color(theme::TEXT));
                ui.label(
                    RichText::new(format!("{} lines", state.console.len()))
                        .size(10.5)
                        .color(theme::MUTED),
                );
            });
        });
    } else {
        // Narrow widths: filters + line counter/Clear on the first row, then
        // search + auto-scroll so the counter never crowds the search field.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for filter in LogFilter::ALL {
                let response = ui.selectable_label(
                    state.log_filter == filter,
                    RichText::new(filter.label()).size(12.0),
                );
                theme::hover_polish(ui, ("console-filter", filter.label()), &response, 7);
                if response.clicked() {
                    state.log_filter = filter;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if theme::action_button(ui, "console-clear", "Clear", true).clicked() {
                    state.console.clear();
                }
                ui.label(
                    RichText::new(format!("{} lines", state.console.len()))
                        .size(10.5)
                        .color(theme::MUTED),
                );
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let right2_w = toggle_w + 8.0 + auto_label_w;
            let search_w = (avail - right2_w - 8.0 - 4.0).max(96.0);
            ui.add(
                egui::TextEdit::singleline(&mut state.log_search)
                    .hint_text("Search logs…")
                    .desired_width(search_w),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let toggle = theme::toggle_switch(ui, "console-auto-scroll", state.auto_scroll);
                if toggle.clicked() {
                    state.auto_scroll = !state.auto_scroll;
                }
                ui.label(RichText::new("Auto-scroll").size(12.0).color(theme::TEXT));
            });
        });
    }
    ui.add_space(6.0);

    // The console fills whatever height the shell gave this panel (the
    // command bar is already reserved below it), minus the frame's padding.
    let auto_scroll = state.auto_scroll;
    let query = state.log_search.trim().to_lowercase();
    let filter = state.log_filter;
    theme::console_frame().show(ui, |ui| {
        let body_height = ui.available_height().max(120.0);
        egui::ScrollArea::vertical()
            .stick_to_bottom(auto_scroll)
            .auto_shrink([false, false])
            .max_height(body_height)
            .show(ui, |ui| {
                let mut shown = 0usize;
                for line in state.console.iter() {
                    if !filter.matches(line) {
                        continue;
                    }
                    if !query.is_empty() && !line.text.to_lowercase().contains(&query) {
                        continue;
                    }
                    shown += 1;
                    console_line(ui, line);
                }
                if shown == 0 {
                    let message = if state.console.is_empty() {
                        "Console is empty — start the server to see output."
                    } else {
                        "No log lines match this filter."
                    };
                    ui.label(RichText::new(message).size(12.0).color(theme::MUTED));
                }
            });
    });
}

/// One console row: playit gets a teal badge; server lines are coloured by
/// level (INFO default, WARN amber, ERROR red, unlevelled muted).
fn console_line(ui: &mut egui::Ui, line: &LogLine) {
    // The engine's own Join Address announcement: no level token, so it would
    // otherwise fall through to the muted `Other` branch.
    if let Some(rest) = line.text.strip_prefix("[SUPERVISOR]") {
        ui.horizontal_wrapped(|ui| {
            theme::badge(ui, "SUPERVISOR", theme::GREEN);
            ui.label(
                RichText::new(rest.trim())
                    .monospace()
                    .size(12.0)
                    .color(theme::GREEN),
            );
        });
        return;
    }
    if is_playit(&line.text) {
        let body_color = match log_level(&line.text) {
            LogLevel::Error => theme::RED,
            LogLevel::Warn => theme::AMBER,
            _ => theme::ACCENT_SOFT,
        };
        ui.horizontal_wrapped(|ui| {
            theme::badge(ui, "PLAYIT", theme::ACCENT);
            ui.label(
                RichText::new(playit_body(&line.text))
                    .monospace()
                    .size(12.0)
                    .color(body_color),
            );
        });
        return;
    }
    let color = match log_level(&line.text) {
        LogLevel::Info => theme::TEXT,
        LogLevel::Warn => theme::AMBER,
        LogLevel::Error => theme::RED,
        LogLevel::Other => theme::MUTED,
    };
    ui.label(
        RichText::new(&line.text)
            .monospace()
            .size(12.0)
            .color(color),
    );
}

/// Command bar: `›` prompt, padded input, Send button. Enter sends, Up/Down
/// recall history while focused. Engine errors surface in the alert banner.
fn command_box(ui: &mut egui::Ui, state: &mut DashboardState, action: &mut Option<Action>) {
    let mut send_clicked = false;
    theme::input_frame().show(ui, |ui| {
        let row_w = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(row_w, 30.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new("›")
                        .monospace()
                        .size(17.0)
                        .strong()
                        .color(theme::ACCENT),
                );
                let response = ui.add(
                    egui::TextEdit::singleline(&mut state.input)
                        .id(egui::Id::unique("command-input"))
                        .hint_text("Type a command and press Enter…")
                        .frame(egui::Frame::NONE)
                        .align(egui::Align2::LEFT_CENTER)
                        .desired_width((row_w - 8.0 - 14.0 - 8.0 - 64.0).max(120.0)),
                );
                let send = ui.add(
                    egui::Button::new(RichText::new("Send").strong().color(theme::BG))
                        .fill(theme::ACCENT)
                        .min_size(egui::vec2(56.0, 26.0)),
                );
                theme::hover_polish(ui, "command-send", &send, 7);
                send_clicked = send.clicked();

                // Focus flags must be read BEFORE `ui.input(...)`: both call back
                // into the context and `Context::input` takes a write lock.
                let has_focus = response.has_focus();
                let lost_focus = response.lost_focus();
                let key = ui.input(|i| {
                    if send_clicked
                        || (i.key_pressed(egui::Key::Enter) && (has_focus || lost_focus))
                    {
                        CmdKey::Enter
                    } else if has_focus && i.key_pressed(egui::Key::ArrowUp) {
                        CmdKey::Up
                    } else if has_focus && i.key_pressed(egui::Key::ArrowDown) {
                        CmdKey::Down
                    } else {
                        CmdKey::None
                    }
                });

                if let Some(cmd) = apply_command_key(state, key) {
                    *action = Some(Action::Send(EngineCmd::Raw(cmd)));
                }
                if key == CmdKey::Enter {
                    // Keep focus after Enter so consecutive commands type straight in.
                    response.request_focus();
                }
            },
        );
    });
}

/// What the command box does with this frame's key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmdKey {
    None,
    Enter,
    Up,
    Down,
}

/// Apply a command-box key to the state. Returns the command to dispatch:
/// Enter with non-empty input pushes onto [`CommandHistory`], clears the
/// field, and hands the trimmed command back (blanks are never sent).
/// Up/Down rewrite the field from history; Down past the newest clears it
/// (back at the prompt).
fn apply_command_key(state: &mut DashboardState, key: CmdKey) -> Option<String> {
    match key {
        CmdKey::None => None,
        CmdKey::Enter => {
            let cmd = state.input.trim().to_string();
            if cmd.is_empty() {
                return None;
            }
            state.history.push(cmd.clone());
            state.input.clear();
            Some(cmd)
        }
        CmdKey::Up => {
            if let Some(prev) = state.history.prev() {
                state.input = prev.to_string();
            }
            None
        }
        CmdKey::Down => {
            state.input = state.history.next().map(str::to_string).unwrap_or_default();
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Formatting helpers
// ---------------------------------------------------------------------------

/// Status-light colour for a state (ruling 10's palette).
fn state_light(state: ServerState) -> Color32 {
    match state {
        ServerState::Offline => OFFLINE,
        ServerState::Starting => STARTING,
        ServerState::Online => ONLINE,
        ServerState::Paused => PAUSED,
        ServerState::Draining => DRAINING,
    }
}

/// Dashboard uptime format: `1h 04m` / `23m` / `45s`.
///
/// `process.rs` has a private `fmt_uptime` with seconds granularity (its
/// `status_text` is out of scope for edits), so the dashboard keeps its own
/// minutes-granularity copy in the same style.
fn fmt_uptime(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

/// `Players: 0` or `Players: 2 → Alice, Bob` (names already sorted by the
/// engine's `BTreeSet`).
#[cfg(test)]
fn players_text(players: &[String]) -> String {
    if players.is_empty() {
        "Players: 0".to_string()
    } else {
        format!("Players: {} → {}", players.len(), players.join(", "))
    }
}

// ---------------------------------------------------------------------------
// Close-while-running flow (ruling 8)
// ---------------------------------------------------------------------------

/// The three-way dialog's choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseChoice {
    StopAndExit,
    LeaveRunning,
    Cancel,
}

/// Side effects the shell must apply for the close flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseCommand {
    /// Dispatch `Lifecycle(Stop)`, then wait for OFFLINE before closing.
    SendStop,
    /// Close the viewport right now.
    SendClose,
}

/// What the shell should do about the viewport close request this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseTick {
    /// Nothing to do (no request, already closing, or offline+allowed).
    Nothing,
    /// Veto the close: send `ViewportCommand::CancelClose`.
    Veto,
    /// The awaited stop finished (OFFLINE): close the viewport now.
    CloseNow,
}

/// How long Stop-and-exit waits for OFFLINE before offering an escape
/// (the engine's own graceful stop can take up to ~55 s; a queued stop
/// behind a drain can take minutes).
pub const CLOSE_STOP_TIMEOUT: Duration = Duration::from_secs(20);

/// State machine behind the close-while-running dialog.
///
/// `close_sent` is the single-close guard: once `Close` has been sent (or
/// the offline path let eframe close by itself), no later frame can send a
/// second one. Pure logic — fully unit-tested without a window.
#[derive(Debug, Default)]
pub struct CloseFlow {
    /// The 3-way dialog is open.
    pending: bool,
    /// Stop-and-exit in flight: waiting for OFFLINE.
    stopping: bool,
    /// When the stop was requested; bounds the wait (review finding).
    stop_started: Option<Instant>,
    /// `ViewportCommand::Close` was sent — never send it again.
    close_sent: bool,
}

impl CloseFlow {
    /// Decide what to do about the viewport close request. Called once per
    /// frame with the raw `close_requested()` flag and the engine state.
    pub fn on_frame(&mut self, close_requested: bool, state: ServerState) -> CloseTick {
        if self.close_sent {
            return CloseTick::Nothing; // closing already — single-close guard
        }
        if self.stopping {
            if state == ServerState::Offline {
                self.close_sent = true;
                return CloseTick::CloseNow;
            }
            // Keep vetoing any further close requests while the stop runs;
            // the dialog stays hidden (the stop *is* the chosen action).
            return if close_requested {
                CloseTick::Veto
            } else {
                CloseTick::Nothing
            };
        }
        if close_requested && state != ServerState::Offline {
            self.pending = true;
            return CloseTick::Veto;
        }
        // Offline (or no request): let eframe close normally.
        CloseTick::Nothing
    }

    /// Is the 3-way dialog due for rendering this frame?
    pub fn show_dialog(&self) -> bool {
        self.pending && !self.stopping
    }

    /// True while waiting for the engine to reach OFFLINE after
    /// Stop-and-exit (the shell shows a "stopping…" note).
    pub fn stopping(&self) -> bool {
        self.stopping
    }

    /// Has the stop waited past [`CLOSE_STOP_TIMEOUT`]? When true the shell
    /// offers "close anyway" instead of an unclosable window (review fix).
    pub fn stopping_overdue(&self, now: Instant) -> bool {
        self.stopping
            && self
                .stop_started
                .is_some_and(|start| now.duration_since(start) >= CLOSE_STOP_TIMEOUT)
    }

    /// Apply the user's dialog choice; returns the command to dispatch.
    pub fn choose(&mut self, choice: CloseChoice) -> Option<CloseCommand> {
        match choice {
            CloseChoice::StopAndExit => {
                self.pending = false;
                self.stopping = true;
                self.stop_started = Some(Instant::now());
                Some(CloseCommand::SendStop)
            }
            CloseChoice::LeaveRunning => {
                self.pending = false;
                self.close_sent = true;
                Some(CloseCommand::SendClose)
            }
            CloseChoice::Cancel => {
                self.pending = false;
                None
            }
        }
    }

    /// Overdue escape: give up waiting for OFFLINE and close now. Only valid
    /// while stopping; guarded by `close_sent` afterwards.
    pub fn close_anyway(&mut self) -> Option<CloseCommand> {
        if !self.stopping {
            return None;
        }
        self.stopping = false;
        self.pending = false;
        self.stop_started = None;
        self.close_sent = true;
        Some(CloseCommand::SendClose)
    }

    /// Dismiss the overdue dialog and keep waiting (timer restarts).
    pub fn keep_waiting(&mut self) {
        if self.stopping {
            self.stop_started = Some(Instant::now());
        }
    }

    /// The Stop dispatch failed (worker gone): drop the wait and re-open the
    /// 3-way dialog so the user can retry / leave running / cancel.
    pub fn abandon_stop(&mut self) {
        self.stopping = false;
        self.stop_started = None;
        self.pending = true;
        self.close_sent = false;
    }
}

/// Render the three-way close-while-running dialog; returns the choice the
/// user made (backdrop click / Esc count as [`CloseChoice::Cancel`]).
pub fn close_dialog(ctx: &egui::Context) -> Option<CloseChoice> {
    let mut choice = None;
    let response = if theme::modal_backdrop(ctx) {
        Some(
            egui::Modal::new(egui::Id::unique("close-while-running"))
                .backdrop_color(egui::Color32::TRANSPARENT)
                .frame(theme::modal_frame())
                .show(ctx, |ui| {
                    ui.set_min_width(390.0);
                    theme::modal_title(ui, "Server is still running");
                    ui.add_space(8.0);
                    theme::modal_body(
                        ui,
                        "The supervised server hasn't stopped yet. What should happen?",
                    );
                    theme::modal_actions(ui, |ui| {
                        let stop_exit = theme::modal_button(
                            ui,
                            "close-stop-exit",
                            "Stop server and exit",
                            theme::ModalButtonKind::Danger,
                            true,
                        );
                        if stop_exit.clicked() {
                            choice = Some(CloseChoice::StopAndExit);
                        }
                        let leave = theme::modal_button(
                            ui,
                            "close-leave-running",
                            "Leave running",
                            theme::ModalButtonKind::Secondary,
                            true,
                        );
                        if leave.clicked() {
                            choice = Some(CloseChoice::LeaveRunning);
                        }
                        let cancel = theme::modal_button(
                            ui,
                            "close-cancel",
                            "Cancel",
                            theme::ModalButtonKind::Ghost,
                            true,
                        );
                        if cancel.clicked() {
                            choice = Some(CloseChoice::Cancel);
                        }
                    });
                }),
        )
    } else {
        None
    };
    if choice.is_none() && response.as_ref().is_some_and(|r| r.should_close()) {
        choice = Some(CloseChoice::Cancel);
    }
    choice
}

/// The user's answer to the overdue "still stopping" dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoppingChoice {
    /// Give up waiting for OFFLINE and close now.
    CloseAnyway,
    /// Keep waiting; the timeout restarts.
    KeepWaiting,
}

/// Overdue escape dialog for Stop-and-exit (review finding: the window must
/// never become unclosable). Backdrop click / Esc count as `KeepWaiting`.
pub fn stopping_dialog(ctx: &egui::Context) -> Option<StoppingChoice> {
    let mut choice = None;
    let response = if theme::modal_backdrop(ctx) {
        Some(
            egui::Modal::new(egui::Id::unique("close-still-stopping"))
                .backdrop_color(egui::Color32::TRANSPARENT)
                .frame(theme::modal_frame())
                .show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    theme::modal_title(ui, "Still stopping…");
                    ui.add_space(8.0);
                    theme::modal_body(
                        ui,
                        "The server hasn't reached OFFLINE yet. You can keep waiting, or close anyway.",
                    );
                    theme::modal_actions(ui, |ui| {
                        let close_anyway = theme::modal_button(
                            ui,
                            "stopping-close-anyway",
                            "Close anyway",
                            theme::ModalButtonKind::Danger,
                            true,
                        );
                        if close_anyway.clicked() {
                            choice = Some(StoppingChoice::CloseAnyway);
                        }
                        let keep_waiting = theme::modal_button(
                            ui,
                            "stopping-keep-waiting",
                            "Keep waiting",
                            theme::ModalButtonKind::Secondary,
                            true,
                        );
                        if keep_waiting.clicked() {
                            choice = Some(StoppingChoice::KeepWaiting);
                        }
                    });
                }),
        )
    } else {
        None
    };
    if choice.is_none() && response.as_ref().is_some_and(|r| r.should_close()) {
        choice = Some(StoppingChoice::KeepWaiting);
    }
    choice
}

// ---------------------------------------------------------------------------
// Tests — everything above is window-free by construction
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, from_stderr: bool) -> LogLine {
        LogLine {
            from_stderr,
            text: text.to_string(),
        }
    }

    fn name(s: &str) -> String {
        s.to_string()
    }

    // -- Defaults (brief's DashboardState interface) -----------------------

    #[test]
    fn default_state_is_a_2000_cap_console_with_autoscroll_and_no_confirm() {
        let mut state = DashboardState::default();
        assert!(state.auto_scroll, "auto-scroll defaults to ON");
        assert!(state.pending_confirm.is_none());
        assert!(state.input.is_empty());
        // Cap check: push past CONSOLE_CAP — the oldest must drop.
        for i in 0..(CONSOLE_CAP + 50) {
            state.console.push(line(&format!("#{i}"), false));
        }
        assert_eq!(state.console.len(), CONSOLE_CAP, "console cap = 2000");
        assert_eq!(
            state.console.iter().next().map(|l| l.text.as_str()),
            Some("#50"),
            "oldest lines dropped first"
        );
    }

    // -- Join Address (smart Playit display) ------------------------------

    /// A dashboard whose Playit agent resolves (PLAYIT on + the shared
    /// binary) but has not published an endpoint yet.
    fn pending_playit() -> DashboardState {
        let mut state = DashboardState::default();
        state.playit.configured = true;
        state
    }

    #[test]
    fn the_join_address_prefers_saved_then_resolved_then_lan() {
        let mut state = DashboardState::default();
        assert_eq!(join_address(&state), "localhost:25565", "LAN last resort");

        state
            .playit
            .observe("[playit] Tunnel running on alpha.joinmc.link:25565");
        assert_eq!(
            join_address(&state),
            "alpha.joinmc.link:25565",
            "a resolved endpoint shows even while OFFLINE"
        );

        state.playit_domain = Some("mine.joinmc.link".into());
        assert_eq!(
            join_address(&state),
            "mine.joinmc.link",
            "the saved domain wins"
        );
    }

    #[test]
    fn a_pending_tunnel_previews_itself_instead_of_the_lan_endpoint() {
        let mut state = pending_playit();
        assert!(playit_pending(&state), "agent ready, nothing captured yet");
        assert_eq!(join_address(&state), "localhost:25565", "the LAN line");

        // Captured during a run → the real address, no longer pending.
        state
            .playit
            .observe("[playit] Tunnel running on alpha.joinmc.link:25565");
        assert!(!playit_pending(&state));
        assert_eq!(join_address(&state), "alpha.joinmc.link:25565");

        // Saved by hand → also not pending.
        let mut saved = pending_playit();
        saved.playit_domain = Some("mine.joinmc.link".into());
        assert!(!playit_pending(&saved));
        assert_eq!(join_address(&saved), "mine.joinmc.link");

        // Playit off (agent does not resolve) → nothing to preview.
        assert!(!playit_pending(&DashboardState::default()));
    }

    #[test]
    fn a_connected_tunnel_prompts_for_the_pasted_address() {
        let mut state = pending_playit();
        assert_eq!(pending_copy(&state).0, "Playit tunnel (starts on boot)");

        state
            .playit
            .observe("[playit] playit connected; tunnels loaded tunnel_count=1");
        assert!(playit_pending(&state), "still pending: no address known");
        assert_eq!(
            pending_copy(&state).0,
            "Set tunnel domain (click ✎)",
            "connected but unnamed: prompt for the playit.gg domain"
        );
        assert_eq!(
            join_address(&state),
            "localhost:25565",
            "the LAN line stays available for local play"
        );
    }

    // -- Status strip helpers (ruling 10) ----------------------------------

    #[test]
    fn uptime_formats_like_the_brief() {
        assert_eq!(fmt_uptime(0), "0s");
        assert_eq!(fmt_uptime(45), "45s");
        assert_eq!(fmt_uptime(60), "1m");
        assert_eq!(fmt_uptime(65), "1m");
        assert_eq!(fmt_uptime(3661), "1h 01m");
        assert_eq!(fmt_uptime(3840), "1h 04m", "the brief's example format");
        assert_eq!(fmt_uptime(3_600_000), "1000h 00m");
    }

    #[test]
    fn state_lights_follow_the_ruling_palette() {
        assert_eq!(state_light(ServerState::Offline), OFFLINE);
        assert_eq!(state_light(ServerState::Starting), STARTING);
        assert_eq!(state_light(ServerState::Online), ONLINE);
        assert_eq!(state_light(ServerState::Paused), PAUSED);
        assert_eq!(state_light(ServerState::Draining), DRAINING);
        // Distinct hues — a stuck amber and a healthy green must not match.
        let lights = [OFFLINE, STARTING, ONLINE, PAUSED, DRAINING];
        for (i, a) in lights.iter().enumerate() {
            for b in lights.iter().skip(i + 1) {
                assert_ne!(a, b, "state lights must be pairwise distinct");
            }
        }
    }

    #[test]
    fn players_line_counts_then_lists_names() {
        assert_eq!(players_text(&[]), "Players: 0");
        assert_eq!(
            players_text(&[name("Steve"), name("Alex")]),
            "Players: 2 → Steve, Alex"
        );
    }

    // -- Control bar: enable matrix ONLY from controls_for (ruling 3) ------

    #[test]
    fn control_bar_enable_flags_are_exactly_controls_for() {
        for state in [
            ServerState::Offline,
            ServerState::Starting,
            ServerState::Online,
            ServerState::Paused,
            ServerState::Draining,
        ] {
            let c = controls_for(state);
            let table = controls_table(state);
            let expected = [c.start, c.stop, c.restart, c.pause, c.resume, c.drain];
            let labels = [
                "Start",
                "Stop",
                "Restart",
                "Pause",
                "Resume",
                "Drain-restart",
            ];
            for (i, (label, enabled, _)) in table.iter().enumerate() {
                assert_eq!(*label, labels[i], "button order");
                assert_eq!(
                    *enabled,
                    expected[i],
                    "controls_for({state:?}).{} enable for {label}",
                    ["start", "stop", "restart", "pause", "resume", "drain"][i]
                );
            }
        }
    }

    #[test]
    fn only_stop_restart_and_drain_ask_for_confirmation() {
        // Across every state, the confirm set is exactly Stop/Restart/
        // DrainRestart; Start/Pause/Resume dispatch immediately (ruling 2).
        let mut confirms = Vec::new();
        for state in [
            ServerState::Offline,
            ServerState::Starting,
            ServerState::Online,
            ServerState::Paused,
            ServerState::Draining,
        ] {
            for (_, _, click) in controls_table(state) {
                if let ControlClick::Confirm(kind) = click {
                    confirms.push(kind);
                }
            }
        }
        confirms.sort_by_key(|k| match k {
            ConfirmKind::Stop => 0,
            ConfirmKind::Restart => 1,
            ConfirmKind::DrainRestart => 2,
        });
        confirms.dedup();
        assert_eq!(
            confirms,
            vec![
                ConfirmKind::Stop,
                ConfirmKind::Restart,
                ConfirmKind::DrainRestart
            ]
        );
        assert_eq!(ConfirmKind::Stop.lifecycle(), Lifecycle::Stop);
        assert_eq!(ConfirmKind::Restart.lifecycle(), Lifecycle::Restart);
        assert_eq!(
            ConfirmKind::DrainRestart.lifecycle(),
            Lifecycle::DrainRestart
        );
    }

    // -- Console drain (brief Step 3 / ruling 4) ---------------------------

    #[test]
    fn console_drain_pulls_every_pending_line_into_the_buffer() {
        let (tx, mut rx) = broadcast::channel::<LogLine>(64);
        for i in 0..5 {
            tx.send(line(&format!("#{i}"), i % 2 == 1))
                .expect("receiver alive");
        }
        let mut buf = LogBuffer::new(CONSOLE_CAP);
        drain_logs(&mut buf, &mut rx);
        assert_eq!(buf.len(), 5, "all pending lines drained");
        let texts: Vec<&str> = buf.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["#0", "#1", "#2", "#3", "#4"], "insertion order");
        // Idempotent: a second drain finds nothing.
        drain_logs(&mut buf, &mut rx);
        assert_eq!(buf.len(), 5);

        // Closed channel: drain stops, never panics.
        drop(tx);
        drain_logs(&mut buf, &mut rx);
        assert_eq!(buf.len(), 5);
    }

    #[test]
    fn console_drain_skips_lagged_lines_and_keeps_the_tail() {
        // Capacity 4, 10 sends without a receive → the first try_recv
        // reports Lagged; the drain must skip it and keep going (ruling 4).
        let (tx, mut rx) = broadcast::channel::<LogLine>(4);
        for i in 0..10 {
            tx.send(line(&format!("#{i}"), false))
                .expect("receiver alive");
        }
        let mut buf = LogBuffer::new(CONSOLE_CAP);
        drain_logs(&mut buf, &mut rx);
        assert_eq!(buf.len(), 4, "Lagged must not stop the drain");
        let texts: Vec<&str> = buf.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts.first().copied(), Some("#6"), "oldest survivor");
        assert_eq!(texts.last().copied(), Some("#9"), "newest line kept");
    }

    // -- Command box (brief Step 4 / ruling 5) -----------------------------

    #[test]
    fn enter_sends_the_trimmed_command_and_resets_the_field() {
        let mut state = DashboardState {
            input: "  say hi  ".to_string(),
            ..DashboardState::default()
        };
        let cmd = apply_command_key(&mut state, CmdKey::Enter);
        assert_eq!(cmd.as_deref(), Some("say hi"), "trimmed, non-empty");
        assert!(state.input.is_empty(), "field cleared after send");
        // Recorded in history → recallable next.
        assert_eq!(state.history.prev(), Some("say hi"));
    }

    #[test]
    fn enter_never_sends_blank_input() {
        let mut state = DashboardState {
            input: "   ".to_string(),
            ..DashboardState::default()
        };
        assert_eq!(apply_command_key(&mut state, CmdKey::Enter), None);
        assert_eq!(state.input, "   ", "blank input left alone");
        assert_eq!(state.history.prev(), None, "nothing pushed");
    }

    #[test]
    fn up_and_down_walk_history_into_the_field() {
        let mut state = DashboardState::default();
        state.history.push("say hi".to_string());
        state.history.push("list".to_string());

        apply_command_key(&mut state, CmdKey::Up);
        assert_eq!(state.input, "list", "Up recalls the newest first");
        apply_command_key(&mut state, CmdKey::Up);
        assert_eq!(state.input, "say hi");
        apply_command_key(&mut state, CmdKey::Up);
        assert_eq!(state.input, "say hi", "stays at the oldest");
        apply_command_key(&mut state, CmdKey::Down);
        assert_eq!(state.input, "list");
        apply_command_key(&mut state, CmdKey::Down);
        assert_eq!(state.input, "", "past the newest → back to the prompt");
        apply_command_key(&mut state, CmdKey::Down);
        assert_eq!(state.input, "", "still at the prompt");
        assert_eq!(apply_command_key(&mut state, CmdKey::None), None);
    }

    // -- Close-while-running (ruling 8) ------------------------------------

    #[test]
    fn offline_close_is_allowed_without_a_dialog() {
        let mut flow = CloseFlow::default();
        assert_eq!(
            flow.on_frame(true, ServerState::Offline),
            CloseTick::Nothing,
            "offline → eframe closes normally"
        );
        assert!(!flow.show_dialog());
    }

    #[test]
    fn running_close_is_vetoed_and_opens_the_dialog() {
        for state in [
            ServerState::Starting,
            ServerState::Online,
            ServerState::Paused,
            ServerState::Draining,
        ] {
            let mut flow = CloseFlow::default();
            assert_eq!(flow.on_frame(true, state), CloseTick::Veto, "{state:?}");
            assert!(flow.show_dialog(), "{state:?} → dialog up");
        }
        // No request → nothing happens.
        let mut flow = CloseFlow::default();
        assert_eq!(
            flow.on_frame(false, ServerState::Online),
            CloseTick::Nothing
        );
        assert!(!flow.show_dialog());
    }

    #[test]
    fn cancel_dismisses_and_the_next_request_vetoes_again() {
        let mut flow = CloseFlow::default();
        assert_eq!(flow.on_frame(true, ServerState::Online), CloseTick::Veto);
        assert_eq!(flow.choose(CloseChoice::Cancel), None);
        assert!(!flow.show_dialog(), "dialog dismissed");
        assert_eq!(
            flow.on_frame(false, ServerState::Online),
            CloseTick::Nothing
        );
        // Clicking X again re-opens it.
        assert_eq!(flow.on_frame(true, ServerState::Online), CloseTick::Veto);
        assert!(flow.show_dialog());
    }

    #[test]
    fn stop_and_exit_waits_for_offline_then_closes_exactly_once() {
        let mut flow = CloseFlow::default();
        flow.on_frame(true, ServerState::Online);
        assert_eq!(
            flow.choose(CloseChoice::StopAndExit),
            Some(CloseCommand::SendStop)
        );
        assert!(!flow.show_dialog(), "dialog hides while the stop runs");
        assert!(flow.stopping());

        // Still running → wait (and veto any extra X clicks).
        assert_eq!(
            flow.on_frame(false, ServerState::Online),
            CloseTick::Nothing
        );
        assert_eq!(flow.on_frame(true, ServerState::Online), CloseTick::Veto);
        assert!(!flow.show_dialog(), "no second dialog mid-stop");

        // OFFLINE → close once…
        assert_eq!(
            flow.on_frame(false, ServerState::Offline),
            CloseTick::CloseNow
        );
        // …and never again, even if another close request slips through.
        assert_eq!(
            flow.on_frame(true, ServerState::Offline),
            CloseTick::Nothing
        );
        assert_eq!(flow.on_frame(true, ServerState::Online), CloseTick::Nothing);
    }

    #[test]
    fn leave_running_closes_immediately_and_only_once() {
        let mut flow = CloseFlow::default();
        flow.on_frame(true, ServerState::Online);
        assert_eq!(
            flow.choose(CloseChoice::LeaveRunning),
            Some(CloseCommand::SendClose)
        );
        assert_eq!(flow.on_frame(true, ServerState::Online), CloseTick::Nothing);
        assert_eq!(
            flow.on_frame(true, ServerState::Offline),
            CloseTick::Nothing,
            "single-close guard: never send Close twice"
        );
        assert!(!flow.show_dialog());
    }

    #[test]
    fn stop_and_exit_on_an_already_offline_engine_still_closes() {
        // The server died between dialog show and the Stop click: the stop
        // command will error, but the flow must still reach CloseNow.
        let mut flow = CloseFlow::default();
        flow.on_frame(true, ServerState::Online);
        flow.choose(CloseChoice::StopAndExit);
        assert_eq!(
            flow.on_frame(false, ServerState::Offline),
            CloseTick::CloseNow,
            "already offline → close immediately"
        );
    }

    // -- Overview / Console split + per-server console history -------------

    #[test]
    fn overview_and_console_are_separate_tabs() {
        assert_eq!(
            Tab::default(),
            Tab::Overview,
            "hero card is the landing tab"
        );
        assert_eq!(Tab::ALL.len(), 10);
        assert!(Tab::ALL.contains(&Tab::Console), "a dedicated console tab");
        for (i, a) in Tab::ALL.iter().enumerate() {
            for b in Tab::ALL.iter().skip(i + 1) {
                assert_ne!(a.label(), b.label(), "tab labels must be distinct");
            }
        }
        assert_eq!(
            Tab::GROUPS
                .iter()
                .map(|(header, _)| *header)
                .collect::<Vec<_>>(),
            ["OPERATE", "CONFIGURE", "SYSTEM"],
            "grouped sidebar sections"
        );
        let grouped: Vec<Tab> = Tab::GROUPS
            .iter()
            .flat_map(|(_, tabs)| tabs.iter().copied())
            .collect();
        assert_eq!(grouped.len(), Tab::ALL.len(), "every tab has a group slot");
        for tab in Tab::ALL {
            assert!(grouped.contains(&tab), "{tab:?} missing from GROUPS");
        }
    }

    #[test]
    fn console_logs_survive_hub_navigation_per_server() {
        let mut state = DashboardState::default();
        // Lines drained before the first attach belong to the first server.
        state.console.push(line("alpha one", false));
        state.switch_console("alpha");
        assert_eq!(
            state.console.len(),
            1,
            "the pre-attach scratch buffer becomes alpha's history"
        );
        state.console.push(line("alpha two", false));

        // ← Home & Projects → open beta: beta starts with its own buffer.
        state.switch_console("beta");
        assert_eq!(state.console.len(), 0, "beta starts clean");
        state.console.push(line("beta one", false));

        // Re-attaching the same server must not reset its buffer.
        state.switch_console("beta");
        assert_eq!(state.console.len(), 1, "same slug is a no-op");

        // Back to alpha: both of its lines are still there.
        state.switch_console("alpha");
        let texts: Vec<&str> = state.console.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["alpha one", "alpha two"], "alpha history restored");

        // And beta's history survived the swap too.
        state.switch_console("beta");
        let texts: Vec<&str> = state.console.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["beta one"], "beta history restored");
    }

    // -- Headless render smoke (no window, no live server) -----------------

    #[test]
    fn overview_and_console_tabs_render_headless() {
        // Real render pass through egui's test harness: hero card, action
        // bar, info cards on Overview; top bar, console, command box and the
        // confirm modal on Console — no eframe window, no server process.
        let ctx = egui::Context::default();
        let mut state = DashboardState {
            pending_confirm: Some(ConfirmKind::Stop), // exercise the modal
            input: "list".to_string(),
            server_name: "Creative".to_string(),
            server_dir: "C:/servers/creative".to_string(),
            ..DashboardState::default()
        };
        state.console.push(line("hello console", false));
        state.console.push(line("boom", true));
        let tel = Telemetry::default();

        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut action = None;
            overview_tab(
                ui,
                &mut state,
                Some("state refreshed"),
                ServerState::Offline,
                &tel,
                &mut action,
                false,
            );
            assert!(action.is_none(), "no clicks → no action");
        });
        output.drop_without_applying_deltas();

        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut action = None;
            console_tab(ui, &mut state, ServerState::Offline, &mut action, false);
            assert!(action.is_none(), "no clicks → no action");
            // Close dialog renders too (no click → no choice).
            assert_eq!(close_dialog(ui.ctx()), None);
        });
        output.drop_without_applying_deltas();

        // Modal dismissed by the render pass? pending_confirm is only
        // cleared by a decision — still pending here.
        assert_eq!(state.pending_confirm, Some(ConfirmKind::Stop));
        assert_eq!(state.console.len(), 2, "console untouched by rendering");
    }

    #[test]
    fn close_dialog_uses_glass_card_and_horizontal_actions() {
        fn walk_text(shape: &egui::Shape, out: &mut Vec<(egui::Rect, String)>) {
            match shape {
                egui::Shape::Text(t) => out.push((
                    egui::Rect::from_min_size(t.pos, t.galley.size()),
                    t.galley.text().to_string(),
                )),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk_text(s, out)),
                _ => {}
            }
        }
        fn walk_rect(shape: &egui::Shape, out: &mut Vec<(egui::Rect, u8, egui::Color32)>) {
            match shape {
                egui::Shape::Rect(r) => {
                    out.push((r.rect, r.corner_radius.nw, r.fill));
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk_rect(s, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        for (width, height) in [(1200.0f32, 800.0f32), (640.0, 520.0)] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
            let mut last: Option<egui::FullOutput> = None;
            for frame in 0..10 {
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(frame as f64 * 0.1),
                        ..Default::default()
                    },
                    |ui| {
                        assert_eq!(close_dialog(ui.ctx()), None);
                    },
                );
                if let Some(previous) = last.take() {
                    previous.drop_without_applying_deltas();
                }
                last = Some(output);
            }
            let output = last.expect("dialog rendered");
            let mut texts = Vec::new();
            let mut rects = Vec::new();
            for clipped in &output.shapes {
                walk_text(&clipped.shape, &mut texts);
                walk_rect(&clipped.shape, &mut rects);
            }
            output.drop_without_applying_deltas();

            let find_text = |label: &str| -> egui::Rect {
                texts
                    .iter()
                    .find(|(_, t)| t == label)
                    .map(|(r, _)| *r)
                    .unwrap_or_else(|| panic!("{label:?} missing at {width}px"))
            };
            let smallest_rect = |at: egui::Pos2| -> egui::Rect {
                rects
                    .iter()
                    .filter(|(r, _, _)| r.contains(at))
                    .min_by(|a, b| a.0.area().partial_cmp(&b.0.area()).unwrap())
                    .map(|(r, _, _)| *r)
                    .expect("button background painted")
            };
            let card = rects
                .iter()
                .find(|(r, rad, fill)| {
                    *rad == 14
                        && *fill == egui::Color32::from_rgba_unmultiplied(22, 26, 34, 240)
                        && r.width() >= 380.0
                })
                .map(|(r, _, _)| *r)
                .unwrap_or_else(|| {
                    let candidates: Vec<_> = rects
                        .iter()
                        .filter(|(r, rad, _)| *rad >= 10 && r.width() >= 300.0)
                        .collect();
                    panic!("glass modal card painted at {width}px: {candidates:?}")
                });
            let title = find_text("Server is still running");
            let body = texts
                .iter()
                .find(|(_, t)| t.contains("hasn't stopped yet"))
                .map(|(r, _)| *r)
                .unwrap_or_else(|| panic!("modal body painted at {width}px"));
            assert!(
                card.contains_rect(title) && card.contains_rect(body),
                "title and body sit inside the glass card at {width}px"
            );
            assert!(
                (title.min.x - card.min.x - 22.0).abs() <= 1.5,
                "generous card padding at {width}px"
            );
            let stop = smallest_rect(find_text("Stop server and exit").center());
            let leave = smallest_rect(find_text("Leave running").center());
            let cancel = smallest_rect(find_text("Cancel").center());
            let buttons = [cancel, leave, stop];
            for (i, a) in buttons.iter().enumerate() {
                assert!(
                    (a.height() - buttons[0].height()).abs() <= 1.0,
                    "modal buttons share one height at {width}px"
                );
                assert!(
                    (a.center().y - stop.center().y).abs() <= 1.0,
                    "modal buttons sit on one horizontal row at {width}px"
                );
                assert!(
                    card.contains_rect(*a),
                    "button {a:?} stays inside the glass card at {width}px"
                );
                for b in buttons.iter().skip(i + 1) {
                    assert!(
                        a.max.x <= b.min.x - 4.0 || b.max.x <= a.min.x - 4.0,
                        "buttons do not overlap at {width}px: {a:?} vs {b:?}"
                    );
                }
            }
            assert!(
                cancel.max.x < leave.min.x && leave.max.x < stop.min.x,
                "Cancel / Leave running / Stop server and exit run left to right \
                 at {width}px"
            );
            assert!(
                (card.max.x - 22.0 - stop.max.x).abs() <= 1.5,
                "action row is right-aligned in the card at {width}px"
            );
            let fill_of = |rect: egui::Rect| -> egui::Color32 {
                rects
                    .iter()
                    .find(|(r, rad, _)| *rad == 9 && *r == rect)
                    .map(|(_, _, fill)| *fill)
                    .expect("modal button fill painted")
            };
            assert_eq!(
                fill_of(stop),
                egui::Color32::from_rgb(139, 38, 38),
                "destructive action uses the danger accent"
            );
            assert_eq!(
                fill_of(leave),
                theme::SURFACE,
                "Leave running uses the neutral secondary fill"
            );
            let cancel_fill = fill_of(cancel);
            assert!(
                cancel_fill.a() <= 20,
                "Cancel stays a subtle ghost button: {cancel_fill:?}"
            );
        }
    }

    // -- Overdue escape + retry (review fix) --------------------------------

    #[test]
    fn stop_and_exit_offers_an_escape_after_the_timeout() {
        let mut flow = CloseFlow::default();
        flow.on_frame(true, ServerState::Online);
        flow.choose(CloseChoice::StopAndExit);
        let started = Instant::now();
        assert!(!flow.stopping_overdue(started + Duration::from_secs(19)));
        assert!(
            flow.stopping_overdue(started + CLOSE_STOP_TIMEOUT),
            "20 s without OFFLINE → offer the escape"
        );
        // Closing anyway wins over the pending stop, exactly once.
        assert_eq!(flow.close_anyway(), Some(CloseCommand::SendClose));
        assert!(!flow.stopping());
        assert_eq!(flow.on_frame(true, ServerState::Online), CloseTick::Nothing);
        assert_eq!(flow.close_anyway(), None, "escape is single-shot");
    }

    #[test]
    fn keep_waiting_restarts_the_timeout() {
        let mut flow = CloseFlow::default();
        flow.on_frame(true, ServerState::Online);
        flow.choose(CloseChoice::StopAndExit);
        let started = Instant::now();
        assert!(flow.stopping_overdue(started + CLOSE_STOP_TIMEOUT));
        flow.keep_waiting();
        assert!(!flow.stopping_overdue(Instant::now()), "timer restarted");
        assert!(flow.stopping(), "still waiting for OFFLINE");
    }

    #[test]
    fn abandoned_stop_reopens_the_dialog_for_a_retry() {
        let mut flow = CloseFlow::default();
        flow.on_frame(true, ServerState::Online);
        flow.choose(CloseChoice::StopAndExit);
        flow.abandon_stop(); // the Stop dispatch failed
        assert!(!flow.stopping());
        assert!(flow.show_dialog(), "3-way dialog is back");
        // A retry is possible, and the single-close guard was reset.
        assert_eq!(
            flow.choose(CloseChoice::StopAndExit),
            Some(CloseCommand::SendStop)
        );
        assert_eq!(
            flow.on_frame(false, ServerState::Offline),
            CloseTick::CloseNow
        );
    }

    // -- Command box keyboard wiring (review fix) ---------------------------

    /// One headless frame of the real console tab with the command box
    /// focused.
    fn command_frame(
        ctx: &egui::Context,
        state: &mut DashboardState,
        key: egui::Key,
    ) -> Option<Action> {
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("command-input")));
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        };
        let input = egui::RawInput {
            events: vec![event],
            ..egui::RawInput::default()
        };
        let mut action = None;
        let output = ctx.run_ui(input, |ui| {
            console_tab(ui, state, ServerState::Offline, &mut action, false);
        });
        output.drop_without_applying_deltas();
        action
    }

    #[test]
    fn enter_sends_the_typed_command_and_up_recalls_history() {
        let ctx = egui::Context::default();
        let mut state = DashboardState {
            input: "say hi".to_string(),
            ..DashboardState::default()
        };

        // Frame 1: Enter with focus → send + push history + clear input.
        let action = command_frame(&ctx, &mut state, egui::Key::Enter);
        assert_eq!(
            action,
            Some(Action::Send(EngineCmd::Raw("say hi".to_string())))
        );
        assert!(state.input.is_empty(), "input cleared after send");

        // Frame 2: Up with focus → recall the sent command.
        let action = command_frame(&ctx, &mut state, egui::Key::ArrowUp);
        assert!(action.is_none(), "recall never dispatches");
        assert_eq!(state.input, "say hi");
    }

    /// Section headers share the sidebar progress curve: words compress and
    /// fade into the divider line on collapse, and reverse on expand.
    #[test]
    fn section_headers_morph_between_words_and_divider_with_sidebar_progress() {
        #[derive(Debug, Default)]
        struct HeaderPaint {
            text: Option<(f32, egui::Color32)>,
            line: Option<(f32, egui::Color32)>,
        }
        fn render(ctx: &egui::Context, progress: f32) -> HeaderPaint {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 120.0));
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        section_header(ui, "CONFIGURE", progress);
                    });
                },
            );
            fn walk(shape: &egui::Shape, out: &mut HeaderPaint) {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == "CONFIGURE" => {
                        let color = t.override_text_color.unwrap_or(t.fallback_color);
                        out.text = Some((t.galley.size().y, color));
                    }
                    egui::Shape::LineSegment { points, stroke }
                        if (points[0].y - points[1].y).abs() < 0.01
                            && (points[0].x - points[1].x).abs() > 0.5 =>
                    {
                        out.line = Some(((points[0].x - points[1].x).abs(), stroke.color));
                    }
                    egui::Shape::Vec(shapes) => {
                        for shape in shapes {
                            walk(shape, out);
                        }
                    }
                    _ => {}
                }
            }
            let mut out = HeaderPaint::default();
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut out);
            }
            output.drop_without_applying_deltas();
            out
        }

        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);

        let collapsed = render(&ctx, 0.0);
        assert!(
            collapsed.text.is_none(),
            "collapsed header shows only the line"
        );
        let (collapsed_line_w, collapsed_line_c) = collapsed.line.expect("divider painted");
        assert_eq!(
            collapsed_line_c.a(),
            255,
            "divider fully opaque when collapsed"
        );

        let mid = render(&ctx, 0.5);
        let (mid_text_h, mid_text_c) = mid.text.expect("words mid-transition");
        let (mid_line_w, mid_line_c) = mid.line.expect("divider mid-transition");
        assert!(
            (119..=137).contains(&mid_text_c.a()),
            "header text fades with progress (alpha {})",
            mid_text_c.a()
        );
        assert!(
            (119..=137).contains(&mid_line_c.a()),
            "divider fades in with the inverse progress (alpha {})",
            mid_line_c.a()
        );
        assert!(
            mid_line_w < collapsed_line_w - 0.5,
            "divider retracts as words return ({mid_line_w} vs {collapsed_line_w})"
        );

        let expanded = render(&ctx, 1.0);
        let (expanded_text_h, expanded_text_c) = expanded.text.expect("header label painted");
        assert_eq!(expanded_text_c.a(), 255, "expanded header fully opaque");
        assert!(expanded.line.is_none(), "expanded header hides the divider");
        assert!(
            mid_text_h < expanded_text_h - 0.1,
            "header text compresses while collapsing ({mid_text_h} vs {expanded_text_h})"
        );
    }

    fn output_texts(output: &egui::FullOutput) -> Vec<(egui::Pos2, String)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, String)>) {
            match shape {
                egui::Shape::Text(t) => out.push((t.pos, t.galley.text().to_string())),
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

    #[test]
    fn overview_and_console_layouts_adapt_at_every_width() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let tel = Telemetry::default();
        for width in [560.0f32, 1100.0, 1600.0] {
            let mut state = DashboardState {
                server_name: "Creative".into(),
                server_dir: "C:/servers/creative".into(),
                engine_state: ServerState::Online,
                ..DashboardState::default()
            };
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 860.0));
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let mut action = None;
                    overview_tab(
                        ui,
                        &mut state,
                        None,
                        ServerState::Online,
                        &tel,
                        &mut action,
                        false,
                    );
                    assert!(action.is_none());
                },
            );
            let texts = output_texts(&output);
            for needle in [
                "PID",
                "UPTIME",
                "PLAYERS",
                "CPU",
                "RAM",
                "PLAYIT",
                "Software & Runtime",
                "Network & Quick Actions",
                "Open Server Folder",
                "Open Console →",
                "JOIN ADDRESS",
            ] {
                assert!(
                    texts.iter().any(|(_, t)| t == needle),
                    "Overview keeps {needle:?} at {width}px"
                );
            }
            for needle in ["Restart", "Drain-restart", "Pause", "Stop"] {
                assert!(
                    texts.iter().any(|(_, t)| t == needle),
                    "Online Overview keeps {needle:?} at {width}px"
                );
            }
            assert!(
                !texts.iter().any(|(_, t)| t == "Start"),
                "Online Overview hides Start at {width}px"
            );
            let right_edge = output
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) => Some(t.visual_bounding_rect().max.x),
                    egui::Shape::Rect(r) => Some(r.rect.max.x),
                    _ => None,
                })
                .fold(0.0f32, f32::max);
            assert!(
                right_edge <= width + 0.5,
                "Overview never paints past the right edge at {width}px (got {right_edge})"
            );
            let _ = state;
            output.drop_without_applying_deltas();

            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let mut action = None;
                    console_tab(ui, &mut state, ServerState::Online, &mut action, false);
                    assert!(action.is_none());
                },
            );
            let texts = output_texts(&output);
            for needle in [
                "Creative",
                "ONLINE",
                "SERVER CONTROLS",
                "Restart",
                "Drain-restart",
                "Pause",
                "Stop",
            ] {
                assert!(
                    texts.iter().any(|(_, t)| t == needle),
                    "Console keeps {needle:?} at {width}px"
                );
            }
            assert!(
                !texts.iter().any(|(_, t)| t == "Start"),
                "Console hides Start while online at {width}px"
            );
            let name_x = texts
                .iter()
                .find(|(_, t)| t == "Creative")
                .map(|(p, _)| p.x)
                .unwrap();
            let status_x = texts
                .iter()
                .find(|(_, t)| t == "ONLINE")
                .map(|(p, _)| p.x)
                .unwrap();
            assert!(
                status_x > name_x,
                "status pill sits on the right of the Console header at {width}px"
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn overview_power_buttons_share_one_row_and_size() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let tel = Telemetry::default();
        for width in [560.0f32, 1100.0, 1600.0] {
            let mut state = DashboardState {
                server_name: "Creative".into(),
                server_dir: "C:/servers/creative".into(),
                engine_state: ServerState::Online,
                ..DashboardState::default()
            };
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 860.0));
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let mut action = None;
                    overview_tab(
                        ui,
                        &mut state,
                        None,
                        ServerState::Online,
                        &tel,
                        &mut action,
                        false,
                    );
                },
            );
            let mut buttons: Vec<egui::Rect> = Vec::new();
            fn walk(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
                match shape {
                    egui::Shape::Rect(r)
                        if r.corner_radius.nw == 8
                            && (r.rect.height() - 38.0).abs() < 0.6
                            && r.rect.width() > 90.0 =>
                    {
                        if !out.iter().any(|b| {
                            (b.min.x - r.rect.min.x).abs() < 0.5
                                && (b.min.y - r.rect.min.y).abs() < 0.5
                        }) {
                            out.push(r.rect);
                        }
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut buttons);
            }
            buttons.sort_by(|a, b| a.min.x.partial_cmp(&b.min.x).unwrap());
            assert_eq!(buttons.len(), 4, "four power buttons at {width}px");
            let first = buttons[0];
            for (i, b) in buttons.iter().enumerate() {
                assert!(
                    (b.width() - first.width()).abs() < 0.75,
                    "power button {i} matches width at {width}px ({:.1} vs {:.1})",
                    b.width(),
                    first.width()
                );
                assert!(
                    (b.height() - 38.0).abs() < 0.5,
                    "power button {i} height at {width}px"
                );
                assert!(
                    (b.center().y - first.center().y).abs() < 0.5,
                    "power button {i} shares one row at {width}px"
                );
                assert!(b.max.x <= width + 0.5, "power button fits at {width}px");
                assert!(
                    b.width() >= first.width() - 0.75,
                    "power button {i} is uniform at {width}px"
                );
            }
            let texts = output_texts(&output);
            let ys: Vec<f32> = ["Restart", "Drain-restart", "Pause", "Stop"]
                .iter()
                .map(|label| {
                    texts
                        .iter()
                        .find(|(_, t)| t == label)
                        .unwrap_or_else(|| panic!("{label} painted at {width}px"))
                        .0
                        .y
                })
                .collect();
            for y in &ys {
                assert!(
                    (y - ys[0]).abs() < 1.0,
                    "power labels share one baseline at {width}px"
                );
            }
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn console_toolbar_never_overlaps_the_line_counter() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        for width in [560.0f32, 1100.0, 1600.0] {
            let mut state = DashboardState {
                server_name: "Creative".into(),
                ..DashboardState::default()
            };
            for i in 0..232 {
                state.console.push(line(&format!("line {i}"), false));
            }
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 760.0));
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let mut action = None;
                    console_tab(ui, &mut state, ServerState::Online, &mut action, false);
                },
            );
            let mut texts: Vec<(egui::Pos2, egui::Vec2, String)> = Vec::new();
            fn walk_text(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, egui::Vec2, String)>) {
                match shape {
                    egui::Shape::Text(t) => {
                        out.push((t.pos, t.galley.size(), t.galley.text().to_string()))
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk_text(s, out)),
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk_text(&clipped.shape, &mut texts);
            }
            let hint = texts
                .iter()
                .find(|(_, _, t)| t == "Search logs\u{2026}")
                .expect("search hint painted");
            let hint_center = hint.0 + hint.1 * 0.5;
            let mut search_rects: Vec<egui::Rect> = Vec::new();
            fn walk_rect(shape: &egui::Shape, hint: egui::Pos2, out: &mut Vec<egui::Rect>) {
                match shape {
                    egui::Shape::Rect(r)
                        if r.rect.contains(hint)
                            && r.rect.height() > 16.0
                            && r.rect.height() < 40.0
                            && r.rect.width() > 40.0 =>
                    {
                        out.push(r.rect);
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk_rect(s, hint, out)),
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk_rect(&clipped.shape, hint_center, &mut search_rects);
            }
            let search = search_rects
                .into_iter()
                .max_by(|a, b| a.width().partial_cmp(&b.width()).unwrap())
                .expect("search field frame around hint");
            let lines = texts
                .iter()
                .find(|(_, _, t)| t == "232 lines")
                .expect("line counter painted");
            let lines_center = lines.0 + lines.1 * 0.5;
            let same_row = (search.center().y - lines_center.y).abs() < 8.0;
            if same_row {
                assert!(
                    search.max.x + 8.0 <= lines.0.x + 0.5,
                    "search input clears the line counter by 8px at {width}px \
                     (search right {:.1}, counter left {:.1})",
                    search.max.x,
                    lines.0.x
                );
            } else {
                assert!(
                    lines_center.y + 4.0 < search.top() || lines_center.y - 4.0 > search.bottom(),
                    "narrow toolbar stacks search and counter on separate rows at {width}px"
                );
            }
            assert!(
                search.max.x <= width + 0.5 && search.width() >= 96.0,
                "search field stays clean and usable at {width}px (w={:.1})",
                search.width()
            );
            assert!(lines_center.y >= 0.0 && lines_center.y <= 760.0);
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn overview_and_console_controls_follow_the_server_state() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let tel = Telemetry::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 760.0));
        let render_overview = |engine_state: ServerState| -> Vec<String> {
            let mut state = DashboardState {
                server_name: "Creative".into(),
                server_dir: "C:/servers/creative".into(),
                ..DashboardState::default()
            };
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let mut action = None;
                    overview_tab(ui, &mut state, None, engine_state, &tel, &mut action, false);
                },
            );
            let texts = output_texts(&output).into_iter().map(|(_, t)| t).collect();
            output.drop_without_applying_deltas();
            texts
        };
        let render_console = |engine_state: ServerState| -> Vec<String> {
            let mut state = DashboardState {
                server_name: "Creative".into(),
                server_dir: "C:/servers/creative".into(),
                ..DashboardState::default()
            };
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let mut action = None;
                    console_tab(ui, &mut state, engine_state, &mut action, false);
                },
            );
            let texts = output_texts(&output).into_iter().map(|(_, t)| t).collect();
            output.drop_without_applying_deltas();
            texts
        };

        for texts in [
            render_overview(ServerState::Offline),
            render_console(ServerState::Offline),
        ] {
            assert!(texts.iter().any(|t| t == "Start"), "offline shows Start");
            for hidden in ["Restart", "Drain-restart", "Pause", "Resume", "Stop"] {
                assert!(
                    !texts.iter().any(|t| t == hidden),
                    "offline hides {hidden:?}: {texts:?}"
                );
            }
        }
        for texts in [
            render_overview(ServerState::Online),
            render_console(ServerState::Online),
        ] {
            for shown in ["Restart", "Drain-restart", "Pause", "Stop"] {
                assert!(texts.iter().any(|t| t == shown), "online shows {shown:?}");
            }
            assert!(!texts.iter().any(|t| t == "Start"), "online hides Start");
            assert!(
                !texts.iter().any(|t| t == "Resume"),
                "online shows Pause only"
            );
        }
        for texts in [
            render_overview(ServerState::Paused),
            render_console(ServerState::Paused),
        ] {
            assert!(texts.iter().any(|t| t == "Resume"), "paused shows Resume");
            assert!(!texts.iter().any(|t| t == "Pause"), "paused hides Pause");
            assert!(!texts.iter().any(|t| t == "Start"), "paused hides Start");
        }
    }

    #[test]
    fn dashboard_sidebar_footer_shows_beta_badge_with_status_clear_at_all_widths() {
        fn collect(
            shape: &egui::Shape,
            texts: &mut Vec<(egui::Pos2, egui::Vec2, String, String)>,
            rects: &mut Vec<egui::Rect>,
        ) {
            match shape {
                egui::Shape::Text(t) => {
                    let visible: String = t.galley.rows.iter().map(|row| row.row.text()).collect();
                    texts.push((t.pos, t.galley.size(), t.galley.text().to_string(), visible));
                }
                egui::Shape::Rect(r) => rects.push(r.rect),
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect(s, texts, rects);
                    }
                }
                _ => {}
            }
        }
        for (width, engine_state, status_label) in [
            (
                crate::gui::sidebar::DEFAULT_WIDTH,
                ServerState::Online,
                "● Online",
            ),
            (
                crate::gui::sidebar::DEFAULT_WIDTH,
                ServerState::Offline,
                "● Offline",
            ),
            (
                crate::gui::sidebar::MIN_WIDTH,
                ServerState::Online,
                "● Online",
            ),
            (
                crate::gui::sidebar::MIN_WIDTH,
                ServerState::Offline,
                "● Offline",
            ),
        ] {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let mut state = DashboardState {
                engine_state,
                ..DashboardState::default()
            };
            let layout = crate::gui::sidebar::SidebarLayout::from_width(width);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 640.0));
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::Panel::left("test-beta-dashboard-nav")
                        .resizable(false)
                        .exact_size(width)
                        .show_separator_line(false)
                        .frame(
                            egui::Frame::new()
                                .fill(theme::SHELL)
                                .inner_margin(egui::Margin::symmetric(12, 12)),
                        )
                        .show(ui, |ui| {
                            let _ = nav(ui, &mut state, layout);
                        });
                },
            );
            let mut texts = Vec::new();
            let mut rects = Vec::new();
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut texts, &mut rects);
            }
            output.drop_without_applying_deltas();

            let find = |needle: &str| {
                texts
                    .iter()
                    .find(|(_, _, t, _)| t == needle)
                    .cloned()
                    .unwrap_or_else(|| {
                        panic!(
                            "expected {needle:?} in dashboard footer at {width}px; got {texts:?}"
                        )
                    })
            };
            let version = find(crate::gui::hub::display_version());
            let beta = find(crate::gui::hub::RELEASE_CHANNEL);
            let status = find(status_label);
            assert!(
                texts
                    .iter()
                    .any(|(_, _, _, visible)| visible == status_label),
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
                .find(|r| {
                    (r.height() - 13.0).abs() < 0.75
                        && r.contains(beta_center)
                        && r.width() > beta.1.x
                })
                .copied()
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
    fn dashboard_sidebar_anchors_system_and_matches_hub_footer() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = DashboardState {
            engine_state: ServerState::Online,
            ..DashboardState::default()
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 640.0));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = nav(ui, &mut state, SidebarLayout::full());
                });
            },
        );
        let texts = output_texts(&output);
        output.drop_without_applying_deltas();
        let version = texts
            .iter()
            .find(|(_, t)| t == crate::gui::hub::display_version())
            .expect("version without v prefix");
        assert!(!texts
            .iter()
            .any(|(_, t)| *t == format!("v{}", crate::gui::hub::display_version())));
        let status = texts
            .iter()
            .find(|(_, t)| t == "● Online")
            .expect("status label on the footer row");
        assert!((version.0.y - status.0.y).abs() < 4.0, "same row");
        assert!(version.0.x < 40.0, "version stays bottom-left");
        assert!(status.0.x > 120.0, "status sits on the right");
        let settings_y = texts
            .iter()
            .find(|(_, t)| t == "Settings")
            .map(|(p, _)| p.y)
            .expect("Settings row");
        let backups_y = texts
            .iter()
            .find(|(_, t)| t == "Backups")
            .map(|(p, _)| p.y)
            .expect("Backups row");
        assert!(settings_y > backups_y + 20.0);
        assert!(
            version.0.y - settings_y >= 28.0 && version.0.y - settings_y < 60.0,
            "SYSTEM group anchored above the footer (settings y={settings_y}, version y={})",
            version.0.y
        );

        // Selected row uses the neutral pill/white text, not the old accent.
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
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = nav(ui, &mut state, SidebarLayout::full());
                    });
                },
            );
            let color = out
                .shapes
                .iter()
                .find_map(|c| find_color(&c.shape, "Overview"));
            out.drop_without_applying_deltas();
            color.expect("Overview text")
        };
        assert_eq!(selected_color, theme::TEXT, "active item is clean white");

        // Collapsed rail shows only the status dot in the footer, no version.
        let compact_out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = nav(ui, &mut state, SidebarLayout::from_width(64.0));
                });
            },
        );
        let compact_texts = output_texts(&compact_out);
        let has_dot = compact_out
            .shapes
            .iter()
            .any(|c| matches!(c.shape, egui::Shape::Circle(_)));
        compact_out.drop_without_applying_deltas();
        assert!(has_dot, "collapsed footer keeps the status dot");
        assert!(!compact_texts.iter().any(|(_, t)| t == "● Online"));
        assert!(!compact_texts
            .iter()
            .any(|(_, t)| t == crate::gui::hub::display_version()));
    }

    #[test]
    fn sidebar_footer_version_scales_and_slides_from_bottom_left() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let render = |label_t: f32| -> (f32, f32, f32) {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(240.0, 200.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        sidebar_footer_row(ui, ServerState::Online, label_t, false);
                    });
                },
            );
            fn walk(shape: &egui::Shape, out: &mut Option<(f32, f32, f32)>) {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == crate::gui::hub::display_version() => {
                        *out = Some((t.pos.x, t.pos.y, t.galley.size().y));
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            let mut found = None;
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut found);
            }
            output.drop_without_applying_deltas();
            found.expect("version painted")
        };
        let (x_full, y_full, h_full) = render(1.0);
        let (x_mid, y_mid, h_mid) = render(0.5);
        assert!(x_mid >= x_full - 0.5, "version slides in from the left");
        assert!(y_mid > y_full, "version slides up from the bottom");
        assert!(h_mid < h_full, "version scales up while expanding");
    }

    #[test]
    fn console_toolbar_search_stretches_and_command_row_is_vertically_centered() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = DashboardState {
            server_name: "Creative".into(),
            input: "say hi".into(),
            ..DashboardState::default()
        };
        state.console.push(line("hello", false));
        for width in [560.0f32, 1100.0, 1600.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 760.0));
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let mut action = None;
                    console_tab(ui, &mut state, ServerState::Online, &mut action, false);
                },
            );
            let texts = output_texts(&output);
            let find = |needle: &str| -> (egui::Pos2, egui::Vec2) {
                fn walk(
                    shape: &egui::Shape,
                    needle: &str,
                    out: &mut Option<(egui::Pos2, egui::Vec2)>,
                ) {
                    match shape {
                        egui::Shape::Text(t) if t.galley.text() == needle => {
                            *out = Some((t.pos, t.galley.size()));
                        }
                        egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, needle, out)),
                        _ => {}
                    }
                }
                let mut found = None;
                for clipped in &output.shapes {
                    walk(&clipped.shape, needle, &mut found);
                }
                found.expect(needle)
            };
            // Toolbar contents survive at every width.
            for needle in ["Auto-scroll", "Clear", "1 lines"] {
                let _ = find(needle);
            }
            // Search field stretches across the free space of the toolbar row.
            let search_rect = output
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Rect(r) if c.clip_rect.width() >= width => Some(r.rect),
                    _ => None,
                })
                .filter(|r| r.height() > 18.0 && r.height() < 30.0 && r.max.y < 140.0)
                .max_by(|a, b| a.width().partial_cmp(&b.width()).unwrap())
                .map(|r| r.width());
            if let Some(w) = search_rect {
                assert!(w > 120.0, "search field stretches at {width}px (got {w})");
            }
            // Command row: prompt, typed text and Send share one center line.
            let prompt = find("›");
            let typed = find("say hi");
            let send = find("Send");
            let prompt_cy = prompt.0.y + prompt.1.y * 0.5;
            let typed_cy = typed.0.y + typed.1.y * 0.5;
            let send_cy = send.0.y + send.1.y * 0.5;
            assert!(
                (typed_cy - prompt_cy).abs() < 3.0,
                "typed line centered with prompt at {width}px ({typed_cy} vs {prompt_cy})"
            );
            assert!(
                (send_cy - prompt_cy).abs() < 3.0,
                "Send centered with prompt at {width}px ({send_cy} vs {prompt_cy})"
            );
            output.drop_without_applying_deltas();
            let _ = &texts;
        }
    }

    #[test]
    fn sidebar_status_labels_and_render_modes() {
        assert_eq!(sidebar_status_label(ServerState::Offline), "Offline");
        assert_eq!(sidebar_status_label(ServerState::Starting), "Starting");
        assert_eq!(sidebar_status_label(ServerState::Online), "Online");
        assert_eq!(sidebar_status_label(ServerState::Paused), "Paused");
        assert_eq!(sidebar_status_label(ServerState::Draining), "Restarting");

        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let render = |label_t: f32, compact: bool| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(240.0, 120.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        sidebar_status(ui, ServerState::Online, label_t, compact);
                    });
                },
            );
            let has_label = output_texts(&output).iter().any(|(_, t)| t == "Online");
            let has_dot = output
                .shapes
                .iter()
                .any(|clipped| matches!(clipped.shape, egui::Shape::Circle(_)));
            output.drop_without_applying_deltas();
            (has_label, has_dot)
        };
        let (expanded_label, expanded_dot) = render(1.0, false);
        assert!(expanded_label && expanded_dot, "expanded: dot + label");
        let (collapsed_label, collapsed_dot) = render(0.0, true);
        assert!(!collapsed_label && collapsed_dot, "collapsed: dot only");
    }
}
