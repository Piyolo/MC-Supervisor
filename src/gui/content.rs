//! Content tab — plugins, mods, resource packs and data packs for the
//! focused server inside one tabbed explorer card with a sliding active-tab
//! highlight and a full-area drag-and-drop overlay that auto-sorts archives
//! into the right folder. Enable/disable is an offline-only rename, delete
//! is two-step, and every item carries a Software/Version compatibility
//! check. Pure render + state: side effects go through `commands`, shell
//! work through [`ContentAction`], and every outcome comes back through
//! [`ContentState::on_event`].

use super::hub::{bytes_label, relative_time};
use super::icons;
use super::skeleton;
use super::theme;
use super::versions::Toast;
use super::worker::{ContentCmd, ContentEvent, EngineCmd};
use crate::compat::{self, CompatCheck, CompatInfo, CompatStatus};
use crate::plugins::{self, ContentKind, Plugin};
use crate::process::ServerState;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::RichText;

/// Shell work the tab cannot do itself (native picker, OS file manager).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentAction {
    /// Open the native picker for `.jar`/`.zip` content; the shell routes
    /// every pick through [`route_unified_drop`] and copies it in via
    /// [`ContentCmd::Add`].
    PickFiles,
    /// Reveal a folder in the OS file manager.
    Reveal(PathBuf),
}

