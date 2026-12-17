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
use crate::process::{LogLine, ServerState, Telemetry};

use std::collections::HashMap;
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
    Versions,
    Content,
    Worlds,
    Files,
    Backups,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 9] = [
        Tab::Overview,
        Tab::Console,
        Tab::Players,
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
            &[Tab::Versions, Tab::Content, Tab::Worlds, Tab::Files],
        ),
        ("SYSTEM", &[Tab::Backups, Tab::Settings]),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Console => "Console",
            Tab::Players => "Players & Access",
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
            Tab::Versions => icons::NavIcon::Layers,
            Tab::Content => icons::NavIcon::Package,
            Tab::Worlds => icons::NavIcon::Globe,
            Tab::Files => icons::NavIcon::Folder,
            Tab::Backups => icons::NavIcon::SnapshotClock,
            Tab::Settings => icons::NavIcon::Sliders,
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
    /// App logo texture for the nav rail (loaded once by the shell).
    pub logo: Option<egui::TextureHandle>,
    /// A `FetchLists` round-trip is in flight (Players & Access Refresh).
    pub lists_loading: bool,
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
            versions: VersionsState::default(),
            backups: BackupsState::default(),
            content: ContentState::default(),
            worlds: WorldsState::default(),
            files: FilesState::default(),
            logo: None,
            lists_loading: false,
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
            header_card(ui, state, engine_state, tel, action);
            ui.add_space(8.0);
            control_bar(ui, state, engine_state, action);

            // Last `WorkerMsg::Info`, kept until replaced (ruling 6 — no
            // timer), rendered as a small status line under the controls.
            if let Some(info) = last_info {
                ui.label(RichText::new(info).small().weak());
            }

            ui.add_space(10.0);
            overview_info_cards(ui, state, action);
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
    ui.horizontal_wrapped(|ui| {
        let name = if state.server_name.trim().is_empty() {
            "Minecraft Server"
        } else {
            state.server_name.as_str()
        };
        ui.label(RichText::new(name).size(15.0).strong());
        status_pill(ui, engine_state);
        join_address_row(ui, state, action);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            compact_controls(ui, state, engine_state, action);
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

        let body_rect = ui.available_rect_before_wrap();
        let mut body = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        console_panel(&mut body, state);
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
        ui.horizontal(|ui| {
            icons::tile(ui, &state.server_icon, 64.0);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    let name = if state.server_name.trim().is_empty() {
                        "Minecraft Server"
                    } else {
                        state.server_name.as_str()
                    };
                    ui.label(RichText::new(name).size(20.0).strong());
                    status_pill(ui, engine_state);
                });
                ui.add_space(2.0);
                let path = if state.server_dir.is_empty() {
                    "No server folder selected".to_string()
                } else {
                    state.server_dir.clone()
                };
                ui.label(
                    RichText::new(path)
                        .monospace()
                        .size(11.0)
                        .color(theme::MUTED),
                );
            });
        });

        ui.add_space(10.0);
        join_address_row(ui, state, action);
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            theme::chip(
                ui,
                "PID",
                tel.pid.map(|p| p.to_string()).unwrap_or_else(|| "—".into()),
            );
            theme::chip(
                ui,
                "UPTIME",
                tel.uptime_secs
                    .map(fmt_uptime)
                    .unwrap_or_else(|| "—".into()),
            );
            theme::chip(
                ui,
                "PLAYERS",
                format!("{}/{}", tel.players.len(), state.max_players.max(1)),
            );
            theme::chip(
                ui,
                "CPU",
                if tel.pid.is_some() {
                    format!("{:.1}%", tel.cpu_percent)
                } else {
                    "—".into()
                },
            );
            theme::chip(
                ui,
                "RAM",
                if tel.pid.is_some() {
                    format!("{:.2} GiB", tel.mem_bytes as f64 / GIB)
                } else {
                    "—".into()
                },
            );
            playit_chip(ui, &state.playit);
        });
    });
}

