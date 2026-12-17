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
    /// `(mc, build)` whose row is asking "Confirm Delete" (two-step delete).
    pub pending_delete: Option<(String, u64)>,
    /// Bottom-right toast: newest message wins, auto-expires.
    pub toast: Option<Toast>,
    /// Manual Refresh is in flight (targets, versions, cache, Java scan).
    pub refreshing: bool,
    /// How many of the four Refresh replies are still outstanding.
    refresh_pending: u8,
}

/// A short-lived confirmation bubble (install, switch, delete, JDK, seed).
#[derive(Debug, Clone)]
pub struct Toast {
    pub message: String,
    pub expires_at: std::time::Instant,
}

/// How long a toast stays on screen.
const TOAST_SECS: f32 = 4.0;

/// The tab's one-time startup commands: refresh targets and the version list.
impl VersionsState {
    pub fn initial_commands(&mut self) -> Vec<VersionsCmd> {
        if self.requested {
            return Vec::new();
        }
        self.requested = true;
        self.refreshing = true;
        self.refresh_pending = 4;
        vec![
            VersionsCmd::RefreshTargets,
            VersionsCmd::FetchVersions,
            VersionsCmd::ScanCache,
            VersionsCmd::ScanJava,
        ]
    }

    /// Manual Refresh: re-fetch targets, version list, cache and Java scan,
    /// and drop the build-list guard so the selected version's builds reload.
    pub fn refresh(&mut self) -> Vec<VersionsCmd> {
        self.builds_for = None;
        self.builds_requested_for = None;
        self.refreshing = true;
        self.refresh_pending = 4;
        vec![
            VersionsCmd::RefreshTargets,
            VersionsCmd::FetchVersions,
            VersionsCmd::ScanCache,
            VersionsCmd::ScanJava,
        ]
    }