/// Stable index for a [`ContentKind`] inside the per-kind state arrays.
pub fn kind_index(kind: ContentKind) -> usize {
    match kind {
        ContentKind::Plugins => 0,
        ContentKind::Mods => 1,
        ContentKind::ResourcePacks => 2,
        ContentKind::DataPacks => 3,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CompatKey {
    kind: ContentKind,
    file_name: String,
    enabled: bool,
    bytes: u64,
    modified_unix: u64,
    engine: String,
    mc_version: String,
}

/// Everything the Content tab renders and gates on.
#[derive(Debug)]
pub struct ContentState {
    /// Active Minecraft version used for compatibility checks.
    pub mc_version: String,
    /// File index per kind, sorted by name.
    pub lists: [Vec<Plugin>; 4],
    /// `initial_commands` has already fired.
    requested: bool,
    /// A `Rows` event arrived at least once per kind.
    pub loaded: [bool; 4],
    /// A `List` round-trip is in flight per kind.
    pub loading: [bool; 4],
    /// `(kind, file_name)` whose row is asking "Confirm Delete" (two-step).
    pub pending_delete: Option<(ContentKind, String)>,
    /// Category tab shown in the explorer card.
    pub active_tab: ContentKind,
    /// Case-insensitive filename filter for the active tab.
    pub search: String,
    /// Last operation error (until the next attempt).
    pub error: Option<String>,
    /// Bottom-right toast: newest message wins, auto-expires.
    pub toast: Option<Toast>,
    compat_cache: HashMap<CompatKey, CompatInfo>,
}

impl Default for ContentState {
    fn default() -> Self {
        ContentState {
            mc_version: String::new(),
            lists: Default::default(),
            requested: false,
            loaded: [false; 4],
            loading: [false; 4],
            pending_delete: None,
            active_tab: ContentKind::Plugins,
            search: String::new(),
            error: None,
            toast: None,
            compat_cache: HashMap::new(),
        }
    }
}

impl ContentState {
    /// Rows of one content kind.
    pub fn rows_for(&self, kind: ContentKind) -> &[Plugin] {
        &self.lists[kind_index(kind)]
    }

    /// The tab's one-time startup command: read all four content folders.
    pub fn initial_commands(&mut self) -> Vec<ContentCmd> {
        if self.requested {
            return Vec::new();
        }
        self.requested = true;
        for kind in ContentKind::ALL {
            self.loading[kind_index(kind)] = true;
        }
        ContentKind::ALL
            .iter()
            .map(|kind| ContentCmd::List { kind: *kind })
            .collect()
    }

    /// Universal Refresh: re-scan all four content folders and drop cached
    /// compatibility results so every item is re-evaluated.
    pub fn refresh_all(&mut self) -> Vec<ContentCmd> {
        self.error = None;
        self.compat_cache.clear();
        for kind in ContentKind::ALL {
            self.loading[kind_index(kind)] = true;
        }
        ContentKind::ALL
            .iter()
            .map(|kind| ContentCmd::List { kind: *kind })
            .collect()
    }

    /// Fold one worker outcome back into the tab.
    pub fn on_event(&mut self, ev: ContentEvent) {
        match ev {
            ContentEvent::Rows { kind, rows } => {
                let idx = kind_index(kind);
                self.lists[idx] = rows;
                self.loaded[idx] = true;
                self.loading[idx] = false;
                self.compat_cache.retain(|key, _| key.kind != kind);
                if self.pending_delete.as_ref().is_some_and(|(k, _)| *k == kind) {
                    self.pending_delete = None;
                }
            }
            ContentEvent::Done(note) => self.notify(note),
            ContentEvent::Failed(err) => {
                for idx in 0..4 {
                    if self.loading[idx] {
                        self.loading[idx] = false;
                        self.loaded[idx] = true;
                    }
                }
                self.error = Some(err);
            }
        }
    }

    /// Show a bottom-right toast; the newest message always wins.
    pub fn notify(&mut self, message: impl Into<String>) {
        self.toast = Some(Toast {
            message: message.into(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs_f32(4.0),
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

    /// First step of the two-step delete: put the row in "Confirm?" mode.
    pub fn request_delete(&mut self, kind: ContentKind, file_name: &str) {
        self.pending_delete = Some((kind, file_name.to_string()));
    }

    /// Second step: the command that actually removes the file.
    pub fn confirm_delete(&mut self) -> Option<ContentCmd> {
        self.pending_delete
            .take()
            .map(|(kind, file_name)| ContentCmd::Delete { kind, file_name })
    }

    /// Back out of "Confirm?" mode without touching disk.
    pub fn cancel_delete(&mut self) {
        self.pending_delete = None;
    }

    fn compat_for(
        &mut self,
        kind: ContentKind,
        row: &Plugin,
        server_dir: &Path,
        engine: &str,
    ) -> CompatInfo {
        let key = CompatKey {
            kind,
            file_name: row.file_name.clone(),
            enabled: row.enabled,
            bytes: row.bytes,
            modified_unix: row.modified_unix,
            engine: engine.to_string(),
            mc_version: self.mc_version.clone(),
        };
        if let Some(info) = self.compat_cache.get(&key) {
            return info.clone();
        }
        let disk_name = if row.enabled {
            row.file_name.clone()
        } else {
            format!("{}.disabled", row.file_name)
        };
        let path = folder_path(server_dir, kind).join(disk_name);
        let info = compat::inspect_file(kind, &path, engine, &self.mc_version);
        if self.compat_cache.len() > 512 {
            self.compat_cache.clear();
        }
        self.compat_cache.insert(key, info.clone());
        info
    }
}

const TAB_ANIM_SECS: f32 = 0.2;
const DROP_OVERLAY_ANIM_SECS: f32 = 0.2;
const ADD_LABEL: &str = "Add / Browse";
const OPEN_LABEL: &str = "Open folder";
const EMPTY_LIST_LABEL: &str =
    "No items yet. Drag and drop .jar/.zip files here or click Add / Browse.";
const DROP_OVERLAY_TITLE: &str = "Drop file here";
const DROP_OVERLAY_HELPER: &str =
    "Release to auto-sort into Plugins, Mods, Resource Packs, or Data Packs";

fn tab_highlight_fill() -> egui::Color32 {
    theme::ACCENT.gamma_multiply(0.20)
}

/// Route one dropped file: archive metadata decides the kind first (plugin
/// or mod manifests, pack layout), with the engine-aware extension fallback.
/// An unreadable archive returns its real open/parse error.
pub fn route_unified_drop(engine: &str, path: &Path) -> Result<ContentKind, String> {
    let raw_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = raw_name
        .strip_suffix(".disabled")
        .unwrap_or(&raw_name)
        .to_string();
    let ext = Path::new(&name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jar") | Some("zip") => {}
        _ => {
            return Err(format!(
                "{raw_name} is not a supported content file (expected .jar or .zip)"
            ))
        }
    }
    let detected = compat::detect_kind(path).map_err(|err| format!("{raw_name}: {err}"))?;
    let kind = detected
        .filter(|kind| Some(kind.extension()) == ext.as_deref())
        .or_else(|| plugins::kind_for_extension(engine, &name))
        .ok_or_else(|| format!("{raw_name}: no plugin, mod or pack metadata found"))?;
    Ok(kind)
}

fn folder_path(server_dir: &Path, kind: ContentKind) -> PathBuf {
    kind.dir_in(server_dir)
}

fn folder_display(server_dir: &Path, kind: ContentKind) -> String {
    let dir = folder_path(server_dir, kind);
    if let Ok(rel) = dir.strip_prefix(server_dir) {
        let rel = rel.to_string_lossy().replace('\\', "/");
        if !rel.is_empty() {
            return format!("/{}", rel.trim_end_matches('/'));
        }
    }
    format!("/{}", kind.folder_label().trim_end_matches('/'))
}

/// The Content tab: header with the universal Open folder, Add / Browse
/// and Refresh actions, then one tabbed explorer card (Plugins, Mods,
/// Resource Packs, Data Packs) with a sliding active-tab highlight, a
/// category search box, and a full-area drag-and-drop overlay that auto-sorts
/// dropped files. Enable/disable and delete are gated on the server being
/// OFFLINE (a loaded jar is locked on Windows); adding files is safe any
/// time.
pub fn content_tab(
    ui: &mut egui::Ui,
    state: &mut ContentState,
    engine_state: ServerState,
    server_dir: &Path,
    engine: &str,
    commands: &mut Vec<EngineCmd>,
) -> Option<ContentAction> {
    let mut action = None;

    let dropped = ui.ctx().input(|i| i.raw.dropped_files.clone());
    let drag_hover = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
    if drag_hover {
        ui.ctx().request_repaint();
    }
    let overlay_t = theme::anim_bool(
        ui,
        "content-drop-overlay",
        drag_hover,
        DROP_OVERLAY_ANIM_SECS,
    );

    egui::ScrollArea::vertical()
        .id_salt("content-tab")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(RichText::new("Content").size(18.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let all_loading = state.loading.iter().all(|loading| *loading);
                    if theme::refresh_button(
                        ui,
                        "content-refresh-all",
                        "Refresh",
                        !all_loading,
                    )
                    .on_hover_text("Re-scan plugins, mods, resource packs and data packs")
                    .clicked()
                    {
                        for cmd in state.refresh_all() {
                            commands.push(EngineCmd::Content(cmd));
                        }
                    }
                    theme::refresh_indicator(
                        ui,
                        state.loading.iter().any(|loading| *loading),
                        "Refreshing…",
                    );
                    if theme::action_button(ui, "content-add-file", ADD_LABEL, true)
                        .on_hover_text("Browse for .jar or .zip content files")
                        .clicked()
                    {
                        action = Some(ContentAction::PickFiles);
                    }
                    if theme::action_button(ui, "content-open-folder", OPEN_LABEL, true)
                        .on_hover_text("Open the server folder")
                        .clicked()
                    {
                        action = Some(ContentAction::Reveal(server_dir.to_path_buf()));
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Manage plugins, mods, resource packs and data packs. Drop .jar and \
                     .zip files anywhere onto the content area and they are auto-sorted \
                     into the right folder; enable/disable and delete need the server offline.",
                )
                .color(theme::MUTED),
            );
            ui.add_space(12.0);

            if let Some(err) = &state.error {
                ui.label(RichText::new(err).size(12.0).color(theme::RED));
                ui.add_space(8.0);
            }

            theme::card_full(ui, |ui| {
                explorer_card(
                    ui,
                    state,
                    engine_state,
                    server_dir,
                    engine,
                    overlay_t,
                    commands,
                );
            });
        });

    if !dropped.is_empty() {
        for file in &dropped {
            let path = file.path();
            if path.as_os_str().is_empty() {
                continue;
            }
            match route_unified_drop(engine, path) {
                Ok(kind) => {
                    state.error = None;
                    state.loaded[kind_index(kind)] = true;
                    state.active_tab = kind;
                    state.search.clear();
                    commands.push(EngineCmd::Content(ContentCmd::Add {
                        kind,
                        path: path.to_path_buf(),
                    }));
                }
                Err(err) => state.error = Some(err),
            }
        }
    }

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

    action
}

/// Single tabbed explorer card: segmented category switcher with a sliding
/// highlight, category search on the right, and the active category list
/// (or its loading skeleton / empty state) under the current folder path.
fn explorer_card(
    ui: &mut egui::Ui,
    state: &mut ContentState,
    engine_state: ServerState,
    server_dir: &Path,
    engine: &str,
    overlay_t: f32,
    commands: &mut Vec<EngineCmd>,
) {
    let online = engine_state != ServerState::Offline;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        explorer_tabs(ui, state);
        let active = state.active_tab;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let search_w = (ui.available_width() - 2.0).clamp(150.0, 260.0);
            let hint = format!("Search {}...", active.label().to_ascii_lowercase());
            ui.add(
                egui::TextEdit::singleline(&mut state.search)
                    .hint_text(RichText::new(hint).color(theme::MUTED))
                    .desired_width(search_w)
                    .margin(egui::Margin::symmetric(10, 6)),
            );
        });
    });
    ui.add_space(10.0);

    let list = egui::Frame::new()
        .fill(theme::SURFACE.gamma_multiply(0.35))
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(320.0);
            let kind = state.active_tab;
            ui.label(
                RichText::new(format!(
                    "Current folder: {}",
                    folder_display(server_dir, kind)
                ))
                .size(11.5)
                .monospace()
                .color(theme::MUTED),
            );
            ui.add_space(10.0);

            let idx = kind_index(kind);
            let rows = state.lists[idx].clone();
            let loaded = state.loaded[idx];
            if !loaded {
                skeleton::caption(ui, &format!("Loading {}…", kind.key()));
                ui.add_space(8.0);
                skeleton::rows(ui, 3, 58.0);
            } else {
                let query = state.search.trim().to_lowercase();
                let filtered: Vec<Plugin> = rows
                    .iter()
                    .filter(|row| query.is_empty() || row.file_name.to_lowercase().contains(&query))
                    .cloned()
                    .collect();
                if rows.is_empty() {
                    ui.label(RichText::new(EMPTY_LIST_LABEL).size(11.5).color(theme::MUTED));
                } else if filtered.is_empty() {
                    ui.label(
                        RichText::new(format!("No items match \"{}\".", state.search.trim()))
                            .size(11.5)
                            .color(theme::MUTED),
                    );
                } else {
                    for row in &filtered {
                        content_row(ui, state, kind, row, online, server_dir, engine, commands);
                        ui.add_space(8.0);
                    }
                }
            }
        });

    if overlay_t > 0.001 {
        let panel_rect = list.response.rect;
        let painter = ui.painter_at(panel_rect);
        painter.rect_filled(
            panel_rect,
            egui::CornerRadius::same(10),
            theme::CARD.gamma_multiply(overlay_t),
        );
        theme::dashed_border(
            &painter,
            panel_rect.shrink(1.5),
            10.0,
            theme::ACCENT.gamma_multiply(overlay_t),
            8.0,
            5.0,
        );
        let center = panel_rect.center();
        let icon_rect = egui::Rect::from_center_size(
            center + egui::vec2(0.0, -44.0),
            egui::vec2(34.0, 34.0),
        );
        icons::nav(
            &painter,
            icon_rect,
            icons::NavIcon::Package,
            theme::ACCENT.gamma_multiply(overlay_t),
        );
        painter.text(
            center + egui::vec2(0.0, -4.0),
            egui::Align2::CENTER_CENTER,
            DROP_OVERLAY_TITLE,
            egui::FontId::proportional(16.0),
            theme::TEXT.gamma_multiply(overlay_t),
        );
        painter.text(
            center + egui::vec2(0.0, 20.0),
            egui::Align2::CENTER_CENTER,
            DROP_OVERLAY_HELPER,
            egui::FontId::proportional(12.0),
            theme::MUTED.gamma_multiply(overlay_t),
        );
    }
}