/// High-contrast status pill (spec: OFFLINE gray, STARTING amber, ONLINE green).
fn status_pill(ui: &mut egui::Ui, state: ServerState) {
    let color = state_light(state);
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.55)))
        .corner_radius(egui::CornerRadius::same(20))
        .inner_margin(egui::Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let dot = ui.label(RichText::new("●").size(9.0).color(color));
                theme::pulse_halo(
                    ui,
                    &dot,
                    color,
                    matches!(state, ServerState::Starting | ServerState::Online),
                );
                ui.label(
                    RichText::new(state.as_str())
                        .size(11.0)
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
        ui.label(
            RichText::new("JOIN ADDRESS")
                .size(10.0)
                .strong()
                .color(theme::MUTED),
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
            if ui
                .small_button("Cancel")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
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
            .small_button("✎")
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

/// Tunnel status chip: dot + PLAYIT + address/state. Configured but not
/// yet connected reads `ready` — the agent resolves (PLAYIT on + the
/// shared `tools/playit.exe`) and starts with the next boot.
fn playit_chip(ui: &mut egui::Ui, playit: &PlayitInfo) {
    let (color, full) = playit_status(playit);
    // Long tunnel addresses must not push the chip past the card edge.
    let value = if full.chars().count() > 34 {
        format!("{}…", full.chars().take(33).collect::<String>())
    } else {
        full.clone()
    };
    let response = egui::Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let dot = ui.label(RichText::new("●").size(9.0).color(color));
                theme::pulse_halo(ui, &dot, color, playit.running);
                ui.label(RichText::new("PLAYIT").size(9.5).strong().color(color));
                ui.label(
                    RichText::new(&value)
                        .monospace()
                        .size(12.0)
                        .color(theme::TEXT),
                );
            });
        })
        .response;
    if let Some(err) = &playit.error {
        response.on_hover_text(err);
    } else if full != value {
        response.on_hover_text(&full);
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
    const VISUAL_ORDER: [usize; 6] = [0, 2, 5, 3, 4, 1];
    let table = controls_table(engine_state);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for index in VISUAL_ORDER {
            let (label, enabled, click) = table[index];
            let button = ui.add_enabled(enabled, styled_control(label));
            let button = if enabled {
                button.on_hover_cursor(egui::CursorIcon::PointingHand)
            } else {
                button
            };
            theme::hover_polish(ui, ("control", label), &button, 7);
            if button.clicked() {
                match click {
                    ControlClick::Lifecycle(l) => {
                        *action = Some(Action::Send(EngineCmd::Lifecycle(l)));
                    }
                    ControlClick::Confirm(kind) => state.pending_confirm = Some(kind),
                }
            }
        }
    });
}