    /// One of the four Refresh replies landed; the spinner clears when the
    /// last one arrives (or immediately on a failure).
    fn note_refresh_reply(&mut self) {
        if self.refreshing {
            self.refresh_pending = self.refresh_pending.saturating_sub(1);
            if self.refresh_pending == 0 {
                self.refreshing = false;
            }
        }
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
        self.builds.clear();
        self.builds_for = None;
        self.builds_requested_for = None;
        self.acknowledge_world_change = false;
        self.pending_delete = None;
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

    /// Any build of the selected version as an installable target. Row
    /// actions act on their own build; there is no build-selection concept.
    pub fn target_for(&self, mc: &str, build_id: u64) -> Option<Target> {
        let build = self.builds.iter().find(|b| b.id == build_id)?;
        Some(Target {
            project: if self.project.is_empty() {
                "paper".into()
            } else {
                self.project.clone()
            },
            mc: mc.to_string(),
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

    /// The command a row's install/switch/stage button emits, or `None`
    /// when it must be disabled: busy, the current build, already staged,
    /// or an unacknowledged cross-version change for *that row's* version.
    pub fn row_install_command(
        &self,
        mc: &str,
        build: u64,
        engine_state: ServerState,
    ) -> Option<VersionsCmd> {
        if self.busy || self.is_current(mc, build) {
            return None;
        }
        let target = self.target_for(mc, build)?;
        let needs_ack = requires_ack(self.installed.as_ref(), mc);
        if needs_ack && !self.acknowledge_world_change {
            return None;
        }
        if let Some(staged) = &self.staged {
            if staged.mc == mc && staged.build == build {
                return None;
            }
        }
        let acknowledge_world_change = needs_ack && self.acknowledge_world_change;
        Some(match engine_state {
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

    /// Deletion is offered for cached, non-current builds only. It is
    /// deliberately independent of the world-change acknowledgement: an
    /// inactive jar never touches the world.
    pub fn row_delete_enabled(&self, mc: &str, build: u64) -> bool {
        !self.busy && self.is_cached(mc, build) && !self.is_current(mc, build)
    }

    /// First click on `Delete`: swap that row into its confirm state.
    pub fn request_delete(&mut self, mc: &str, build: u64) {
        if self.row_delete_enabled(mc, build) {
            self.pending_delete = Some((mc.to_string(), build));
        }
    }

    pub fn cancel_delete(&mut self) {
        self.pending_delete = None;
    }

    pub fn is_confirming_delete(&self, mc: &str, build: u64) -> bool {
        self.pending_delete
            .as_ref()
            .is_some_and(|(m, b)| m == mc && *b == build)
    }

    /// Second click: consume the pending delete and answer with the command
    /// (re-validated — the cache may have changed under the confirm row).
    pub fn confirm_delete(&mut self) -> Option<VersionsCmd> {
        let (mc, build) = self.pending_delete.take()?;
        if !self.row_delete_enabled(&mc, build) {
            return None;
        }
        Some(VersionsCmd::DeleteCached { mc, build })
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

    /// A row's action label: Current / Switch (offline + cached) / Install
    /// (offline) / Stage (anything running always stages for the next start).
    pub fn row_label(&self, mc: &str, build: u64, engine_state: ServerState) -> &'static str {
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
        let target_mc = self.selected_mc.as_deref()?;
        let installed = self.installed.as_ref()?;
        if direction_from_order(&self.groups, target_mc, &installed.mc) != WorldChange::Downgrade {
            return None;
        }
        let last = self.last_booted.as_deref()?;
        if direction_from_order(&self.groups, last, target_mc) != WorldChange::Upgrade {
            return None;
        }
        Some(format!(
            "This world has already run on Minecraft {last}; downgrading to {target_mc} can \
             corrupt it."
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
                self.note_refresh_reply();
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
                self.note_refresh_reply();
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
                self.notify(format!(
                    "Staged {} build {} — applies on next start",
                    target.mc, target.build
                ));
                self.staged = Some(target);
                self.acknowledge_world_change = false;
                self.pending_delete = None;
                self.error = None;
            }
            VersionsEvent::Installed {
                target,
                world_change: _,
                backup,
            } => {
                self.busy = false;
                self.progress = (0, None);
                let verb = if self.is_cached(&target.mc, target.build) {
                    "Switched instantly to"
                } else {
                    "Installed & cached"
                };
                match &backup {
                    Some(path) => self.notify(format!(
                        "{verb} Paper {} build {} — world backed up to {}",
                        target.mc,
                        target.build,
                        path.display()
                    )),
                    None => {
                        self.notify(format!("{verb} Paper {} build {}", target.mc, target.build))
                    }
                }
                self.installed = Some(target);
                self.staged = None;
                self.acknowledge_world_change = false;
                self.pending_delete = None;
                self.error = None;
            }
            VersionsEvent::Cancelled => {
                self.busy = false;
                self.progress = (0, None);
                self.staged = None;
                self.pending_delete = None;
                self.error = None;
            }
            VersionsEvent::Cache { entries, bytes } => {
                self.cache = entries;
                self.cache_bytes = bytes;
                // A confirm row whose jar vanished (deleted elsewhere) must
                // not keep offering a delete that can no longer succeed.
                if let Some((mc, build)) = &self.pending_delete {
                    if !self.is_cached(mc, *build) {
                        self.pending_delete = None;
                    }
                }
                self.note_refresh_reply();
            }
            // Only fires when startup seeding actually copied a jar.
            VersionsEvent::Seeded { mc, build } => {
                self.notify(format!("Cached the running jar: {mc} build {build}"));
            }
            VersionsEvent::Deleted { mc, build } => {
                self.notify(format!("Deleted cached JAR for Paper {mc} build {build}"));
            }
            VersionsEvent::Failed(msg) => {
                self.busy = false;
                self.progress = (0, None);
                // Also clears a JDK download's spinner: a failed job must
                // never leave the Download button disabled forever.
                self.java_download = None;
                self.java_progress = (0, None);
                self.refreshing = false;
                self.refresh_pending = 0;
                self.error = Some(msg);
            }
            VersionsEvent::Runtimes { entries } => {
                self.runtimes = entries;
                self.note_refresh_reply();
            }
            VersionsEvent::TemurinScanned { entries, .. } => {
                self.runtimes = entries;
                self.note_refresh_reply();
            }
            VersionsEvent::JavaImportFailed(_) => {}
            VersionsEvent::JdkStarted { major } => {
                self.java_download = Some(major);
                self.java_progress = (0, None);
                self.error = None;
            }
            VersionsEvent::JdkProgress { downloaded, total } => {
                self.java_progress = (downloaded, total);
            }
            // A fresh `Runtimes` was sent just before this.
            VersionsEvent::JdkReady { major } => {
                self.java_download = None;
                self.java_progress = (0, None);
                self.notify(format!(
                    "Installed portable Eclipse Temurin Java {major} into runtimes/jdk-{major}/"
                ));
            }
            VersionsEvent::JdkRemoved { major } => {
                self.notify(format!("Removed runtimes/jdk-{major}/"));
            }
            // A cancelled hub-level JDK download: clear the spinner like a
            // failure but without the error line.
            VersionsEvent::JdkCancelled => {
                self.java_download = None;
                self.java_progress = (0, None);
            }
        }
    }

    /// Show a bottom-right toast; the newest message always wins.
    pub fn notify(&mut self, message: impl Into<String>) {
        self.toast = Some(Toast {
            message: message.into(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs_f32(TOAST_SECS),
        });
    }

    /// Drop the toast once its lifetime elapsed (called every frame).
    pub fn expire_toast(&mut self) {
        if self
            .toast
            .as_ref()
            .is_some_and(|t| t.expires_at <= std::time::Instant::now())
        {
            self.toast = None;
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

/// Table geometry: one shared column layout for the pinned header and every
/// row, so the columns always line up.
const ROW_H: f32 = 40.0;
const HEADER_H: f32 = 26.0;
const COL_GAP: f32 = 8.0;
/// Inner left padding before the first cell.
const CELL_PAD: f32 = 10.0;
/// Right-pane width at which the table switches to its wide column set.
const WIDE_MIN: f32 = 720.0;
/// Right-pane width below which the toolbar hint is dropped.
const HINT_MIN: f32 = 680.0;
/// Extra padding reserved next to the scrollbar, on top of its bar width.
const GUTTER_PAD: f32 = 8.0;

/// Space to keep clear at the right edge of the table so the floating
/// scrollbar never overlaps the action buttons.
fn scroll_gutter(bar_width: f32) -> f32 {
    bar_width + GUTTER_PAD
}

fn toolbar_hint_visible(pane_width: f32) -> bool {
    pane_width >= HINT_MIN
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Build,
    Date,
    Size,
    Channel,
    Recommended,
    Cache,
    Actions,
}

impl Column {
    fn header(self) -> &'static str {
        match self {
            Column::Build => "BUILD",
            Column::Date => "RELEASE DATE",
            Column::Size => "FILE SIZE",
            Column::Channel => "CHANNEL",
            Column::Recommended => "RECOMMENDED",
            Column::Cache => "CACHE STATUS",
            Column::Actions => "ACTIONS",
        }
    }

    /// Smallest width that keeps this cell's content readable.
    fn min_width(self) -> f32 {
        match self {
            Column::Build => 120.0,
            Column::Date => 85.0,
            Column::Size => 68.0,
            Column::Channel => 62.0,
            Column::Recommended => 92.0,
            Column::Cache => 82.0,
            Column::Actions => 150.0,
        }
    }

    /// Share of the spare width this column receives.
    fn weight(self) -> f32 {
        match self {
            Column::Build => 2.0,
            Column::Date => 1.5,
            Column::Size => 1.0,
            Column::Channel => 1.0,
            Column::Recommended => 2.0,
            Column::Cache => 1.5,
            Column::Actions => 2.5,
        }
    }
}

const WIDE_COLUMNS: [Column; 7] = [
    Column::Build,
    Column::Date,
    Column::Size,
    Column::Channel,
    Column::Recommended,
    Column::Cache,
    Column::Actions,
];
const COMPACT_COLUMNS: [Column; 5] = [
    Column::Build,
    Column::Date,
    Column::Channel,
    Column::Cache,
    Column::Actions,
];

/// Responsive column layout shared by the pinned header and the rows.
/// `pane_width` is the right pane's full width; `gutter` is reserved on the
/// right for the scrollbar so buttons never sit under it.
struct TableLayout {
    columns: &'static [Column],
    widths: Vec<f32>,
}

impl TableLayout {
    fn for_pane(pane_width: f32, gutter: f32) -> Self {
        let compact = pane_width < WIDE_MIN;
        let columns: &'static [Column] = if compact {
            &COMPACT_COLUMNS
        } else {
            &WIDE_COLUMNS
        };
        let gaps = COL_GAP * (columns.len() as f32 - 1.0);
        let usable = (pane_width - gutter - gaps - CELL_PAD).max(0.0);
        let mins: Vec<f32> = columns.iter().map(|c| c.min_width()).collect();
        let total_min: f32 = mins.iter().sum();
        let widths = if usable >= total_min {
            let extra = usable - total_min;
            let total_weight: f32 = columns.iter().map(|c| c.weight()).sum();
            columns
                .iter()
                .zip(&mins)
                .map(|(c, min)| min + extra * c.weight() / total_weight)
                .collect()
        } else {
            // Crushed below every minimum: scale down, never to zero.
            let scale = usable / total_min.max(1.0);
            mins.iter().map(|m| (m * scale).max(1.0)).collect()
        };
        Self { columns, widths }
    }

    /// Full width of the header/row content: left pad, cells and gaps.
    fn content_width(&self) -> f32 {
        CELL_PAD + self.widths.iter().sum::<f32>() + COL_GAP * (self.widths.len() as f32 - 1.0)
    }

    /// Split a row rect into one cell rect per visible column.
    fn cells(&self, rect: egui::Rect) -> Vec<egui::Rect> {
        let mut x = rect.min.x + CELL_PAD;
        self.widths
            .iter()
            .map(|w| {
                let cell = egui::Rect::from_min_size(
                    egui::pos2(x, rect.min.y),
                    egui::vec2(*w, rect.height()),
                );
                x += w + COL_GAP;
                cell
            })
            .collect()
    }

    fn index_of(&self, column: Column) -> Option<usize> {
        self.columns.iter().position(|c| *c == column)
    }
}

fn channel_color(channel: crate::versions::Channel) -> egui::Color32 {
    match channel {
        crate::versions::Channel::Stable => theme::GREEN,
        crate::versions::Channel::Beta => theme::AMBER,
        crate::versions::Channel::Alpha => theme::PURPLE,
        crate::versions::Channel::Unknown => theme::MUTED,
    }
}

/// Lay out a single line of text, eliding with `…` when it exceeds
/// `max_width`, so a label can never spill into the next cell.
fn fit_text(
    painter: &egui::Painter,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

/// Draw a small coloured pill whose left edge sits at `left_center`,
/// shrinking its label so the pill never exceeds `max_width`.
fn pill(
    painter: &egui::Painter,
    left_center: egui::Pos2,
    text: &str,
    color: egui::Color32,
    max_width: f32,
) {
    let pad = egui::vec2(6.0, 2.0);
    let galley = fit_text(
        painter,
        text,
        egui::FontId::proportional(10.5),
        color,
        (max_width - pad.x * 2.0).max(1.0),
    );
    let size = galley.size() + pad * 2.0;
    let rect = egui::Rect::from_min_size(left_center - egui::vec2(0.0, size.y / 2.0), size);
    painter.rect_filled(
        rect,
        egui::CornerRadius::same(4),
        color.gamma_multiply(0.16),
    );
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(4),
        egui::Stroke::new(1.0, color.gamma_multiply(0.45)),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + pad, galley, color);
}

/// Everything a row needs that comes from tab state, resolved by the caller.
struct RowFlags {
    current: bool,
    recommended: bool,
    cached: bool,
    confirming: bool,
    install_label: &'static str,
    install_enabled: bool,
    install_hint: &'static str,
    delete_enabled: bool,
}

/// What a click on a row's action buttons resolved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowHit {
    None,
    Install,
    Delete,
    ConfirmDelete,
    CancelDelete,
}

/// Pinned column header, sharing the row layout so titles stay aligned.
fn table_header(ui: &mut egui::Ui, layout: &TableLayout) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(layout.content_width(), HEADER_H),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        egui::CornerRadius::same(4),
        theme::SURFACE.gamma_multiply(0.45),
    );
    for (column, cell) in layout.columns.iter().zip(layout.cells(rect)) {
        let galley = fit_text(
            &painter,
            column.header(),
            egui::FontId::proportional(10.0),
            theme::MUTED,
            cell.width() - 4.0,
        );
        let x = if *column == Column::Actions {
            cell.max.x - 2.0 - galley.size().x
        } else {
            cell.min.x
        };
        let y = cell.center().y - galley.size().y / 2.0;
        painter.galley(egui::pos2(x, y), galley, theme::MUTED);
    }
}

/// One table row: highlight, metric cells, badges and its action buttons.
fn build_row(ui: &mut egui::Ui, build: &Build, layout: &TableLayout, flags: RowFlags) -> RowHit {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(layout.content_width(), ROW_H),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return RowHit::None;
    }

    let painter = ui.painter_at(rect);
    let fill = if flags.current {
        theme::GREEN.gamma_multiply(0.09)
    } else if response.hovered() {
        theme::SURFACE.gamma_multiply(0.55)
    } else {
        egui::Color32::TRANSPARENT
    };
    painter.rect_filled(rect, egui::CornerRadius::same(6), fill);
    if flags.current {
        // Left accent: this row is the jar on disk right now.
        painter.rect_filled(
            egui::Rect::from_min_size(
                rect.min + egui::vec2(0.0, 5.0),
                egui::vec2(3.0, rect.height() - 10.0),
            ),
            egui::CornerRadius::same(2),
            theme::GREEN,
        );
    }

    let cells = layout.cells(rect);
    let recommended_column_shown = layout.index_of(Column::Recommended).is_some();

    for (column, cell) in layout.columns.iter().zip(&cells) {
        match column {
            Column::Build => {
                // Emerald dot on the current row, and (compact mode only) a
                // small star folding in the hidden RECOMMENDED column.
                let mut x = cell.left_center().x;
                if flags.current {
                    painter.circle_filled(egui::pos2(x + 3.0, rect.center().y), 3.0, theme::GREEN);
                    x += 12.0;
                }
                if flags.recommended && !recommended_column_shown {
                    let star = fit_text(
                        &painter,
                        "★",
                        egui::FontId::proportional(11.0),
                        theme::ACCENT,
                        cell.max.x - x,
                    );
                    painter.galley(
                        egui::pos2(x, rect.center().y - star.size().y / 2.0),
                        star,
                        theme::ACCENT,
                    );
                    x += 14.0;
                }
                let color = if flags.current {
                    theme::GREEN
                } else {
                    theme::TEXT
                };
                let galley = fit_text(
                    &painter,
                    &format!("build {}", build.id),
                    egui::FontId::monospace(12.5),
                    color,
                    (cell.max.x - x).max(1.0),
                );
                painter.galley(
                    egui::pos2(x, rect.center().y - galley.size().y / 2.0),
                    galley,
                    color,
                );
            }
            Column::Date => {
                // Fill's RFC 3339 timestamp, trimmed to the day.
                let date = if build.published.is_empty() {
                    "—"
                } else if build.published.len() >= 10 {
                    &build.published[..10]
                } else {
                    build.published.as_str()
                };
                let galley = fit_text(
                    &painter,
                    date,
                    egui::FontId::monospace(11.5),
                    theme::MUTED,
                    cell.width(),
                );
                painter.galley(
                    egui::pos2(cell.min.x, rect.center().y - galley.size().y / 2.0),
                    galley,
                    theme::MUTED,
                );
            }
            Column::Size => {
                let galley = fit_text(
                    &painter,
                    &format!("{:.1} MiB", build.size as f64 / 1_048_576.0),
                    egui::FontId::monospace(11.5),
                    theme::MUTED,
                    cell.width(),
                );
                painter.galley(
                    egui::pos2(cell.min.x, rect.center().y - galley.size().y / 2.0),
                    galley,
                    theme::MUTED,
                );
            }
            Column::Channel => {
                pill(
                    &painter,
                    cell.left_center(),
                    build.channel.label(),
                    channel_color(build.channel),
                    cell.width(),
                );
            }
            Column::Recommended => {
                if flags.recommended {
                    pill(
                        &painter,
                        cell.left_center(),
                        "RECOMMENDED",
                        theme::ACCENT,
                        cell.width(),
                    );
                } else {
                    let galley = fit_text(
                        &painter,
                        "—",
                        egui::FontId::monospace(11.5),
                        theme::MUTED,
                        cell.width(),
                    );
                    painter.galley(
                        egui::pos2(cell.min.x, rect.center().y - galley.size().y / 2.0),
                        galley,
                        theme::MUTED,
                    );
                }
            }
            Column::Cache => {
                // While a delete is being confirmed the buttons borrow this
                // cell, so no pill is drawn.
                if !flags.confirming {
                    if flags.current {
                        pill(
                            &painter,
                            cell.left_center(),
                            "CURRENT",
                            theme::GREEN,
                            cell.width(),
                        );
                    } else if flags.cached {
                        pill(
                            &painter,
                            cell.left_center(),
                            "CACHED",
                            theme::ACCENT_SOFT,
                            cell.width(),
                        );
                    } else {
                        let galley = fit_text(
                            &painter,
                            "—",
                            egui::FontId::monospace(11.5),
                            theme::MUTED,
                            cell.width(),
                        );
                        painter.galley(
                            egui::pos2(cell.min.x, rect.center().y - galley.size().y / 2.0),
                            galley,
                            theme::MUTED,
                        );
                    }
                }
            }
            Column::Actions => {}
        }
    }

    // Actions: right-aligned buttons inside their own cell, so they can never
    // reach the scrollbar gutter. The confirm pair borrows the cache cell's
    // width so both buttons fit even at the minimum window size.
    let actions_index = layout
        .index_of(Column::Actions)
        .expect("every layout has an actions column");
    let actions_rect = if flags.confirming {
        match layout.index_of(Column::Cache) {
            Some(cache) => egui::Rect::from_min_max(cells[cache].min, cells[actions_index].max),
            None => cells[actions_index],
        }
    } else {
        cells[actions_index]
    };
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(actions_rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    actions.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
    actions.spacing_mut().item_spacing.x = 8.0;
    let mut hit = RowHit::None;
    if flags.current {
        actions
            .add_enabled(false, egui::Button::new("Current"))
            .on_disabled_hover_text("This build is already installed");
    } else if flags.confirming {
        let confirm = actions.add(
            egui::Button::new(RichText::new("Confirm Delete").color(egui::Color32::WHITE))
                .fill(theme::RED),
        );
        let confirm = confirm.on_hover_cursor(egui::CursorIcon::PointingHand);
        theme::hover_polish(&actions, "versions-confirm-delete", &confirm, 6);
        if confirm.clicked() {
            hit = RowHit::ConfirmDelete;
        }
        if theme::action_button(&mut actions, "versions-cancel-delete", "Cancel", true).clicked() {
            hit = RowHit::CancelDelete;
        }
    } else if flags.cached {
        if theme::action_button(
            &mut actions,
            ("versions-delete", build.id),
            "Delete",
            flags.delete_enabled,
        )
        .clicked()
        {
            hit = RowHit::Delete;
        }
        if theme::action_button(
            &mut actions,
            ("versions-install", build.id),
            flags.install_label,
            flags.install_enabled,
        )
        .on_disabled_hover_text(flags.install_hint)
        .clicked()
        {
            hit = RowHit::Install;
        }
    } else if theme::action_button(
        &mut actions,
        ("versions-install", build.id),
        flags.install_label,
        flags.install_enabled,
    )
    .on_disabled_hover_text(flags.install_hint)
    .clicked()
    {
        hit = RowHit::Install;
    }
    hit
}
/// The Versions tab: header chips, version rail, build table and the safety
/// gate. Pure render — every side effect goes through `commands`.
pub fn versions_tab(
    ui: &mut egui::Ui,
    state: &mut VersionsState,
    engine_state: ServerState,
    commands: &mut Vec<EngineCmd>,
) {
    theme::card().show(ui, |ui| {
        // The card spans the whole window; the panes below then have the
        // full width to lay the table out in.
        ui.set_min_width(ui.available_width());

        // --- pinned title row: heading, chips, cache readout ---------------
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
                match crate::java::pick(required, &state.runtimes) {
                    Some(exe) => {
                        let major = state
                            .runtimes
                            .iter()
                            .find(|r| r.java_exe == exe)
                            .map(|r| r.major)
                            .unwrap_or(required);
                        ui.label(RichText::new(format!("Java {major} ✓")).color(theme::GREEN))
                            .on_hover_text(exe.display().to_string());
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
                            if theme::action_button(ui, "versions-download-jdk", "Download", can)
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
            // The old header action is gone: every row owns its own button.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                theme::caption(
                    ui,
                    &format!(
                        "cache {:.0} MiB ({} JARs)",
                        state.cache_bytes as f64 / 1_048_576.0,
                        state.cache.len()
                    ),
                );
                if theme::refresh_button(
                    ui,
                    "versions-refresh",
                    "Refresh",
                    !state.refreshing,
                )
                .on_hover_text("Re-check targets, versions, cache and Java")
                .clicked()
                {
                    for cmd in state.refresh() {
                        commands.push(EngineCmd::Versions(cmd));
                    }
                }
                theme::refresh_indicator(ui, state.refreshing, "Refreshing…");
            });
        });
        ui.add_space(6.0);

        // --- pinned alert area: nothing here may scroll away --------------
        if let Some(err) = &state.error {
            ui.label(RichText::new(err.as_str()).color(theme::RED));
            ui.add_space(6.0);
        }

        // --- staged banner + cancel ---------------------------------------
        if let Some(s) = &state.staged {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new(format!(
                        "Staged: {} — applies on next start/restart",
                        staged_label(s)
                    ))
                    .color(theme::ACCENT_SOFT),
                );
                if theme::action_button(ui, "versions-cancel-staged", "Cancel", !state.busy)
                    .clicked()
                {
                    commands.push(EngineCmd::Versions(VersionsCmd::CancelStaged));
                }
            });
            ui.add_space(6.0);
        }

        // --- safety gate, pinned under the header -------------------------
        if state.selected_mc.is_some() && state.requires_ack() {
            let target_mc = state.selected_mc.clone().unwrap_or_default();
            let direction = state
                .installed
                .as_ref()
                .map(|i| direction_from_order(&state.groups, &target_mc, &i.mc))
                .unwrap_or(WorldChange::Unknown);
            let warning = match direction {
                WorldChange::Upgrade => {
                    "Worlds will be upgraded to the new format and cannot be downgraded"
                }
                WorldChange::Downgrade => {
                    "Paper cannot load newer worlds on an older Minecraft version without resetting the world"
                }
                WorldChange::Same | WorldChange::Unknown => {
                    "Current world version is unknown; confirm before installing"
                }
            };
            ui.colored_label(theme::AMBER, warning);
            // Extra detail: this world already booted on a newer version
            // than the install target.
            if let Some(extra) = state.downgrade_boot_warning() {
                ui.colored_label(theme::AMBER, extra);
            }
            ui.add_space(4.0);
            ui.checkbox(&mut state.acknowledge_world_change, "I understand");
            ui.add_space(6.0);
        }

        // --- download progress, next to the rows that started it ----------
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

        // LEFT — pinned header + filter, then its own scroll area. The
        // scroll area fills the rail (`auto_shrink` off) so the scrollbar
        // mounts at the far-right edge and the wheel works anywhere.
        let mut left = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        theme::caption(&mut left, "MINECRAFT VERSIONS");
        left.add_space(4.0);
        left.horizontal(|ui| {
            let clear_w = if state.version_filter.is_empty() {
                0.0
            } else {
                24.0
            };
            let w = (ui.available_width() - clear_w - ui.spacing().item_spacing.x).max(40.0);
            ui.add_sized(
                [w, 24.0],
                egui::TextEdit::singleline(&mut state.version_filter).hint_text("filter…"),
            );
            if clear_w > 0.0 && ui.small_button("✕").clicked() {
                state.version_filter.clear();
            }
        });
        left.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("versions_rail_scroll")
            .auto_shrink([false, false])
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
                    ui.add_space(2.0);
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
                        // Full-width hit area (click + wheel anywhere), but the
                        // label stays left-aligned with a little padding.
                        let (row_rect, row) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 22.0),
                            egui::Sense::click(),
                        );
                        if ui.is_rect_visible(row_rect) {
                            let painter = ui.painter_at(row_rect);
                            if selected {
                                painter.rect_filled(
                                    row_rect,
                                    egui::CornerRadius::same(4),
                                    ui.visuals().selection.bg_fill.gamma_multiply(0.35),
                                );
                            } else if row.hovered() {
                                painter.rect_filled(
                                    row_rect,
                                    egui::CornerRadius::same(4),
                                    theme::SURFACE.gamma_multiply(0.55),
                                );
                            }
                        }
                        let mut text_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(row_rect.shrink2(egui::vec2(8.0, 0.0)))
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        if installed_here {
                            text_ui.label(
                                RichText::new(format!("● {version}")).color(theme::GREEN),
                            );
                        } else if selected {
                            text_ui.label(RichText::new(version.as_str()).strong());
                        } else {
                            text_ui.label(RichText::new(version.as_str()));
                        }
                        if row.clicked() && !selected {
                            clicked = Some(version.clone());
                        }
                    }
                }
                if let Some(mc) = clicked {
                    state.select_mc(&mc);
                }
            });

        // RIGHT — pinned toolbar + column header, then the table body.
        let mut right = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let pane_width = right.available_width();
        right.horizontal(|ui| {
            let toggled = ui.checkbox(&mut state.show_experimental, "Show experimental builds");
            if toggled.changed() {
                // The recommended/visible set changes in place.
                ui.ctx().request_repaint();
            }
            // The hint is the first thing to go when the pane narrows.
            if toolbar_hint_visible(pane_width) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::caption(
                        ui,
                        "Active row highlighted in emerald · cached builds switch instantly",
                    );
                });
            }
        });
        right.add_space(4.0);

        // One layout for the header and every row, with the scrollbar's
        // gutter already subtracted so the actions column stops short of it.
        let gutter = scroll_gutter(right.spacing().scroll.bar_width);
        let layout = TableLayout::for_pane(pane_width, gutter);
        table_header(&mut right, &layout);
        right.add_space(2.0);

        egui::ScrollArea::vertical()
            .id_salt("builds_table_scroll")
            .auto_shrink([false, false])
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
                        RichText::new("Pick a Minecraft version on the left.").color(theme::MUTED),
                    );
                    return;
                }

                // Only a response still in flight may read as loading; a
                // filtered-out list must say so.
                match state.builds_pane() {
                    BuildsPane::Loading => {
                        ui.label(RichText::new("Loading builds…").color(theme::MUTED));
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
                        if theme::action_button(
                            ui,
                            "versions-show-experimental",
                            "Show experimental builds",
                            true,
                        )
                        .clicked()
                        {
                            state.show_experimental = true;
                            ui.ctx().request_repaint();
                        }
                        return;
                    }
                    BuildsPane::Ready => {}
                }

                // Clone out of the borrow so the rows can mutate the
                // pending-delete state while they exist.
                let builds: Vec<Build> = visible_builds(&state.builds, state.show_experimental)
                    .into_iter()
                    .cloned()
                    .collect();
                let recommended = latest_stable(&state.builds).map(|b| b.id);
                let selected_mc = state.selected_mc.clone().unwrap_or_default();
                let installed = state.installed.clone();
                let staged = state.staged.clone();
                // Cached builds of the selected version, from the cloned
                // data so the row loop never holds `state`.
                let cached_builds: std::collections::HashSet<u64> = state
                    .cache
                    .iter()
                    .filter(|e| e.mc == selected_mc)
                    .map(|e| e.build)
                    .collect();

                let mut hit: Option<(RowHit, u64)> = None;
                for build in &builds {
                    let current = installed
                        .as_ref()
                        .is_some_and(|t| t.mc == selected_mc && t.build == build.id);
                    let staged_here = staged
                        .as_ref()
                        .is_some_and(|t| t.mc == selected_mc && t.build == build.id);
                    let install_hint = if state.busy {
                        "Waiting for the current download…"
                    } else if state.requires_ack() && !state.acknowledge_world_change {
                        "Confirm the world-change warning first"
                    } else if staged_here {
                        "This build is already staged"
                    } else {
                        "This build is already installed"
                    };
                    let flags = RowFlags {
                        current,
                        recommended: recommended == Some(build.id),
                        cached: cached_builds.contains(&build.id),
                        confirming: state.is_confirming_delete(&selected_mc, build.id),
                        install_label: state.row_label(&selected_mc, build.id, engine_state),
                        install_enabled: state
                            .row_install_command(&selected_mc, build.id, engine_state)
                            .is_some(),
                        install_hint,
                        delete_enabled: state.row_delete_enabled(&selected_mc, build.id),
                    };
                    match build_row(ui, build, &layout, flags) {
                        RowHit::None => {}
                        other => hit = Some((other, build.id)),
                    }
                }

                if let Some((hit, build)) = hit {
                    match hit {
                        RowHit::Install => {
                            if let Some(cmd) =
                                state.row_install_command(&selected_mc, build, engine_state)
                            {
                                commands.push(EngineCmd::Versions(cmd));
                            }
                        }
                        RowHit::Delete => state.request_delete(&selected_mc, build),
                        RowHit::ConfirmDelete => {
                            if let Some(cmd) = state.confirm_delete() {
                                commands.push(EngineCmd::Versions(cmd));
                            }
                        }
                        RowHit::CancelDelete => state.cancel_delete(),
                        RowHit::None => {}
                    }
                }
            });
    });

    // --- toast: bottom-right of the tab, newest wins, auto-expiring ------
    state.expire_toast();
    if let Some(toast) = &state.toast {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
        let screen = ui.max_rect();
        let pad = egui::vec2(14.0, 9.0);
        let max_text_w = (screen.width() * 0.45).clamp(180.0, 460.0);
        let painter = ui.painter();
        let galley = painter.layout(
            toast.message.clone(),
            egui::FontId::proportional(12.0),
            theme::TEXT,
            max_text_w,
        );
        let size = galley.size() + pad * 2.0;
        let rect = egui::Rect::from_min_size(screen.max - size - egui::vec2(18.0, 16.0), size);
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(8),
            theme::SURFACE.gamma_multiply(0.98),
        );
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(8),
            egui::Stroke::new(1.0, theme::GREEN.gamma_multiply(0.55)),
            egui::StrokeKind::Inside,
        );
        // Left accent bar, matching the emerald "done" language of the rows.
        painter.rect_filled(
            egui::Rect::from_min_size(
                rect.min + egui::vec2(0.0, 6.0),
                egui::vec2(3.0, rect.height() - 12.0),
            ),
            egui::CornerRadius::same(2),
            theme::GREEN,
        );
        painter.galley(rect.min + pad, galley, theme::TEXT);
    }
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

    /// Fold a one-entry cache event into the state (the worker answers
    /// `ScanCache`/`DeleteCached` with a fresh `Cache`).
    fn with_cache(state: &mut VersionsState, mc: &str, build: u64) {
        state.on_event(VersionsEvent::Cache {
            entries: vec![crate::cache::CacheEntry {
                mc: mc.into(),
                build,
                sha256: "aa".into(),
                path: std::path::PathBuf::from("x.jar"),
                bytes: 1,
            }],
            bytes: 1,
        });
    }

    #[test]
    fn row_labels_follow_cache_and_engine_state() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 132));

        // uncached: Offline → Install, running → Stage.
        assert_eq!(
            state.row_label("1.21.11", 133, ServerState::Offline),
            "Install"
        );
        assert_eq!(
            state.row_label("1.21.11", 133, ServerState::Online),
            "Stage"
        );
        assert_eq!(
            state.row_label("1.21.11", 133, ServerState::Starting),
            "Stage"
        );

        // cached: Offline → Switch (the jar comes from the cache), but a
        // running server always stages for the next start.
        with_cache(&mut state, "1.21.11", 133);
        assert!(state.is_cached("1.21.11", 133));
        assert_eq!(
            state.row_label("1.21.11", 133, ServerState::Offline),
            "Switch"
        );
        assert_eq!(
            state.row_label("1.21.11", 133, ServerState::Online),
            "Stage"
        );

        // current wins over everything, in every state.
        assert_eq!(
            state.row_label("1.21.11", 132, ServerState::Offline),
            "Current"
        );
        assert_eq!(
            state.row_label("1.21.11", 132, ServerState::Online),
            "Current"
        );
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
    fn row_install_commands_are_gated_by_ack_busy_and_staged() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 132));

        // Offline row, same MC version → no acknowledgement needed.
        assert!(matches!(
            state.row_install_command("1.21.11", 133, ServerState::Offline),
            Some(VersionsCmd::Install {
                acknowledge_world_change: false,
                ..
            })
        ));
        // A running server always stages for the next start.
        assert!(matches!(
            state.row_install_command("1.21.11", 133, ServerState::Online),
            Some(VersionsCmd::Stage { .. })
        ));

        // The current build never offers an action.
        assert!(state
            .row_install_command("1.21.11", 132, ServerState::Offline)
            .is_none());

        // Busy blocks every row action.
        state.busy = true;
        assert!(state
            .row_install_command("1.21.11", 133, ServerState::Offline)
            .is_none());
        state.busy = false;

        // A staged target is already handled.
        state.staged = Some(target("1.21.11", 133));
        assert!(state
            .row_install_command("1.21.11", 133, ServerState::Offline)
            .is_none());
        state.staged = None;

        // The row's own MC version gates the acknowledgement — not the
        // version selected in the rail.
        state.installed = Some(target("26.4", 10));
        assert!(state
            .row_install_command("1.21.11", 133, ServerState::Offline)
            .is_none());
        state.acknowledge_world_change = true;
        assert!(matches!(
            state.row_install_command("1.21.11", 133, ServerState::Offline),
            Some(VersionsCmd::Install {
                acknowledge_world_change: true,
                ..
            })
        ));
    }

    #[test]
    fn delete_is_two_step_and_exempt_from_the_world_change_gate() {
        let mut state = selecting("1.21.11", 133);
        // Cross-version target: the ack gate is active, but deletion of an
        // inactive jar never touches the world.
        state.installed = Some(target("26.4", 10));
        with_cache(&mut state, "1.21.11", 133);

        assert!(!state.acknowledge_world_change);
        assert!(state.row_delete_enabled("1.21.11", 133));
        assert!(!state.is_confirming_delete("1.21.11", 133));

        state.request_delete("1.21.11", 133);
        assert!(state.is_confirming_delete("1.21.11", 133));
        assert_eq!(state.pending_delete, Some(("1.21.11".into(), 133)));

        state.cancel_delete();
        assert!(!state.is_confirming_delete("1.21.11", 133));
        assert!(
            state.confirm_delete().is_none(),
            "cancel drops the pending delete"
        );

        state.request_delete("1.21.11", 133);
        assert!(matches!(
            state.confirm_delete(),
            Some(VersionsCmd::DeleteCached { mc, build }) if mc == "1.21.11" && build == 133
        ));
        assert!(
            !state.is_confirming_delete("1.21.11", 133),
            "confirm consumes the pending delete"
        );
    }

    #[test]
    fn delete_is_only_offered_for_cached_non_current_builds() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 133));
        assert!(
            !state.row_delete_enabled("1.21.11", 133),
            "the current build is never deletable"
        );

        with_cache(&mut state, "1.21.11", 132);
        assert!(state.row_delete_enabled("1.21.11", 132));
        assert!(!state.row_delete_enabled("1.21.11", 131), "not cached");

        state.busy = true;
        assert!(!state.row_delete_enabled("1.21.11", 132));
        state.busy = false;

        state.request_delete("1.21.11", 131); // not cached → no-op
        assert!(!state.is_confirming_delete("1.21.11", 131));
    }

    #[test]
    fn version_switch_and_finished_jobs_clear_a_pending_delete() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 132));
        with_cache(&mut state, "1.21.11", 133);

        state.request_delete("1.21.11", 133);
        state.select_mc("26.4");
        assert!(state.pending_delete.is_none(), "version switch clears it");

        state.select_mc("1.21.11");
        with_cache(&mut state, "1.21.11", 133);
        state.request_delete("1.21.11", 133);
        state.on_event(VersionsEvent::Installed {
            target: target("1.21.11", 132),
            world_change: WorldChange::Same,
            backup: None,
        });
        assert!(state.pending_delete.is_none(), "a completed job clears it");
    }

    #[test]
    fn cache_refresh_drops_a_pending_delete_that_vanished() {
        let mut state = selecting("1.21.11", 133);
        state.installed = Some(target("1.21.11", 132));
        with_cache(&mut state, "1.21.11", 133);
        state.request_delete("1.21.11", 133);
        with_cache(&mut state, "1.21.11", 132); // 133 is gone
        assert!(state.pending_delete.is_none());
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
    fn wide_table_keeps_all_seven_columns_and_respects_the_gutter() {
        let layout = TableLayout::for_pane(900.0, 16.0);
        assert_eq!(layout.columns, &WIDE_COLUMNS);
        assert_eq!(layout.widths.len(), 7);
        for (col, width) in layout.columns.iter().zip(&layout.widths) {
            assert!(
                *width >= col.min_width(),
                "{col:?} below its minimum: {width}"
            );
        }
        assert!(
            (layout.content_width() + 16.0 - 900.0).abs() < 0.5,
            "content + gutter must fill the pane, got {}",
            layout.content_width()
        );
    }

    #[test]
    fn compact_table_drops_file_size_and_recommended() {
        let layout = TableLayout::for_pane(650.0, 16.0);
        assert_eq!(layout.columns, &COMPACT_COLUMNS);
        assert!(layout.content_width() + 16.0 <= 650.0 + 0.5);
        for (col, width) in layout.columns.iter().zip(&layout.widths) {
            assert!(
                *width >= col.min_width(),
                "{col:?} below its minimum: {width}"
            );
        }
    }

    #[test]
    fn a_crushed_pane_never_produces_zero_or_negative_widths() {
        let layout = TableLayout::for_pane(200.0, 16.0);
        assert!(layout.widths.iter().all(|w| *w >= 1.0));
        assert!(layout.content_width() <= 200.0 + 0.5);
    }

    #[test]
    fn row_cells_never_overlap_and_end_before_the_gutter() {
        let layout = TableLayout::for_pane(800.0, 16.0);
        let rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(layout.content_width(), 40.0));
        let cells = layout.cells(rect);
        assert_eq!(cells.len(), layout.columns.len());
        for pair in cells.windows(2) {
            assert!(pair[0].max.x < pair[1].min.x, "cells overlap");
        }
        assert!(
            cells.last().unwrap().max.x <= 800.0 - 16.0 + 0.5,
            "the last cell must stop before the scrollbar gutter"
        );
    }

    #[test]
    fn the_toolbar_hint_hides_on_narrow_panes() {
        assert!(toolbar_hint_visible(680.0));
        assert!(!toolbar_hint_visible(679.0));
        assert!(!toolbar_hint_visible(500.0));
    }

    #[test]
    fn versions_tab_renders_cached_rows_without_commands() {
        let ctx = egui::Context::default();
        let mut state = selecting("1.21.11", 133);
        state.groups = vec![VersionGroup {
            major: "1.21".into(),
            versions: vec!["1.21.11".into()],
        }];
        state.builds_for = Some("1.21.11".into());
        state.installed = Some(target("1.21.11", 132));
        with_cache(&mut state, "1.21.11", 133);
        let mut commands = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            versions_tab(ui, &mut state, ServerState::Offline, &mut commands);
        });
        output.drop_without_applying_deltas();
        assert!(commands.is_empty(), "a headless frame clicks nothing");
    }

    #[test]
    fn versions_tab_renders_a_pending_delete_row_without_commands() {
        let ctx = egui::Context::default();
        let mut state = selecting("1.21.11", 133);
        state.groups = vec![VersionGroup {
            major: "1.21".into(),
            versions: vec!["1.21.11".into()],
        }];
        state.builds_for = Some("1.21.11".into());
        state.installed = Some(target("1.21.11", 132));
        with_cache(&mut state, "1.21.11", 133);
        state.request_delete("1.21.11", 133);
        let mut commands = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            versions_tab(ui, &mut state, ServerState::Offline, &mut commands);
        });
        output.drop_without_applying_deltas();
        assert!(commands.is_empty(), "a headless frame clicks nothing");
        assert!(state.is_confirming_delete("1.21.11", 133));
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

    #[test]
    fn install_and_seed_events_raise_toasts() {
        let mut state = VersionsState::default();
        assert!(state.toast.is_none());

        state.on_event(VersionsEvent::Seeded {
            mc: "1.21.11".into(),
            build: 132,
        });
        let toast = state.toast.as_ref().expect("seeding toast");
        assert!(toast.message.contains("1.21.11"), "{}", toast.message);
        assert!(toast.message.contains("132"), "{}", toast.message);

        state.on_event(VersionsEvent::Installed {
            target: target("1.21.11", 132),
            world_change: WorldChange::Same,
            backup: Some(std::path::PathBuf::from("updates/backups/worlds-1")),
        });
        let toast = state.toast.as_ref().expect("install toast");
        assert!(
            toast.message.contains("world backed up"),
            "{}",
            toast.message
        );

        state.on_event(VersionsEvent::JdkReady { major: 21 });
        assert!(
            state.toast.as_ref().unwrap().message.contains("Java 21"),
            "JDK toast names the major"
        );

        state.on_event(VersionsEvent::Deleted {
            mc: "1.21.11".into(),
            build: 131,
        });
        assert!(state.toast.as_ref().unwrap().message.contains("131"));
    }

    #[test]
    fn newest_toast_wins_and_expiry_clears_it() {
        let mut state = VersionsState::default();
        state.notify("first");
        state.notify("second");
        assert_eq!(state.toast.as_ref().unwrap().message, "second");

        state.toast.as_mut().unwrap().expires_at =
            std::time::Instant::now() - std::time::Duration::from_secs(1);
        state.expire_toast();
        assert!(state.toast.is_none());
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
