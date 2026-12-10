//! Versions tab state — selection, targets and command gating (Task 5);
//! rendering lands in Task 6.

use super::theme;
use super::worker::{EngineCmd, VersionsCmd, VersionsEvent};
use crate::process::ServerState;
use crate::versions::{
    direction_from_order, is_experimental_version, latest_stable, Build, Target, VersionGroup,
    WorldChange,
};

use egui::RichText;

/// Everything the Versions tab needs to render and to decide which single
/// primary command (install/stage) is available right now.
#[derive(Debug, Clone, Default)]
pub struct VersionsState {
    /// Fill project to browse (`supervisor.toml` `paper_project`).
    pub project: String,
    /// Version groups, newest first (sidebar).
    pub groups: Vec<VersionGroup>,
    pub selected_mc: Option<String>,
    pub selected_build: Option<u64>,
    pub builds: Vec<Build>,
    /// MC version `builds` belongs to.
    pub builds_for: Option<String>,
    /// MC version a `FetchBuilds` was already sent for (request-once guard).
    builds_requested_for: Option<String>,
    /// `initial_commands` has already fired.
    requested: bool,
    /// Live targets, kept fresh by `RefreshTargets` and the job events.
    pub installed: Option<Target>,
    pub staged: Option<Target>,
    /// MC version the server last booted with (downgrade-warning base).
    pub last_booted: Option<String>,
    /// Show ALPHA/BETA and `-pre`/`-rc` builds.
    pub show_experimental: bool,
    /// A download job is running.
    pub busy: bool,
    /// (downloaded bytes, total bytes).
    pub progress: (u64, Option<u64>),
    /// The cross-format world-change checkbox.
    pub acknowledge_world_change: bool,
    /// Last job error (until the next attempt).
    pub error: Option<String>,
    /// Local jar cache contents (Task 2).
    pub cache: Vec<crate::cache::CacheEntry>,
    /// Total size of the cache in bytes.
    pub cache_bytes: u64,
    /// Installed JDKs from the last `ScanJava` (Task 9).
    pub runtimes: Vec<crate::java::Runtime>,
    /// Major of an in-flight portable-JDK download (`None` = idle).
    pub java_download: Option<u32>,
    /// (downloaded bytes, total bytes) of that download.
    pub java_progress: (u64, Option<u64>),
    /// Sidebar text filter.
    pub version_filter: String,
    /// Set by `select_mc`; consumed by the render's one-shot builds-scroll
    /// reset so switching versions never lands mid-list.
    pub reset_builds_scroll: bool,
}

/// The tab's one-time startup commands: refresh targets and the version list.
impl VersionsState {
    pub fn initial_commands(&mut self) -> Vec<VersionsCmd> {
        if self.requested {
            return Vec::new();
        }
        self.requested = true;
        vec![
            VersionsCmd::RefreshTargets,
            VersionsCmd::FetchVersions,
            VersionsCmd::ScanCache,
            VersionsCmd::ScanJava,
        ]
    }

    /// Ask the worker for the selected version's builds — once per selection
    /// (`select_mc` clears the guard, as does a successful response).
    pub fn take_build_request(&mut self) -> Option<VersionsCmd> {
        let mc = self.selected_mc.clone()?;
        if self.builds_for.as_deref() == Some(mc.as_str())
            || self.builds_requested_for.as_deref() == Some(mc.as_str())
        {
            return None;
        }
        self.builds_requested_for = Some(mc.clone());
        Some(VersionsCmd::FetchBuilds { mc })
    }

    /// Change the selected Minecraft version; the build list belongs to it.
    pub fn select_mc(&mut self, mc: &str) {
        self.selected_mc = Some(mc.to_string());
        self.selected_build = None;
        self.builds.clear();
        self.builds_for = None;
        self.builds_requested_for = None;
        self.acknowledge_world_change = false;
        self.reset_builds_scroll = true;
    }

    /// Classify the builds pane from what actually arrived: only a response
    /// that is still in flight may read as loading.
    pub fn builds_pane(&self) -> BuildsPane {
        let Some(mc) = self.selected_mc.as_deref() else {
            return BuildsPane::Loading;
        };
        if self.builds_for.as_deref() != Some(mc) {
            return BuildsPane::Loading;
        }
        if self.builds.is_empty() {
            return BuildsPane::Empty;
        }
        if visible_builds(&self.builds, self.show_experimental).is_empty() {
            BuildsPane::Filtered {
                hidden: self.builds.len(),
            }
        } else {
            BuildsPane::Ready
        }
    }

    /// The selected build as an installable target.
    pub fn selected_target(&self) -> Option<Target> {
        let mc = self.selected_mc.clone()?;
        let build_id = self.selected_build?;
        let build = self.builds.iter().find(|b| b.id == build_id)?;
        Some(Target {
            project: if self.project.is_empty() {
                "paper".into()
            } else {
                self.project.clone()
            },
            mc,
            build: build.id,
            channel: build.channel,
            sha256: build.sha256.clone(),
        })
    }

    /// Cross-format safety: acknowledge whenever the current jar is unknown
    /// or the target is a different Minecraft version.
    pub fn requires_ack(&self) -> bool {
        requires_ack(
            self.installed.as_ref(),
            self.selected_mc.as_deref().unwrap_or(""),
        )
    }

    /// The single primary button's command, or `None` when it must be
    /// disabled (busy, no target, already current/staged, unacked change).
    pub fn primary_command(&self, state: ServerState) -> Option<VersionsCmd> {
        if self.busy || self.requires_ack() && !self.acknowledge_world_change {
            return None;
        }
        let target = self.selected_target()?;
        if let Some(installed) = &self.installed {
            if installed.mc == target.mc && installed.build == target.build && target.build > 0 {
                return None;
            }
        }
        if let Some(staged) = &self.staged {
            if staged.mc == target.mc && staged.build == target.build {
                return None;
            }
        }
        let acknowledge_world_change = self.requires_ack() && self.acknowledge_world_change;
        Some(match state {
            ServerState::Offline => VersionsCmd::Install {
                target,
                acknowledge_world_change,
            },
            // Starting/Online/Paused/Draining: stage for the next start.
            _ => VersionsCmd::Stage {
                target,
                acknowledge_world_change,
            },
        })
    }