/// Colour-coded control buttons: Start emerald, Stop muted red, the rest
/// secondary surface buttons.
fn styled_control(label: &'static str) -> egui::Button<'static> {
    let text = RichText::new(label).strong();
    match label {
        "Start" => egui::Button::new(text.color(theme::BG)).fill(theme::GREEN),
        "Stop" => egui::Button::new(text.color(theme::RED)).fill(theme::RED.gamma_multiply(0.16)),
        _ => egui::Button::new(text.color(theme::TEXT)).fill(theme::SURFACE),
    }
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

/// Console top bar's quick trio — Start, Restart, Stop — from the same
/// [`controls_table`] the full action bar uses (ruling 3 holds here too).
fn compact_controls(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    action: &mut Option<Action>,
) {
    let table = controls_table(engine_state);
    ui.spacing_mut().item_spacing.x = 8.0;
    for index in [0usize, 2, 1] {
        let (label, enabled, click) = table[index];
        let button = ui.add_enabled(enabled, styled_control(label));
        let button = if enabled {
            button.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            button
        };
        theme::hover_polish(ui, ("control", label), &button, 7);
        if button.clicked() {
            match click {
                ControlClick::Lifecycle(l) => {
                    *action = Some(Action::Send(EngineCmd::Lifecycle(l)));
                }
                ControlClick::Confirm(kind) => state.pending_confirm = Some(kind),
            }
        }
    }
}

/// The Overview tab's two info cards, stacked full width so neither stops
/// at the window's midway line: Software & Runtime, then Network & Quick
/// Actions.
fn overview_info_cards(ui: &mut egui::Ui, state: &mut DashboardState, action: &mut Option<Action>) {
    theme::card_full(ui, |ui| {
        ui.label(RichText::new("Software & Runtime").size(13.0).strong());
        ui.add_space(8.0);
        info_row(ui, "Server software", &software_line(state));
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
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if theme::action_button(ui, "overview-open-folder", "Open Server Folder", true)
                .clicked()
            {
                *action = Some(Action::OpenFolder);
            }
            if theme::action_button(ui, "overview-open-console", "Open Console →", true).clicked()
            {
                state.tab = Tab::Console;
            }
        });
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
fn software_line(state: &DashboardState) -> String {
    if let Some(target) = &state.versions.installed {
        format!("{} {} (build {})", target.project, target.mc, target.build)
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
    let response = egui::Modal::new(egui::Id::unique("dashboard-confirm")).show(ui.ctx(), |ui| {
        ui.set_min_width(340.0);
        ui.heading("Confirm");
        ui.label(kind.question());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if theme::action_button(ui, "confirm-modal-ok", "Confirm", true).clicked() {
                confirmed = true;
            }
            if theme::action_button(ui, "confirm-modal-cancel", "Cancel", true).clicked() {
                dismissed = true;
            }
        });
    });
    if confirmed || dismissed || response.should_close() {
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

/// Left navigation rail (spec: a home for upcoming features).
///
/// Returns `true` when the user asked to go back to Home & Projects; the
/// shell turns that into a screen change without touching the engine.
pub fn nav(ui: &mut egui::Ui, state: &mut DashboardState) -> bool {
    let mut go_home = false;
    ui.add_space(4.0);
    if let Some(logo) = &state.logo {
        ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(30.0, 30.0)));
        ui.add_space(6.0);
    }
    ui.label(
        RichText::new("SERVER CONTROL")
            .size(17.0)
            .strong()
            .color(theme::TEXT),
    );
    ui.add_space(12.0);

    // ← Home & Projects: the rail's way back to the hub. Servers keep
    // running while the dashboard is away — this only moves the focus.
    let (home_rect, home) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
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
    if home.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().text(
        home_rect.left_center() + egui::vec2(12.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "← Home & Projects",
        egui::FontId::proportional(12.5),
        theme::MUTED.lerp_to_gamma(theme::TEXT, home_hover),
    );
    if home.clicked() {
        go_home = true;
    }
    ui.add_space(10.0);

    // Grouped tab sections, each with a small header and icon rows.
    for (header, tabs) in Tab::GROUPS {
        ui.add_space(6.0);
        ui.label(RichText::new(header).size(9.5).strong().color(theme::MUTED));
        ui.add_space(3.0);
        for tab in tabs.iter().copied() {
            let selected = state.tab == tab;
            let label = tab.label();
            let (rect, response) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 31.0), egui::Sense::click());
            // These rows are painted by hand, so declare the widget for
            // accessibility tools (and UI automation) explicitly.
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, selected, label)
            });

            let hover_t =
                theme::anim_bool(ui, ("nav-hover", label), response.hovered(), theme::ANIM_HOVER);
            let sel_t = theme::anim_bool(ui, ("nav-selected", label), selected, theme::ANIM_SLIDE);
            if hover_t > 0.0 || sel_t > 0.0 {
                let fill = theme::SURFACE
                    .gamma_multiply(0.45 * hover_t)
                    .lerp_to_gamma(theme::ACCENT.gamma_multiply(0.14), sel_t);
                ui.painter().rect_filled(rect, egui::CornerRadius::same(7), fill);
            }
            if sel_t > 0.0 {
                // The active bar grows from its centre as the tab lights up.
                let bar = egui::Rect::from_center_size(
                    egui::pos2(rect.left() + 1.5, rect.center().y),
                    egui::vec2(3.0, (rect.height() - 12.0) * sel_t),
                );
                ui.painter().rect_filled(bar, egui::CornerRadius::same(2), theme::ACCENT);
            }

            let color = theme::MUTED.lerp_to_gamma(theme::TEXT, sel_t);
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(rect.left() + 12.0 + 7.0, rect.center().y),
                egui::vec2(14.0, 14.0),
            );
            icons::nav(ui.painter(), icon_rect, tab.icon(), color);
            ui.painter().text(
                rect.left_center() + egui::vec2(34.0, 0.0),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(12.5),
                color,
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() && state.tab != tab {
                state.tab = tab;
            }
            ui.add_space(1.0);
        }
    }

    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                .size(9.5)
                .color(theme::MUTED),
        );
    });

    go_home
}

