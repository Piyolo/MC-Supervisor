//! Application shell: screen routing, worker message polling, and the alert
//! line. The onboarding wizard lives in [`super::onboarding`]; the dashboard
//! (status strip, controls, console, command box, close dialog) lives in
//! [`super::dashboard`] and is routed through [`App::ui_dashboard`].

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::{load_settings, save_settings, settings_path, AppSettings, Config};
use crate::process::ServerState;
use crate::server_files;
use crate::validation::Report;

use super::chrome;
use super::dashboard::{self, CloseCommand, CloseFlow, CloseTick, DashboardState, StoppingChoice};
use super::hub;
use super::onboarding::{self, Action, Onboarding};
use super::sidebar;
use super::theme;
use super::worker::{
    self, CreateEvent, EngineCmd, Lifecycle, MigrationEvent, PlayitEvent, VersionsCmd,
    VersionsEvent, WorkerHandles, WorkerMsg,
};

/// Unified shell gutter around the rounded main content panel.
const SHELL_GAP: f32 = 8.0;
const SHELL_TOP: f32 = 4.0;

/// Which screen the shell is drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Onboarding,
    /// Home & Projects: the landing screen with the workspace sidebar.
    Hub,
    Dashboard,
}

/// One visited page: a Hub pane or a dashboard server/tab pair. Back and
/// Forward walk this stack from the custom title bar.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Location {
    Hub(hub::HubTab),
    Dashboard {
        slug: Option<String>,
        tab: dashboard::Tab,
    },
}

/// The eframe application: routing, message polling, alert, and the
/// settings-backed config it persists.
pub struct App {
    /// Loaded `supervisor.toml`, overlaid with remembered GUI settings.
    pub cfg: Config,
    pub screen: Screen,
    pub handles: WorkerHandles,
    pub alert: Option<String>,
    /// `egui` time the current alert expires at (floating bottom-right
    /// toast; 5 s after it first appeared).
    alert_deadline: Option<f64>,
    /// The alert text the deadline belongs to, so a *new* alert restarts
    /// the countdown instead of inheriting the previous one's.
    alert_shown: Option<String>,
    pub onboarding: Onboarding,
    /// Dashboard screen state (console, history, input, confirm dialog…).
    dashboard: DashboardState,
    /// Home & Projects state: cards, search, active pane, confirmations.
    hub: hub::HubState,
    /// Shared left-sidebar width and icon-rail state.
    sidebar: sidebar::SidebarState,
    /// Whether the 500 ms hub snapshot ticker is currently switched on. The
    /// toggle fires once per screen transition, never once per frame (and
    /// never in tests, which do not render).
    hub_mode: bool,
    /// Last `WorkerMsg::Info`, rendered as the dashboard's status line.
    last_info: Option<String>,
    /// Close-while-running dialog state machine (ruling 8).
    close_flow: CloseFlow,
    /// Engine state last rendered, so `last_info` is cleared on transitions
    /// instead of showing a stale line (review fix).
    last_state: Option<ServerState>,
    /// Slug of a freshly created server whose folder is being run through
    /// the onboarding wizard (validate → Continue → dashboard).
    awaiting_create: Option<String>,
    /// Kept so Continue can respawn the worker against the new config.
    ctx: egui::Context,
    /// Manual Java major override mirrored from `app_settings.toml`
    /// (`None` = automatic). The worker learns it via `ConfigureJava`.
    java_override: Option<u32>,
    /// The focused server's heap pick (MB) for the Settings slider: the
    /// persisted `workspace.json` value (via `Attached`) while idle, the
    /// draft while dragging.
    ram_mb: u64,
    /// The last heap value sent to the worker, so a no-op slider release
    /// does not re-save `workspace.json`.
    ram_applied: u64,
    /// Cached `online-mode` from `server.properties`. `None` = not read yet
    /// for the focused server; the Settings tab fills it on first paint and
    /// `Attached` / config changes clear it again.
    online_mode: Option<bool>,
    /// The authentication toggle changed while the server was already up, so
    /// the amber "restart to apply" note belongs under it.
    online_mode_restart_note: bool,
    /// Transient status line rendered inside the Settings card (its toast).
    settings_note: Option<String>,
    /// Visited pages and the cursor into them, for title-bar Back/Forward.
    nav_history: Vec<Location>,
    nav_index: usize,
    /// The location last reconciled with `nav_history`, so direct tab/screen
    /// mutations only push once.
    nav_last: Option<Location>,
    /// Server slug the dashboard history location refers to.
    nav_slug: Option<String>,
}

/// Custom slim memory slider: rounded dark track filled emerald up to the
/// thumb, a light circular thumb that scales slightly on hover/drag, tick
/// marks and 1–4 GB labels underneath, plus a right-aligned value pill.
/// Returns `(changed, drag_stopped, dragged)`.
fn ram_slider(
    ui: &mut egui::Ui,
    ram_mb: &mut u64,
    min: u64,
    max: u64,
    step: u64,
) -> (bool, bool, bool) {
    let full_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(full_w, 46.0), egui::Sense::hover());
    let pill_w = 78.0;
    let track_w = (full_w - pill_w - 12.0).max(120.0);
    let track_left = rect.left() + 8.0;
    let track_right = (rect.left() + track_w - 8.0).max(track_left + 1.0);
    let track_y = rect.top() + 12.0;
    let hit_rect = egui::Rect::from_min_size(rect.min, egui::vec2(track_w, 30.0));
    let response = ui.interact(
        hit_rect,
        ui.scope_id().with("ram-slider-track"),
        egui::Sense::click_and_drag(),
    );
    let range = (max.saturating_sub(min)) as f32;
    let mut changed = false;
    if response.clicked() || response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            let t = ((pos.x - track_left) / (track_right - track_left)).clamp(0.0, 1.0);
            let raw = min as f32 + t * range;
            let snapped = ((raw - min as f32) / step as f32).round() * step as f32 + min as f32;
            let snapped = snapped.clamp(min as f32, max as f32) as u64;
            if snapped != *ram_mb {
                *ram_mb = snapped;
                changed = true;
            }
        }
    }
    let value = (*ram_mb).clamp(min, max);
    let ratio = if range > 0.0 {
        (value.saturating_sub(min)) as f32 / range
    } else {
        0.0
    };
    let thumb_x = track_left + ratio * (track_right - track_left);
    let active = response.hovered() || response.dragged();
    let hover_t = theme::anim_bool(ui, "ram-slider-hover", active, theme::ANIM_SLIDE);
    let painter = ui.painter();
    let track_rect = egui::Rect::from_min_max(
        egui::pos2(track_left, track_y - 3.0),
        egui::pos2(track_right, track_y + 3.0),
    );
    painter.rect_filled(
        track_rect,
        egui::CornerRadius::same(3),
        egui::Color32::from_rgb(36, 43, 56),
    );
    if thumb_x > track_left {
        let fill_rect = egui::Rect::from_min_max(
            egui::pos2(track_left, track_y - 3.0),
            egui::pos2(thumb_x, track_y + 3.0),
        );
        painter.rect_filled(fill_rect, egui::CornerRadius::same(3), theme::GREEN);
    }
    // Minor and major ticks with labels directly below the track.
    let mut tick_mb = min;
    while tick_mb <= max {
        let x = track_left + ((tick_mb - min) as f32 / range) * (track_right - track_left);
        let major = tick_mb % 1024 == 0;
        let h = if major { 5.0 } else { 3.0 };
        painter.line_segment(
            [
                egui::pos2(x, track_y + 7.0),
                egui::pos2(x, track_y + 7.0 + h),
            ],
            egui::Stroke::new(
                1.0,
                theme::MUTED.gamma_multiply(if major { 0.8 } else { 0.45 }),
            ),
        );
        if major {
            let label = format!("{} GB", tick_mb / 1024);
            let galley =
                painter.layout_no_wrap(label, egui::FontId::proportional(10.5), theme::MUTED);
            let min_x = rect.left() + galley.size().x * 0.5 + 2.0;
            let max_x = rect.left() + track_w - galley.size().x * 0.5 - 2.0;
            let cx = x.clamp(min_x, max_x.max(min_x));
            painter.galley(
                egui::pos2(cx - galley.size().x * 0.5, track_y + 14.0),
                galley,
                theme::MUTED,
            );
        }
        tick_mb += step;
    }
    let thumb_r = 7.4 + hover_t * 1.2;
    if hover_t > 0.01 {
        painter.circle_stroke(
            egui::pos2(thumb_x, track_y),
            thumb_r + 2.5,
            egui::Stroke::new(1.0, theme::GREEN.gamma_multiply(0.35 * hover_t)),
        );
    }
    painter.circle_filled(
        egui::pos2(thumb_x, track_y),
        thumb_r,
        egui::Color32::from_rgb(241, 245, 249),
    );
    painter.circle_stroke(
        egui::pos2(thumb_x, track_y),
        thumb_r,
        egui::Stroke::new(1.8, theme::GREEN),
    );
    // Value pill right of the track.
    let pill_rect = egui::Rect::from_min_size(
        egui::pos2(rect.right() - pill_w, track_y - 12.0),
        egui::vec2(pill_w, 24.0),
    );
    painter.rect_filled(pill_rect, egui::CornerRadius::same(7), theme::SURFACE);
    painter.rect_stroke(
        pill_rect,
        egui::CornerRadius::same(7),
        egui::Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    let value_text = format!("{:.1} GB", value as f32 / 1024.0);
    let galley = painter.layout_no_wrap(value_text, egui::FontId::monospace(12.0), theme::TEXT);
    painter.galley(
        egui::pos2(
            pill_rect.center().x - galley.size().x * 0.5,
            pill_rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::TEXT,
    );
    (changed, response.drag_stopped(), response.dragged())
}

fn ram_preset_chips(ui: &mut egui::Ui, ram_mb: u64, min: u64, max: u64) -> Option<u64> {
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for gb in 1u64..=4 {
            let mb = gb * 1024;
            if mb < min || mb > max {
                continue;
            }
            let selected = ram_mb == mb;
            let fill = if selected {
                theme::GREEN.gamma_multiply(0.16)
            } else {
                theme::SURFACE
            };
            let stroke = if selected {
                theme::GREEN.gamma_multiply(0.65)
            } else {
                theme::BORDER
            };
            let text_color = if selected {
                egui::Color32::from_rgb(110, 231, 183)
            } else {
                theme::TEXT
            };
            let response = ui.add(
                egui::Button::new(
                    egui::RichText::new(format!("{gb} GB"))
                        .size(11.0)
                        .color(text_color),
                )
                .fill(fill)
                .stroke(egui::Stroke::new(1.0, stroke))
                .corner_radius(egui::CornerRadius::same(8)),
            );
            theme::hover_polish(ui, ("ram-preset", gb), &response, 8);
            if response.clicked() {
                picked = Some(mb);
            }
        }
    });
    picked
}

impl App {
    /// Build the shell: overlay remembered settings onto the loaded config
    /// and spawn the engine worker. The Hub is the first screen — startup
    /// never runs the validation wizard (ruling 3).
    pub fn build(mut cfg: Config, ctx: egui::Context) -> App {
        let settings = load_settings(&settings_path(&cfg.config_dir));
        let java_override = settings.as_ref().and_then(|s| s.java_override);
        if let Some(settings) = &settings {
            cfg.apply_settings(settings);
        }
        let handles = worker::spawn(cfg.clone(), ctx.clone());
        let mut dashboard = DashboardState::default();
        if let Some(width) = settings.as_ref().and_then(|s| s.versions_rail_width) {
            dashboard.versions.rail_width = Some(width as f32);
        }
        let sidebar = sidebar::SidebarState::with_restored_width(
            settings.as_ref().and_then(|s| s.sidebar_width),
        );
        let mut app = App {
            cfg,
            screen: Screen::Hub,
            handles,
            alert: None,
            alert_deadline: None,
            alert_shown: None,
            onboarding: Onboarding::default(),
            dashboard,
            hub: hub::HubState::default(),
            sidebar,
            hub_mode: false,
            last_info: None,
            close_flow: CloseFlow::default(),
            last_state: None,
            awaiting_create: None,
            ctx,
            java_override,
            ram_mb: crate::workspace::default_ram_mb(),
            ram_applied: crate::workspace::default_ram_mb(),
            online_mode: None,
            online_mode_restart_note: false,
            settings_note: None,
            nav_history: vec![Location::Hub(hub::HubTab::Projects)],
            nav_index: 0,
            nav_last: Some(Location::Hub(hub::HubTab::Projects)),
            nav_slug: None,
        };
        // No in-app brand logo: the SVG asset stays reserved for the
        // OS window/taskbar icon (see `super::run`).
        app.refresh_dashboard_meta();
        // The worker starts with automatic Java selection; hand it the
        // persisted override immediately (fresh worker, fresh resolution cache).
        if app
            .handles
            .cmds
            .send(EngineCmd::ConfigureJava {
                override_major: java_override,
            })
            .is_err()
        {
            app.alert = Some("Engine worker is not running".to_string());
        }
        if settings.is_some() {
            // The Hub is the landing screen: startup never runs the
            // validation wizard. Prefetch the moderation lists the old
            // validate → Hub hop used to dispatch, so the dashboard's rail
            // is warm on first open.
            if app.handles.cmds.send(EngineCmd::FetchLists).is_err() {
                app.alert = Some("Engine worker is not running".to_string());
            }
        }
        // Scan the machine for Java on startup so the create form and the
        // Java Runtimes pane already know what is installed.
        if app
            .handles
            .cmds
            .send(EngineCmd::Versions(VersionsCmd::ScanJava))
            .is_err()
        {
            app.alert = Some("Engine worker is not running".to_string());
        }
        app
    }

    /// Apply `WorkerMsg::Attached`: swap the live receivers to the focused
    /// server and reset everything that belonged to the previous one. The
    /// console is the exception — its history is kept per server slug, so
    /// `← Home & Projects` → re-open restores the output instead of losing
    /// it ([`DashboardState::switch_console`]).
    fn on_attached(&mut self, msg: WorkerMsg) {
        let WorkerMsg::Attached {
            slug,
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
        } = msg
        else {
            return;
        };
        self.handles.state = state;
        self.handles.telemetry = telemetry;
        self.handles.logs = logs;
        // The hero card shows the workspace's name and icon for the server.
        self.dashboard.server_name = name;
        self.dashboard.server_icon = icon;
        // Folders and versions follow the focused server: the base config
        // only holds the last workspace it loaded, so leaving it stale made
        // Content/Worlds/Backups resolve against another server's folder.
        self.cfg.server_dir = server_dir;
        self.dashboard.server_dir = self.cfg.server_dir.to_string_lossy().into_owned();
        self.dashboard.max_players = server_files::max_players(&self.cfg.server_dir).unwrap_or(20);
        if !mc.is_empty() {
            self.cfg.minecraft_version = mc.clone();
            self.dashboard.minecraft_version = mc;
        }
        // The active engine drives the Software tab and the Versions catalog.
        let engine = crate::engines::normalize(&engine);
        self.cfg.paper_project = engine.clone();
        self.dashboard.versions.set_project(&engine);
        self.dashboard.software.sync(&engine, java_override);
        self.dashboard.initial_loading = false;
        // The Settings slider shows this server's heap pick.
        self.ram_mb = ram_mb;
        self.ram_applied = ram_mb;
        // …and the header shows this server's Join Address.
        self.dashboard.playit_domain = playit_domain;
        // The tunnel status belongs to the newly focused server: agent
        // availability, lifecycle and any endpoint it has published (never
        // the previous server's).
        self.dashboard.playit = playit;
        self.dashboard.join_copied_at = None;
        self.dashboard.join_editing = false;
        self.dashboard.join_edit_input.clear();
        // A different server means a different server.properties.
        self.online_mode = None;
        self.online_mode_restart_note = false;
        self.settings_note = None;
        self.nav_slug = Some(slug.clone());
        // Per-server console history: swap buffers instead of clearing.
        self.dashboard.switch_console(&slug);
        // Snapshots and plugins belong to the previously focused server.
        self.dashboard.backups = Default::default();
        self.dashboard.content = Default::default();
        self.dashboard.worlds = Default::default();
        self.dashboard.files = Default::default();
        self.dashboard.lists = Default::default();
        self.dashboard.known_players.clear();
        self.dashboard.lists_synced = false;
        self.dashboard.last_live_players.clear();
        self.dashboard.lists_loading = false;
        self.dashboard.skins_requested.clear();
        self.dashboard.skins_failed.clear();
        self.last_info = None;
        self.last_state = None;
    }

    /// Keep the header card and access cards in sync with the loaded config
    /// (server name/folder, player cap, playit availability, version).
    fn refresh_dashboard_meta(&mut self) {
        self.dashboard.server_name = self.cfg.server_name.clone();
        self.dashboard.server_dir = self.cfg.server_dir.to_string_lossy().into_owned();
        self.dashboard.max_players = server_files::max_players(&self.cfg.server_dir).unwrap_or(20);
        self.dashboard.playit.configured = self.cfg.resolved_playit_command().is_some();
        self.dashboard.minecraft_version = self.cfg.minecraft_version.clone();
        self.dashboard.versions.set_project(&self.cfg.paper_project);
        // The folder may have changed: re-read `server.properties` next paint.
        self.online_mode = None;
        self.settings_note = None;
    }