    /// The selected build is the installed one (`build > 0` = known build;
    /// `0` means "detected from a jar", never "current").
    pub fn is_current(&self, mc: &str, build: u64) -> bool {
        match &self.installed {
            Some(i) => build > 0 && i.mc == mc && i.build == build,
            None => false,
        }
    }

    /// The selected build is already in the local jar cache.
    pub fn is_cached(&self, mc: &str, build: u64) -> bool {
        self.cache.iter().any(|e| e.mc == mc && e.build == build)
    }

    /// The primary button's label for the current selection + engine state:
    /// Current / Switch (offline + cached) / Install (offline) / Stage
    /// (anything running always stages for the next start).
    pub fn button_label(&self, engine_state: ServerState) -> &'static str {
        let mc = self.selected_mc.as_deref().unwrap_or("");
        let build = self.selected_build.unwrap_or(0);
        if self.is_current(mc, build) {
            return "Current";
        }
        match engine_state {
            ServerState::Offline if self.is_cached(mc, build) => "Switch",
            ServerState::Offline => "Install",
            _ => "Stage",
        }
    }

    /// Java major the selection — or, without one, the installed jar —
    /// needs. `None` when neither is known (badge hidden, nothing blocked).
    pub fn java_required(&self) -> Option<u32> {
        let mc = self
            .selected_mc
            .as_deref()
            .or_else(|| self.installed.as_ref().map(|t| t.mc.as_str()))?;
        Some(crate::java::required_java(mc))
    }

    /// Extra detail when downgrading away from a Minecraft version the
    /// world has already booted on (the generic world-change warning still
    /// shows alongside — this is additive, per spec).
    pub fn downgrade_boot_warning(&self) -> Option<String> {
        let target = self.selected_target()?;
        let installed = self.installed.as_ref()?;
        if direction_from_order(&self.groups, &target.mc, &installed.mc) != WorldChange::Downgrade {
            return None;
        }
        let last = self.last_booted.as_deref()?;
        if direction_from_order(&self.groups, last, &target.mc) != WorldChange::Upgrade {
            return None;
        }
        Some(format!(
            "This world has already run on Minecraft {last}; downgrading to {} can \
             corrupt it.",
            target.mc
        ))
    }

    /// Fold a worker event into the tab state.
    pub fn on_event(&mut self, ev: VersionsEvent) {
        match ev {
            VersionsEvent::Versions(groups) => {
                if self.selected_mc.is_none() {
                    let installed_mc = self.installed.as_ref().map(|t| t.mc.clone());
                    let pick = installed_mc
                        .filter(|mc| groups.iter().any(|g| g.versions.contains(mc)))
                        .or_else(|| groups.first().and_then(|g| g.versions.first().cloned()));
                    if let Some(mc) = pick {
                        self.selected_mc = Some(mc);
                    }
                }
                self.groups = groups;
            }
            VersionsEvent::Builds { mc, builds } => {
                // Stale responses for a deselected version are dropped; only
                // the answer to the outstanding request is stored.
                if self.builds_requested_for.as_deref() == Some(mc.as_str()) {
                    self.builds_for = Some(mc);
                    self.builds = builds;
                    self.builds_requested_for = None;
                }
            }
            VersionsEvent::Targets {
                installed,
                staged,
                last_booted,
            } => {
                // Store what is on disk — including "no known target".
                self.installed = installed;
                if let Some(t) = &self.installed {
                    if self.selected_mc.is_none() {
                        self.selected_mc = Some(t.mc.clone());
                    }
                }
                self.staged = staged;
                self.last_booted = last_booted;
            }
            VersionsEvent::Started { target: _ } => {
                self.busy = true;
                self.error = None;
                self.progress = (0, None);
            }
            VersionsEvent::Progress { downloaded, total } => {
                self.progress = (downloaded, total);
            }
            VersionsEvent::Staged { target } => {
                self.busy = false;
                self.progress = (0, None);
                self.staged = Some(target);
                self.acknowledge_world_change = false;
                self.error = None;
            }
            VersionsEvent::Installed {
                target,
                world_change: _,
                backup: _,
            } => {
                self.busy = false;
                self.progress = (0, None);
                self.installed = Some(target);
                self.staged = None;
                self.acknowledge_world_change = false;
                self.error = None;
            }
            VersionsEvent::Cancelled => {
                self.busy = false;
                self.progress = (0, None);
                self.staged = None;
                self.error = None;
            }
            VersionsEvent::Cache { entries, bytes } => {
                self.cache = entries;
                self.cache_bytes = bytes;
            }
            // Only fires when startup seeding actually copied a jar — the
            // toast lands with the table redesign; nothing to record yet.
            VersionsEvent::Seeded { .. } => {}
            VersionsEvent::Failed(msg) => {
                self.busy = false;
                self.progress = (0, None);
                // Also clears a JDK download's spinner: a failed job must
                // never leave the Download button disabled forever.
                self.java_download = None;
                self.java_progress = (0, None);
                self.error = Some(msg);
            }
            VersionsEvent::Runtimes { entries } => {
                self.runtimes = entries;
            }
            VersionsEvent::JdkStarted { major } => {
                self.java_download = Some(major);
                self.java_progress = (0, None);
                self.error = None;
            }
            VersionsEvent::JdkProgress { downloaded, total } => {
                self.java_progress = (downloaded, total);
            }
            // A fresh `Runtimes` was sent just before this.
            VersionsEvent::JdkReady { .. } => {
                self.java_download = None;
                self.java_progress = (0, None);
            }
        }
    }
}