/// Segmented category switcher: one shared rounded highlight pill glides
/// between the selected tabs and label colors blend as the pill passes under.
fn explorer_tabs(ui: &mut egui::Ui, state: &mut ContentState) {
    const PILL_H: f32 = 28.0;
    const PAD_X: f32 = 13.0;
    let font = egui::FontId::proportional(12.0);
    let mut labels: [String; 4] = Default::default();
    let mut widths = [0.0f32; 4];
    for (i, kind) in ContentKind::ALL.into_iter().enumerate() {
        let count = state.lists[kind_index(kind)].len();
        labels[i] = format!("{} ({})", kind.label(), count);
        widths[i] = super::sidebar::text_width(ui, &labels[i], font.clone()) + PAD_X * 2.0;
    }
    let total_w: f32 = widths.iter().sum();
    let (track_rect, _) = ui.allocate_exact_size(
        egui::vec2(total_w + 8.0, PILL_H + 6.0),
        egui::Sense::hover(),
    );
    let inner = egui::Rect::from_min_size(
        track_rect.min + egui::vec2(4.0, 3.0),
        egui::vec2(total_w, PILL_H),
    );
    let mut tab_rects = [egui::Rect::NOTHING; 4];
    let mut x = inner.left();
    for i in 0..4 {
        tab_rects[i] = egui::Rect::from_min_size(
            egui::pos2(x, inner.top()),
            egui::vec2(widths[i], inner.height()),
        );
        x += widths[i];
    }

    let mut clicked = None;
    let mut responses = Vec::with_capacity(4);
    for (i, kind) in ContentKind::ALL.into_iter().enumerate() {
        let response = ui
            .interact(
                tab_rects[i],
                ui.scope_id().with(("content-tab-pill", i)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() && state.active_tab != kind {
            clicked = Some(kind);
        }
        responses.push(response);
    }
    if let Some(kind) = clicked {
        state.active_tab = kind;
        state.search.clear();
        ui.ctx().request_repaint();
    }

    let active_idx = kind_index(state.active_tab);
    let target = tab_rects[active_idx];
    let ctx = ui.ctx().clone();
    let hi_x = ctx.animate_value_with_time(
        ui.scope_id().with("content-tab-highlight-x"),
        target.min.x,
        TAB_ANIM_SECS,
    );
    let hi_w = ctx.animate_value_with_time(
        ui.scope_id().with("content-tab-highlight-w"),
        target.width(),
        TAB_ANIM_SECS,
    );

    let painter = ui.painter();
    painter.rect_filled(
        track_rect,
        egui::CornerRadius::same(16),
        theme::SURFACE.gamma_multiply(0.55),
    );
    painter.rect_stroke(
        track_rect,
        egui::CornerRadius::same(16),
        egui::Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    for (i, response) in responses.iter().enumerate() {
        if i != active_idx && response.hovered() {
            painter.rect_filled(
                tab_rects[i],
                egui::CornerRadius::same(14),
                theme::TEXT.gamma_multiply(0.05),
            );
        }
    }
    let pill = egui::Rect::from_min_size(
        egui::pos2(hi_x, inner.top()),
        egui::vec2(hi_w.max(0.0), inner.height()),
    );
    painter.rect_filled(pill, egui::CornerRadius::same(14), tab_highlight_fill());
    painter.rect_stroke(
        pill,
        egui::CornerRadius::same(14),
        egui::Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.45)),
        egui::StrokeKind::Inside,
    );
    for i in 0..4 {
        let rect = tab_rects[i];
        let coverage = (pill.intersect(rect).width() / rect.width().max(1.0)).clamp(0.0, 1.0);
        let color = theme::MUTED.lerp_to_gamma(egui::Color32::WHITE, coverage);
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            &labels[i],
            font.clone(),
            color,
        );
    }
}



fn content_row(
    ui: &mut egui::Ui,
    state: &mut ContentState,
    kind: ContentKind,
    row: &Plugin,
    online: bool,
    server_dir: &Path,
    engine: &str,
    commands: &mut Vec<EngineCmd>,
) {
    let compat = state.compat_for(kind, row, server_dir, engine);
    egui::Frame::new()
        .fill(theme::SURFACE.gamma_multiply(0.45))
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(RichText::new(&row.file_name).size(13.0).strong());
                let badge_color = match &compat.status {
                    CompatStatus::Compatible => theme::GREEN,
                    CompatStatus::Unsupported(_) => theme::RED,
                    CompatStatus::Unknown(_) => theme::AMBER,
                };
                theme::badge(ui, compat.status.label(), badge_color);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let confirming = state
                        .pending_delete
                        .as_ref()
                        .is_some_and(|(k, name)| *k == kind && name == &row.file_name);
                    if confirming {
                        let confirm = ui.add(
                            egui::Button::new(
                                RichText::new("Confirm Delete").color(egui::Color32::WHITE),
                            )
                            .fill(theme::RED),
                        );
                        let confirm = confirm.on_hover_cursor(egui::CursorIcon::PointingHand);
                        theme::hover_polish(ui, ("content-confirm", &row.file_name), &confirm, 8);
                        if confirm.clicked() {
                            if let Some(cmd) = state.confirm_delete() {
                                commands.push(EngineCmd::Content(cmd));
                            }
                        }
                        if theme::action_button(
                            ui,
                            ("content-cancel", &row.file_name),
                            "Cancel",
                            true,
                        )
                        .clicked()
                        {
                            state.cancel_delete();
                        }
                    } else {
                        if theme::action_button(
                            ui,
                            ("content-delete", &row.file_name),
                            "Delete",
                            !online,
                        )
                        .on_disabled_hover_text(format!(
                            "Stop the server before changing {}",
                            kind.key()
                        ))
                        .clicked()
                        {
                            state.request_delete(kind, &row.file_name);
                        }
                        let label = if row.enabled { "Disable" } else { "Enable" };
                        if theme::action_button(
                            ui,
                            ("content-toggle", &row.file_name),
                            label,
                            !online,
                        )
                        .on_disabled_hover_text(format!(
                            "Stop the server before changing {}",
                            kind.key()
                        ))
                        .clicked()
                        {
                            commands.push(EngineCmd::Content(ContentCmd::Toggle {
                                kind,
                                file_name: row.file_name.clone(),
                                enable: !row.enabled,
                            }));
                        }
                    }
                });
            });
            ui.label(
                RichText::new(format!(
                    "{} • {} • {}",
                    if row.enabled { "Enabled" } else { "Disabled" },
                    bytes_label(row.bytes),
                    relative_time(row.modified_unix),
                ))
                .size(11.0)
                .color(theme::MUTED),
            );
            ui.add_space(6.0);
            compat_section(ui, &compat);
        });
}

/// Compact "Compatibility Check" block: explicit Software and Version
/// indicators plus the real error/missing-metadata reason when present.
fn compat_section(ui: &mut egui::Ui, compat: &CompatInfo) {
    ui.label(
        RichText::new("Compatibility Check")
            .size(10.0)
            .strong()
            .color(theme::MUTED),
    );
    ui.add_space(3.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
        compat_check_badge(ui, "Software", &compat.software);
        compat_check_badge(ui, "Version", &compat.version);
    });
    if let Some(err) = &compat.error {
        ui.add_space(3.0);
        let color = match &compat.status {
            CompatStatus::Unsupported(_) => theme::RED,
            _ => theme::MUTED,
        };
        ui.add(egui::Label::new(RichText::new(err).size(10.5).color(color)).wrap());
    }
}