    /// Send `EngineCmd::Validate` for the path in the box. `busy` is already
    /// on (set by the button, the create flow, or the import flow); if the
    /// worker is gone, surface that instead of spinning forever.
    fn send_validate(&mut self) {
        let cmd = EngineCmd::Validate {
            server_dir: PathBuf::from(self.onboarding.path.trim()),
            java_bin: self.cfg.java_bin.clone(),
            java_args: self.cfg.java_args.clone(),
        };
        if self.handles.cmds.send(cmd).is_err() {
            self.onboarding.busy = false;
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Persist a manual Java major override (`None` = back to automatic)
    /// and tell the worker. Load → modify → save keeps the other settings
    /// intact; `app_settings.toml` is GUI-owned, `supervisor.toml` untouched.
    pub fn set_java_override(&mut self, m: Option<u32>) {
        let path = settings_path(&self.cfg.config_dir);
        let mut s = load_settings(&path).unwrap_or_else(|| AppSettings {
            server_dir: self.cfg.server_dir.clone(),
            jar_name: self.cfg.jar_name.clone(),
            validated_at: now_rfc3339(),
            java_override: None,
            versions_rail_width: self.dashboard.versions.rail_width.map(|w| w.round() as u32),
            sidebar_width: Some(self.sidebar.preferred_width().round() as u32),
        });
        s.java_override = m;
        if let Err(err) = save_settings(&path, &s) {
            self.alert = Some(format!("Could not save settings: {err:#}"));
            return;
        }
        self.java_override = m;
        if self
            .handles
            .cmds
            .send(EngineCmd::ConfigureJava { override_major: m })
            .is_err()
        {
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Persist the dragged width of the Versions tab's left rail in
    /// `app_settings.toml`, preserving every other setting.
    pub fn set_versions_rail_width(&mut self, width: f32) {
        let path = settings_path(&self.cfg.config_dir);
        let mut s = load_settings(&path).unwrap_or_else(|| AppSettings {
            server_dir: self.cfg.server_dir.clone(),
            jar_name: self.cfg.jar_name.clone(),
            validated_at: now_rfc3339(),
            java_override: self.java_override,
            versions_rail_width: None,
            sidebar_width: Some(self.sidebar.preferred_width().round() as u32),
        });
        s.versions_rail_width = Some(width.max(0.0).round() as u32);
        if let Err(err) = save_settings(&path, &s) {
            self.alert = Some(format!("Could not save settings: {err:#}"));
        }
    }

    /// Persist the dragged width of the shared left sidebar in
    /// `app_settings.toml`, preserving every other setting.
    pub fn set_sidebar_width(&mut self, width: f32) {
        let path = settings_path(&self.cfg.config_dir);
        let mut s = load_settings(&path).unwrap_or_else(|| AppSettings {
            server_dir: self.cfg.server_dir.clone(),
            jar_name: self.cfg.jar_name.clone(),
            validated_at: now_rfc3339(),
            java_override: self.java_override,
            versions_rail_width: self.dashboard.versions.rail_width.map(|w| w.round() as u32),
            sidebar_width: None,
        });
        s.sidebar_width = Some(width.max(0.0).round() as u32);
        if let Err(err) = save_settings(&path, &s) {
            self.alert = Some(format!("Could not save settings: {err:#}"));
        }
    }

    /// Persist the focused server's heap pick for its next start. The worker
    /// clamps to the plan window and writes `workspace.json` (server settings
    /// live there; `app_settings.toml` and `supervisor.toml` are untouched).
    pub fn set_ram(&mut self, mb: u64) {
        self.ram_applied = mb;
        if self.handles.cmds.send(EngineCmd::SetRam { mb }).is_err() {
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Drain everything the worker said since the last frame — non-blocking,
    /// once per frame, in [`eframe::App::ui`].
    fn poll_messages(&mut self) {
        while let Ok(msg) = self.handles.msgs.try_recv() {
            match msg {
                WorkerMsg::Validation(report) => self.on_validation(report),
                WorkerMsg::Lists {
                    whitelist_on,
                    whitelist,
                    banned,
                    known,
                } => {
                    // Consumed by Task 9's rail; stored as it arrives.
                    self.dashboard.lists.on = whitelist_on;
                    self.dashboard.lists.whitelist = whitelist;
                    self.dashboard.lists.banned = banned;
                    self.dashboard.known_players = known;
                    self.dashboard.lists_synced = true;
                    self.dashboard.lists_loading = false;
                }
                WorkerMsg::Skin { key, rgba } => {
                    self.dashboard.skins_requested.remove(&key);
                    match rgba {
                        Some(rgba) => {
                            self.dashboard.skins_failed.remove(&key);
                            self.dashboard.skins.insert(key, rgba);
                        }
                        None => {
                            self.dashboard.skins_failed.insert(key);
                        }
                    }
                }
                // Transient status line under the control bar (ruling 6).
                WorkerMsg::Info(msg) => self.last_info = Some(msg),
                WorkerMsg::Error(err) => {
                    self.dashboard.lists_loading = false;
                    self.alert = Some(err);
                }
                // Focus moved: the dashboard's live channels now belong to
                // the newly focused server. Its console keeps its history.
                msg @ WorkerMsg::Attached { .. } => self.on_attached(msg),
                // The hub consumes its own frame: cards, workspace list and
                // usage arrive as one unit. A workspace switch resets the
                // view; the `Hub` message that follows carries the new one.
                WorkerMsg::Hub(snapshot) => {
                    self.hub.apply(snapshot);
                    self.hub.refreshing = false;
                }
                WorkerMsg::WorkspaceChanged { .. } => self.on_workspace_changed(),
                // Create Server panel: version browsing + the install job.
                WorkerMsg::HubVersions { project, groups } => {
                    if let Some((engine, mc)) = self.hub.create.on_versions(project, groups) {
                        if self
                            .handles
                            .cmds
                            .send(EngineCmd::HubBuilds { engine, mc })
                            .is_err()
                        {
                            self.alert = Some("Engine worker is not running".to_string());
                        }
                    }
                }
                WorkerMsg::HubBuilds {
                    project,
                    mc,
                    builds,
                } => self.hub.create.on_builds(&project, &mc, builds),
                // Disk-derived pane catalogs, walked on the worker: the
                // GUI only swaps the rows in and drops the spinner.
                WorkerMsg::JdkRows { rows } => {
                    self.hub.runtimes.rows = rows;
                    self.hub.runtimes.loading = false;
                }
                WorkerMsg::HubBackups { rows } => {
                    self.hub.backups = Some(rows);
                    self.hub.backups_loading = false;
                }
                WorkerMsg::Create(ev) => self.on_create_event(ev),
                WorkerMsg::Migration(ev) => self.on_migration_event(ev),
                WorkerMsg::PlayitSetup(ev) => self.on_playit_event(ev),
                WorkerMsg::Backups(ev) => self.dashboard.backups.on_event(ev),
                WorkerMsg::Content(ev) => self.dashboard.content.on_event(ev),
                WorkerMsg::Worlds(ev) => self.dashboard.worlds.on_event(ev),
                WorkerMsg::Files(ev) => self.dashboard.files.on_event(ev),
                WorkerMsg::Versions(ev) => {
                    self.sync_hub_runtimes(&ev);
                    let refresh_targets = matches!(
                        ev,
                        VersionsEvent::Staged { .. } | VersionsEvent::Installed { .. }
                    );
                    // The header follows the real jar, not just the config.
                    if let VersionsEvent::Targets {
                        installed: Some(t), ..
                    } = &ev
                    {
                        self.dashboard.minecraft_version = t.mc.clone();
                    }
                    if let VersionsEvent::Installed { target, .. } = &ev {
                        self.dashboard.minecraft_version = target.mc.clone();
                    }
                    self.dashboard.versions.on_event(ev);
                    // A successful job re-reads the targets from disk so the
                    // header/chips reflect what is actually installed.
                    if refresh_targets {
                        let _ = self.handles.cmds.send(EngineCmd::Versions(
                            super::worker::VersionsCmd::RefreshTargets,
                        ));
                    }
                }
            }
        }
    }

    /// The active workspace was switched, relocated, removed or deleted:
    /// drop every disk-derived view so stale servers/paths cannot linger.
    fn on_workspace_changed(&mut self) {
        self.hub.search.clear();
        self.hub.pending = None;
        self.hub.reset_card_highlight();
        self.hub.cards.clear();
        self.hub.tab = hub::HubTab::Projects;
        // The form's directory prefill belonged to the old root.
        self.hub.create = hub::CreatePanel::default();
        // Every pane's disk-derived state did too.
        self.hub.migration = hub::MigrationPanel::default();
        self.hub.runtimes = hub::RuntimesPane::default();
        self.hub.backups = None;
        self.hub.backups_loading = false;
        self.hub.settings = hub::SettingsPane::default();
        self.hub.playit_installed = false;
        self.hub.playit = hub::PlayitSetup::default();
        self.hub.refreshing = false;
        // So did the dashboard's disk-derived state, including cached
        // per-server consoles for a deleted workspace.
        self.dashboard.backups = Default::default();
        self.dashboard.content = Default::default();
        self.dashboard.worlds = Default::default();
        self.dashboard.files = Default::default();
        self.dashboard.lists = Default::default();
        self.dashboard.known_players.clear();
        self.dashboard.lists_synced = false;
        self.dashboard.last_live_players.clear();
        self.dashboard.lists_loading = false;
        self.dashboard.skins_requested.clear();
        self.dashboard.skins_failed.clear();
        self.dashboard.consoles.clear();
        self.dashboard.console_slug = None;
        self.dashboard.tab = dashboard::Tab::default();
        // Removing the last/active workspace lands cleanly on Home &
        // Projects with a fresh history stack.
        self.screen = Screen::Hub;
        self.nav_slug = None;
        self.reset_nav_history(Location::Hub(hub::HubTab::Projects));
    }

    fn on_validation(&mut self, report: Report) {
        let passes = !report.has_blocking_failures();
        self.onboarding.picked_jar = report.jar.clone();
        self.onboarding.report = Some(report);
        self.onboarding.busy = false;
        // NOTE: never clear `alert` here — an Error drained after a
        // Validation in the same poll loop would be wiped before rendering.
        // The banner clears on dismissal or when Continue succeeds.
        if let Some(slug) = self.awaiting_create.take() {
            if passes {
                // "Create & Open Server": the wizard's own Continue
                // persists the settings (and respins the worker), then the
                // dashboard opens on the fresh server.
                self.continue_onboarding();
                self.open_dashboard(slug);
            } else {
                // The wizard shows the blocking report (Java, jar, …).
                self.screen = Screen::Onboarding;
            }
        }
    }

    /// Create Server job events: lock/unlock the form, then hand a finished
    /// server to the wizard flow (or the error back to the form).
    fn on_create_event(&mut self, ev: CreateEvent) {
        match ev {
            CreateEvent::Progress { downloaded, total } => {
                self.hub.create.progress = Some((downloaded, total));
            }
            CreateEvent::Phase {
                phase,
                downloaded,
                total,
            } => {
                self.hub.create.phase = Some(phase);
                self.hub.create.progress = Some((downloaded, total));
            }
            CreateEvent::Created { slug } => {
                self.hub.create.busy = false;
                self.hub.create.phase = None;
                self.hub.create.progress = None;
                self.hub.create.open = false;
                self.on_created(slug);
            }
            CreateEvent::Failed(error) => {
                self.hub.create.busy = false;
                self.hub.create.phase = None;
                self.hub.create.progress = None;
                // A failed version/build fetch is reported here too — stop
                // any spinner it left running.
                self.hub.create.versions_loading = false;
                self.hub.create.builds_loading = false;
                self.hub.create.error = error;
            }
        }
    }

    /// A fresh server is provisioned and installed. Drive it through the
    /// existing onboarding wizard: validate the new folder, and a passing
    /// report continues to the dashboard (the original UI's create flow).
    fn on_created(&mut self, slug: String) {
        // Managed servers live at `<workspace>/servers/<slug>` (what
        // provision_server wrote); the wizard validates that folder.
        let dir = self.hub.workspace.path.join("servers").join(&slug);
        self.onboarding.path = dir.to_string_lossy().into_owned();
        self.onboarding.report = None;
        self.onboarding.picked_jar = None;
        self.onboarding.busy = true;
        self.awaiting_create = Some(slug);
        self.send_validate();
    }

    /// Fold one Versions event into the hub's Java state: the create panel's
    /// `Java N` badge and the Runtimes pane's catalog + job progress.
    fn sync_hub_runtimes(&mut self, ev: &VersionsEvent) {
        match ev {
            // The create panel badges Java from the same scan the
            // Versions tab shows.
            VersionsEvent::Runtimes { entries } => {
                self.hub.create.runtimes = entries.clone();
                self.hub.create.runtimes_scanned = true;
                self.hub.runtimes.detected = entries.clone();
                self.hub.runtimes.scanned = true;
                self.hub.runtimes.scanning_java = false;
            }
            VersionsEvent::TemurinScanned { entries, rows } => {
                self.hub.create.runtimes = entries.clone();
                self.hub.create.runtimes_scanned = true;
                self.hub.runtimes.detected = entries.clone();
                self.hub.runtimes.scanned = true;
                self.hub.runtimes.rows = rows.clone();
                self.hub.runtimes.loading = false;
            }
            VersionsEvent::JavaImportFailed(err) => {
                self.hub.runtimes.scanning_java = false;
                self.hub.runtimes.loading = false;
                self.hub.runtimes.error = err.clone();
            }
            VersionsEvent::JdkStarted { major } => {
                self.hub.runtimes.busy_major = Some(*major);
                self.hub.runtimes.progress = (0, None);
                self.hub.runtimes.error.clear();
            }
            VersionsEvent::JdkProgress { downloaded, total } => {
                self.hub.runtimes.progress = (*downloaded, *total);
            }
            VersionsEvent::JdkReady { .. } | VersionsEvent::JdkRemoved { .. } => {
                self.hub.runtimes.busy_major = None;
                self.request_jdk_rows();
            }
            // Cancelled from the runtimes pane: drop the busy row and
            // rescan (the partial zip is already gone).
            VersionsEvent::JdkCancelled => {
                self.hub.runtimes.busy_major = None;
                self.hub.runtimes.progress = (0, None);
                self.request_jdk_rows();
            }
            VersionsEvent::Failed(err) => {
                // Only a JDK job's failure belongs here; jar install
                // failures are the create panel's.
                if self.hub.runtimes.busy_major.take().is_some() {
                    self.hub.runtimes.error = err.clone();
                }
            }
            _ => {}
        }
    }

    /// Recompute the Runtimes pane's catalog on the worker: `jdk_rows`
    /// sizes every runtime tree recursively — seconds of stat calls that
    /// must never run on the UI thread. The pane spins until `JdkRows`
    /// arrives.
    fn request_jdk_rows(&mut self) {
        self.hub.runtimes.loading = true;
        if self.handles.cmds.send(EngineCmd::HubJdkRows).is_err() {
            self.hub.runtimes.loading = false;
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Re-scan system Java installations (Java Runtimes pane Scan System).
    fn scan_java(&mut self) {
        if self.hub.runtimes.scanning_java {
            return;
        }
        self.hub.runtimes.scanning_java = true;
        self.hub.runtimes.error.clear();
        if self
            .handles
            .cmds
            .send(EngineCmd::Versions(VersionsCmd::ScanJava))
            .is_err()
        {
            self.hub.runtimes.scanning_java = false;
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Re-scan Eclipse Temurin + the workspace JDK catalog on the worker.
    fn scan_temurin(&mut self) {
        if self.hub.runtimes.loading {
            return;
        }
        self.hub.runtimes.loading = true;
        self.hub.runtimes.error.clear();
        if self
            .handles
            .cmds
            .send(EngineCmd::Versions(VersionsCmd::ScanTemurin))
            .is_err()
        {
            self.hub.runtimes.loading = false;
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Pick a Java executable manually and remember it in the workspace so
    /// later scans find it. The worker validates it before persisting.
    fn browse_java(&mut self, temurin: bool) {
        let title = if temurin {
            "Locate Eclipse Temurin java.exe"
        } else {
            "Locate Java java.exe"
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title(title)
            .add_filter("Java executable", &["exe"])
            .pick_file()
        else {
            return;
        };
        self.hub.runtimes.error.clear();
        if temurin {
            self.hub.runtimes.loading = true;
        } else {
            self.hub.runtimes.scanning_java = true;
        }
        if self
            .handles
            .cmds
            .send(EngineCmd::Versions(VersionsCmd::ImportJava { path }))
            .is_err()
        {
            self.hub.runtimes.loading = false;
            self.hub.runtimes.scanning_java = false;
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Migration Assistant events: feed the pane's scan results, then drop
    /// back to the Projects grid once a folder lands in the workspace.
    fn on_migration_event(&mut self, ev: MigrationEvent) {
        match ev {
            MigrationEvent::Scan(report) => {
                self.hub.migration.scanning = false;
                self.hub.migration.scan = Some(*report);
            }
            MigrationEvent::Imported { slug, name, link } => {
                self.hub.migration.busy = false;
                self.hub.migration.scan = None;
                self.hub.migration.error.clear();
                // Back to the grid with a confirmation toast that survives
                // the pane switch.
                self.hub.tab = hub::HubTab::Projects;
                self.hub.focused = Some(slug.clone());
                self.hub.toast(format!("Added {name} to workspace"));
                let verb = if link { "Linked" } else { "Imported" };
                self.last_info = Some(format!("{verb} {name} into the workspace"));
                // Focus the imported server on the worker so it is ready for
                // the dashboard; the card itself never paints a selection
                // outline.
                if self.handles.cmds.send(EngineCmd::Focus { slug }).is_err() {
                    self.alert = Some("Engine worker is not running".to_string());
                }
            }
            MigrationEvent::Failed(error) => {
                // A failed *scan* drops any stale result so the inline
                // error box below the input card is the only thing shown;
                // a failed import keeps the panel so the user can retry.
                let was_scanning = self.hub.migration.scanning;
                self.hub.migration.busy = false;
                self.hub.migration.scanning = false;
                if was_scanning {
                    self.hub.migration.scan = None;
                }
                self.hub.migration.error = error;
            }
        }
    }

    /// Guided Playit setup outcomes update the Tunnels pane's card.
    fn on_playit_event(&mut self, ev: PlayitEvent) {
        match ev {
            PlayitEvent::Imported { path } => {
                self.hub.playit.error.clear();
                self.hub.playit_installed = self.hub.workspace.shared_playit().is_some();
                self.hub
                    .toast(format!("playit.exe ready at {}", path.display()));
            }
            PlayitEvent::ImportFailed { reason } => self.hub.playit.error = reason,
            PlayitEvent::ClaimUrl { url } => {
                self.hub.playit.claiming = true;
                self.hub.playit.claim_url = Some(url);
            }
            PlayitEvent::ClaimLinked => {
                self.hub.playit.claiming = false;
                self.hub.playit.linked = true;
                self.hub.playit.error.clear();
            }
            PlayitEvent::ClaimFailed { reason } => {
                self.hub.playit.claiming = false;
                self.hub.playit.error = reason;
            }
        }
    }

    /// Ruling 4: persist the wizard's choices, overlay them onto the config,
    /// fetch the player lists, and move to the dashboard.
    fn continue_onboarding(&mut self) {
        let Some(jar) = onboarding::selected_jar(&self.onboarding).map(str::to_string) else {
            // Defensive: Continue is disabled without a report/auto-pick, so
            // this is unreachable — but never fail silently (review minor).
            self.alert = Some("No server jar selected — run validation again".to_string());
            return;
        };
        let settings = {
            let report = match self.onboarding.report.as_ref() {
                Some(report) if onboarding::continue_enabled(Some(report)) => report,
                _ => return, // belt and braces: the button is disabled anyway
            };
            AppSettings {
                server_dir: report.server_dir.clone(),
                jar_name: jar,
                validated_at: now_rfc3339(),
                // Load → modify → save: keep the persisted override.
                java_override: self.java_override,
                versions_rail_width: self.dashboard.versions.rail_width.map(|w| w.round() as u32),
                sidebar_width: Some(self.sidebar.preferred_width().round() as u32),
            }
        };
        if let Err(err) = save_settings(&settings_path(&self.cfg.config_dir), &settings) {
            self.alert = Some(format!("Could not save settings: {err:#}"));
            return;
        }
        if same_server_target(
            &self.cfg.server_dir,
            &self.cfg.jar_name,
            &settings.server_dir,
            &settings.jar_name,
        ) {
            // Same folder + jar: keep the live worker (PID, uptime, console,
            // lists) instead of respawning against identical settings.
            self.cfg.apply_settings(&settings);
            self.refresh_dashboard_meta();
            if self.handles.cmds.send(EngineCmd::FetchLists).is_err() {
                self.alert = Some("Engine worker is not running".to_string());
                return;
            }
            self.alert = None;
            self.screen = Screen::Hub;
            return;
        }
        self.cfg.apply_settings(&settings);
        self.refresh_dashboard_meta();
        // The worker's Supervisor is pinned to its spawn-time config, so the
        // repoint happens by respawn: dropping the old handles closes the
        // command channel (worker thread exits cleanly) and the new handles
        // carry fresh state/telemetry/logs receivers bound to folder B.
        drop(std::mem::replace(
            &mut self.handles,
            worker::spawn(self.cfg.clone(), self.ctx.clone()),
        ));
        // Fresh worker → fresh Java resolution cache: resend the override.
        if self
            .handles
            .cmds
            .send(EngineCmd::ConfigureJava {
                override_major: self.java_override,
            })
            .is_err()
        {
            self.alert = Some("Engine worker is not running".to_string());
            return;
        }
        if self.handles.cmds.send(EngineCmd::FetchLists).is_err() {
            self.alert = Some("Engine worker is not running".to_string());
            return;
        }
        self.alert = None;
        self.screen = Screen::Hub;
    }

    /// Status / warning toast: a floating overlay pinned to the bottom-right
    /// corner so it never pushes headings down or leaves a gap when
    /// dismissed. Auto-expires after 5 s; the × clears it immediately.
    fn alert_banner(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        // A different message starts a fresh 5 s window.
        if self.alert.as_deref() != self.alert_shown.as_deref() {
            self.alert_shown = self.alert.clone();
            self.alert_deadline = self.alert.as_ref().map(|_| now + 5.0);
        }
        if self.alert_deadline.is_some_and(|deadline| now >= deadline) {
            self.alert = None;
            self.alert_deadline = None;
            self.alert_shown = None;
        }
        let Some(message) = self.alert.clone() else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let mut dismiss = false;
        egui::Area::new(egui::Id::unique("status-toast"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
            .show(&ctx, |ui| {
                ui.set_max_width(380.0);
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(21, 28, 39)) // #151C27
                    .stroke(egui::Stroke::new(
                        1.0,
                        egui::Color32::from_rgb(42, 53, 70), // #2A3546
                    ))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("⚠")
                                    .size(12.5)
                                    .strong()
                                    .color(hub::AMBER),
                            );
                            ui.label(
                                egui::RichText::new("NOTICE")
                                    .size(9.5)
                                    .strong()
                                    .color(hub::TEXT_DIM),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let close = ui.small_button("×");
                                    theme::hover_polish(ui, "app-alert-dismiss", &close, 6);
                                    if close.clicked() {
                                        dismiss = true;
                                    }
                                },
                            );
                        });
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(message.clone())
                                    .size(12.5)
                                    .color(hub::TEXT),
                            )
                            .wrap(),
                        );
                    });
            });
        if dismiss {
            self.alert = None;
            self.alert_deadline = None;
            self.alert_shown = None;
        }
    }

    fn ui_onboarding(&mut self, ui: &mut egui::Ui) {
        if let Some(action) = onboarding::show(ui, &mut self.onboarding) {
            match action {
                Action::Validate => self.send_validate(),
                Action::Continue => self.continue_onboarding(),
            }
        }
    }

    /// Read `online-mode` once per focused server (not per frame): `None` on
    /// the first paint after a focus/config change.
    fn ensure_online_mode(&mut self) {
        if self.online_mode.is_none() {
            self.online_mode =
                Some(server_files::load_properties(&self.cfg.server_dir).online_mode);
        }
    }

    /// Dashboard: the selected sidebar tab. The hero card lives on Overview
    /// only, so the secondary tabs get the full viewport height. Moderation
    /// is a server command, so its buttons follow
    /// `controls_for(state).moderation`; the lists themselves render while
    /// offline because they are just files.
    fn ui_dashboard(&mut self, ui: &mut egui::Ui) {
        let suppress_confirm = self.close_flow.stopping() || self.close_flow.show_dialog();
        let engine_state = *self.handles.state.borrow();
        let telemetry = self.handles.telemetry.borrow().clone();

        // Mirror the shell-owned metadata the hero and info cards show.
        self.ensure_online_mode();
        self.dashboard.ram_mb = self.ram_mb;
        self.dashboard.online_mode = self.online_mode.unwrap_or(true);
        self.dashboard.java_label = match self.java_override {
            Some(m) => format!("Java {m} (override)"),
            None => match self.dashboard.versions.java_required() {
                Some(m) => format!("Java {m} (auto)"),
                None => "Auto".to_string(),
            },
        };

        let mut action = None;
        match self.dashboard.tab {
            dashboard::Tab::Overview => {
                // One-time startup commands so the Software card has a
                // target to show (request-once inside the state).
                for cmd in self.dashboard.versions.initial_commands() {
                    if self.handles.cmds.send(EngineCmd::Versions(cmd)).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                if let Some(cmd) = self.dashboard.versions.take_build_request() {
                    if self.handles.cmds.send(EngineCmd::Versions(cmd)).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                dashboard::overview_tab(
                    ui,
                    &mut self.dashboard,
                    self.last_info.as_deref(),
                    engine_state,
                    &telemetry,
                    &mut action,
                    suppress_confirm,
                );
            }
            dashboard::Tab::Console => {
                dashboard::console_tab(
                    ui,
                    &mut self.dashboard,
                    engine_state,
                    &mut action,
                    suppress_confirm,
                );
            }
            dashboard::Tab::Players => {
                let players = telemetry.players.clone();
                // First open (or after attach/workspace switch) syncs the
                // player files; any live join/leave re-reads them so the
                // known list picks up new names and persists as OFFLINE.
                let live_changed = self.dashboard.last_live_players != players;
                if live_changed {
                    self.dashboard.last_live_players = players.clone();
                }
                if (!self.dashboard.lists_synced && !self.dashboard.lists_loading) || live_changed {
                    self.dashboard.lists_loading = true;
                    if self.handles.cmds.send(EngineCmd::FetchLists).is_err() {
                        self.dashboard.lists_loading = false;
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                let mut commands = Vec::new();
                dashboard::players_tab(
                    ui,
                    &mut self.dashboard,
                    engine_state,
                    &players,
                    &mut commands,
                );
                for cmd in commands {
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
            }
            dashboard::Tab::Software => {
                let mut commands = Vec::new();
                dashboard::software_tab(
                    ui,
                    &mut self.dashboard.software,
                    engine_state,
                    &self.dashboard.versions.runtimes,
                    &mut commands,
                );
                for cmd in commands {
                    if let EngineCmd::SetEngine { engine } = &cmd {
                        self.dashboard.versions.set_project(engine);
                    }
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
            }
            dashboard::Tab::Versions => {
                // One-time startup commands, then a build request per
                // selection; both are request-once inside the state.
                for cmd in self.dashboard.versions.initial_commands() {
                    if self.handles.cmds.send(EngineCmd::Versions(cmd)).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                if let Some(cmd) = self.dashboard.versions.take_build_request() {
                    if self.handles.cmds.send(EngineCmd::Versions(cmd)).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                let mut commands = Vec::new();
                dashboard::versions_tab(
                    ui,
                    &mut self.dashboard.versions,
                    engine_state,
                    &mut commands,
                );
                if let Some(width) = self.dashboard.versions.take_rail_width_to_persist() {
                    self.set_versions_rail_width(width);
                }
                for cmd in commands {
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
            }
            dashboard::Tab::Content => {
                // One-time startup scan, then whatever the buttons asked for.
                for cmd in self.dashboard.content.initial_commands() {
                    if self.handles.cmds.send(EngineCmd::Content(cmd)).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                let mut commands = Vec::new();
                let engine = self.cfg.paper_project.clone();
                self.dashboard.content.mc_version = if self.dashboard.minecraft_version.is_empty() {
                    self.cfg.minecraft_version.clone()
                } else {
                    self.dashboard.minecraft_version.clone()
                };
                let action = dashboard::content_tab(
                    ui,
                    &mut self.dashboard.content,
                    engine_state,
                    std::path::Path::new(&self.dashboard.server_dir),
                    &engine,
                    &mut commands,
                );
                for cmd in commands {
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                match action {
                    Some(super::content::ContentAction::PickFiles) => {
                        let picks = rfd::FileDialog::new()
                            .add_filter("Content files", &["jar", "zip"])
                            .pick_files()
                            .unwrap_or_default();
                        for path in picks {
                            match super::content::route_unified_drop(&engine, &path) {
                                Ok(kind) => {
                                    self.dashboard.content.error = None;
                                    self.dashboard.content.loaded
                                        [super::content::kind_index(kind)] = true;
                                    self.dashboard.content.active_tab = kind;
                                    self.dashboard.content.search.clear();
                                    let cmd = EngineCmd::Content(super::worker::ContentCmd::Add {
                                        kind,
                                        path,
                                    });
                                    if self.handles.cmds.send(cmd).is_err() {
                                        self.alert =
                                            Some("Engine worker is not running".to_string());
                                    }
                                }
                                Err(err) => self.dashboard.content.error = Some(err),
                            }
                        }
                    }
                    Some(super::content::ContentAction::Reveal(dir)) => self.reveal_path(&dir),
                    None => {}
                }
            }
            dashboard::Tab::Worlds => {
                // One-time startup scan, then whatever the buttons asked for.
                for cmd in self.dashboard.worlds.initial_commands() {
                    if self.handles.cmds.send(EngineCmd::Worlds(cmd)).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                let mut commands = Vec::new();
                let action = dashboard::worlds_tab(
                    ui,
                    &mut self.dashboard.worlds,
                    engine_state,
                    &mut commands,
                );
                for cmd in commands {
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                match action {
                    Some(super::worlds::WorldsAction::Export(name)) => {
                        let dest = rfd::FileDialog::new()
                            .set_file_name(format!("{name}.zip"))
                            .add_filter("World zip", &["zip"])
                            .save_file();
                        if let Some(dest) = dest {
                            let cmd =
                                EngineCmd::Worlds(super::worker::WorldsCmd::Export { name, dest });
                            if self.handles.cmds.send(cmd).is_err() {
                                self.alert = Some("Engine worker is not running".to_string());
                            }
                        }
                    }
                    Some(super::worlds::WorldsAction::Import) => {
                        let pick = rfd::FileDialog::new()
                            .add_filter("World zip", &["zip"])
                            .pick_file();
                        if let Some(path) = pick {
                            let cmd = EngineCmd::Worlds(super::worker::WorldsCmd::Import(path));
                            if self.handles.cmds.send(cmd).is_err() {
                                self.alert = Some("Engine worker is not running".to_string());
                            }
                        }
                    }
                    None => {}
                }
            }
            dashboard::Tab::Files => {
                for cmd in self.dashboard.files.initial_commands() {
                    if self.handles.cmds.send(EngineCmd::Files(cmd)).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                let mut commands = Vec::new();
                dashboard::files_tab(ui, &mut self.dashboard.files, engine_state, &mut commands);
                for cmd in commands {
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
            }
            dashboard::Tab::Backups => {
                // One-time startup scan, then whatever the buttons asked for.
                for cmd in self.dashboard.backups.initial_commands() {
                    if self.handles.cmds.send(EngineCmd::Backups(cmd)).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
                let mut commands = Vec::new();
                dashboard::backups_tab(
                    ui,
                    &mut self.dashboard.backups,
                    engine_state,
                    &mut commands,
                );
                for cmd in commands {
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
            }
            dashboard::Tab::Settings => self.ui_settings(ui),
        }

        match action {
            None => {}
            Some(dashboard::Action::Send(cmd)) => {
                if self.handles.cmds.send(cmd).is_err() {
                    self.alert = Some("Engine worker is not running".to_string());
                }
            }
            // Overview's "Open Server Folder" button.
            Some(dashboard::Action::OpenFolder) => {
                let dir = PathBuf::from(&self.dashboard.server_dir);
                self.reveal_path(&dir);
            }
            // The header's ✎ editor: mirror the new hostname locally so the
            // badge flips this frame, then persist it through the worker.
            Some(dashboard::Action::SetPlayitDomain { domain }) => {
                self.dashboard.playit_domain = domain.clone();
                if self
                    .handles
                    .cmds
                    .send(EngineCmd::SetPlayitDomain { domain })
                    .is_err()
                {
                    self.alert = Some("Engine worker is not running".to_string());
                }
            }
        }
    }

    /// The Settings tab: the GUI-only Java override and the focused server's
    /// heap slider. Persists through [`App::set_java_override`] →
    /// `app_settings.toml` + `ConfigureJava`, and [`App::set_ram`] →
    /// `workspace.json` (via the worker) + `SetRam`.
    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        theme::card_full(ui, |ui| {
            ui.label(egui::RichText::new("Settings").size(18.0).strong());
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Java runtime").strong());
            ui.label(
                egui::RichText::new(
                    "The app picks the JDK matching the installed Minecraft version. \
                 Override it only if automatic selection picks wrong.",
                )
                .size(11.0)
                .color(theme::MUTED),
            );
            ui.add_space(4.0);
            let current = self.java_override;
            let selected_text = match current {
                None => "Auto (recommended)".to_string(),
                Some(m) => format!("Java {m}"),
            };
            let mut options = vec![(None, "Auto (recommended)".to_string())];
            for m in [8u32, 17, 21, 25] {
                options.push((Some(m), format!("Java {m}")));
            }
            if let Some(next) =
                theme::dropdown(ui, "java_override", 0.0, &selected_text, &current, options)
            {
                if next != current {
                    self.set_java_override(next);
                }
            }

            ui.add_space(14.0);
            ui.label(egui::RichText::new("Server memory").strong());
            ui.label(
                egui::RichText::new(
                    "Heap the server JVM is started with (-Xms/-Xmx) on its next \
                 start. The free edition allows 1–4 GB.",
                )
                .size(11.0)
                .color(theme::MUTED),
            );
            ui.add_space(4.0);
            let limits = crate::workspace::PlanLimits::free();
            let (changed, drag_stopped, dragged) = ram_slider(
                ui,
                &mut self.ram_mb,
                limits.min_ram_mb,
                limits.max_ram_mb,
                512,
            );
            // Commit on release or keyboard step — never once per drag frame,
            // and never for a release that changed nothing (each commit
            // writes `workspace.json`).
            if (drag_stopped || (changed && !dragged)) && self.ram_mb != self.ram_applied {
                self.set_ram(self.ram_mb);
            }
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("-Xms{}M -Xmx{}M", self.ram_mb, self.ram_mb))
                    .size(11.0)
                    .color(theme::MUTED),
            );
            ui.add_space(8.0);
            if let Some(preset) =
                ram_preset_chips(ui, self.ram_mb, limits.min_ram_mb, limits.max_ram_mb)
            {
                self.ram_mb = preset;
                if self.ram_mb != self.ram_applied {
                    self.set_ram(self.ram_mb);
                }
            }

            ui.add_space(14.0);
            ui.label(egui::RichText::new("Authentication").strong());
            // Read once per focused server (not per frame); `None` on the
            // first paint after a focus/config change.
            self.ensure_online_mode();
            let online = self.online_mode.unwrap_or(true);
            let mut next = online;
            egui::Frame::new()
                .fill(theme::SURFACE.gamma_multiply(0.55))
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(egui::CornerRadius::same(7))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Minecraft Authentication (Online Mode)").strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::toggle_switch(ui, "server-settings-auth", online).clicked() {
                                next = !online;
                            }
                        });
                    });
                    ui.label(
                        egui::RichText::new(
                            "Disable this if you or your friends are playing on a cracked / \
                         offline Minecraft launcher.",
                        )
                        .size(11.0)
                        .color(theme::MUTED),
                    );
                });
            if next != online {
                self.set_online_mode(next);
            }
            if let Some(note) = &self.settings_note {
                ui.label(egui::RichText::new(note).size(11.0).color(theme::GREEN));
            }
            let engine_state = *self.handles.state.borrow();
            if self.online_mode_restart_note && engine_state == ServerState::Online {
                ui.label(
                    egui::RichText::new(
                        "Restart the server for authentication changes to take effect.",
                    )
                    .size(11.0)
                    .color(theme::AMBER),
                );
            }
            // A note about an offline server is stale by definition: the
            // next boot applies it.
            if engine_state != ServerState::Online {
                self.online_mode_restart_note = false;
            }
        });
    }

    /// Flip `online-mode` in `server.properties`. The existing load → modify
    /// → save path keeps every other key and comment intact, so only the one
    /// managed line changes.
    fn set_online_mode(&mut self, value: bool) {
        let mut props = server_files::load_properties(&self.cfg.server_dir);
        props.online_mode = value;
        if let Err(e) = server_files::save_properties(&self.cfg.server_dir, &props) {
            self.settings_note = Some(format!("Could not save online-mode: {e}"));
            self.online_mode = Some(!value);
            return;
        }
        self.online_mode = Some(value);
        self.settings_note = Some(format!("Saved online-mode={value} to server.properties"));
        if *self.handles.state.borrow() == ServerState::Online {
            self.online_mode_restart_note = true;
        }
    }

    // -- Home & Projects ----------------------------------------------------

    /// Turn the 500 ms hub snapshot ticker on exactly when the hub screen is
    /// visible. Called once per frame; the send happens only on a transition,
    /// so tests that never render never generate hub traffic.
    fn sync_hub_mode(&mut self) {
        let want = self.screen == Screen::Hub;
        if want == self.hub_mode {
            return;
        }
        self.hub_mode = want;
        if self
            .handles
            .cmds
            .send(EngineCmd::HubMode { on: want })
            .is_err()
            && want
        {
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Back to Home & Projects. Deliberately sends nothing: navigating away
    /// from a dashboard must never stop or restart a server.
    fn go_home(&mut self) {
        self.screen = Screen::Hub;
        self.hub.pending = None;
        self.hub.reset_card_highlight();
    }

    /// Attach the dashboard to one project card and switch screens. The
    /// worker answers with `Attached`, which swaps the live receivers.
    fn open_dashboard(&mut self, slug: String) {
        if self
            .handles
            .cmds
            .send(EngineCmd::Focus { slug: slug.clone() })
            .is_err()
        {
            self.alert = Some("Engine worker is not running".to_string());
            return;
        }
        self.nav_slug = Some(slug);
        self.screen = Screen::Dashboard;
        self.dashboard.initial_loading = true;
    }

    // -- Back / Forward navigation history ---------------------------------

    fn current_location(&self) -> Option<Location> {
        match self.screen {
            Screen::Hub => Some(Location::Hub(self.hub.tab)),
            Screen::Dashboard => Some(Location::Dashboard {
                slug: self
                    .nav_slug
                    .clone()
                    .or_else(|| self.dashboard.console_slug.clone()),
                tab: self.dashboard.tab,
            }),
            Screen::Onboarding => None,
        }
    }

    fn reset_nav_history(&mut self, location: Location) {
        self.nav_history.clear();
        self.nav_history.push(location.clone());
        self.nav_index = 0;
        self.nav_last = Some(location);
    }

    /// Record any screen/tab change made directly by panes or messages. A
    /// new location truncates the forward stack; consecutive duplicates are
    /// ignored.
    fn sync_nav_history(&mut self) {
        let Some(location) = self.current_location() else {
            return;
        };
        if self.nav_last.as_ref() == Some(&location) {
            return;
        }
        if self.nav_history.get(self.nav_index) == Some(&location) {
            self.nav_last = Some(location);
            return;
        }
        self.nav_history.truncate(self.nav_index + 1);
        if self.nav_history.last() != Some(&location) {
            self.nav_history.push(location.clone());
            self.nav_index = self.nav_history.len() - 1;
        }
        self.nav_last = Some(location);
    }

    fn can_go_back(&self) -> bool {
        self.nav_index > 0 && self.nav_index < self.nav_history.len()
    }

    fn can_go_forward(&self) -> bool {
        self.nav_index + 1 < self.nav_history.len()
    }

    /// Move to a history location. Returns false when the worker could not
    /// take the focus command, leaving the cursor untouched.
    fn apply_location(&mut self, location: Location) -> bool {
        match &location {
            Location::Hub(tab) => {
                let tab = *tab;
                self.screen = Screen::Hub;
                self.hub.pending = None;
                if tab == hub::HubTab::Projects {
                    self.hub.reset_card_highlight();
                }
                self.open_tab(tab);
                self.nav_last = Some(location.clone());
                true
            }
            Location::Dashboard { slug, tab } => {
                let tab = *tab;
                if let Some(slug) = slug {
                    if self.dashboard.console_slug.as_deref() != Some(slug.as_str())
                        && self
                            .handles
                            .cmds
                            .send(EngineCmd::Focus { slug: slug.clone() })
                            .is_err()
                    {
                        self.alert = Some("Engine worker is not running".to_string());
                        return false;
                    }
                    if self.dashboard.console_slug.as_deref() != Some(slug.as_str()) {
                        self.dashboard.initial_loading = true;
                    }
                    self.nav_slug = Some(slug.clone());
                }
                self.dashboard.tab = tab;
                self.screen = Screen::Dashboard;
                self.nav_last = Some(location.clone());
                true
            }
        }
    }

    fn nav_back(&mut self) {
        if self.nav_index == 0 || self.nav_index >= self.nav_history.len() {
            return;
        }
        let target = self.nav_history[self.nav_index - 1].clone();
        if self.apply_location(target) {
            self.nav_index -= 1;
        }
    }

    fn nav_forward(&mut self) {
        if self.nav_index + 1 >= self.nav_history.len() {
            return;
        }
        let target = self.nav_history[self.nav_index + 1].clone();
        if self.apply_location(target) {
            self.nav_index += 1;
        }
    }

    /// Translate one hub action into an engine command (or a screen change).
    fn dispatch_hub(&mut self, action: hub::Action) {
        match action {
            hub::Action::Open(slug) => self.open_dashboard(slug),
            // Reveal the server folder in the OS file manager.
            hub::Action::Reveal(slug) => self.reveal_folder(&slug),
            // An explicit path (e.g. `<workspace>/tools/`): reveal as-is.
            hub::Action::RevealPath(path) => {
                self.reveal_path(std::path::Path::new(&path));
            }
            hub::Action::SetTab(tab) => self.open_tab(tab),
            hub::Action::RescanBackups => self.refresh_backups(),
            hub::Action::ScanJava => self.scan_java(),
            hub::Action::ScanTemurin => self.scan_temurin(),
            hub::Action::BrowseJava => self.browse_java(false),
            hub::Action::BrowseTemurin => self.browse_java(true),
            hub::Action::Refresh => {
                self.hub.playit_installed = self.hub.workspace.shared_playit().is_some();
                self.hub.refreshing = true;
                if self.handles.cmds.send(EngineCmd::RefreshHub).is_err() {
                    self.hub.refreshing = false;
                    self.alert = Some("Engine worker is not running".to_string());
                }
            }
            // Cheap local fast-fails first; the worker re-checks everything
            // and its error comes back through `WorkerMsg::Error`.
            hub::Action::RelocateWorkspace(path) => {
                self.hub.settings.error.clear();
                if self.hub.cards.iter().any(|c| c.online()) {
                    self.hub.settings.error =
                        "Stop every server before moving the workspace root.".to_string();
                } else if !PathBuf::from(path.trim()).is_dir() {
                    self.hub.settings.error = format!("{} is not a folder.", path.trim());
                } else if let Some(cmd) = hub_command(&hub::Action::RelocateWorkspace(path)) {
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
            }
            hub::Action::OpenCreate => {
                let create = &mut self.hub.create;
                create.open = true;
                create.error.clear();
                create.versions_loading = true;
                create.runtimes_scanned = false;
                // Populate the version picker and the `Java N ✓` badge.
                let engine = create.engine.clone();
                if self
                    .handles
                    .cmds
                    .send(EngineCmd::HubVersions { engine })
                    .is_err()
                {
                    self.alert = Some("Engine worker is not running".to_string());
                }
                if self
                    .handles
                    .cmds
                    .send(EngineCmd::Versions(VersionsCmd::ScanJava))
                    .is_err()
                {
                    self.alert = Some("Engine worker is not running".to_string());
                }
            }
            // One unified import path: the Migration Assistant. Opens the
            // pane and the folder picker together instead of the legacy
            // single-server onboarding wizard (which never registered the
            // folder in `workspace.json`).
            hub::Action::OpenImport => {
                self.open_tab(hub::HubTab::Migration);
                self.hub.migration.error.clear();
                if !self.hub.at_cap() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        self.hub.migration.path = folder.to_string_lossy().into_owned();
                        self.hub.migration.scan = None;
                        self.hub.migration.scanning = true;
                        if self
                            .handles
                            .cmds
                            .send(EngineCmd::ScanFolder { path: folder })
                            .is_err()
                        {
                            self.hub.migration.scanning = false;
                            self.alert = Some("Engine worker is not running".to_string());
                        }
                    }
                }
            }
            // The claim helper's live status belongs to the setup card.
            hub::Action::ClaimPlayit => {
                self.hub.playit.claiming = true;
                self.hub.playit.error.clear();
                if self.handles.cmds.send(EngineCmd::PlayitClaim).is_err() {
                    self.hub.playit.claiming = false;
                    self.alert = Some("Engine worker is not running".to_string());
                }
            }
            hub::Action::OpenUrl(url) => self.open_url(&url),
            hub::Action::RemoveWorkspace { path, delete_files } => {
                if self.hub.cards.iter().any(|c| c.online()) {
                    self.alert = Some(
                        "Stop every running server before removing or deleting this workspace."
                            .to_string(),
                    );
                } else if self
                    .handles
                    .cmds
                    .send(EngineCmd::RemoveWorkspace {
                        path: PathBuf::from(path),
                        delete_files,
                    })
                    .is_err()
                {
                    self.alert = Some("Engine worker is not running".to_string());
                }
            }
            other => {
                if let Some(cmd) = hub_command(&other) {
                    if self.handles.cmds.send(cmd).is_err() {
                        self.alert = Some("Engine worker is not running".to_string());
                    }
                }
            }
        }
    }

    /// Switch hub panes, refreshing whichever disk-derived state the pane
    /// shows first (the panes themselves stay free of filesystem access).
    fn open_tab(&mut self, tab: hub::HubTab) {
        if tab == self.hub.tab {
            return;
        }
        if tab == hub::HubTab::Projects {
            self.hub.reset_card_highlight();
        }
        if tab != hub::HubTab::Settings {
            self.hub.settings.removal = None;
        }
        self.hub.tab = tab;
        match tab {
            hub::HubTab::Runtimes => {
                if !self.hub.runtimes.scanning_java {
                    self.scan_java();
                }
                if !self.hub.runtimes.loading {
                    self.request_jdk_rows();
                }
            }
            hub::HubTab::Tunnels => {
                self.hub.playit_installed = self.hub.workspace.shared_playit().is_some();
            }
            hub::HubTab::Backups => self.refresh_backups(),
            hub::HubTab::Settings => {
                self.hub.settings.root_edit = self.hub.workspace.path.display().to_string();
            }
            hub::HubTab::Projects | hub::HubTab::Migration => {}
        }
    }

    /// Re-walk `<workspace>/backups/` for every card's snapshot folders —
    /// on the worker. The recursive walk (plus every `snapshot.json` read)
    /// used to run here, freezing the UI for the whole scan; the pane now
    /// spins until `HubBackups` arrives.
    fn refresh_backups(&mut self) {
        let servers: Vec<(String, String)> = self
            .hub
            .cards
            .iter()
            .map(|card| (card.slug.clone(), card.name.clone()))
            .collect();
        self.hub.backups_loading = true;
        if self
            .handles
            .cmds
            .send(EngineCmd::HubBackups { servers })
            .is_err()
        {
            self.hub.backups_loading = false;
            self.alert = Some("Engine worker is not running".to_string());
        }
    }

    /// Show a server's folder in the OS file manager (card `•••` menu).
    fn reveal_folder(&mut self, slug: &str) {
        let dir = self
            .hub
            .cards
            .iter()
            .find(|c| c.slug == slug)
            .map(|card| self.hub.workspace.path.join(&card.directory));
        let Some(dir) = dir else {
            self.alert = Some(format!("Unknown server '{slug}'"));
            return;
        };
        self.reveal_path(&dir);
    }

    /// Show `dir` in the OS file manager.
    fn reveal_path(&mut self, dir: &std::path::Path) {
        // `hidden_command`: explorer is a console child on some systems and
        // would flash a terminal over the app without CREATE_NO_WINDOW.
        let spawned = if cfg!(windows) {
            crate::cmd::hidden_command("explorer")
                .arg(dir)
                .spawn()
                .is_ok()
        } else {
            crate::cmd::hidden_command("xdg-open")
                .arg(dir)
                .spawn()
                .is_ok()
        };
        if !spawned {
            self.alert = Some(format!("Could not open {}", dir.display()));
        }
    }

    /// Open `url` in the system browser (playit.gg download / tunnels / claim
    /// pages). Same hidden-spawn idiom as [`Self::reveal_path`].
    fn open_url(&mut self, url: &str) {
        // `explorer <url>` hands the URL to the default browser on Windows;
        // `xdg-open` does the same off it.
        let spawned = if cfg!(windows) {
            crate::cmd::hidden_command("explorer")
                .arg(url)
                .spawn()
                .is_ok()
        } else {
            crate::cmd::hidden_command("xdg-open")
                .arg(url)
                .spawn()
                .is_ok()
        };
        if !spawned {
            self.alert = Some(format!("Could not open {url}"));
        }
    }

    /// The hub screen: the active pane, then whatever actions it produced.
    fn ui_hub(&mut self, ui: &mut egui::Ui) {
        let actions = match self.hub.tab {
            hub::HubTab::Projects => hub::projects(ui, &mut self.hub),
            hub::HubTab::Migration => hub::migration(ui, &mut self.hub),
            hub::HubTab::Runtimes => hub::runtimes(ui, &mut self.hub),
            hub::HubTab::Tunnels => hub::tunnels(ui, &mut self.hub),
            hub::HubTab::Backups => hub::backups(ui, &mut self.hub),
            hub::HubTab::Settings => hub::settings(ui, &mut self.hub),
        };
        for action in actions {
            self.dispatch_hub(action);
        }
    }

    /// Engine state the close dialog reasons about. On the hub the focused
    /// watch would describe one server, so the card grid decides instead.
    fn close_engine_state(&mut self) -> ServerState {
        if self.screen == Screen::Hub {
            if self.hub.cards.iter().any(|c| c.online()) {
                ServerState::Online
            } else {
                ServerState::Offline
            }
        } else {
            *self.handles.state.borrow_and_update()
        }
    }

    /// Ruling 8: veto a close while the engine isn't OFFLINE and offer the
    /// three-way dialog; the single-close guard lives in [`CloseFlow`].
    /// Runs every frame on both screens — the server can be running while
    /// the wizard is open (navigating never stops it).
    fn handle_close_request(&mut self, ctx: &egui::Context) {
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        let engine_state = self.close_engine_state();
        if let Some(cmd) =
            close_viewport_command(self.close_flow.on_frame(close_requested, engine_state))
        {
            ctx.send_viewport_cmd(cmd);
        }

        if self.close_flow.show_dialog() {
            if let Some(choice) = dashboard::close_dialog(ctx) {
                match self.close_flow.choose(choice) {
                    Some(CloseCommand::SendStop) => {
                        // On the hub "stop" means *every* server: the dialog
                        // says "N servers running", so one focused stop would
                        // leave children behind.
                        let cmd = if self.screen == Screen::Hub {
                            EngineCmd::StopAll
                        } else {
                            EngineCmd::Lifecycle(Lifecycle::Stop)
                        };
                        if self.handles.cmds.send(cmd).is_err() {
                            // Worker gone: the stop can never complete. Drop
                            // the wait and re-open the 3-way dialog instead
                            // of leaving the window unclosable.
                            self.close_flow.abandon_stop();
                            self.alert = Some("Engine worker is not running".to_string());
                        }
                    }
                    Some(CloseCommand::SendClose) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    None => {}
                }
            }
        }

        // Feedback while Stop-and-exit waits for OFFLINE; past the deadline
        // the user gets an escape so a failed/queued stop can't trap them.
        if self.close_flow.stopping() {
            if self.close_flow.stopping_overdue(std::time::Instant::now()) {
                if let Some(choice) = dashboard::stopping_dialog(ctx) {
                    match choice {
                        StoppingChoice::CloseAnyway => {
                            if let Some(CloseCommand::SendClose) = self.close_flow.close_anyway() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                        StoppingChoice::KeepWaiting => self.close_flow.keep_waiting(),
                    }
                }
            } else {
                egui::Area::new(egui::Id::unique("close-stopping-note"))
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 56.0))
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label("Stopping server before exit…");
                        });
                    });
            }
        }
    }
}

/// Pure mapping from a hub action to the engine command it stands for.
/// `None` for the actions that only move the shell (open a dashboard, switch
/// pane, open the create panel) — extracted so the wiring is testable
/// without a worker thread.
fn hub_command(action: &hub::Action) -> Option<EngineCmd> {
    match action {
        hub::Action::Start(slug) => Some(EngineCmd::HubStart { slug: slug.clone() }),
        hub::Action::Stop(slug) => Some(EngineCmd::HubStop { slug: slug.clone() }),
        hub::Action::Restart(slug) => Some(EngineCmd::HubLifecycle {
            slug: slug.clone(),
            action: Lifecycle::Restart,
        }),
        hub::Action::Pause(slug) => Some(EngineCmd::HubLifecycle {
            slug: slug.clone(),
            action: Lifecycle::Pause,
        }),
        hub::Action::Resume(slug) => Some(EngineCmd::HubLifecycle {
            slug: slug.clone(),
            action: Lifecycle::Resume,
        }),
        // Unlink keeps the files; delete also removes a managed folder.
        hub::Action::Unlink(slug) => Some(EngineCmd::DeleteServer {
            slug: slug.clone(),
            purge: false,
        }),
        hub::Action::Delete(slug) => Some(EngineCmd::DeleteServer {
            slug: slug.clone(),
            purge: true,
        }),
        hub::Action::SwitchWorkspace(name) => {
            Some(EngineCmd::SwitchWorkspace { name: name.clone() })
        }
        hub::Action::CreateWorkspace(name) => {
            Some(EngineCmd::CreateWorkspace { name: name.clone() })
        }
        hub::Action::Refresh => Some(EngineCmd::RefreshHub),
        // The create panel's form: version browsing + provision/install.
        hub::Action::FetchVersions(engine) => {
            Some(EngineCmd::HubVersions { engine: engine.clone() })
        }
        hub::Action::FetchBuilds { engine, mc } => Some(EngineCmd::HubBuilds {
            engine: engine.clone(),
            mc: mc.clone(),
        }),
        hub::Action::Create(request) => Some(EngineCmd::CreateServer {
            request: request.clone(),
        }),
        // The Migration Assistant + the hub's global panes.
        hub::Action::ScanFolder(path) => Some(EngineCmd::ScanFolder {
            path: PathBuf::from(path),
        }),
        hub::Action::Migrate(request) => Some(EngineCmd::ImportServer {
            request: request.clone(),
        }),
        hub::Action::DownloadJdk(major) => {
            Some(EngineCmd::Versions(VersionsCmd::DownloadJdk { major: *major }))
        }
        // Cancels whichever JDK download the job guard is holding; the
        // major is just the row that asked.
        hub::Action::CancelJdk(_) => Some(EngineCmd::Versions(VersionsCmd::CancelJdk)),
        hub::Action::RemoveJdk(major) => {
            Some(EngineCmd::Versions(VersionsCmd::RemoveJdk { major: *major }))
        }
        hub::Action::ScanJava => Some(EngineCmd::Versions(VersionsCmd::ScanJava)),
        hub::Action::ScanTemurin => Some(EngineCmd::Versions(VersionsCmd::ScanTemurin)),
        hub::Action::SetPlayit(slug, on) => Some(EngineCmd::SetPlayit {
            slug: slug.clone(),
            on: *on,
        }),
        // Guided Playit setup: a copy into `<workspace>/tools/` (worker side).
        hub::Action::ScanImportPlayit => Some(EngineCmd::PlayitImport { src: None }),
        hub::Action::ImportPlayit(path) => Some(EngineCmd::PlayitImport {
            src: Some(PathBuf::from(path)),
        }),
        hub::Action::RelocateWorkspace(path) => Some(EngineCmd::RelocateWorkspace {
            path: path.clone(),
        }),
        hub::Action::Open(_)
        | hub::Action::Reveal(_)
        // A literal path reveal (e.g. the shared tools/ folder): opened
        // directly in `dispatch_hub`, no engine round-trip.
        | hub::Action::RevealPath(_)
        | hub::Action::SetTab(_)
        | hub::Action::OpenCreate
        | hub::Action::OpenImport
        // Claim spawn + URL opening run locally in `dispatch_hub`.
        | hub::Action::ClaimPlayit
        | hub::Action::OpenUrl(_)
        // Handled locally in `dispatch_hub` (a plain disk rescan / file dialog).
        | hub::Action::RescanBackups
        | hub::Action::BrowseJava
        | hub::Action::BrowseTemurin
        // Handled locally in `dispatch_hub` (guarded destructive workspace action).
        | hub::Action::RemoveWorkspace { .. } => None,
    }
}

/// Map a close tick to the viewport command the shell sends (ruling 8).
/// Extracted so the wiring is unit-testable without a window.
fn close_viewport_command(tick: CloseTick) -> Option<egui::ViewportCommand> {
    match tick {
        CloseTick::Nothing => None,
        CloseTick::Veto => Some(egui::ViewportCommand::CancelClose),
        CloseTick::CloseNow => Some(egui::ViewportCommand::Close),
    }
}

/// True when two (folder, jar) pairs point at the same server. Canonicalizes
/// when both paths exist so a trailing separator or a different spelling of
/// the same folder still counts as "no change" (and keeps the live worker).
fn same_server_target(
    a_dir: &std::path::Path,
    a_jar: &str,
    b_dir: &std::path::Path,
    b_jar: &str,
) -> bool {
    if a_jar != b_jar {
        return false;
    }
    match (a_dir.canonicalize(), b_dir.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a_dir == b_dir,
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // egui 0.38 makes plain labels text-selectable, and a selectable
        // label swallows the click meant for the card or row underneath it.
        // Nothing in this app selects label text, so opt out app-wide.
        ui.style_mut().interaction.selectable_labels = false;
        self.poll_messages();
        self.sync_nav_history();
        // Console keeps filling on every screen (review fix): lines logged
        // while the wizard is open are not lost. Playit status is folded in
        // from the same stream.
        dashboard::drain_logs_observed(&mut self.dashboard, &mut self.handles.logs);
        // Clear the transient Info line when the engine state actually
        // changes, so it can never show a lying state (review fix).
        let engine_state = *self.handles.state.borrow();
        if self.last_state != Some(engine_state) {
            self.last_state = Some(engine_state);
            self.last_info = None;
        }
        let ctx = ui.ctx().clone();
        // Ruling 7, refined: the rolling 500 ms repaint advances
        // uptime/telemetry while the server runs; a fully idle app schedules
        // no repaint and parks near 0 % CPU. Transient UI (toasts, the
        // Copied! badge, spinners) schedules its own expiry/animation.
        if engine_state != ServerState::Offline {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        self.dashboard.engine_state = engine_state;
        // The hub ticker follows the screen: on while Home & Projects is
        // visible, off everywhere else. Once per transition, never per frame.
        self.sync_hub_mode();
        self.handle_close_request(&ctx);

        chrome::handle_resize_edges(ui);
        let show_sidebar = self.screen != Screen::Onboarding;
        let can_back = self.can_go_back();
        let can_forward = self.can_go_forward();
        if let Some(action) =
            chrome::title_bar(ui, &mut self.sidebar, show_sidebar, can_back, can_forward)
        {
            match action {
                chrome::NavAction::Back => self.nav_back(),
                chrome::NavAction::Forward => self.nav_forward(),
            }
            self.sync_hub_mode();
        }

        let content_rect = ctx.content_rect();
        let divider_top = content_rect.top() + chrome::TITLE_BAR_HEIGHT;
        let divider_bottom = content_rect.bottom();

        if show_sidebar {
            let start_width = self.sidebar.current_width();
            let handle_rect = egui::Rect::from_center_size(
                egui::pos2(
                    content_rect.left() + start_width + SHELL_GAP * 0.5,
                    (divider_top + divider_bottom) * 0.5,
                ),
                egui::vec2(
                    sidebar::DIVIDER_HIT_WIDTH,
                    (divider_bottom - divider_top).max(0.0),
                ),
            );
            let divider = ui.interact(
                handle_rect,
                egui::Id::unique("app-sidebar-divider"),
                egui::Sense::drag(),
            );
            if divider.hovered() || divider.dragged() {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let mut dragging = false;
            if divider.drag_started() {
                self.sidebar.begin_drag();
            }
            if divider.dragged() {
                if let Some(total) = divider.total_drag_delta() {
                    self.sidebar.drag_to(total.x);
                }
                dragging = true;
            }
            if divider.drag_stopped() {
                self.sidebar.end_drag();
            }
            let sidebar_width = self.sidebar.visible_width(&ctx, dragging);
            let layout = self.sidebar.layout(sidebar_width);

            if self.screen == Screen::Hub {
                let online = self.hub.counts().online;
                let mut picked = None;
                egui::Panel::left("hub-nav")
                    .resizable(false)
                    .exact_size(sidebar_width)
                    .show_separator_line(false)
                    .frame(
                        egui::Frame::new()
                            .fill(theme::SHELL)
                            .inner_margin(egui::Margin::symmetric(12, 12)),
                    )
                    .show(ui, |ui| {
                        picked = hub::sidebar(ui, &mut self.hub, online, layout);
                    });
                if let Some(action) = picked {
                    self.dispatch_hub(action);
                }
            } else if self.screen == Screen::Dashboard {
                let mut go_home = false;
                egui::Panel::left("nav")
                    .resizable(false)
                    .exact_size(sidebar_width)
                    .show_separator_line(false)
                    .frame(
                        egui::Frame::new()
                            .fill(theme::SHELL)
                            .inner_margin(egui::Margin::symmetric(12, 12)),
                    )
                    .show(ui, |ui| {
                        go_home = dashboard::nav(ui, &mut self.dashboard, layout);
                    });
                if go_home {
                    // No stop, no respawn: the child process keeps running and
                    // only the focus moves (plan C2).
                    self.go_home();
                }
            }
        }
        if let Some(width) = self.sidebar.take_width_to_persist() {
            self.set_sidebar_width(width);
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::SHELL)
                    .inner_margin(egui::Margin {
                        left: SHELL_GAP as i8,
                        right: SHELL_GAP as i8,
                        top: SHELL_TOP as i8,
                        bottom: SHELL_GAP as i8,
                    }),
            )
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(theme::MAIN_SURFACE)
                    .stroke(egui::Stroke::new(1.0, theme::MAIN_BORDER))
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                        ui.set_min_size(ui.available_size());
                        self.alert_banner(ui);
                        match self.screen {
                            Screen::Onboarding => self.ui_onboarding(ui),
                            Screen::Hub => self.ui_hub(ui),
                            Screen::Dashboard => self.ui_dashboard(ui),
                        }
                    });
            });
        self.sync_nav_history();
        theme::modal_backdrop_tick(&ctx);
    }
}

// ---------------------------------------------------------------------------
// validated_at timestamp (no date crate)
// ---------------------------------------------------------------------------

/// UTC timestamp in RFC 3339 shape (`2026-12-08T14:03:05Z`) for
/// `AppSettings::validated_at`. Chrono-free by design: `SystemTime` →
/// civil days via Howard Hinnant's `civil_from_days`, then hand-formatted.
fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0); // clock before 1970 — degenerate but never panics
    format_rfc3339(secs)
}

/// Format unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
fn format_rfc3339(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let (hour, min, sec) = (
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60,
    );
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Days since 1970-01-01 → (year, month, day); the inverse of Hinnant's
/// `days_from_civil` (integer division truncates toward zero, matching the
/// reference algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::thread;
    use std::time::{Duration, Instant};

    /// Generous but finite: pump loops turn a hang into a panic.
    const WAIT: Duration = Duration::from_secs(10);

    /// A folder that passes every deterministic check (java is on PATH here).
    fn valid_folder() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().expect("temp dir");
        fs::write(tmp.path().join("server.jar"), "").expect("write server.jar");
        fs::write(tmp.path().join("eula.txt"), "eula=true\n").expect("write eula.txt");
        tmp
    }

    fn settings(server_dir: &std::path::Path) -> AppSettings {
        AppSettings {
            server_dir: server_dir.to_path_buf(),
            jar_name: "server.jar".to_string(),
            validated_at: "2026-12-08T00:00:00Z".to_string(),
            java_override: None,
            versions_rail_width: None,
            sidebar_width: None,
        }
    }

    /// Config whose `config_dir` is `cfg_dir`: `with_defaults` derives
    /// config_dir from the server folder's parent, so fixtures nest the
    /// (possibly nonexistent) server folder inside it.
    fn config_in(cfg_dir: &std::path::Path) -> Config {
        let server = cfg_dir.join("server");
        fs::create_dir_all(&server).expect("fixture server folder");
        Config::with_defaults(server, "server.jar".to_string())
    }

    /// Drain worker messages until `done` holds or WAIT elapses.
    fn pump(app: &mut App, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            app.poll_messages();
            if done(app) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not answer within {WAIT:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    // -- Startup routing (plan Step 1 / ruling 3) --------------------------

    #[test]
    fn no_settings_lands_directly_on_the_hub() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        // No app_settings.toml anywhere near config_dir.

        let app = App::build(config_in(cfg_dir.path()), egui::Context::default());

        assert_eq!(app.screen, Screen::Hub, "first run opens the server menu");
        assert!(!app.onboarding.busy, "startup never validates");
        assert!(app.onboarding.report.is_none());
        assert!(app.onboarding.path.is_empty());
    }

    #[test]
    fn passing_startup_settings_route_straight_to_the_hub() {
        let folder = valid_folder();
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let cfg = config_in(cfg_dir.path());
        save_settings(&settings_path(&cfg.config_dir), &settings(folder.path()))
            .expect("write settings");

        let app = App::build(cfg, egui::Context::default());
        // Saved settings must never flash the validation wizard…
        assert_eq!(
            app.screen,
            Screen::Hub,
            "saved settings land on Home & Projects"
        );
        assert!(!app.onboarding.busy, "no startup validation runs");
        assert!(app.onboarding.report.is_none());
        assert!(
            app.onboarding.path.is_empty(),
            "the wizard's box is filled only when the wizard is opened"
        );

        // …and the moderation lists are prefetched instead (the old
        // validate → Hub hop used to dispatch this), so the rail is warm
        // on the first dashboard open.
        let mut prefetched = false;
        while let Ok(msg) = app.handles.msgs.recv_timeout(WAIT) {
            if matches!(msg, WorkerMsg::Lists { .. }) {
                prefetched = true;
                break;
            }
        }
        assert!(prefetched, "startup prefetches the moderation lists");
    }

    #[test]
    fn failing_startup_settings_still_land_on_the_hub() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let missing = cfg_dir.path().join("no-such-server");
        let cfg = config_in(cfg_dir.path());
        save_settings(&settings_path(&cfg.config_dir), &settings(&missing))
            .expect("write settings");

        let app = App::build(cfg, egui::Context::default());

        assert_eq!(
            app.screen,
            Screen::Hub,
            "a stale folder must never trap startup in the wizard"
        );
        assert!(!app.onboarding.busy, "startup never validates");
        assert!(app.onboarding.report.is_none());
        assert!(app.onboarding.path.is_empty());
    }

    // -- Alert line (ruling 6) ---------------------------------------------

    #[test]
    fn worker_errors_surface_in_the_alert_line() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        // server folder doesn't exist → Lifecycle(Start) fails its config
        // validation immediately, answering with WorkerMsg::Error.
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());

        app.handles
            .cmds
            .send(EngineCmd::Lifecycle(worker::Lifecycle::Start))
            .expect("worker alive");

        pump(&mut app, |a| a.alert.is_some());
        assert!(!app.alert.as_deref().unwrap_or_default().is_empty());
    }

    // -- Disk-derived pane catalogs (UI freeze fix) ------------------------

    /// Opening the Runtimes pane must dispatch the recursive JDK-tree walk
    /// to the worker — `jdk_rows` used to run here, on the UI thread,
    /// freezing the app for the whole scan.
    #[test]
    fn the_runtimes_catalog_is_walked_on_the_worker() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());

        app.open_tab(hub::HubTab::Runtimes);

        assert!(
            app.hub.runtimes.loading,
            "opening the pane must ask the worker, not walk the disk here"
        );
        assert!(
            app.hub.runtimes.scanning_java,
            "opening the pane also re-scans system Java"
        );
        pump(&mut app, |a| {
            !a.hub.runtimes.loading && !a.hub.runtimes.scanning_java
        });
        assert!(
            !app.hub.runtimes.rows.is_empty(),
            "the worker's catalog rows land in the pane"
        );
        assert!(
            app.hub.runtimes.rows.iter().all(|r| !r.installed),
            "a fresh temp workspace has no installed JDKs"
        );
    }

    /// Re-clicking the active Runtimes tab must be a no-op: opening it once
    /// kicks the Java + catalog scans, but a second selection while already
    /// active must not respawn them.
    #[test]
    fn re_clicking_the_active_runtimes_tab_does_not_retrigger_scans() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        // Let the startup one-shot ScanJava land first so its state does not
        // blur the pane-entry assertion below.
        pump(&mut app, |a| a.hub.runtimes.scanned);
        assert_eq!(app.hub.tab, hub::HubTab::Projects);
        assert!(!app.hub.runtimes.scanning_java);
        assert!(!app.hub.runtimes.loading);

        app.dispatch_hub(hub::Action::SetTab(hub::HubTab::Runtimes));
        assert_eq!(app.hub.tab, hub::HubTab::Runtimes);
        assert!(
            app.hub.runtimes.scanning_java,
            "the first activation triggers the initial Java auto-scan"
        );
        assert!(
            app.hub.runtimes.loading,
            "the first activation asks the worker for the runtime catalog"
        );
        pump(&mut app, |a| {
            !a.hub.runtimes.scanning_java && !a.hub.runtimes.loading
        });

        // Re-clicking the active sidebar item emits no SetTab action (covered
        // headlessly in hub.rs), and even a repeated SetTab is ignored here.
        app.dispatch_hub(hub::Action::SetTab(hub::HubTab::Runtimes));
        assert_eq!(app.hub.tab, hub::HubTab::Runtimes);
        assert!(
            !app.hub.runtimes.scanning_java && !app.hub.runtimes.loading,
            "re-clicking Java Runtimes while active must not spawn another scan"
        );
    }