/// World-format gate shared with the engine: an unknown current jar or a
/// different Minecraft version both demand an explicit acknowledgement.
pub fn requires_ack(installed: Option<&Target>, mc: &str) -> bool {
    match installed {
        None => true,
        Some(installed) => installed.mc != mc,
    }
}

/// What the builds pane should say. Separates "still fetching" from
/// "fetched but nothing visible" — the old UI rendered both as loading,
/// so a version whose builds are all experimental looked stuck forever.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildsPane {
    /// No response for the selected version yet.
    Loading,
    /// The response arrived; the version has no builds at all.
    Empty,
    /// The response arrived, but every build is hidden by the toggle.
    Filtered { hidden: usize },
    /// At least one build is visible.
    Ready,
}

/// Builds the tab shows: everything, or stable-only (spec: experimental
/// builds — ALPHA/BETA and `-pre`/`-rc` versions — stay behind the toggle;
/// version-level filtering uses [`crate::versions::is_experimental_version`]).
pub fn visible_builds(builds: &[Build], show_experimental: bool) -> Vec<&Build> {
    if show_experimental {
        builds.iter().collect()
    } else {
        builds.iter().filter(|b| b.channel.is_stable()).collect()
    }
}

/// Human label for a staged jar: `Paper <mc> build <n>`, or the spec's
/// wording when the staged jar has no sidecar to identify it.
fn staged_label(s: &Target) -> String {
    if s.build > 0 {
        format!("Paper {} build {}", s.mc, s.build)
    } else {
        "staged jar (unknown target)".to_string()
    }
}

/// Build-grid tile metrics: square-ish cards, sized so a row always fits
/// the free width of the right pane.
const TILE_W_MIN: f32 = 180.0;
const TILE_H: f32 = 104.0;

/// Per-tile status, computed once per build before drawing.
#[derive(Debug, Clone, Copy)]
struct TileFlags {
    selected: bool,
    current: bool,
    staged: bool,
    recommended: bool,
    /// In the local jar cache (raw cache membership; the badge and the
    /// delete affordance additionally require `!current`).
    cached: bool,
}

/// What a tile click resolved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TileHit {
    None,
    Select,
    Delete,
}

/// Resolve a click position against the tile and its optional delete
/// affordance (the `×` in the top-right corner). Outside the tile or
/// without a pointer → [`TileHit::None`].
fn tile_hit(rect: egui::Rect, delete_rect: Option<egui::Rect>, pos: Option<egui::Pos2>) -> TileHit {
    let Some(pos) = pos else {
        return TileHit::None;
    };
    if !rect.contains(pos) {
        return TileHit::None;
    }
    if let Some(d) = delete_rect {
        if d.contains(pos) {
            return TileHit::Delete;
        }
    }
    TileHit::Select
}

/// Draw one build tile (number, channel, date, size, status badges) and
/// report what was clicked. Painted manually: the tile is a fixed
/// square, not a text widget.
fn build_tile(ui: &mut egui::Ui, build: &Build, width: f32, flags: TileFlags) -> TileHit {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, TILE_H), egui::Sense::click());

    let fill = if flags.selected {
        theme::SURFACE
    } else if response.hovered() {
        // Lift toward the card colour so the tile reads as interactive.
        theme::INPUT.gamma_multiply(2.0)
    } else {
        theme::INPUT
    };
    let stroke = if flags.selected {
        egui::Stroke::new(1.5, theme::ACCENT)
    } else {
        egui::Stroke::new(1.0, theme::BORDER)
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, egui::CornerRadius::same(7), fill);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(7),
        stroke,
        egui::StrokeKind::Inside,
    );

    let x = rect.min.x + 10.0;
    let mut y = rect.min.y + 9.0;

    painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_TOP,
        format!("build {}", build.id),
        egui::FontId::monospace(13.5),
        theme::TEXT,
    );
    y += 18.0;

    let channel_color = match build.channel {
        crate::versions::Channel::Stable => theme::GREEN,
        crate::versions::Channel::Beta => theme::AMBER,
        crate::versions::Channel::Alpha => theme::PURPLE,
        crate::versions::Channel::Unknown => theme::MUTED,
    };
    painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_TOP,
        build.channel.label(),
        egui::FontId::proportional(10.5),
        channel_color,
    );
    y += 15.0;

    if !build.published.is_empty() {
        let date = &build.published;
        let date = if date.len() >= 10 {
            &date[..10]
        } else {
            date.as_str()
        };
        painter.text(
            egui::pos2(x, y),
            egui::Align2::LEFT_TOP,
            date,
            egui::FontId::monospace(10.5),
            theme::MUTED,
        );
    }
    y += 15.0;

    painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_TOP,
        format!("{:.1} MiB", build.size as f64 / 1_048_576.0),
        egui::FontId::monospace(10.5),
        theme::MUTED,
    );
    y += 16.0;

    // Status badges left to right, each in its own colour; a badge that
    // would pass the right edge wraps to a second line (TILE_H fits two).
    let badge_font = egui::FontId::proportional(9.5);
    let mut bx = x;
    let mut by = y;
    for (text, color) in [
        flags.recommended.then_some(("RECOMMENDED", theme::ACCENT)),
        flags.current.then_some(("CURRENT", theme::GREEN)),
        (flags.cached && !flags.current).then_some(("CACHED", theme::ACCENT_SOFT)),
        flags.staged.then_some(("STAGED", theme::AMBER)),
    ]
    .into_iter()
    .flatten()
    {
        let galley = painter.layout_no_wrap(text.to_string(), badge_font.clone(), color);
        let w = galley.size().x;
        if bx > x && bx + w > rect.max.x - 8.0 {
            bx = x;
            by += 14.0;
        }
        painter.galley(egui::pos2(bx, by), galley, color);
        bx += w + 8.0;
    }

    // Delete affordance: cached but not the current build. Muted at rest,
    // red while the tile is hovered.
    let delete_rect = (flags.cached && !flags.current).then(|| {
        egui::Rect::from_min_size(rect.max - egui::vec2(20.0, 20.0), egui::vec2(14.0, 14.0))
    });
    if let Some(d) = delete_rect {
        let color = if response.hovered() {
            theme::RED
        } else {
            theme::MUTED
        };
        painter.text(
            d.center(),
            egui::Align2::CENTER_CENTER,
            "×",
            egui::FontId::proportional(12.0),
            color,
        );
    }

    if response.clicked() {
        tile_hit(rect, delete_rect, response.interact_pointer_pos())
    } else {
        TileHit::None
    }
}