fn compat_check_badge(ui: &mut egui::Ui, axis: &str, check: &CompatCheck) {
    let (symbol, color, status, detail) = match check {
        CompatCheck::Compatible(detail) => {
            ("✓", theme::GREEN, "Compatible", Some(detail.as_str()))
        }
        CompatCheck::NotCompatible(detail) => {
            ("✗", theme::RED, "Not Compatible", Some(detail.as_str()))
        }
        CompatCheck::Unknown(detail) => (
            "?",
            theme::AMBER,
            "Unknown",
            (detail.as_str() != "Unknown").then_some(detail.as_str()),
        ),
    };
    let text = match detail {
        Some(detail) => format!("{symbol} {axis}: {status} — {detail}"),
        None => format!("{symbol} {axis}: {status}"),
    };
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(egui::CornerRadius::same(5))
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.5).strong().color(color));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(file_name: &str, enabled: bool) -> Plugin {
        Plugin {
            file_name: file_name.into(),
            enabled,
            bytes: 2048,
            modified_unix: 1_700_000_000,
        }
    }

    fn ready_state(kind: ContentKind, rows: Vec<Plugin>) -> ContentState {
        let mut state = ContentState::default();
        for k in ContentKind::ALL {
            let idx = kind_index(k);
            state.loaded[idx] = true;
            state.loading[idx] = false;
        }
        state.lists[kind_index(kind)] = rows;
        state.active_tab = kind;
        state
    }

    /// One full render frame; `click` presses on frame one and releases on
    /// frame two so `clicked()` completes (egui 0.38 hit-testing rules).
    fn frame(
        ctx: &egui::Context,
        state: &mut ContentState,
        engine_state: ServerState,
        commands: &mut Vec<EngineCmd>,
        action: &mut Option<ContentAction>,
        click: Option<egui::Pos2>,
    ) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        for events in match click {
            None => vec![Vec::new()],
            Some(pos) => vec![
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
            ],
        } {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    // Same opt-out as `App::ui`: labels must not steal the
                    // click meant for the button beneath them.
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        *action = content_tab(
                            ui,
                            state,
                            engine_state,
                            Path::new("C:/server"),
                            "paper",
                            commands,
                        );
                    });
                },
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn initial_commands_fetch_every_list_once() {
        let mut state = ContentState::default();
        let cmds = state.initial_commands();
        assert_eq!(cmds.len(), 4);
        for kind in ContentKind::ALL {
            assert!(cmds.contains(&ContentCmd::List { kind }));
            assert!(state.loading[kind_index(kind)]);
        }
        assert!(state.initial_commands().is_empty(), "request-once guard");

        state.error = Some("stale error".to_string());
        state.compat_cache.insert(
            CompatKey {
                kind: ContentKind::Plugins,
                file_name: "essentials.jar".to_string(),
                enabled: true,
                bytes: 1,
                modified_unix: 1,
                engine: "paper".to_string(),
                mc_version: String::new(),
            },
            CompatInfo {
                status: CompatStatus::Unknown("cached".to_string()),
                software: CompatCheck::Unknown("cached".to_string()),
                version: CompatCheck::Unknown("cached".to_string()),
                error: None,
                loader: None,
                built_for: None,
            },
        );
        let cmds = state.refresh_all();
        assert_eq!(cmds.len(), 4);
        for kind in ContentKind::ALL {
            assert!(cmds.contains(&ContentCmd::List { kind }));
        }
        assert!(state.loading.iter().all(|loading| *loading));
        assert!(state.error.is_none());
        assert!(
            state.compat_cache.is_empty(),
            "refresh drops cached compatibility results"
        );
    }

    #[test]
    fn header_refresh_rescans_all_four_lists_and_reevaluates_compat() {
        let dir = temp_server_dir("refresh-all");
        write_zip(
            &dir.join("plugins").join("essentials.jar"),
            &[("plugin.yml", b"name: Essentials\napi-version: '1.21'\n")],
        );
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = ready_state(
            ContentKind::Plugins,
            vec![plugin("essentials.jar", true)],
        );
        state.mc_version = "1.21.11".to_string();
        state.error = Some("stale error".to_string());
        let mut commands = Vec::new();
        let screen = egui::vec2(1200.0, 1600.0);
        let (texts, _, _) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &dir,
            "paper",
            screen,
            Vec::new(),
            Vec::new(),
            &mut commands,
        );
        assert!(
            !state.compat_cache.is_empty(),
            "rendering the item populates the compatibility cache"
        );
        let refresh = texts
            .iter()
            .find(|(_, t)| t.contains("Refresh"))
            .map(|(r, _)| *r)
            .expect("header Refresh button");

        let pos = refresh.center();
        let _ = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &dir,
            "paper",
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
            Vec::new(),
            &mut commands,
        );
        commands.clear();
        let _ = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &dir,
            "paper",
            screen,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            Vec::new(),
            &mut commands,
        );
        let expected: Vec<EngineCmd> = ContentKind::ALL
            .iter()
            .map(|kind| EngineCmd::Content(ContentCmd::List { kind: *kind }))
            .collect();
        assert_eq!(
            commands, expected,
            "one Refresh click must re-scan all four folders"
        );
        assert!(
            state.loading.iter().all(|loading| *loading),
            "all four cards show their loading state"
        );
        assert!(state.error.is_none(), "a refresh clears the stale error");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn events_drive_rows_and_error_per_kind() {
        let mut state = ContentState::default();
        state.request_delete(ContentKind::Plugins, "essentials.jar");

        state.on_event(ContentEvent::Rows {
            kind: ContentKind::Plugins,
            rows: vec![plugin("essentials.jar", true)],
        });
        assert_eq!(state.rows_for(ContentKind::Plugins).len(), 1);
        assert!(state.loaded[kind_index(ContentKind::Plugins)]);
        assert!(
            state.pending_delete.is_none(),
            "a fresh index clears the confirm prompt"
        );

        state.on_event(ContentEvent::Rows {
            kind: ContentKind::Mods,
            rows: vec![plugin("fabric-api.jar", true)],
        });
        assert_eq!(state.rows_for(ContentKind::Mods).len(), 1);
        assert!(state.rows_for(ContentKind::Plugins).len() == 1);

        state.on_event(ContentEvent::Done("Disabled essentials.jar".into()));
        assert_eq!(
            state.toast.as_ref().unwrap().message,
            "Disabled essentials.jar"
        );

        state.on_event(ContentEvent::Failed("stop the server first".into()));
        assert_eq!(state.error.as_deref(), Some("stop the server first"));
    }

    #[test]
    fn delete_is_two_step() {
        let mut state = ContentState::default();
        state.request_delete(ContentKind::Mods, "sodium.jar");
        assert_eq!(
            state.confirm_delete(),
            Some(ContentCmd::Delete {
                kind: ContentKind::Mods,
                file_name: "sodium.jar".into()
            })
        );
        assert!(
            state.pending_delete.is_none(),
            "confirm consumes the prompt"
        );

        state.request_delete(ContentKind::Mods, "sodium.jar");
        state.cancel_delete();
        assert!(state.pending_delete.is_none());
        assert_eq!(state.confirm_delete(), None, "cancel leaves nothing to run");
    }

    #[test]
    fn unified_drop_routes_by_archive_contents_then_extension() {
        let dir = temp_server_dir("routes");
        let plugin = dir.join("plugin.jar");
        write_zip(&plugin, &[("plugin.yml", b"name: Demo\napi-version: '1.21'\n")]);
        let fabric_mod = dir.join("fabric-mod.jar");
        write_zip(
            &fabric_mod,
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"demo","depends":{"minecraft":">=1.21"}}"#,
            )],
        );
        let textures = dir.join("textures.zip");
        write_zip(
            &textures,
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":88}}"#),
                ("assets/minecraft/a.txt", b"x"),
            ],
        );
        let datapack = dir.join("loot.zip");
        write_zip(
            &datapack,
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":121}}"#),
                ("data/demo/a.json", b"{}"),
            ],
        );
        let bare_jar = dir.join("bare.jar");
        write_zip(&bare_jar, &[("readme.txt", b"x")]);
        let bare_zip = dir.join("bare.zip");
        write_zip(&bare_zip, &[("readme.txt", b"x")]);
        let disabled = dir.join("cool-plugin.jar.disabled");
        write_zip(&disabled, &[("plugin.yml", b"name: Demo\n")]);
        let broken = dir.join("broken.jar");
        std::fs::write(&broken, b"not a zip at all").unwrap();
        let notes = dir.join("notes.txt");
        std::fs::write(&notes, b"plain text").unwrap();

        assert_eq!(route_unified_drop("paper", &plugin), Ok(ContentKind::Plugins));
        assert_eq!(
            route_unified_drop("paper", &fabric_mod),
            Ok(ContentKind::Mods),
            "mod metadata wins over the engine default"
        );
        assert_eq!(
            route_unified_drop("paper", &textures),
            Ok(ContentKind::ResourcePacks)
        );
        assert_eq!(
            route_unified_drop("paper", &datapack),
            Ok(ContentKind::DataPacks)
        );
        assert_eq!(
            route_unified_drop("paper", &bare_jar),
            Ok(ContentKind::Plugins),
            "metadata-less jar falls back to the engine default"
        );
        assert_eq!(
            route_unified_drop("fabric", &bare_jar),
            Ok(ContentKind::Mods)
        );
        assert!(
            route_unified_drop("vanilla", &bare_jar).is_err(),
            "vanilla cannot take a jar without metadata"
        );
        assert_eq!(
            route_unified_drop("paper", &bare_zip),
            Ok(ContentKind::ResourcePacks)
        );
        assert_eq!(
            route_unified_drop("paper", &disabled),
            Ok(ContentKind::Plugins),
            ".disabled suffix is ignored when routing"
        );
        let err = route_unified_drop("paper", &broken).unwrap_err();
        assert!(
            err.starts_with("broken.jar: Not a readable .jar/.zip archive:"),
            "real archive error expected, got {err:?}"
        );
        let err = route_unified_drop("paper", &notes).unwrap_err();
        assert_eq!(
            err,
            "notes.txt is not a supported content file (expected .jar or .zip)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tab_renders_headless_with_plugin_rows() {
        let ctx = egui::Context::default();
        let mut state = ready_state(
            ContentKind::Plugins,
            vec![
                plugin("essentials.jar", true),
                plugin("worldedit.jar", false),
            ],
        );
        let mut commands = Vec::new();
        let mut action = None;
        frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &mut commands,
            &mut action,
            None,
        );
        assert!(commands.is_empty(), "no click → no command");
        assert!(action.is_none(), "no click → no shell action");
    }

    #[test]
    fn the_tab_shows_skeleton_rows_while_a_kind_loads() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = ContentState::default();
        state.active_tab = ContentKind::Mods;
        state.loading[kind_index(ContentKind::Mods)] = true;
        let mut commands = Vec::new();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1200.0));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = content_tab(
                        ui,
                        &mut state,
                        ServerState::Offline,
                        Path::new("C:/server"),
                        "paper",
                        &mut commands,
                    );
                });
            },
        );
        let mut texts: Vec<String> = Vec::new();
        fn walk_text(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk_text(s, out)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk_text(&clipped.shape, &mut texts);
        }
        output.drop_without_applying_deltas();
        assert!(
            texts.iter().any(|t| t.contains("Loading mods")),
            "skeleton caption missing: {texts:?}"
        );
    }

    #[test]
    fn toggling_a_plugin_is_only_live_while_the_server_is_offline() {
        let ctx = egui::Context::default();
        let want = EngineCmd::Content(ContentCmd::Toggle {
            kind: ContentKind::Plugins,
            file_name: "essentials.jar".into(),
            enable: false,
        });
        let mut pos = None;
        'scan: for y in (120..560).step_by(12) {
            for x in (500..1180).step_by(20) {
                let p = egui::pos2(x as f32, y as f32);
                let mut state = ready_state(
                    ContentKind::Plugins,
                    vec![plugin("essentials.jar", true)],
                );
                let mut commands = Vec::new();
                let mut action = None;
                frame(
                    &ctx,
                    &mut state,
                    ServerState::Offline,
                    &mut commands,
                    &mut action,
                    Some(p),
                );
                if commands == vec![want.clone()] {
                    pos = Some(p);
                    break 'scan;
                }
            }
        }
        let pos = pos.expect("the Disable button must be clickable offline");

        // The same spot is dead while the server runs.
        let mut state = ready_state(ContentKind::Plugins, vec![plugin("essentials.jar", true)]);
        let mut commands = Vec::new();
        let mut action = None;
        frame(
            &ctx,
            &mut state,
            ServerState::Online,
            &mut commands,
            &mut action,
            Some(pos),
        );
        assert!(commands.is_empty(), "online → the toggle must not fire");
    }

    #[test]
    fn header_actions_sit_in_one_row_and_emit_actions() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        for width in [1200.0f32, 900.0] {
            let mut state = ready_state(ContentKind::Plugins, Vec::new());
            let mut commands = Vec::new();
            let (texts, rects, _) = run_frame(
                &ctx,
                &mut state,
                ServerState::Offline,
                Path::new("C:/server"),
                "paper",
                egui::vec2(width, 1200.0),
                Vec::new(),
                Vec::new(),
                &mut commands,
            );
            let text_rect = |needle: &str| -> egui::Rect {
                texts
                    .iter()
                    .find(|(_, t)| t == needle || t.contains(needle))
                    .map(|(r, _)| *r)
                    .unwrap_or_else(|| panic!("{needle:?} missing at {width}px"))
            };
            let button_rect = |label: &str| -> egui::Rect {
                let t = texts
                    .iter()
                    .find(|(_, t)| t.contains(label))
                    .map(|(r, _)| *r)
                    .unwrap_or_else(|| panic!("{label} missing at {width}px"));
                rects
                    .iter()
                    .filter(|(r, _)| r.contains(t.center()))
                    .map(|(r, _)| *r)
                    .min_by(|a, b| a.area().partial_cmp(&b.area()).unwrap())
                    .unwrap_or_else(|| panic!("{label} button background missing at {width}px"))
            };
            let title = text_rect("Content");
            let add = button_rect(ADD_LABEL);
            let open = button_rect(OPEN_LABEL);
            let refresh = button_rect("Refresh");
            let buttons = [open, add, refresh];
            for (i, a) in buttons.iter().enumerate() {
                for b in buttons.iter().skip(i + 1) {
                    let overlap = a.intersect(*b);
                    assert!(
                        overlap.width() <= 0.5 || overlap.height() <= 0.5,
                        "header buttons overlap at {width}px: {a:?} vs {b:?}"
                    );
                }
                assert!(
                    (a.center().y - title.center().y).abs() <= 10.0,
                    "header actions must sit in one row with the title at {width}px: \
                     {a:?} vs {title:?}"
                );
            }
            assert!(
                open.center().x < add.center().x && add.center().x < refresh.center().x,
                "header order must be Open folder, Add / Browse, Refresh at {width}px"
            );
            let cards = content_cards(&rects);
            assert_eq!(cards.len(), 1, "one explorer card expected at {width}px");
            for button in buttons {
                assert!(
                    button.max.y <= cards[0].min.y,
                    "header actions must stay above the explorer card at {width}px"
                );
            }
            assert!(
                !texts.iter().any(|(_, t)| t.contains("Drop files to add content")),
                "the separate top drop-zone box must be gone"
            );
            assert!(
                !texts
                    .iter()
                    .any(|(_, t)| t.contains("Drop plugins, mods, resource packs, or data packs here")),
                "the separate top drop-zone helper must be gone"
            );
        }

        let screen = egui::vec2(1200.0, 1200.0);
        let mut state = ready_state(ContentKind::Plugins, Vec::new());
        let mut commands = Vec::new();
        let (texts, _, _) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
            screen,
            Vec::new(),
            Vec::new(),
            &mut commands,
        );
        let pos = texts
            .iter()
            .find(|(_, t)| t.contains(ADD_LABEL))
            .map(|(r, _)| r.center())
            .expect("Add / Browse button");
        let _ = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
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
            Vec::new(),
            &mut commands,
        );
        let (_, _, action) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
            screen,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            Vec::new(),
            &mut commands,
        );
        assert_eq!(
            action,
            Some(ContentAction::PickFiles),
            "Add / Browse opens the universal jar/zip picker"
        );

        let pos = texts
            .iter()
            .find(|(_, t)| t.contains(OPEN_LABEL))
            .map(|(r, _)| r.center())
            .expect("Open folder button");
        let _ = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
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
            Vec::new(),
            &mut commands,
        );
        let (_, _, action) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
            screen,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            Vec::new(),
            &mut commands,
        );
        assert_eq!(
            action,
            Some(ContentAction::Reveal(PathBuf::from("C:/server"))),
            "Open folder reveals the server root folder"
        );
    }

    #[derive(Debug)]
    struct TestDrop(PathBuf);

    impl egui::DroppedFile for TestDrop {
        fn path(&self) -> &Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|e| e.to_string())
        }
    }

    fn temp_server_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mc-supervisor-content-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let file = std::fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (entry, bytes) in entries {
            writer.start_file(*entry, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    struct FrameOut {
        texts: Vec<(egui::Rect, String, egui::Color32)>,
        rects: Vec<(egui::Rect, egui::Color32)>,
        lines: Vec<(egui::Pos2, egui::Pos2, egui::Color32)>,
        action: Option<ContentAction>,
    }

    #[allow(clippy::too_many_arguments)]
    fn run_frame_ext(
        ctx: &egui::Context,
        state: &mut ContentState,
        engine_state: ServerState,
        server_dir: &Path,
        engine: &str,
        screen: egui::Vec2,
        events: Vec<egui::Event>,
        hovered: Vec<egui::HoveredFile>,
        dropped: Vec<std::sync::Arc<dyn egui::DroppedFile + Send + Sync>>,
        time: Option<f64>,
        commands: &mut Vec<EngineCmd>,
    ) -> FrameOut {
        let mut action = None;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                time,
                events,
                hovered_files: hovered,
                dropped_files: dropped,
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    action = content_tab(ui, state, engine_state, server_dir, engine, commands);
                });
            },
        );
        let mut texts = Vec::new();
        let mut rects = Vec::new();
        let mut lines = Vec::new();
        fn walk(
            shape: &egui::Shape,
            texts: &mut Vec<(egui::Rect, String, egui::Color32)>,
            rects: &mut Vec<(egui::Rect, egui::Color32)>,
            lines: &mut Vec<(egui::Pos2, egui::Pos2, egui::Color32)>,
        ) {
            match shape {
                egui::Shape::Text(t) => {
                    let color = t
                        .override_text_color
                        .or_else(|| {
                            t.galley
                                .job
                                .sections
                                .first()
                                .map(|s| s.format.color)
                                .filter(|c| *c != egui::Color32::PLACEHOLDER)
                        })
                        .unwrap_or(t.fallback_color);
                    texts.push((
                        egui::Rect::from_min_size(t.pos, t.galley.size()),
                        t.galley.text().to_string(),
                        color,
                    ));
                }
                egui::Shape::Rect(r) => rects.push((r.rect, r.fill)),
                egui::Shape::LineSegment { points, stroke } => {
                    lines.push((points[0], points[1], stroke.color));
                }
                egui::Shape::Vec(v) => v
                    .iter()
                    .for_each(|s| walk(s, texts, rects, lines)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts, &mut rects, &mut lines);
        }
        output.drop_without_applying_deltas();
        FrameOut {
            texts,
            rects,
            lines,
            action,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_frame(
        ctx: &egui::Context,
        state: &mut ContentState,
        engine_state: ServerState,
        server_dir: &Path,
        engine: &str,
        screen: egui::Vec2,
        events: Vec<egui::Event>,
        dropped: Vec<std::sync::Arc<dyn egui::DroppedFile + Send + Sync>>,
        commands: &mut Vec<EngineCmd>,
    ) -> (
        Vec<(egui::Rect, String)>,
        Vec<(egui::Rect, egui::Color32)>,
        Option<ContentAction>,
    ) {
        let out = run_frame_ext(
            ctx,
            state,
            engine_state,
            server_dir,
            engine,
            screen,
            events,
            Vec::new(),
            dropped,
            None,
            commands,
        );
        (
            out.texts
                .into_iter()
                .map(|(rect, text, _)| (rect, text))
                .collect(),
            out.rects,
            out.action,
        )
    }

    fn content_cards(rects: &[(egui::Rect, egui::Color32)]) -> Vec<egui::Rect> {
        let mut cards: Vec<egui::Rect> = rects
            .iter()
            .filter(|(r, fill)| {
                *fill == theme::CARD && r.width() > 100.0 && r.height() > 50.0
            })
            .map(|(r, _)| *r)
            .collect();
        cards.sort_by(|a, b| a.min.y.partial_cmp(&b.min.y).unwrap());
        cards
    }

    #[test]
    fn content_tab_renders_one_tabbed_explorer_card() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = ready_state(ContentKind::Plugins, Vec::new());
        let mut commands = Vec::new();
        let (texts, rects, _) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
            egui::vec2(1200.0, 1600.0),
            Vec::new(),
            Vec::new(),
            &mut commands,
        );
        let count = |needle: &str| texts.iter().filter(|(_, t)| t.contains(needle)).count();
        for tab in [
            "Plugins (0)",
            "Mods (0)",
            "Resource Packs (0)",
            "Data Packs (0)",
        ] {
            assert_eq!(
                texts.iter().filter(|(_, t)| t == tab).count(),
                1,
                "category tab {tab:?} missing"
            );
        }
        assert_eq!(count("Search plugins..."), 1, "search box hint missing");
        assert_eq!(
            count("Current folder: /plugins"),
            1,
            "list panel must show the active folder"
        );
        let slash_plugins: Vec<&String> = texts
            .iter()
            .filter(|(_, t)| t.contains("/plugins"))
            .map(|(_, t)| t)
            .collect();
        assert_eq!(
            slash_plugins,
            vec!["Current folder: /plugins"],
            "the duplicate top-right /plugins label must be gone"
        );
        assert_eq!(
            count(EMPTY_LIST_LABEL),
            1,
            "the tab shows the compact muted empty state"
        );
        assert_eq!(
            count("Drop files to add content")
                + count("Drop plugins, mods, resource packs, or data packs here"),
            0,
            "the separate top drop-zone box must be gone"
        );
        assert_eq!(
            count("Drop file here"),
            0,
            "the drop overlay stays hidden while idle"
        );
        assert_eq!(
            texts.iter().filter(|(_, t)| t == ADD_LABEL).count(),
            1,
            "one universal Add / Browse button stays in the header"
        );
        assert_eq!(
            texts.iter().filter(|(_, t)| t == OPEN_LABEL).count(),
            1,
            "one universal Open folder button stays in the header"
        );
        assert_eq!(
            count("Refresh"),
            1,
            "one universal Refresh button stays in the header"
        );
        assert_eq!(
            count("Compatibility Check"),
            0,
            "no item cards render when the active category is empty"
        );
        for kind in ContentKind::ALL {
            let description = kind.description();
            assert!(
                !texts.iter().any(|(_, t)| t == description),
                "per-card description {description:?} should be gone"
            );
        }
        let cards = content_cards(&rects);
        assert_eq!(
            cards.len(),
            1,
            "one unified explorer card expected, got {cards:?}"
        );
        let card = cards[0];
        assert!(
            card.width() > 1000.0,
            "the explorer card spans the pane: {card:?}"
        );
        let text_rect = |needle: &str| -> egui::Rect {
            texts
                .iter()
                .find(|(_, t)| t == needle || t.contains(needle))
                .map(|(r, _)| *r)
                .unwrap_or_else(|| panic!("{needle:?} missing"))
        };
        let plugins_tab = text_rect("Plugins (0)");
        let search = text_rect("Search plugins...");
        let folder = text_rect("Current folder: /plugins");
        let empty = text_rect(EMPTY_LIST_LABEL);
        for (name, rect) in [
            ("Plugins tab", plugins_tab),
            ("search", search),
            ("folder", folder),
            ("empty state", empty),
        ] {
            assert!(
                card.contains(rect.center()),
                "{name} must live inside the single explorer card: {rect:?} vs {card:?}"
            );
        }
        assert!(
            (plugins_tab.center().y - search.center().y).abs() <= 10.0,
            "search sits on the same top bar as the tabs"
        );
        assert!(
            folder.min.y > plugins_tab.max.y,
            "Current folder sits inside the list panel below the top bar"
        );
        assert!(
            empty.min.y > folder.max.y,
            "empty state sits inside the list panel below Current folder"
        );
        for label in [ADD_LABEL, OPEN_LABEL] {
            let rect = text_rect(label);
            assert!(
                rect.max.y <= card.min.y,
                "{label} stays in the header above the card"
            );
        }
    }

    #[test]
    fn switching_tabs_slides_highlight_and_updates_search_and_folder() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = ready_state(ContentKind::Plugins, Vec::new());
        state.lists[kind_index(ContentKind::Mods)] = vec![plugin("sodium.jar", true)];
        let mut commands = Vec::new();
        let screen = egui::vec2(1200.0, 1400.0);
        let run = |state: &mut ContentState,
                   events: Vec<egui::Event>,
                   time: f64,
                   commands: &mut Vec<EngineCmd>| {
            run_frame_ext(
                &ctx,
                state,
                ServerState::Offline,
                Path::new("C:/server"),
                "paper",
                screen,
                events,
                Vec::new(),
                Vec::new(),
                Some(time),
                commands,
            )
        };
        let find_text = |out: &FrameOut, label: &str| -> (egui::Rect, egui::Color32) {
            out.texts
                .iter()
                .find(|(_, t, _)| t == label)
                .map(|(r, _, c)| (*r, *c))
                .unwrap_or_else(|| panic!("{label:?} missing"))
        };
        let highlight = |out: &FrameOut| -> egui::Rect {
            let pills: Vec<egui::Rect> = out
                .rects
                .iter()
                .filter(|(_, fill)| *fill == tab_highlight_fill())
                .map(|(r, _)| *r)
                .collect();
            assert_eq!(pills.len(), 1, "one shared sliding highlight pill expected");
            pills[0]
        };

        let out0 = run(&mut state, Vec::new(), 0.0, &mut commands);
        let (plugins_rect, plugins_color) = find_text(&out0, "Plugins (0)");
        let (mods_rect, mods_color) = find_text(&out0, "Mods (1)");
        assert_eq!(plugins_color, egui::Color32::WHITE, "active tab is bright");
        assert_eq!(mods_color, theme::MUTED, "inactive tab is muted");
        let hi0 = highlight(&out0);
        assert!(
            (hi0.center().x - plugins_rect.center().x).abs() <= 2.0,
            "initial highlight sits under Plugins: {hi0:?} vs {plugins_rect:?}"
        );

        let click = mods_rect.center();
        let _ = run(
            &mut state,
            vec![
                egui::Event::PointerMoved(click),
                egui::Event::PointerButton {
                    pos: click,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            0.08,
            &mut commands,
        );
        let _ = run(
            &mut state,
            vec![egui::Event::PointerButton {
                pos: click,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            0.16,
            &mut commands,
        );
        assert_eq!(
            state.active_tab,
            ContentKind::Mods,
            "clicking the Mods tab selects it"
        );

        let mid = run(&mut state, Vec::new(), 0.26, &mut commands);
        let hi_mid = highlight(&mid);
        assert!(
            hi_mid.center().x > plugins_rect.center().x + 5.0
                && hi_mid.center().x < mods_rect.center().x - 5.0,
            "highlight glides between tabs mid-animation: {:?} vs {:?}..{:?}",
            hi_mid.center().x,
            plugins_rect.center().x,
            mods_rect.center().x
        );

        let done = run(&mut state, Vec::new(), 0.46, &mut commands);
        let hi_done = highlight(&done);
        assert!(
            (hi_done.center().x - mods_rect.center().x).abs() <= 2.0,
            "highlight settles under Mods: {hi_done:?} vs {mods_rect:?}"
        );
        let (_, plugins_done_color) = find_text(&done, "Plugins (0)");
        let (_, mods_done_color) = find_text(&done, "Mods (1)");
        assert_eq!(mods_done_color, egui::Color32::WHITE, "new active tab is bright");
        assert_eq!(plugins_done_color, theme::MUTED, "old tab returns to muted");
        let has = |needle: &str| done.texts.iter().any(|(_, t, _)| t.contains(needle));
        assert!(has("Current folder: /mods"), "folder label follows active tab");
        assert!(has("Search mods..."), "search placeholder follows active tab");
        assert!(!has("Search plugins..."), "old placeholder must be gone");
    }

    #[test]
    fn search_filters_the_active_category_list() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = ready_state(
            ContentKind::Plugins,
            vec![
                plugin("essentials.jar", true),
                plugin("worldedit.jar", true),
            ],
        );
        state.lists[kind_index(ContentKind::Mods)] = vec![plugin("sodium.jar", true)];
        let mut commands = Vec::new();
        let screen = egui::vec2(1200.0, 1200.0);
        let mut render = |state: &mut ContentState| {
            let (texts, _, _) = run_frame(
                &ctx,
                state,
                ServerState::Offline,
                Path::new("C:/server"),
                "paper",
                screen,
                Vec::new(),
                Vec::new(),
                &mut commands,
            );
            texts
        };

        state.search = "world".into();
        let texts = render(&mut state);
        assert!(texts.iter().any(|(_, t)| t == "worldedit.jar"));
        assert!(!texts.iter().any(|(_, t)| t == "essentials.jar"));
        assert!(texts.iter().any(|(_, t)| t == "Plugins (2)"));

        state.search = "zzz".into();
        let texts = render(&mut state);
        assert!(!texts.iter().any(|(_, t)| t == "worldedit.jar"));
        assert!(texts
            .iter()
            .any(|(_, t)| t == "No items match \"zzz\"."));
        assert!(!texts.iter().any(|(_, t)| t == EMPTY_LIST_LABEL));

        state.active_tab = ContentKind::Mods;
        state.search = "sod".into();
        let texts = render(&mut state);
        assert!(texts.iter().any(|(_, t)| t == "sodium.jar"));
        assert!(texts.iter().any(|(_, t)| t == "Current folder: /mods"));

        state.search.clear();
        let texts = render(&mut state);
        assert!(texts.iter().any(|(_, t)| t == "Search mods..."));
    }

    #[test]
    fn drag_hover_animates_the_explorer_into_a_dashed_drop_overlay() {
        let dir = temp_server_dir("overlay-drop");
        let datapack = dir.join("cool-data.zip");
        write_zip(
            &datapack,
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":121}}"#),
                ("data/cool/a.json", b"{}"),
            ],
        );
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let screen = egui::vec2(1200.0, 1400.0);
        let mut state = ready_state(
            ContentKind::Plugins,
            vec![plugin("essentials.jar", true)],
        );
        let mut commands = Vec::new();
        let hovered = vec![egui::HoveredFile {
            path: Some(datapack.clone()),
            mime: "application/zip".into(),
        }];
        let idle = run_frame_ext(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
            screen,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some(0.0),
            &mut commands,
        );
        let has_text = |out: &FrameOut, needle: &str| {
            out.texts.iter().any(|(_, t, _)| t.contains(needle))
        };
        assert!(has_text(&idle, "essentials.jar"));
        assert!(!has_text(&idle, DROP_OVERLAY_TITLE));

        let mut t = 0.0;
        let mut hovering = idle;
        for _ in 0..25 {
            t += 0.02;
            hovering = run_frame_ext(
                &ctx,
                &mut state,
                ServerState::Offline,
                Path::new("C:/server"),
                "paper",
                screen,
                Vec::new(),
                hovered.clone(),
                Vec::new(),
                Some(t),
                &mut commands,
            );
        }
        assert!(has_text(&hovering, DROP_OVERLAY_TITLE));
        assert!(has_text(&hovering, DROP_OVERLAY_HELPER));
        let min_x = hovering
            .lines
            .iter()
            .flat_map(|(a, b, _)| [a.x, b.x])
            .fold(f32::INFINITY, f32::min);
        let max_x = hovering
            .lines
            .iter()
            .flat_map(|(a, b, _)| [a.x, b.x])
            .fold(f32::NEG_INFINITY, f32::max);
        let min_y = hovering
            .lines
            .iter()
            .flat_map(|(a, b, _)| [a.y, b.y])
            .fold(f32::INFINITY, f32::min);
        let max_y = hovering
            .lines
            .iter()
            .flat_map(|(a, b, _)| [a.y, b.y])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            hovering.lines.len() > 20,
            "dashed border segments must wrap the drop target"
        );
        assert!(
            max_x - min_x > 800.0 && max_y - min_y > 200.0,
            "the dashed drop overlay spans the whole lower explorer area: \
             x {min_x:?}..{max_x:?}, y {min_y:?}..{max_y:?}"
        );
        assert_eq!(hovering.action, None);

        state.search = "keep?".into();
        let t_drop = t + 0.02;
        let dropped = run_frame_ext(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
            screen,
            Vec::new(),
            Vec::new(),
            vec![std::sync::Arc::new(TestDrop(datapack.clone()))],
            Some(t_drop),
            &mut commands,
        );
        assert_eq!(
            commands,
            vec![EngineCmd::Content(ContentCmd::Add {
                kind: ContentKind::DataPacks,
                path: datapack.clone(),
            })],
            "dropping a data pack auto-routes to Data Packs"
        );
        assert_eq!(state.error, None);
        assert_eq!(state.active_tab, ContentKind::DataPacks);
        assert!(state.search.is_empty(), "drop clears the category filter");

        state.on_event(ContentEvent::Rows {
            kind: ContentKind::DataPacks,
            rows: vec![plugin("cool-data.zip", true)],
        });
        let mut t2 = t_drop;
        let mut settled = dropped;
        for _ in 0..30 {
            t2 += 0.02;
            settled = run_frame_ext(
                &ctx,
                &mut state,
                ServerState::Offline,
                Path::new("C:/server"),
                "paper",
                screen,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Some(t2),
                &mut commands,
            );
        }
        assert!(!has_text(&settled, DROP_OVERLAY_TITLE), "overlay fades out after drop");
        assert!(has_text(&settled, "Current folder: /world/datapacks"));
        assert!(has_text(&settled, "cool-data.zip"), "added item is listed");
        assert!(has_text(&settled, "Data Packs (1)"));
        assert!(has_text(&settled, "Search data packs..."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_rows_show_compatibility_checks_with_both_axes() {
        let dir = temp_server_dir("compat-ui");
        write_zip(
            &dir.join("plugins").join("legacy-plugin.jar"),
            &[("plugin.yml", b"name: Legacy\napi-version: '1.20'\n")],
        );
        write_zip(
            &dir.join("plugins").join("mystery.jar"),
            &[("notes.txt", b"no metadata here")],
        );
        write_zip(
            &dir.join("mods").join("fabric-sodium.jar"),
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"sodium","version":"1.0","depends":{"minecraft":"1.21.11"}}"#,
            )],
        );
        write_zip(
            &dir.join("mods").join("empty-mod.jar"),
            &[("notes.txt", b"no metadata here")],
        );

        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = ready_state(
            ContentKind::Plugins,
            vec![plugin("legacy-plugin.jar", true), plugin("mystery.jar", true)],
        );
        state.lists[kind_index(ContentKind::Mods)] =
            vec![plugin("fabric-sodium.jar", true), plugin("empty-mod.jar", true)];
        state.mc_version = "1.21.11".to_string();
        let screen = egui::vec2(1200.0, 1600.0);
        let mut commands = Vec::new();
        let (texts, _, _) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &dir,
            "fabric",
            screen,
            Vec::new(),
            Vec::new(),
            &mut commands,
        );
        let has = |needle: &str| texts.iter().any(|(_, t)| t.contains(needle));
        let exact = |needle: &str| texts.iter().any(|(_, t)| t == needle);
        assert_eq!(
            texts
                .iter()
                .filter(|(_, t)| t == "Compatibility Check")
                .count(),
            2,
            "each visible plugin row owns a Compatibility Check section"
        );
        assert!(has(
            "✗ Software: Not Compatible — Requires Paper/Spigot — server is Fabric"
        ));
        assert!(has("✓ Version: Compatible — API 1.20 (supported)"));
        assert!(has("? Software: Unknown"));
        assert!(has("? Version: Unknown"));
        assert!(
            !texts.iter().any(|(_, t)| t == "Compatible"),
            "no plugin matches both axes"
        );
        assert!(exact("Unsupported"), "mismatched plugin must be flagged");
        assert_eq!(
            texts.iter().filter(|(_, t)| t.as_str() == "Unknown").count(),
            1,
            "metadata-less plugin must be flagged unknown"
        );
        assert!(has("Missing plugin metadata (plugin.yml / paper-plugin.yml)"));
        assert!(
            !has("Missing mod metadata"),
            "mods are hidden while the Plugins tab is active"
        );

        state.active_tab = ContentKind::Mods;
        let mut commands = Vec::new();
        let (texts, _, _) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &dir,
            "fabric",
            screen,
            Vec::new(),
            Vec::new(),
            &mut commands,
        );
        let has = |needle: &str| texts.iter().any(|(_, t)| t.contains(needle));
        let exact = |needle: &str| texts.iter().any(|(_, t)| t == needle);
        assert_eq!(
            texts
                .iter()
                .filter(|(_, t)| t == "Compatibility Check")
                .count(),
            2,
            "each visible mod row owns a Compatibility Check section"
        );
        assert!(has("✓ Software: Compatible — Fabric (matches server)"));
        assert!(has("✓ Version: Compatible — 1.21.11 (matches server)"));
        assert_eq!(
            texts.iter().filter(|(_, t)| t.as_str() == "Compatible").count(),
            1,
            "only the fabric mod matches both axes"
        );
        assert_eq!(
            texts.iter().filter(|(_, t)| t.as_str() == "Unknown").count(),
            1,
            "metadata-less mod must be flagged unknown"
        );
        assert!(has("Missing mod metadata (fabric.mod.json / quilt.mod.json / mods.toml)"));
        assert!(
            !has("✓ Version: Compatible — API 1.20"),
            "plugins are hidden while the Mods tab is active"
        );
        assert!(exact("Unknown"));

        state.mc_version = "26.3".to_string();
        let mut commands = Vec::new();
        let (texts, _, _) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &dir,
            "fabric",
            screen,
            Vec::new(),
            Vec::new(),
            &mut commands,
        );
        let has = |needle: &str| texts.iter().any(|(_, t)| t.contains(needle));
        assert!(
            !texts.iter().any(|(_, t)| t == "Compatible"),
            "changing the active version must re-check cached compatibility"
        );
        assert!(
            has("✗ Version: Not Compatible — Built for 1.21.11 — server is 26.3"),
            "fabric mod on 26.3 must show its build target"
        );
        assert!(
            has("✓ Software: Compatible — Fabric (matches server)"),
            "software axis stays compatible while only the version mismatches"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compat_reads_disabled_archives_using_the_disabled_disk_name() {
        let dir = temp_server_dir("compat-disabled");
        write_zip(
            &dir.join("mods").join("sodium.jar.disabled"),
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"sodium","depends":{"minecraft":"1.21.11"}}"#,
            )],
        );
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = ready_state(ContentKind::Mods, vec![plugin("sodium.jar", false)]);
        state.mc_version = "1.21.11".to_string();
        let mut commands = Vec::new();
        let (texts, _, _) = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &dir,
            "fabric",
            egui::vec2(1200.0, 1200.0),
            Vec::new(),
            Vec::new(),
            &mut commands,
        );
        let has = |needle: &str| texts.iter().any(|(_, t)| t.contains(needle));
        assert!(has("Disabled"));
        assert!(has("✓ Software: Compatible — Fabric (matches server)"));
        assert!(has("✓ Version: Compatible — 1.21.11 (matches server)"));
        assert!(texts.iter().any(|(_, t)| t == "Compatible"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropping_files_auto_routes_by_archive_metadata_and_shows_real_errors() {
        let dir = temp_server_dir("drops");
        let plugin = dir.join("cool-plugin.jar");
        write_zip(&plugin, &[("plugin.yml", b"name: Cool\napi-version: '1.21'\n")]);
        let fabric_mod = dir.join("cool-mod.jar");
        write_zip(
            &fabric_mod,
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"cool","depends":{"minecraft":">=1.21"}}"#,
            )],
        );
        let textures = dir.join("cool-textures.zip");
        write_zip(
            &textures,
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":88}}"#),
                ("assets/minecraft/a.txt", b"x"),
            ],
        );
        let datapack = dir.join("cool-data.zip");
        write_zip(
            &datapack,
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":121}}"#),
                ("data/cool/a.json", b"{}"),
            ],
        );
        let broken = dir.join("broken.jar");
        std::fs::write(&broken, b"not a zip").unwrap();
        let notes = dir.join("notes.txt");
        std::fs::write(&notes, b"plain text").unwrap();

        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let screen = egui::vec2(1200.0, 2400.0);
        // Pointer position is irrelevant: drops land on the explorer area and
        // route by archive contents.
        let drop_at = egui::pos2(600.0, 900.0);
        for (path, expected) in [
            (&plugin, ContentKind::Plugins),
            (&fabric_mod, ContentKind::Mods),
            (&textures, ContentKind::ResourcePacks),
            (&datapack, ContentKind::DataPacks),
        ] {
            let mut state = ready_state(ContentKind::Plugins, Vec::new());
            state.search = "stale filter".into();
            let mut commands = Vec::new();
            let _ = run_frame(
                &ctx,
                &mut state,
                ServerState::Offline,
                Path::new("C:/server"),
                "paper",
                screen,
                vec![egui::Event::PointerMoved(drop_at)],
                vec![std::sync::Arc::new(TestDrop(path.clone()))],
                &mut commands,
            );
            assert_eq!(
                commands,
                vec![EngineCmd::Content(ContentCmd::Add {
                    kind: expected,
                    path: path.clone(),
                })],
                "{} must auto-route to {expected:?}",
                path.display()
            );
            assert_eq!(state.error, None, "no error for {}", path.display());
            assert_eq!(
                state.active_tab, expected,
                "dropping reveals the auto-sorted category"
            );
            assert!(state.search.is_empty(), "drop clears the stale filter");
        }

        let mut state = ready_state(ContentKind::Plugins, Vec::new());
        let mut commands = Vec::new();
        let _ = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
            screen,
            Vec::new(),
            vec![std::sync::Arc::new(TestDrop(broken.clone()))],
            &mut commands,
        );
        assert!(commands.is_empty());
        let err = state.error.clone().expect("broken archive error");
        assert!(
            err.starts_with("broken.jar: Not a readable .jar/.zip archive:"),
            "real archive error expected, got {err:?}"
        );

        let mut state = ready_state(ContentKind::Plugins, Vec::new());
        let mut commands = Vec::new();
        let _ = run_frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            Path::new("C:/server"),
            "paper",
            screen,
            Vec::new(),
            vec![std::sync::Arc::new(TestDrop(notes.clone()))],
            &mut commands,
        );
        assert!(commands.is_empty());
        assert_eq!(
            state.error.as_deref(),
            Some("notes.txt is not a supported content file (expected .jar or .zip)")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