    #[test]
    fn back_and_forward_walk_visited_hub_pages_without_duplicates() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.sync_nav_history();
        assert_eq!(app.nav_history, vec![Location::Hub(hub::HubTab::Projects)]);
        assert!(!app.can_go_back(), "Back starts disabled");
        assert!(!app.can_go_forward(), "Forward starts disabled");

        app.dispatch_hub(hub::Action::SetTab(hub::HubTab::Migration));
        app.sync_nav_history();
        assert_eq!(
            app.nav_history,
            vec![
                Location::Hub(hub::HubTab::Projects),
                Location::Hub(hub::HubTab::Migration),
            ]
        );
        assert_eq!(app.nav_index, 1);
        assert!(app.can_go_back());
        assert!(!app.can_go_forward());

        app.dispatch_hub(hub::Action::SetTab(hub::HubTab::Settings));
        app.sync_nav_history();
        app.sync_nav_history();
        assert_eq!(
            app.nav_history.len(),
            3,
            "re-syncing the same page never pushes a duplicate"
        );
        assert_eq!(app.nav_history[2], Location::Hub(hub::HubTab::Settings));
        assert_eq!(app.nav_index, 2);

        app.nav_back();
        assert_eq!(app.screen, Screen::Hub);
        assert_eq!(app.hub.tab, hub::HubTab::Migration);
        assert_eq!(app.nav_index, 1);
        assert!(app.can_go_forward());
        app.nav_back();
        assert_eq!(app.hub.tab, hub::HubTab::Projects);
        assert_eq!(app.nav_index, 0);
        assert!(!app.can_go_back());
        app.nav_back();
        assert_eq!(app.nav_index, 0, "Back at the start is a no-op");