/// The Versions tab: header chips, version/build panes, safety gate and the
/// primary action. Pure render — every side effect goes through `commands`.
pub fn versions_tab(
    ui: &mut egui::Ui,
    state: &mut VersionsState,
    engine_state: ServerState,
    commands: &mut Vec<EngineCmd>,
) {
    theme::card().show(ui, |ui| {
        // The card spans the whole window; the panes below then have the
        // full width to lay their tiles out in.
        ui.set_min_width(ui.available_width());

        // --- pinned title row: heading, chips, primary action -------------
        ui.horizontal(|ui| {
            ui.label(RichText::new("Versions").size(18.0).strong());
            let current = match &state.installed {
                Some(t) if t.build > 0 => format!("Paper {} build {}", t.mc, t.build),
                Some(t) => format!("{} (build unknown)", t.mc),
                None => "unknown".to_string(),
            };
            theme::chip(ui, "CURRENT TARGET", current);
            if let Some(s) = &state.staged {
                theme::chip(ui, "STAGED", staged_label(s));
            }
            // Java badge: green when the required major is installed,
            // spinner while downloading, amber + one-click download when
            // missing. Never blocks Install (warning + action only).
            if let Some(required) = state.java_required() {
                match state.runtimes.iter().find(|r| r.major == required) {
                    Some(rt) => {
                        ui.label(
                            RichText::new(format!("Java {required} ✓")).color(theme::GREEN),
                        )
                        .on_hover_text(rt.java_exe.display().to_string());
                    }
                    None => {
                        if state.java_download == Some(required) {
                            let (downloaded, _) = state.java_progress;
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new());
                                ui.label(format!(
                                    "downloading Java {required} … {:.1} MiB",
                                    downloaded as f64 / 1_048_576.0
                                ));
                            });
                        } else {
                            ui.colored_label(theme::AMBER, format!("Java {required} missing"));
                            let can = !state.busy && state.java_download.is_none();
                            if ui
                                .add_enabled(can, egui::Button::new("Download"))
                                .clicked()
                            {
                                commands.push(EngineCmd::Versions(VersionsCmd::DownloadJdk {
                                    major: required,
                                }));
                            }
                        }
                    }
                }
            }
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if state.selected_target().is_none() {
                        return;
                    }
                    let cmd = state.primary_command(engine_state);
                    let label = state.button_label(engine_state);
                    let hint = if state.busy {
                        "Waiting for the current download…"
                    } else if state.requires_ack() && !state.acknowledge_world_change {
                        "Confirm the world-change warning first"
                    } else if label == "Current" {
                        "This build is already installed"
                    } else {
                        "This build is already installed or staged"
                    };
                    let response = ui
                        .add_enabled(cmd.is_some(), egui::Button::new(label))
                        .on_disabled_hover_text(hint);
                    if response.clicked() {
                        if let Some(cmd) = cmd {
                            commands.push(EngineCmd::Versions(cmd));
                        }
                    }
                },
            );
        });
        ui.add_space(6.0);

        // --- pinned alert area: nothing here may scroll away --------------
        if let Some(err) = &state.error {
            ui.label(RichText::new(err.as_str()).color(theme::RED));
            ui.add_space(6.0);
        }

        // --- staged banner + cancel -------------------------------------
        if let Some(s) = &state.staged {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Staged: {} — applies on next start/restart",
                        staged_label(s)
                    ))
                    .color(theme::ACCENT_SOFT),
                );
                if ui
                    .add_enabled(!state.busy, egui::Button::new("Cancel"))
                    .clicked()
                {
                    commands.push(EngineCmd::Versions(VersionsCmd::CancelStaged));
                }
            });
            ui.add_space(6.0);
        }

                // --- safety gate, directly under the action button -------------
                if let Some(target) = state.selected_target() {
                    if state.requires_ack() {
                        let direction = state
                            .installed
                            .as_ref()
                            .map(|i| direction_from_order(&state.groups, &target.mc, &i.mc))
                            .unwrap_or(WorldChange::Unknown);
                        let warning = match direction {
                            WorldChange::Upgrade => {
                                "Worlds will be upgraded to the new format and cannot be downgraded"
                            }
                            WorldChange::Downgrade => {
                                "Paper cannot load newer worlds on an older Minecraft version without resetting the world"
                            }
                            WorldChange::Same => {
                                "Current world version is unknown; confirm before installing"
                            }
                            WorldChange::Unknown => {
                                "Current world version is unknown; confirm before installing"
                            }
                        };
                        ui.colored_label(theme::AMBER, warning);
                        // Extra detail: this world already booted on a
                        // newer version than the install target.
                        if let Some(extra) = state.downgrade_boot_warning() {
                            ui.colored_label(theme::AMBER, extra);
                        }
                        ui.add_space(4.0);
                        ui.checkbox(&mut state.acknowledge_world_change, "I understand");
                        ui.add_space(6.0);
                    }
                }

                // --- download progress, next to the button that started it -----
                if state.busy {
                    let (downloaded, total) = state.progress;
                    match total {
                        Some(total) if total > 0 => {
                            ui.add(
                                egui::ProgressBar::new(downloaded as f32 / total as f32)
                                    .show_percentage(),
                            );
                        }
                        _ => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new());
                                ui.label(format!(
                                    "{:.1} MiB downloaded",
                                    downloaded as f64 / 1_048_576.0
                                ));
                            });
                        }
                    }
                    ui.add_space(6.0);
                }

        // --- two panes, exactly the remaining viewport ---------------------
        let (panes, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), ui.available_height().max(160.0)),
            egui::Sense::hover(),
        );
        let left_w = 200.0;
        let gap = 8.0;
        let left_rect = egui::Rect::from_min_size(panes.min, egui::vec2(left_w, panes.height()));
        let right_rect = egui::Rect::from_min_size(
            panes.min + egui::vec2(left_w + gap, 0.0),
            egui::vec2(panes.width() - left_w - gap, panes.height()),
        );
        // Thin separator between the panes.
        ui.painter().vline(
            left_rect.max.x + gap / 2.0,
            left_rect.y_range(),
            egui::Stroke::new(1.0, theme::BORDER),
        );

        // LEFT — pinned header + filter, then its own scroll area.
        let mut left = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        theme::caption(&mut left, "MINECRAFT VERSIONS");
        left.add_space(4.0);
        left.add(
            egui::TextEdit::singleline(&mut state.version_filter)
                .hint_text("filter…")
                .desired_width(left_w - 4.0),
        );
        left.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("versions_rail_scroll")
            .max_height(left.available_height())
            .show(&mut left, |ui| {
                if state.groups.is_empty() {
                    ui.label(RichText::new("Loading version list…").color(theme::MUTED));
                }
                let filter = state.version_filter.to_lowercase();
                // Defer the selection until after the immutable walk.
                let mut clicked: Option<String> = None;
                for group in &state.groups {
                    // Visible = experimental toggle + text filter.
                    let versions: Vec<&String> = group
                        .versions
                        .iter()
                        .filter(|v| {
                            (state.show_experimental || !is_experimental_version(v))
                                && (filter.is_empty() || v.to_lowercase().contains(&filter))
                        })
                        .collect();
                    if versions.is_empty() {
                        continue;
                    }
                    ui.label(
                        RichText::new(group.major.as_str())
                            .strong()
                            .color(theme::MUTED),
                    );
                    for version in versions {
                        let selected = state.selected_mc.as_deref() == Some(version.as_str());
                        let installed_here = state
                            .installed
                            .as_ref()
                            .is_some_and(|t| t.mc.as_str() == version.as_str());
                        let label = if installed_here {
                            RichText::new(format!("● {version}")).color(theme::GREEN)
                        } else {
                            RichText::new(version.as_str())
                        };
                        if ui.selectable_label(selected, label).clicked() && !selected {
                            clicked = Some(version.clone());
                        }
                    }
                }
                if let Some(mc) = clicked {
                    state.select_mc(&mc);
                }
            });

        // RIGHT — pinned toolbar, then its own scroll area.
        let mut right = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        right.horizontal(|ui| {
            let toggled = ui.checkbox(&mut state.show_experimental, "Show experimental builds");
            if toggled.changed() {
                // The recommended/visible set changes in place.
                ui.ctx().request_repaint();
            }
            theme::caption(
                ui,
                &format!(
                    "cache {:.0} MiB",
                    state.cache_bytes as f64 / 1_048_576.0
                ),
            );
        });
        right.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("builds_grid_scroll")
            .max_height(right.available_height())
            .show(&mut right, |ui| {
                // One-shot: a freshly selected version starts at the top.
                if state.reset_builds_scroll {
                    state.reset_builds_scroll = false;
                    let top = ui.cursor().min;
                    ui.scroll_to_rect(
                        egui::Rect::from_min_size(top, egui::vec2(1.0, 1.0)),
                        Some(egui::Align::Min),
                    );
                }

                        if state.selected_mc.is_none() {
                            ui.label(
                                RichText::new("Pick a Minecraft version on the left.")
                                    .color(theme::MUTED),
                            );
                            return;
                        }

                        // Only a response still in flight may read as
                        // loading; a filtered-out list must say so.
                        match state.builds_pane() {
                            BuildsPane::Loading => {
                                ui.label(
                                    RichText::new("Loading builds…").color(theme::MUTED),
                                );
                                return;
                            }
                            BuildsPane::Empty => {
                                ui.label(
                                    RichText::new("No builds published for this version.")
                                        .color(theme::MUTED),
                                );
                                return;
                            }
                            BuildsPane::Filtered { hidden } => {
                                ui.label(
                                    RichText::new(format!(
                                        "All {hidden} builds for this version are \
                                         experimental — none are stable yet."
                                    ))
                                    .color(theme::MUTED),
                                );
                                ui.add_space(4.0);
                                if ui.button("Show experimental builds").clicked() {
                                    state.show_experimental = true;
                                    ui.ctx().request_repaint();
                                }
                                return;
                            }
                            BuildsPane::Ready => {}
                        }

                        // Clone out of the borrow so the rows can mutate the
                        // selection while they exist.
                        let builds: Vec<Build> =
                            visible_builds(&state.builds, state.show_experimental)
                                .into_iter()
                                .cloned()
                                .collect();

                        let recommended = latest_stable(&state.builds).map(|b| b.id);
                        let selected_mc = state.selected_mc.clone().unwrap_or_default();
                        // Cloned out of the borrow so the row closures can
                        // paint without holding `state`.
                        let installed = state.installed.clone();
                        let staged = state.staged.clone();
                        let selected_build = state.selected_build;

                        // One row at a time; each row divides the free width
                        // evenly so the grid fills the whole right pane.
                        let spacing = ui.spacing().item_spacing.x;
                        let avail = ui.available_width();
                        let cols = (((avail + spacing) / (TILE_W_MIN + spacing)).floor() as usize)
                            .max(1);
                        let tile_w =
                            ((avail - spacing * (cols as f32 - 1.0)) / cols as f32).max(96.0);

                        // Cached builds of the selected version, from the
                        // cloned data so the row closure never holds `state`.
                        let cached_builds: std::collections::HashSet<u64> = state
                            .cache
                            .iter()
                            .filter(|e| e.mc == selected_mc)
                            .map(|e| e.build)
                            .collect();

                        let mut clicked: Option<u64> = None;
                        let mut delete: Option<(String, u64)> = None;
                        for row in builds.chunks(cols) {
                            ui.horizontal(|ui| {
                                for build in row {
                                    let flags = TileFlags {
                                        selected: selected_build == Some(build.id),
                                        current: installed.as_ref().is_some_and(|t| {
                                            t.mc == selected_mc && t.build == build.id
                                        }),
                                        staged: staged.as_ref().is_some_and(|t| {
                                            t.mc == selected_mc && t.build == build.id
                                        }),
                                        recommended: recommended == Some(build.id),
                                        cached: cached_builds.contains(&build.id),
                                    };
                                    match build_tile(ui, build, tile_w, flags) {
                                        TileHit::Select => clicked = Some(build.id),
                                        TileHit::Delete => {
                                            delete = Some((selected_mc.clone(), build.id));
                                        }
                                        TileHit::None => {}
                                    }
                                }
                            });
                        }
                        if let Some(id) = clicked {
                            state.selected_build = Some(id);
                            state.acknowledge_world_change = false;
                        }
                        if let Some((mc, build)) = delete {
                            // The worker answers with a fresh `Cache` event,
                            // which updates the badge and the readout.
                            commands.push(EngineCmd::Versions(VersionsCmd::DeleteCached {
                                mc,
                                build,
                            }));
                        }
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::{Channel, WorldChange};

    fn target(mc: &str, build: u64) -> Target {
        Target {
            project: "paper".into(),
            mc: mc.into(),
            build,
            channel: Channel::Stable,
            sha256: "aa".into(),
        }
    }

    fn selecting(mc: &str, build: u64) -> VersionsState {
        VersionsState {
            selected_mc: Some(mc.into()),
            selected_build: Some(build),
            builds: vec![Build {
                id: build,
                channel: Channel::Stable,
                published: String::new(),
                sha256: "aa".into(),
                size: 1,
                url: String::new(),
            }],
            ..VersionsState::default()
        }
    }

    #[test]
    fn targets_event_records_last_booted() {
        let mut state = VersionsState::default();
        state.on_event(VersionsEvent::Targets {
            installed: None,
            staged: None,
            last_booted: Some("1.21.11".into()),
        });
        assert_eq!(state.last_booted.as_deref(), Some("1.21.11"));
    }

    #[test]
    fn initial_commands_include_cache_and_java_scans() {
        let mut state = VersionsState::default();
        let cmds = state.initial_commands();
        assert_eq!(cmds.len(), 4);
        assert!(matches!(cmds[0], VersionsCmd::RefreshTargets));
        assert!(matches!(cmds[1], VersionsCmd::FetchVersions));
        assert!(matches!(cmds[2], VersionsCmd::ScanCache));
        assert!(matches!(cmds[3], VersionsCmd::ScanJava));
    }

    #[test]
    fn button_label_matrix() {
        let mut state = selecting("1.21.11", 133);

        // uncached: Offline → Install, running → Stage.
        assert_eq!(state.button_label(ServerState::Offline), "Install");
        assert_eq!(state.button_label(ServerState::Online), "Stage");
        assert_eq!(state.button_label(ServerState::Starting), "Stage");

        // cached: Offline → Switch (the jar comes from the cache), but a
        // running server always stages for the next start.
        state.on_event(VersionsEvent::Cache {
            entries: vec![crate::cache::CacheEntry {
                mc: "1.21.11".into(),
                build: 133,
                sha256: "aa".into(),
                path: std::path::PathBuf::from("x.jar"),
                bytes: 1,
            }],
            bytes: 1,
        });
        assert!(state.is_cached("1.21.11", 133));
        assert_eq!(state.button_label(ServerState::Offline), "Switch");
        assert_eq!(state.button_label(ServerState::Online), "Stage");

        // current wins over everything, in every state.
        state.installed = Some(target("1.21.11", 133));
        assert_eq!(state.button_label(ServerState::Offline), "Current");
        assert_eq!(state.button_label(ServerState::Online), "Current");
    }

    #[test]
    fn is_cached_reads_the_cache_event() {
        let mut state = VersionsState::default();
        assert!(!state.is_cached("1.21.11", 132));
        state.on_event(VersionsEvent::Cache {
            entries: vec![crate::cache::CacheEntry {
                mc: "1.21.11".into(),
                build: 132,
                sha256: "aa".into(),
                path: std::path::PathBuf::from("x.jar"),
                bytes: 1,
            }],
            bytes: 1,
        });
        assert!(state.is_cached("1.21.11", 132));
        assert!(!state.is_cached("1.21.11", 131), "other build");
        assert!(!state.is_cached("1.20.4", 132), "other version");
    }

    #[test]
    fn select_mc_requests_a_scroll_reset() {
        let mut state = VersionsState::default();
        assert!(!state.reset_builds_scroll);
        state.select_mc("1.21.11");
        assert!(state.reset_builds_scroll);
    }

    #[test]
    fn downgrade_boot_warning_only_after_booting_newer() {
        let mut state = selecting("1.20.4", 100);
        state.groups = vec![
            VersionGroup {
                major: "1.21".into(),
                versions: vec!["1.21.11".into()],
            },
            VersionGroup {
                major: "1.20".into(),
                versions: vec!["1.20.4".into()],
            },
        ];
        state.installed = Some(target("1.21.11", 132)); // target is a downgrade

        // never booted → no extra detail
        assert!(state.downgrade_boot_warning().is_none());

        // booted on the newer version → warn about the downgrade
        state.last_booted = Some("1.21.11".into());
        let w = state
            .downgrade_boot_warning()
            .expect("downgrade after booting newer must warn");
        assert!(w.contains("1.21.11"), "{w}");
        assert!(w.contains("1.20.4"), "{w}");

        // last boot equals the target → nothing to warn about
        state.last_booted = Some("1.20.4".into());
        assert!(state.downgrade_boot_warning().is_none());

        // a version the order does not know → no direction, no warning
        state.last_booted = Some("1.19.0".into());
        assert!(state.downgrade_boot_warning().is_none());
    }

    #[test]
    fn java_required_follows_selection() {
        let mut state = VersionsState::default();
        assert_eq!(state.java_required(), None, "nothing known yet");

        // no selection → fall back to the installed jar
        state.installed = Some(target("1.20.4", 10));
        assert_eq!(state.java_required(), Some(17));

        // selection wins over the installed version
        state.selected_mc = Some("1.21.11".into());
        assert_eq!(state.java_required(), Some(21));
    }

    #[test]
    fn jdk_events_fold_progress_and_clear_on_ready_or_failure() {
        let mut state = VersionsState::default();
        state.on_event(VersionsEvent::JdkStarted { major: 21 });
        assert_eq!(state.java_download, Some(21));
        assert_eq!(state.java_progress, (0, None));

        state.on_event(VersionsEvent::JdkProgress {
            downloaded: 5,
            total: Some(10),
        });
        assert_eq!(state.java_progress, (5, Some(10)));

        state.on_event(VersionsEvent::Runtimes {
            entries: vec![crate::java::Runtime {
                java_exe: std::path::PathBuf::from("java.exe"),
                major: 21,
            }],
        });
        assert_eq!(state.runtimes.len(), 1);

        state.on_event(VersionsEvent::JdkReady { major: 21 });
        assert_eq!(state.java_download, None);
        assert_eq!(state.java_progress, (0, None));

        // a failed download must clear the spinner too, or the Download
        // button would stay disabled forever
        state.on_event(VersionsEvent::JdkStarted { major: 17 });
        state.on_event(VersionsEvent::Failed("boom".into()));
        assert_eq!(state.java_download, None);
        assert_eq!(state.error.as_deref(), Some("boom"));
    }

    #[test]
    fn cache_event_is_folded() {
        let mut state = VersionsState::default();
        state.on_event(VersionsEvent::Cache {
            entries: vec![crate::cache::CacheEntry {
                mc: "1.21.11".into(),
                build: 132,
                sha256: "abcdef0123456789".into(),
                path: std::path::PathBuf::from("x.jar"),
                bytes: 1024,
            }],
            bytes: 1024,
        });
        assert_eq!(state.cache.len(), 1);
        assert_eq!(state.cache_bytes, 1024);
    }

    #[test]
    fn builds_pane_separates_loading_from_filtered_and_empty() {
        let mut state = VersionsState {
            selected_mc: Some("26.4".into()),
            ..VersionsState::default()
        };
        assert_eq!(state.builds_pane(), BuildsPane::Loading, "no response yet");

        // The Fill response arrived, but every build is ALPHA and the
        // experimental toggle is off: this must NOT read as "loading".
        state.builds_for = Some("26.4".into());
        state.builds = vec![
            Build {
                id: 4,
                channel: Channel::Alpha,
                ..build(4)
            },
            Build {
                id: 3,
                channel: Channel::Alpha,
                ..build(3)
            },
        ];
        assert_eq!(state.builds_pane(), BuildsPane::Filtered { hidden: 2 });

        state.show_experimental = true;
        assert_eq!(state.builds_pane(), BuildsPane::Ready);

        state.show_experimental = false;
        state.builds.clear();
        assert_eq!(
            state.builds_pane(),
            BuildsPane::Empty,
            "fetched, zero builds"
        );
    }

    #[test]
    fn ack_is_required_without_an_installed_target_or_across_mc_versions() {
        assert!(requires_ack(None, "1.21.11"));
        assert!(requires_ack(Some(&target("1.21.11", 132)), "26.4"));
        assert!(!requires_ack(Some(&target("1.21.11", 132)), "1.21.11"));
    }

    #[test]
    fn primary_command_is_install_offline_and_stage_when_running() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 132));
        assert!(matches!(
            state.primary_command(ServerState::Offline),
            Some(VersionsCmd::Install { .. })
        ));
        assert!(matches!(
            state.primary_command(ServerState::Online),
            Some(VersionsCmd::Stage { .. })
        ));
        assert!(matches!(
            state.primary_command(ServerState::Starting),
            Some(VersionsCmd::Stage { .. })
        ));
    }

    #[test]
    fn primary_command_is_disabled_for_the_current_build_and_until_acknowledged() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 133));
        assert!(state.primary_command(ServerState::Offline).is_none());
        state.installed = Some(target("1.21.11", 132));
        state.acknowledge_world_change = false;
        state.selected_mc = Some("26.4".into());
        assert!(state.primary_command(ServerState::Offline).is_none());
        state.acknowledge_world_change = true;
        assert!(state.primary_command(ServerState::Offline).is_some());
    }

    #[test]
    fn events_clear_busy_and_track_targets() {
        let mut state = VersionsState::default();
        state.on_event(VersionsEvent::Started {
            target: target("1.21.11", 133),
        });
        assert!(state.busy);
        state.on_event(VersionsEvent::Installed {
            target: target("1.21.11", 133),
            world_change: WorldChange::Same,
            backup: None,
        });
        assert!(!state.busy);
        assert_eq!(state.installed.as_ref().unwrap().build, 133);
        assert!(state.staged.is_none());
        state.on_event(VersionsEvent::Failed("boom".into()));
        assert_eq!(state.error.as_deref(), Some("boom"));
    }

    #[test]
    fn initial_commands_run_once_and_experimental_builds_are_hidden() {
        let mut state = VersionsState::default();
        assert_eq!(state.initial_commands().len(), 4);
        assert!(state.initial_commands().is_empty());
        state.selected_mc = Some("1.21.11".into());
        assert!(matches!(
            state.take_build_request(),
            Some(VersionsCmd::FetchBuilds { .. })
        ));
        assert!(
            state.take_build_request().is_none(),
            "asked once per selection"
        );
        let builds = vec![
            Build {
                id: 133,
                channel: Channel::Beta,
                ..build(133)
            },
            Build {
                id: 132,
                channel: Channel::Stable,
                ..build(132)
            },
        ];
        assert_eq!(visible_builds(&builds, false).len(), 1);
        assert_eq!(visible_builds(&builds, true).len(), 2);
    }

    #[test]
    fn versions_tab_renders_headless_with_targets_and_builds() {
        let ctx = egui::Context::default();
        let mut state = selecting("1.21.11", 133);
        state.groups = vec![VersionGroup {
            major: "1.21".into(),
            versions: vec!["1.21.11".into()],
        }];
        state.builds_for = Some("1.21.11".into());
        state.installed = Some(target("1.21.11", 132));
        state.staged = Some(target("1.21.11", 134));
        state.acknowledge_world_change = true;
        let mut commands = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            versions_tab(ui, &mut state, ServerState::Offline, &mut commands);
        });
        output.drop_without_applying_deltas();
        assert!(commands.is_empty(), "a headless frame clicks nothing");
    }

    #[test]
    fn versions_tab_uses_the_viewport_height() {
        let ctx = egui::Context::default();
        let mut state = selecting("1.21.11", 133);
        state.groups = vec![VersionGroup {
            major: "1.21".into(),
            versions: vec!["1.21.11".into()],
        }];
        state.builds_for = Some("1.21.11".into());
        state.installed = Some(target("1.21.11", 132));
        // Far more tiles than fit: the tab must clamp to the viewport
        // instead of growing with its content.
        state.builds = (1u64..=40).chain(std::iter::once(133)).map(build).collect();
        let mut commands = Vec::new();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut used = 0.0;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let inner = ui.scope(|ui| {
                    versions_tab(ui, &mut state, ServerState::Offline, &mut commands);
                });
                used = inner.response.rect.height();
            },
        );
        output.drop_without_applying_deltas();
        assert!(
            used <= screen.height(),
            "tab occupied {used}px of a {}px viewport",
            screen.height()
        );
        assert!(commands.is_empty(), "a headless frame clicks nothing");
    }

    #[test]
    fn tile_hit_geometry() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(150.0, 96.0));
        let delete_rect =
            egui::Rect::from_min_size(rect.max - egui::vec2(20.0, 20.0), egui::vec2(14.0, 14.0));

        // Click inside the delete affordance → Delete.
        assert_eq!(
            tile_hit(rect, Some(delete_rect), Some(delete_rect.center())),
            TileHit::Delete
        );
        // Elsewhere inside the tile → Select.
        assert_eq!(
            tile_hit(
                rect,
                Some(delete_rect),
                Some(rect.min + egui::vec2(10.0, 10.0))
            ),
            TileHit::Select
        );
        // No affordance → any click inside the tile selects.
        assert_eq!(
            tile_hit(rect, None, Some(delete_rect.center())),
            TileHit::Select
        );
        // Click outside the tile → nothing.
        assert_eq!(
            tile_hit(rect, Some(delete_rect), Some(egui::pos2(10.0, 10.0))),
            TileHit::None
        );
        // No pointer (not a click) → nothing.
        assert_eq!(tile_hit(rect, Some(delete_rect), None), TileHit::None);
    }

    #[test]
    fn versions_tab_renders_cached_tiles_without_commands() {
        let ctx = egui::Context::default();
        let mut state = selecting("1.21.11", 133);
        state.groups = vec![VersionGroup {
            major: "1.21".into(),
            versions: vec!["1.21.11".into()],
        }];
        state.builds_for = Some("1.21.11".into());
        state.installed = Some(target("1.21.11", 132));
        state.on_event(VersionsEvent::Cache {
            entries: vec![crate::cache::CacheEntry {
                mc: "1.21.11".into(),
                build: 133,
                sha256: "aa".into(),
                path: std::path::PathBuf::from("x.jar"),
                bytes: 1,
            }],
            bytes: 1,
        });
        let mut commands = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            versions_tab(ui, &mut state, ServerState::Offline, &mut commands);
        });
        output.drop_without_applying_deltas();
        assert!(commands.is_empty(), "a headless frame clicks nothing");
    }

    #[test]
    fn java_badge_renders_all_three_paths_without_commands() {
        let ctx = egui::Context::default();
        let mut state = selecting("1.21.11", 133);
        state.groups = vec![VersionGroup {
            major: "1.21".into(),
            versions: vec!["1.21.11".into()],
        }];
        state.builds_for = Some("1.21.11".into());
        // java_required() == Some(21); no runtimes installed yet → the
        // "missing" path with an enabled Download button.
        assert_eq!(state.java_required(), Some(21));
        assert!(state.runtimes.is_empty());

        let mut commands = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            versions_tab(ui, &mut state, ServerState::Offline, &mut commands);
        });
        output.drop_without_applying_deltas();
        assert!(commands.is_empty(), "no click → no command");

        // Spinner path: a download in flight renders without panic.
        state.java_download = Some(21);
        state.java_progress = (512 * 1_048_576, Some(1_073_741_824));
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            versions_tab(ui, &mut state, ServerState::Offline, &mut commands);
        });
        output.drop_without_applying_deltas();
        assert!(commands.is_empty());

        // Installed runtime → the green badge path.
        state.java_download = None;
        state.runtimes = vec![crate::java::Runtime {
            java_exe: std::path::PathBuf::from("C:/jdk/bin/java.exe"),
            major: 21,
        }];
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            versions_tab(ui, &mut state, ServerState::Offline, &mut commands);
        });
        output.drop_without_applying_deltas();
        assert!(commands.is_empty());
    }

    fn build(id: u64) -> Build {
        Build {
            id,
            channel: Channel::Stable,
            published: String::new(),
            sha256: "aa".into(),
            size: 1,
            url: String::new(),
        }
    }
}