/// Players & Access tab: online players, whitelist and bans as distinct cards.
pub fn players_tab(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    players: &[String],
    commands: &mut Vec<EngineCmd>,
) {
    let enabled = controls_for(engine_state).moderation;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if theme::refresh_button(
                        ui,
                        "players-refresh",
                        "Refresh",
                        !state.lists_loading,
                    )
                    .on_hover_text("Re-read online players, whitelist and bans")
                    .clicked()
                    {
                        state.lists_loading = true;
                        commands.push(EngineCmd::FetchLists);
                    }
                    theme::refresh_indicator(ui, state.lists_loading, "Refreshing…");
                });
            });
            ui.add_space(8.0);
            super::rail::players_card(ui, state, engine_state, players, commands);
            ui.add_space(10.0);
            super::rail::whitelist_card(ui, state, enabled, commands);
            ui.add_space(10.0);
            super::rail::bans_card(ui, state, enabled, commands);
        });
}

/// Console toolbar (filter pills, search, auto-scroll, clear) and the
/// scrolling log well. ANSI is stripped by the engine; this layer only
/// colours and filters.
fn console_panel(ui: &mut egui::Ui, state: &mut DashboardState) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for filter in LogFilter::ALL {
            if ui
                .selectable_label(
                    state.log_filter == filter,
                    RichText::new(filter.label()).size(12.0),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                state.log_filter = filter;
            }
        }
        ui.add_space(6.0);
        ui.add(
            egui::TextEdit::singleline(&mut state.log_search)
                .hint_text("Search logs…")
                .desired_width(170.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let clear = ui
                .small_button("Clear")
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            theme::hover_polish(ui, "console-clear", &clear, 6);
            if clear.clicked() {
                state.console.clear();
            }
            ui.checkbox(&mut state.auto_scroll, "Auto-scroll");
            ui.label(
                RichText::new(format!("{} lines", state.console.len()))
                    .size(10.5)
                    .color(theme::MUTED),
            );
        });
    });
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
        ui.horizontal(|ui| {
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
                    .desired_width((ui.available_width() - 68.0).max(120.0)),
            );
            send_clicked = ui
                .add(
                    egui::Button::new(RichText::new("Send").strong().color(theme::BG))
                        .fill(theme::ACCENT)
                        .min_size(egui::vec2(56.0, 26.0)),
                )
                .clicked();

            // Focus flags must be read BEFORE `ui.input(...)`: both call back
            // into the context and `Context::input` takes a write lock.
            let has_focus = response.has_focus();
            let lost_focus = response.lost_focus();
            let key = ui.input(|i| {
                if send_clicked || (i.key_pressed(egui::Key::Enter) && (has_focus || lost_focus)) {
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
        });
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
    let response = egui::Modal::new(egui::Id::unique("close-while-running")).show(ctx, |ui| {
        ui.set_min_width(340.0);
        ui.heading("Server is still running");
        ui.label("The supervised server hasn't stopped yet. What should happen?");
        ui.add_space(8.0);
        ui.vertical(|ui| {
            if ui.button("Stop server and exit").clicked() {
                choice = Some(CloseChoice::StopAndExit);
            }
            if ui.button("Leave running").clicked() {
                choice = Some(CloseChoice::LeaveRunning);
            }
            if ui.button("Cancel").clicked() {
                choice = Some(CloseChoice::Cancel);
            }
        });
    });
    if choice.is_none() && response.should_close() {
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
    let response = egui::Modal::new(egui::Id::unique("close-still-stopping")).show(ctx, |ui| {
        ui.set_min_width(340.0);
        ui.heading("Still stopping…");
        ui.label("The server hasn't reached OFFLINE yet. You can keep waiting, or close anyway.");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Close anyway").clicked() {
                choice = Some(StoppingChoice::CloseAnyway);
            }
            if ui.button("Keep waiting").clicked() {
                choice = Some(StoppingChoice::KeepWaiting);
            }
        });
    });
    if choice.is_none() && response.should_close() {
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
        assert_eq!(Tab::ALL.len(), 9);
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
}