        app.nav_forward();
        assert_eq!(app.hub.tab, hub::HubTab::Migration);
        assert_eq!(app.nav_index, 1);
        app.nav_forward();
        assert_eq!(app.hub.tab, hub::HubTab::Settings);
        assert_eq!(app.nav_index, 2);
        assert!(!app.can_go_forward());

        // Back once, then visit a new page: the forward entry is dropped.
        app.nav_back();
        assert_eq!(app.hub.tab, hub::HubTab::Migration);
        app.dispatch_hub(hub::Action::SetTab(hub::HubTab::Tunnels));
        app.sync_nav_history();
        assert_eq!(
            app.nav_history,
            vec![
                Location::Hub(hub::HubTab::Projects),
                Location::Hub(hub::HubTab::Migration),
                Location::Hub(hub::HubTab::Tunnels),
            ],
            "a new visit clears the forward stack"
        );
        assert_eq!(app.nav_index, 2);
        assert!(!app.can_go_forward());
    }

    #[test]
    fn back_and_forward_track_dashboard_server_tabs_and_return_home() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.sync_nav_history();

        app.open_dashboard("alpha".to_string());
        assert_eq!(app.screen, Screen::Dashboard);
        app.sync_nav_history();
        assert_eq!(
            app.nav_history.last(),
            Some(&Location::Dashboard {
                slug: Some("alpha".to_string()),
                tab: dashboard::Tab::Overview,
            })
        );
        assert_eq!(app.nav_index, 1);

        app.dashboard.tab = dashboard::Tab::Console;
        app.sync_nav_history();
        app.sync_nav_history();
        assert_eq!(app.nav_history.len(), 3);
        assert_eq!(app.nav_index, 2);
        assert_eq!(
            app.nav_history[2],
            Location::Dashboard {
                slug: Some("alpha".to_string()),
                tab: dashboard::Tab::Console,
            }
        );

        app.go_home();
        app.sync_nav_history();
        assert_eq!(app.nav_history.len(), 4);
        assert_eq!(app.nav_history[3], Location::Hub(hub::HubTab::Projects));
        assert_eq!(app.nav_index, 3);

        app.nav_back();
        assert_eq!(app.screen, Screen::Dashboard);
        assert_eq!(app.dashboard.tab, dashboard::Tab::Console);
        assert_eq!(app.nav_index, 2);
        app.nav_back();
        assert_eq!(app.screen, Screen::Dashboard);
        assert_eq!(app.dashboard.tab, dashboard::Tab::Overview);
        assert_eq!(app.nav_index, 1);
        app.nav_back();
        assert_eq!(app.screen, Screen::Hub);
        assert_eq!(app.nav_index, 0);
        assert!(!app.can_go_back());

        app.nav_forward();
        assert_eq!(app.screen, Screen::Dashboard);
        assert_eq!(app.dashboard.tab, dashboard::Tab::Overview);
        assert_eq!(app.nav_index, 1);

        app.go_home();
        app.sync_nav_history();
        assert_eq!(
            app.nav_history,
            vec![
                Location::Hub(hub::HubTab::Projects),
                Location::Dashboard {
                    slug: Some("alpha".to_string()),
                    tab: dashboard::Tab::Overview,
                },
                Location::Hub(hub::HubTab::Projects),
            ],
            "returning home after Back clears the abandoned forward entry"
        );
        assert!(!app.can_go_forward());
    }

    #[test]
    fn returning_to_projects_clears_leftover_card_highlight_and_menu() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());

        app.hub.focused = Some("alpha".to_string());
        app.hub.card_menu = Some("alpha".to_string());
        app.go_home();
        assert!(app.hub.focused.is_none());
        assert!(app.hub.card_menu.is_none());

        app.hub.focused = Some("alpha".to_string());
        app.hub.card_menu = Some("alpha".to_string());
        app.screen = Screen::Dashboard;
        assert!(app.apply_location(Location::Hub(hub::HubTab::Projects)));
        assert!(app.hub.focused.is_none());
        assert!(app.hub.card_menu.is_none());

        app.hub.tab = hub::HubTab::Settings;
        app.hub.focused = Some("alpha".to_string());
        app.hub.card_menu = Some("alpha".to_string());
        app.open_tab(hub::HubTab::Projects);
        assert!(app.hub.focused.is_none());
        assert!(app.hub.card_menu.is_none());
    }

    #[test]
    fn workspace_changed_clears_cached_views_and_resets_navigation() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.sync_nav_history();

        app.open_dashboard("alpha".to_string());
        app.sync_nav_history();
        app.dashboard.tab = dashboard::Tab::Console;
        app.dashboard.console_slug = Some("alpha".to_string());
        app.dashboard.consoles.insert(
            "alpha".to_string(),
            crate::gui::ui_state::LogBuffer::new(16),
        );
        app.sync_nav_history();
        app.hub.tab = hub::HubTab::Settings;
        app.hub.search = "alpha".to_string();
        app.hub.focused = Some("alpha".to_string());
        app.hub.card_menu = Some("alpha".to_string());
        app.hub.settings.removal = Some(hub::WorkspaceRemovalDialog {
            delete_files: true,
            workspace_name: "Default".to_string(),
            workspace_path: "C:/ws".to_string(),
            server_count: 1,
            used_bytes: 10,
            confirm: "Default".to_string(),
        });

        app.on_workspace_changed();

        assert_eq!(app.screen, Screen::Hub, "lands back on Home & Projects");
        assert_eq!(app.hub.tab, hub::HubTab::Projects);
        assert!(app.hub.search.is_empty());
        assert!(app.hub.focused.is_none());
        assert!(app.hub.card_menu.is_none());
        assert!(app.hub.cards.is_empty());
        assert!(app.hub.settings.removal.is_none());
        assert_eq!(app.dashboard.tab, dashboard::Tab::Overview);
        assert!(app.dashboard.console_slug.is_none());
        assert!(app.dashboard.consoles.is_empty());
        assert_eq!(
            app.nav_history,
            vec![Location::Hub(hub::HubTab::Projects)],
            "history is reset to a clean Home & Projects entry"
        );
        assert_eq!(app.nav_index, 0);
        assert!(!app.can_go_back());
        assert!(!app.can_go_forward());
    }

    #[test]
    fn remove_workspace_is_locally_blocked_while_a_server_is_online() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        let ws = crate::workspace::Workspace {
            name: "Default".to_string(),
            path: std::path::PathBuf::from("C:/ws"),
        };
        app.hub.apply(worker::HubSnapshot {
            workspace: ws.clone(),
            workspaces: vec![ws],
            entries: vec![crate::workspace::ServerEntry::managed("alpha", "Alpha")],
            statuses: vec![worker::ServerStatus {
                slug: "alpha".to_string(),
                name: "Alpha".to_string(),
                kind: crate::workspace::ServerKind::Managed,
                state: ServerState::Online,
                players: 1,
                playit: crate::tunnel::PlayitInfo::default(),
            }],
            usage: crate::workspace::WorkspaceUsage::default(),
            focused: None,
        });
        app.hub.tab = hub::HubTab::Settings;
        app.dispatch_hub(hub::Action::RemoveWorkspace {
            path: "C:/ws".to_string(),
            delete_files: true,
        });
        assert!(
            app.alert
                .as_deref()
                .is_some_and(|m| m.contains("Stop every running server")),
            "running server blocks the destructive workspace command locally: {:?}",
            app.alert
        );
        assert_eq!(app.hub.tab, hub::HubTab::Settings, "no navigation happened");
    }

    /// The same round trip for the Workspace Backups pane: the snapshot
    /// walk (recursive sizes + `snapshot.json` reads) belongs to the
    /// worker, and the pane's spinner tracks the real reply.
    #[test]
    fn the_backups_index_is_walked_on_the_worker() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.hub.backups = None;

        app.open_tab(hub::HubTab::Backups);

        assert!(
            app.hub.backups_loading,
            "opening the pane must ask the worker, not walk the disk here"
        );
        pump(&mut app, |a| a.hub.backups.is_some());
        assert!(
            !app.hub.backups_loading,
            "the spinner stops when the worker's rows land"
        );
    }

    // -- Worker repoint at Continue (review fix) ---------------------------

    /// First run: the worker spawns against folder A, the wizard picks
    /// folder B. Continue must respawn the worker so `FetchLists` — and
    /// every later lifecycle command — reads B, not the spawn-time A.
    #[test]
    fn continue_respawns_the_worker_so_lists_come_from_the_picked_folder() {
        let tmp = tempfile::tempdir().expect("cfg dir");
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::create_dir_all(&a).expect("dir a");
        fs::create_dir_all(&b).expect("dir b");
        // Distinguishable whitelists: spawn-time A vs picked B.
        fs::write(
            a.join("whitelist.json"),
            r#"[{"name":"OldWorld","uuid":"aaaaaaaa-0000-0000-0000-000000000000"}]"#,
        )
        .expect("write A whitelist");
        fs::write(
            b.join("whitelist.json"),
            r#"[{"name":"RepointProof","uuid":"bbbbbbbb-0000-0000-0000-000000000000"}]"#,
        )
        .expect("write B whitelist");
        // B must pass validation for Continue to be reachable.
        fs::write(b.join("server.jar"), "").expect("write server.jar");
        fs::write(b.join("eula.txt"), "eula=true\n").expect("write eula.txt");

        // No app_settings.toml → first run: worker spawns on folder A.
        let cfg = Config::with_defaults(a, "server.jar".to_string());
        let mut app = App::build(cfg, egui::Context::default());

        // The wizard validates folder B (real round-trip through the worker)…
        app.onboarding.path = b.to_string_lossy().into_owned();
        app.onboarding.busy = true;
        app.send_validate();
        pump(&mut app, |state| !state.onboarding.busy);
        let report = app.onboarding.report.as_ref().expect("report for B");
        assert_eq!(report.server_dir, b, "validated folder B");
        assert!(!report.has_blocking_failures());

        // …then Continues: settings saved, cfg repointed, worker respawned
        // on B, FetchLists dispatched (ruling 4).
        app.continue_onboarding();
        assert_eq!(app.screen, Screen::Hub);

        // The reply must come from folder B. Without the respawn the
        // spawn-time worker would answer "OldWorld" from folder A.
        //
        // The fresh worker announces its focus first (`Attached` carries the
        // live receivers), then answers the FetchLists Continue dispatched.
        match app.handles.msgs.recv_timeout(WAIT) {
            Ok(WorkerMsg::Attached { .. }) => {}
            other => panic!("expected the respawn's Attached, got {other:?}"),
        }
        let msg = app
            .handles
            .msgs
            .recv_timeout(WAIT)
            .expect("FetchLists reply");
        match msg {
            WorkerMsg::Lists { whitelist, .. } => {
                assert_eq!(
                    whitelist,
                    vec!["RepointProof"],
                    "lists must come from the picked folder B"
                );
            }
            other => panic!("expected Lists, got {other:?}"),
        }
    }

    // -- Same-folder Continue is a no-op (user safeguard) ------------------

    #[test]
    fn same_server_target_matches_canonical_paths_and_jars() {
        let dir = tempfile::tempdir().unwrap();
        let spelled_differently = dir.path().join(".");
        assert!(
            same_server_target(dir.path(), "server.jar", &spelled_differently, "server.jar"),
            "same folder spelled differently must count as unchanged"
        );
        assert!(
            !same_server_target(dir.path(), "server.jar", dir.path(), "paper.jar"),
            "a different jar is a different target"
        );
        let other = tempfile::tempdir().unwrap();
        assert!(
            !same_server_target(dir.path(), "server.jar", other.path(), "server.jar"),
            "a different folder is a different target"
        );
    }

    #[test]
    fn continue_on_the_same_folder_keeps_the_live_worker() {
        let tmp = tempfile::tempdir().expect("cfg dir");
        let folder = tmp.path().join("server");
        fs::create_dir_all(&folder).expect("server dir");
        fs::write(folder.join("server.jar"), "").expect("server.jar");
        fs::write(folder.join("eula.txt"), "eula=true\n").expect("eula.txt");

        // No settings yet: the worker spawns on the folder we then pick.
        let cfg = Config::with_defaults(folder.clone(), "server.jar".to_string());
        let mut app = App::build(cfg, egui::Context::default());
        app.onboarding.path = folder.to_string_lossy().into_owned();
        app.onboarding.busy = true;
        app.send_validate();
        pump(&mut app, |a| !a.onboarding.busy);
        assert!(!app
            .onboarding
            .report
            .as_ref()
            .expect("report")
            .has_blocking_failures());

        // A reply in flight on the CURRENT worker proves Continue did not
        // respawn it — a respawn would drop the receiver holding the reply.
        app.handles
            .cmds
            .send(EngineCmd::RefreshState)
            .expect("worker alive");
        app.continue_onboarding();
        assert_eq!(app.screen, Screen::Hub);

        let msg = app
            .handles
            .msgs
            .recv_timeout(WAIT)
            .expect("the original worker still answers → no respawn");
        match msg {
            WorkerMsg::Info(s) => assert_eq!(s, "OFFLINE"),
            other => panic!("expected Info from the original worker, got {other:?}"),
        }
    }

    // -- validated_at timestamp --------------------------------------------

    #[test]
    fn rfc3339_timestamps_match_known_epochs() {
        assert_eq!(format_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_rfc3339(86_400), "1970-01-02T00:00:00Z");
        assert_eq!(format_rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_rfc3339(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(format_rfc3339(1_704_067_200), "2024-01-01T00:00:00Z");
    }

    #[test]
    fn now_rfc3339_is_well_formed() {
        let stamp = now_rfc3339();
        let bytes = stamp.as_bytes();
        assert_eq!(stamp.len(), 20, "shape: {stamp}");
        assert_eq!(bytes[10], b'T', "shape: {stamp}");
        assert!(stamp.ends_with('Z'), "shape: {stamp}");
        assert!(
            stamp
                .chars()
                .all(|c| c.is_ascii_digit() || "TZ-:".contains(c)),
            "shape: {stamp}"
        );
    }

    // -- Attached: name display + per-server console history ----------------

    /// A fake `WorkerMsg::Attached` for `slug`, with detached channel ends.
    fn attached_msg(
        slug: &str,
        name: &str,
    ) -> (
        WorkerMsg,
        tokio::sync::watch::Sender<ServerState>,
        tokio::sync::broadcast::Sender<crate::process::LogLine>,
    ) {
        let (state_tx, state_rx) = tokio::sync::watch::channel(ServerState::Offline);
        let (_tel_tx, tel_rx) = tokio::sync::watch::channel(crate::process::Telemetry::default());
        let (log_tx, log_rx) = tokio::sync::broadcast::channel(8);
        let msg = WorkerMsg::Attached {
            slug: slug.to_string(),
            name: name.to_string(),
            icon: "grass".to_string(),
            ram_mb: 2048,
            playit_domain: None,
            playit: crate::tunnel::PlayitInfo::default(),
            state: state_rx,
            telemetry: tel_rx,
            logs: log_rx,
            engine: "paper".to_string(),
            java_override: None,
            server_dir: std::path::PathBuf::from("C:/servers").join(slug),
            mc: "1.21.11".to_string(),
        };
        (msg, state_tx, log_tx)
    }

    #[test]
    fn attached_shows_the_server_name_and_keeps_per_server_console_history() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        // Consume the startup `Attached`.
        app.poll_messages();

        let (msg, _state_tx, _log_tx) = attached_msg("alpha", "Creative");
        app.on_attached(msg);
        assert_eq!(
            app.dashboard.server_name, "Creative",
            "the hero card shows ServerEntry.name, not the config fallback"
        );
        assert_eq!(app.dashboard.server_icon, "grass");
        assert_eq!(
            app.cfg.server_dir.to_string_lossy().replace('\\', "/"),
            "C:/servers/alpha",
            "the base config folder follows the focused server"
        );
        assert_eq!(
            app.dashboard.server_dir.replace('\\', "/"),
            "C:/servers/alpha",
            "content/backup views resolve against the focused server's folder"
        );
        assert_eq!(app.cfg.minecraft_version, "1.21.11");
        assert_eq!(app.dashboard.minecraft_version, "1.21.11");
        app.dashboard.console.push(crate::process::LogLine {
            from_stderr: false,
            text: "alpha line".to_string(),
        });

        // ← Home & Projects → open beta: beta starts with a clean console…
        let (msg, _state_tx, _log_tx) = attached_msg("beta", "Skyblock");
        app.on_attached(msg);
        assert_eq!(app.dashboard.server_name, "Skyblock");
        assert_eq!(
            app.dashboard.server_dir.replace('\\', "/"),
            "C:/servers/beta",
            "switching servers retargets the folder-backed views"
        );
        assert_eq!(app.dashboard.console.len(), 0, "beta starts clean");

        // …and alpha's history is still there when it is re-opened.
        let (msg, _state_tx, _log_tx) = attached_msg("alpha", "Creative");
        app.on_attached(msg);
        assert_eq!(app.dashboard.server_name, "Creative");
        let texts: Vec<&str> = app
            .dashboard
            .console
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(
            texts,
            ["alpha line"],
            "console history survives Hub navigation, per server"
        );
    }

    // -- Info → status line (ruling 6) -------------------------------------

    #[test]
    fn info_messages_surface_in_the_dashboard_status_line() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());

        app.handles
            .cmds
            .send(EngineCmd::RefreshState)
            .expect("worker alive");

        pump(&mut app, |a| a.last_info.is_some());
        assert_eq!(app.last_info.as_deref(), Some("OFFLINE"));
    }

    // -- Headless dashboard render (no window, no live server) -------------

    #[test]
    fn dashboard_renders_through_the_app_headless() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.screen = Screen::Dashboard;
        app.dashboard.pending_confirm = Some(dashboard::ConfirmKind::Stop);
        app.last_info = Some("state refreshed".to_string());

        let ctx = app.ctx.clone();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.poll_messages();
            app.handle_close_request(ui.ctx());
            egui::CentralPanel::default().show(ui, |ui| {
                app.alert_banner(ui);
                app.ui_dashboard(ui);
            });
        });
        output.drop_without_applying_deltas();

        // Rendering alone never dispatches or dismisses anything.
        assert_eq!(
            app.dashboard.pending_confirm,
            Some(dashboard::ConfirmKind::Stop)
        );
        assert!(app.alert.is_none());
        assert_eq!(app.screen, Screen::Dashboard);
    }

    #[test]
    fn settings_tab_renders_headless() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.screen = Screen::Dashboard;
        app.dashboard.tab = dashboard::Tab::Settings;
        assert_eq!(app.java_override, None);
        assert_eq!(app.ram_mb, 2048, "plan default until a server attaches");

        let ctx = app.ctx.clone();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.poll_messages();
            egui::CentralPanel::default().show(ui, |ui| {
                app.alert_banner(ui);
                app.ui_dashboard(ui);
            });
        });
        output.drop_without_applying_deltas();

        // Rendering alone persists nothing and dispatches nothing.
        assert_eq!(app.java_override, None);
        assert_eq!(
            app.ram_mb, app.ram_applied,
            "no slider interaction → nothing committed"
        );
        assert!(app.alert.is_none());
        assert_eq!(app.screen, Screen::Dashboard);
    }

    #[test]
    fn the_settings_slider_shows_the_attached_server_heap() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        assert_eq!(app.ram_mb, 2048, "plan default before the attach lands");

        app.poll_messages();
        // The base server migrates from `supervisor.toml`, whose `-Xmx3G`
        // seeds the pick — the slider must not silently fall back to 2 GB.
        assert_eq!(app.ram_mb, 3072);
        assert_eq!(app.ram_applied, 3072, "the attached value needs no commit");

        app.set_ram(2048);
        assert_eq!(app.ram_applied, 2048, "a commit updates the guard value");
    }

    #[test]
    fn custom_memory_slider_draws_ticks_labels_pill_and_thumb() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut ram = 2048u64;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 140.0));
        let mut track_y = 0.0f32;
        let mut track_right = 0.0f32;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let x0 = ui.cursor().min.x;
                    let y0 = ui.cursor().min.y;
                    let full_w = ui.available_width();
                    let track_w = (full_w - 78.0 - 12.0).max(120.0);
                    let _ = x0;
                    track_y = y0 + 12.0;
                    track_right = (x0 + track_w - 8.0).max(x0 + 9.0);
                    let _ = ram_slider(ui, &mut ram, 1024, 4096, 512);
                });
            },
        );
        let mut texts: Vec<(egui::Rect, String)> = Vec::new();
        let mut rects: Vec<(egui::Rect, u8, egui::Color32)> = Vec::new();
        let mut circles: Vec<(egui::Pos2, f32, egui::Color32, egui::Stroke)> = Vec::new();
        let mut segments = 0usize;
        fn walk(
            shape: &egui::Shape,
            texts: &mut Vec<(egui::Rect, String)>,
            rects: &mut Vec<(egui::Rect, u8, egui::Color32)>,
            circles: &mut Vec<(egui::Pos2, f32, egui::Color32, egui::Stroke)>,
            segments: &mut usize,
        ) {
            match shape {
                egui::Shape::Text(t) => texts.push((
                    egui::Rect::from_min_size(t.pos, t.galley.size()),
                    t.galley.text().to_string(),
                )),
                egui::Shape::Rect(r) => {
                    rects.push((r.rect, r.corner_radius.nw, r.fill));
                }
                egui::Shape::Circle(c) => circles.push((c.center, c.radius, c.fill, c.stroke)),
                egui::Shape::LineSegment { .. } => *segments += 1,
                egui::Shape::Vec(v) => {
                    for s in v {
                        walk(s, texts, rects, circles, segments);
                    }
                }
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk(
                &clipped.shape,
                &mut texts,
                &mut rects,
                &mut circles,
                &mut segments,
            );
        }
        output.drop_without_applying_deltas();

        for label in ["1 GB", "2 GB", "3 GB", "4 GB", "2.0 GB"] {
            assert!(
                texts.iter().any(|(_, t)| t == label),
                "slider paints {label:?}: {texts:?}"
            );
        }
        for gb in 1..=4 {
            let label = format!("{gb} GB");
            let rect = texts
                .iter()
                .find(|(_, t)| *t == label)
                .map(|(r, _)| *r)
                .unwrap();
            assert!(
                rect.min.y >= track_y + 7.0,
                "tick label {label:?} sits below the track (y {:.1} vs {track_y:.1})",
                rect.min.y
            );
        }
        let pill_text = texts
            .iter()
            .find(|(_, t)| t == "2.0 GB")
            .map(|(r, _)| *r)
            .unwrap();
        assert!(
            pill_text.min.x > track_right,
            "value pill sits cleanly right of the track ({:.1} vs {track_right:.1})",
            pill_text.min.x
        );
        assert!(
            rects
                .iter()
                .any(|(r, rad, fill)| *rad == 3 && *fill == theme::GREEN && r.height() < 8.0),
            "active emerald fill bar painted up to the thumb"
        );
        assert!(
            rects.iter().any(|(r, rad, fill)| {
                *rad == 3 && *fill == egui::Color32::from_rgb(36, 43, 56) && r.height() < 8.0
            }),
            "slim rounded dark track painted"
        );
        let thumb = circles
            .iter()
            .find(|(_, _, fill, _)| *fill == egui::Color32::from_rgb(241, 245, 249))
            .expect("light circular thumb painted");
        let thumb_border = circles
            .iter()
            .find(|(_, _, _, stroke)| {
                stroke.color == theme::GREEN && (stroke.width - 1.8).abs() < 0.05
            })
            .expect("thumb emerald accent border painted");
        assert!(
            (thumb.1 - 7.4).abs() < 0.5,
            "resting thumb radius {:.1}",
            thumb.1
        );
        assert!(
            (thumb_border.1 - thumb.1).abs() < 0.1,
            "border hugs the thumb"
        );
        assert!((thumb.0.y - track_y).abs() < 0.5, "thumb sits on the track");
        assert!(
            (thumb_border.0 - thumb.0).length() < 0.1,
            "thumb border is concentric"
        );
        assert!(segments >= 7, "at least seven 0.5 GB tick marks painted");
    }

    #[test]
    fn custom_memory_slider_clicks_drags_and_snaps_to_half_gigabyte_steps() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 140.0));
        let geom = std::cell::Cell::new((0.0f32, 0.0f32, 0.0f32, 0.0f32)); // x0, y0, left, right
        let run = |ram: &mut u64, events: Vec<egui::Event>| -> (bool, bool, bool) {
            let mut outcome = (false, false, false);
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let x0 = ui.cursor().min.x;
                        let y0 = ui.cursor().min.y;
                        let full_w = ui.available_width();
                        let track_w = (full_w - 78.0 - 12.0).max(120.0);
                        let left = x0 + 8.0;
                        let right = (x0 + track_w - 8.0).max(left + 1.0);
                        geom.set((x0, y0, left, right));
                        outcome = ram_slider(ui, ram, 1024, 4096, 512);
                    });
                },
            );
            output.drop_without_applying_deltas();
            outcome
        };
        let press = |pos: egui::Pos2| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let release = |pos: egui::Pos2| {
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };

        let mut ram = 2048u64;
        run(&mut ram, Vec::new());
        let (_, y0, left, right) = geom.get();
        let at =
            |ratio: f32| -> egui::Pos2 { egui::pos2(left + ratio * (right - left), y0 + 12.0) };
        // Click at 80% snaps to 3.5 GB (3584 MiB).
        let pos = at(0.8);
        run(&mut ram, press(pos));
        let (_, drag_stopped, dragged) = run(&mut ram, release(pos));
        assert_eq!(ram, 3584, "click snaps to the nearest 0.5 GB step");
        assert!(!drag_stopped && !dragged, "a plain click is not a drag");

        // Click at the right end reaches 4 GB.
        let pos = at(1.0);
        run(&mut ram, press(pos));
        run(&mut ram, release(pos));
        assert_eq!(ram, 4096, "right end clamps to 4 GB");

        // Click at the left end reaches 1 GB.
        let pos = at(0.0);
        run(&mut ram, press(pos));
        run(&mut ram, release(pos));
        assert_eq!(ram, 1024, "left end clamps to 1 GB");

        // Drag from 20% to 70%: changes mid-drag, commits on release.
        ram = 2048;
        let start = at(0.2);
        let end = at(0.7);
        run(&mut ram, press(start));
        let (changed, drag_stopped, dragged) = run(&mut ram, vec![egui::Event::PointerMoved(end)]);
        assert!(changed && dragged && !drag_stopped, "drag updates live");
        assert_eq!(ram, 3072, "70% snaps to 3.0 GB");
        let (_, drag_stopped, _) = run(&mut ram, release(end));
        assert!(drag_stopped, "release reports drag_stopped for the commit");
    }

    #[test]
    fn ram_preset_chips_render_and_pick_a_value() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 100.0));
        let render = |events: Vec<egui::Event>| -> (Option<u64>, Vec<(egui::Pos2, String)>) {
            let mut picked = None;
            let mut centers: Vec<(egui::Pos2, String)> = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        picked = ram_preset_chips(ui, 2048, 1024, 4096);
                    });
                },
            );
            fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, String)>) {
                match shape {
                    egui::Shape::Text(t) => {
                        out.push((t.pos + t.galley.size() * 0.5, t.galley.text().to_string()))
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut centers);
            }
            output.drop_without_applying_deltas();
            (picked, centers)
        };
        let (_, centers) = render(Vec::new());
        for label in ["1 GB", "2 GB", "3 GB", "4 GB"] {
            assert!(
                centers.iter().any(|(_, t)| t == label),
                "preset chip {label:?} painted"
            );
        }
        let at = centers
            .iter()
            .find(|(_, t)| t == "3 GB")
            .map(|(p, _)| *p)
            .expect("3 GB chip");
        render(vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let (picked, _) = render(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(picked, Some(3072), "clicking 3 GB picks 3072 MiB");
    }

    #[test]
    fn settings_tab_renders_the_custom_slider_controls() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.screen = Screen::Dashboard;
        app.dashboard.tab = dashboard::Tab::Settings;
        let ctx = app.ctx.clone();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                app.poll_messages();
                egui::CentralPanel::default().show(ui, |ui| {
                    app.alert_banner(ui);
                    app.ui_dashboard(ui);
                });
            },
        );
        let mut texts = Vec::new();
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts);
        }
        output.drop_without_applying_deltas();
        assert!(texts.iter().any(|t| t == "Server memory"));
        for label in ["1 GB", "2 GB", "3 GB", "4 GB"] {
            assert!(
                texts.iter().any(|t| t == label),
                "settings memory slider paints {label:?}"
            );
        }
        let value_label = format!("{:.1} GB", app.ram_mb as f32 / 1024.0);
        let readout = format!("-Xms{}M -Xmx{}M", app.ram_mb, app.ram_mb);
        assert!(
            texts.iter().any(|t| *t == value_label),
            "settings memory value pill {value_label:?} painted"
        );
        assert!(
            texts.iter().any(|t| *t == readout),
            "settings memory readout {readout:?} painted"
        );
        assert_eq!(app.ram_mb, app.ram_applied, "rendering commits nothing");
    }

    #[test]
    fn close_tick_maps_to_the_right_viewport_command() {
        assert_eq!(close_viewport_command(CloseTick::Nothing), None);
        assert_eq!(
            close_viewport_command(CloseTick::Veto),
            Some(egui::ViewportCommand::CancelClose)
        );
        assert_eq!(
            close_viewport_command(CloseTick::CloseNow),
            Some(egui::ViewportCommand::Close)
        );
    }

    // -- Home & Projects routing (plan Step C2) ----------------------------

    #[test]
    fn every_hub_action_maps_to_the_expected_engine_command() {
        let start = hub::Action::Start("alpha".to_string());
        assert_eq!(
            hub_command(&start),
            Some(EngineCmd::HubStart {
                slug: "alpha".to_string()
            })
        );
        let stop = hub::Action::Stop("alpha".to_string());
        assert_eq!(
            hub_command(&stop),
            Some(EngineCmd::HubStop {
                slug: "alpha".to_string()
            })
        );
        for (action, lifecycle) in [
            (
                hub::Action::Restart("alpha".to_string()),
                Lifecycle::Restart,
            ),
            (hub::Action::Pause("alpha".to_string()), Lifecycle::Pause),
            (hub::Action::Resume("alpha".to_string()), Lifecycle::Resume),
        ] {
            assert_eq!(
                hub_command(&action),
                Some(EngineCmd::HubLifecycle {
                    slug: "alpha".to_string(),
                    action: lifecycle,
                })
            );
        }
        // Unlink keeps the files, delete purges the managed folder.
        assert_eq!(
            hub_command(&hub::Action::Unlink("alpha".to_string())),
            Some(EngineCmd::DeleteServer {
                slug: "alpha".to_string(),
                purge: false
            })
        );
        assert_eq!(
            hub_command(&hub::Action::Delete("alpha".to_string())),
            Some(EngineCmd::DeleteServer {
                slug: "alpha".to_string(),
                purge: true
            })
        );
        assert_eq!(
            hub_command(&hub::Action::SwitchWorkspace("Other".to_string())),
            Some(EngineCmd::SwitchWorkspace {
                name: "Other".to_string()
            })
        );
        assert_eq!(
            hub_command(&hub::Action::CreateWorkspace("SMP".to_string())),
            Some(EngineCmd::CreateWorkspace {
                name: "SMP".to_string()
            })
        );
        assert_eq!(
            hub_command(&hub::Action::Refresh),
            Some(EngineCmd::RefreshHub)
        );
        // Shell-only moves never reach the engine.
        assert_eq!(hub_command(&hub::Action::Open("alpha".to_string())), None);
        assert_eq!(hub_command(&hub::Action::Reveal("alpha".to_string())), None);
        assert_eq!(
            hub_command(&hub::Action::SetTab(hub::HubTab::Runtimes)),
            None
        );
        assert_eq!(hub_command(&hub::Action::OpenCreate), None);
        // The create panel's form maps straight onto the create job…
        assert_eq!(
            hub_command(&hub::Action::FetchBuilds {
                engine: "paper".to_string(),
                mc: "1.21.11".to_string(),
            }),
            Some(EngineCmd::HubBuilds {
                engine: "paper".to_string(),
                mc: "1.21.11".to_string()
            })
        );
        assert_eq!(
            hub_command(&hub::Action::FetchVersions("fabric".to_string())),
            Some(EngineCmd::HubVersions {
                engine: "fabric".to_string()
            })
        );
        let request = sample_create_request();
        assert_eq!(
            hub_command(&hub::Action::Create(request.clone())),
            Some(EngineCmd::CreateServer { request })
        );
        // …while Import moves the shell into the onboarding wizard.
        assert_eq!(hub_command(&hub::Action::OpenImport), None);
        // The Migration Assistant and the hub's global panes.
        assert_eq!(
            hub_command(&hub::Action::ScanFolder("C:\\Old".to_string())),
            Some(EngineCmd::ScanFolder {
                path: PathBuf::from("C:\\Old")
            })
        );
        let migrate = crate::workspace::ImportRequest {
            path: PathBuf::from("C:\\Old"),
            name: "Old Factions".to_string(),
            link: false,
        };
        assert_eq!(
            hub_command(&hub::Action::Migrate(migrate.clone())),
            Some(EngineCmd::ImportServer { request: migrate })
        );
        assert_eq!(
            hub_command(&hub::Action::DownloadJdk(21)),
            Some(EngineCmd::Versions(VersionsCmd::DownloadJdk { major: 21 }))
        );
        assert_eq!(
            hub_command(&hub::Action::RemoveJdk(21)),
            Some(EngineCmd::Versions(VersionsCmd::RemoveJdk { major: 21 }))
        );
        assert_eq!(
            hub_command(&hub::Action::ScanJava),
            Some(EngineCmd::Versions(VersionsCmd::ScanJava))
        );
        assert_eq!(
            hub_command(&hub::Action::ScanTemurin),
            Some(EngineCmd::Versions(VersionsCmd::ScanTemurin))
        );
        // Browse opens a file dialog on the shell thread.
        assert_eq!(hub_command(&hub::Action::BrowseJava), None);
        assert_eq!(hub_command(&hub::Action::BrowseTemurin), None);
        assert_eq!(
            hub_command(&hub::Action::SetPlayit("alpha".to_string(), true)),
            Some(EngineCmd::SetPlayit {
                slug: "alpha".to_string(),
                on: true
            })
        );
        assert_eq!(
            hub_command(&hub::Action::RelocateWorkspace("D:\\ws".to_string())),
            Some(EngineCmd::RelocateWorkspace {
                path: "D:\\ws".to_string()
            })
        );
        // Guided Playit setup: import reaches the worker, claim and URL
        // opening stay on the shell side.
        assert_eq!(
            hub_command(&hub::Action::ScanImportPlayit),
            Some(EngineCmd::PlayitImport { src: None })
        );
        assert_eq!(
            hub_command(&hub::Action::ImportPlayit("C:\\DL\\playit.exe".to_string())),
            Some(EngineCmd::PlayitImport {
                src: Some(PathBuf::from("C:\\DL\\playit.exe"))
            })
        );
        assert_eq!(hub_command(&hub::Action::ClaimPlayit), None);
        assert_eq!(
            hub_command(&hub::Action::OpenUrl("https://playit.gg".to_string())),
            None
        );
        // A plain disk rescan stays on the shell side.
        assert_eq!(hub_command(&hub::Action::RescanBackups), None);
    }

    fn sample_create_request() -> crate::workspace::CreateRequest {
        crate::workspace::CreateRequest {
            name: "A Fresh Start".to_string(),
            icon: "grass".to_string(),
            icon_png: None,
            target: crate::versions::Target {
                project: "paper".to_string(),
                mc: "1.21.11".to_string(),
                build: 132,
                channel: crate::versions::Channel::Stable,
                sha256: "ab".to_string(),
            },
            port: 25565,
            gamemode: "survival".to_string(),
            difficulty: "normal".to_string(),
            max_players: 20,
            online_mode: true,
            playit: false,
            eula: true,
            seed: String::new(),
        }
    }

    #[test]
    fn a_failed_create_event_releases_the_form_with_the_error() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.poll_messages();

        app.hub.create.busy = true;
        app.on_create_event(CreateEvent::Progress {
            downloaded: 5,
            total: Some(10),
        });
        assert_eq!(app.hub.create.progress, Some((5, Some(10))));

        app.on_create_event(CreateEvent::Failed("disk full".to_string()));
        assert!(!app.hub.create.busy, "the form unlocks");
        assert_eq!(app.hub.create.error, "disk full");
        assert!(!app.hub.create.versions_loading, "spinners stop too");
    }

    #[test]
    fn migration_events_drive_the_assistant_pane() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.poll_messages();

        let report = crate::workspace::ScanReport {
            path: PathBuf::from("C:\\Old"),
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
        };
        app.hub.migration.scanning = true;
        app.on_migration_event(MigrationEvent::Scan(Box::new(report.clone())));
        assert!(!app.hub.migration.scanning);
        assert_eq!(app.hub.migration.scan.as_ref(), Some(&report));

        // A finished migration unlocks the pane, returns to the grid, and
        // leaves a confirmation toast naming the server.
        app.hub.migration.busy = true;
        app.on_migration_event(MigrationEvent::Imported {
            slug: "old-factions".to_string(),
            name: "Old Factions".to_string(),
            link: true,
        });
        assert!(!app.hub.migration.busy);
        assert!(app.hub.migration.scan.is_none());
        assert_eq!(app.hub.tab, hub::HubTab::Projects);
        assert_eq!(app.hub.focused.as_deref(), Some("old-factions"));
        let (toast, _) = app.hub.toast.clone().expect("confirmation toast");
        assert_eq!(toast, "Added Old Factions to workspace");
        assert_eq!(
            app.last_info.as_deref(),
            Some("Linked Old Factions into the workspace")
        );

        // A failure lands inline on the pane, not in the alert line.
        app.hub.migration.scanning = true;
        app.on_migration_event(MigrationEvent::Failed("not a folder".to_string()));
        assert!(!app.hub.migration.scanning);
        assert_eq!(app.hub.migration.error, "not a folder");
    }

    #[test]
    fn runtimes_scans_and_import_failures_update_independent_flags() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());

        // A Java scan reply clears only the Java scan flag.
        app.hub.runtimes.scanning_java = true;
        app.hub.runtimes.loading = true;
        let detected = vec![crate::java::Runtime {
            java_exe: PathBuf::from("C:/Program Files/Eclipse Adoptium/jdk-21/bin/java.exe"),
            major: 21,
        }];
        app.sync_hub_runtimes(&VersionsEvent::Runtimes {
            entries: detected.clone(),
        });
        assert!(!app.hub.runtimes.scanning_java);
        assert!(
            app.hub.runtimes.loading,
            "a Java-only scan must not clear the Temurin loading state"
        );
        assert_eq!(app.hub.runtimes.detected, detected);
        assert!(app.hub.runtimes.scanned);

        // A Temurin scan lands both detected runtimes and the catalog rows.
        let rows = vec![crate::workspace::JdkRow {
            major: 21,
            installed: false,
            java_exe: None,
            bytes: 0,
        }];
        app.sync_hub_runtimes(&VersionsEvent::TemurinScanned {
            entries: detected.clone(),
            rows: rows.clone(),
        });
        assert!(!app.hub.runtimes.loading);
        assert_eq!(app.hub.runtimes.rows, rows);
        assert_eq!(app.hub.runtimes.detected, detected);
        assert_eq!(app.hub.create.runtimes, detected);

        // A failed Browse/Import clears both loading states and surfaces
        // the worker's explanation on the pane.
        app.hub.runtimes.scanning_java = true;
        app.hub.runtimes.loading = true;
        app.sync_hub_runtimes(&VersionsEvent::JavaImportFailed(
            "no Java executable found".to_string(),
        ));
        assert!(!app.hub.runtimes.scanning_java);
        assert!(!app.hub.runtimes.loading);
        assert_eq!(app.hub.runtimes.error, "no Java executable found");
    }

    #[test]
    fn scan_actions_run_on_the_worker_and_clear_their_own_flags() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        pump(&mut app, |a| a.hub.runtimes.scanned);

        app.dispatch_hub(hub::Action::ScanJava);
        assert!(app.hub.runtimes.scanning_java);
        assert!(!app.hub.runtimes.loading);
        pump(&mut app, |a| !a.hub.runtimes.scanning_java);
        assert!(
            !app.hub.runtimes.loading,
            "a Java scan leaves the Temurin state alone"
        );

        app.dispatch_hub(hub::Action::ScanTemurin);
        assert!(app.hub.runtimes.loading);
        assert!(!app.hub.runtimes.scanning_java);
        pump(&mut app, |a| !a.hub.runtimes.loading);
        assert!(
            !app.hub.runtimes.rows.is_empty(),
            "Temurin scan lands the catalog rows"
        );
    }

    #[test]
    fn the_runtimes_pane_follows_shared_jdk_jobs() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        // Land the worker's real workspace path in the hub (the snapshot
        // the live UI applies on startup) so the fake JDK below sits
        // exactly where the worker's catalog walk looks.
        app.handles
            .cmds
            .send(EngineCmd::RefreshHub)
            .expect("worker alive");
        pump(&mut app, |a| !a.hub.workspace.path.as_os_str().is_empty());

        app.sync_hub_runtimes(&VersionsEvent::JdkStarted { major: 21 });
        assert_eq!(app.hub.runtimes.busy_major, Some(21));
        app.sync_hub_runtimes(&VersionsEvent::JdkProgress {
            downloaded: 5,
            total: Some(10),
        });
        assert_eq!(app.hub.runtimes.progress, (5, Some(10)));

        // A finished job stops spinning and asks the worker to rescan the
        // catalog — the recursive walk never runs on the UI thread.
        let java_dir = app
            .hub
            .workspace
            .path
            .join("runtimes")
            .join("jdk-21")
            .join("bin");
        fs::create_dir_all(&java_dir).expect("fake jdk folder");
        fs::write(java_dir.join("java.exe"), b"").expect("fake java");
        fs::write(java_dir.join("java"), b"").expect("fake java");
        app.sync_hub_runtimes(&VersionsEvent::JdkReady { major: 21 });
        assert_eq!(app.hub.runtimes.busy_major, None);
        assert!(app.hub.runtimes.loading, "the rescan was dispatched");
        pump(&mut app, |a| !a.hub.runtimes.loading);
        assert!(
            app.hub
                .runtimes
                .rows
                .iter()
                .any(|r| r.major == 21 && r.installed),
            "the catalog sees the installed jdk-21"
        );
        // A removal mirrors the worker: the folder goes first, then the
        // event, and the catalog follows the disk.
        fs::remove_dir_all(app.hub.workspace.path.join("runtimes").join("jdk-21"))
            .expect("drop the fake jdk");
        app.sync_hub_runtimes(&VersionsEvent::JdkRemoved { major: 21 });
        pump(&mut app, |a| !a.hub.runtimes.loading);
        assert!(
            !app.hub
                .runtimes
                .rows
                .iter()
                .any(|r| r.major == 21 && r.installed),
            "the catalog drops a removed jdk"
        );

        // Only a busy JDK job's failure lands here.
        app.sync_hub_runtimes(&VersionsEvent::JdkStarted { major: 8 });
        app.sync_hub_runtimes(&VersionsEvent::Failed("offline".to_string()));
        assert_eq!(app.hub.runtimes.error, "offline");
        assert_eq!(app.hub.runtimes.busy_major, None);
        app.sync_hub_runtimes(&VersionsEvent::Failed("disk".to_string()));
        assert_eq!(
            app.hub.runtimes.error, "offline",
            "idle failures stay out of the pane"
        );
    }

    #[test]
    fn relocate_is_validated_before_it_reaches_the_engine() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.poll_messages();

        app.dispatch_hub(hub::Action::RelocateWorkspace(
            "Z:\\not\\a\\folder".to_string(),
        ));
        assert_eq!(
            app.hub.settings.error, "Z:\\not\\a\\folder is not a folder.",
            "missing folders are rejected inline"
        );

        let target = tempfile::tempdir().expect("target root");
        app.dispatch_hub(hub::Action::RelocateWorkspace(
            target.path().to_string_lossy().into_owned(),
        ));
        assert_eq!(app.hub.settings.error, "", "valid targets go to the worker");
        pump(&mut app, |a| a.hub.workspace.path == target.path());
        assert!(
            app.hub.backups.is_none() && app.hub.migration.scan.is_none(),
            "a root move resets every pane's disk-derived state"
        );
    }

    #[test]
    fn a_created_server_flows_through_the_wizard_to_its_dashboard() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.poll_messages();
        app.hub.workspace.path = cfg_dir.path().to_path_buf();

        // The provisioned folder the create job would have written.
        let server_dir = cfg_dir.path().join("servers").join("a-fresh-start");
        fs::create_dir_all(&server_dir).expect("provisioned folder");
        fs::write(server_dir.join("server.jar"), "").expect("write server.jar");
        fs::write(server_dir.join("eula.txt"), "eula=true\n").expect("write eula.txt");

        app.on_create_event(CreateEvent::Created {
            slug: "a-fresh-start".to_string(),
        });
        assert_eq!(
            app.onboarding.path,
            server_dir.to_string_lossy(),
            "the wizard validates the new folder"
        );
        assert!(app.awaiting_create.is_some());
        assert!(!app.hub.create.open, "the panel closes on success");

        // A passing report drives Continue, which lands on the dashboard —
        // the original UI's "Create & Open Server".
        pump(&mut app, |a| a.screen == Screen::Dashboard);
        assert!(app.awaiting_create.is_none());
    }

    #[test]
    fn opening_a_project_sends_focus_and_switches_to_the_dashboard() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        // Consume the startup `Attached` so the next reply is ours.
        app.poll_messages();

        // An unknown slug proves the Focus command left the GUI: the worker
        // answers with its "unknown server" error.
        app.open_dashboard("no-such-project".to_string());

        assert_eq!(app.screen, Screen::Dashboard);
        pump(&mut app, |a| a.alert.is_some());
        assert!(
            app.alert
                .as_deref()
                .unwrap_or_default()
                .contains("no-such-project"),
            "the worker must have been asked to focus that slug"
        );
    }

    #[test]
    fn going_home_changes_the_screen_without_touching_the_engine() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.poll_messages();
        app.screen = Screen::Dashboard;

        app.go_home();

        assert_eq!(app.screen, Screen::Hub);
        assert!(
            !app.hub_mode,
            "the ticker is switched on by the next frame, not by go_home"
        );
        // Nothing was sent: the worker has no reason to answer, and the
        // focused server's state watch is exactly where it was. On a slow
        // machine the startup Java scan's `Runtimes` reply can still land
        // here — background traffic is fine, anything else is not.
        if let Ok(msg) = app.handles.msgs.recv_timeout(Duration::from_millis(150)) {
            assert!(
                matches!(msg, WorkerMsg::Versions(VersionsEvent::Runtimes { .. })),
                "going home must not stop, restart or re-announce anything: {msg:?}"
            );
        }
        assert_eq!(*app.handles.state.borrow(), ServerState::Offline);
    }

    #[test]
    fn the_hub_renders_through_the_app_headless() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.screen = Screen::Hub;
        app.hub.workspace.name = "Default".to_string();

        let ctx = app.ctx.clone();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.poll_messages();
            app.handle_close_request(ui.ctx());
            egui::Panel::left("hub-nav").show(ui, |ui| {
                let _ = hub::sidebar(ui, &mut app.hub, 0, sidebar::SidebarLayout::full());
            });
            egui::CentralPanel::default().show(ui, |ui| {
                app.alert_banner(ui);
                app.ui_hub(ui);
            });
        });
        output.drop_without_applying_deltas();

        assert_eq!(app.screen, Screen::Hub);
        assert!(app.alert.is_none());
    }

    #[test]
    fn the_hub_screen_turns_the_snapshot_ticker_on_and_off() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let mut app = App::build(config_in(cfg_dir.path()), egui::Context::default());
        app.poll_messages();

        app.screen = Screen::Hub;
        app.sync_hub_mode();
        assert!(app.hub_mode);
        // Idempotent: a second frame with the same screen sends nothing.
        app.handles
            .msgs
            .recv_timeout(Duration::from_millis(50))
            .ok();
        app.sync_hub_mode();
        assert!(app.hub_mode);

        app.screen = Screen::Dashboard;
        app.sync_hub_mode();
        assert!(!app.hub_mode, "the ticker follows the screen back off");
    }
}
