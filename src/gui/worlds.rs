//! Worlds tab — live world folders for the focused server: metadata,
//! `.zip` export/import, and a guarded World Reset (offline-only, backed
//! up first). Pure render + state: side effects go through `commands`,
//! shell work (native pickers) through [`WorldsAction`].

use super::hub::{bytes_label, relative_time};
use super::icons;
use super::theme;
use super::versions::Toast;
use super::worker::{EngineCmd, WorldsCmd, WorldsEvent};
use crate::process::ServerState;
use crate::worlds::WorldInfo;

use egui::RichText;

/// Shell work the tab cannot do itself (native zip pickers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldsAction {
    /// Open the native zip save dialog for this world; the shell sends
    /// [`WorldsCmd::Export`] with the chosen destination.
    Export(String),
    /// Open the native zip picker; the shell sends [`WorldsCmd::Import`].
    Import,
}

/// Everything the Worlds tab renders and gates on.
#[derive(Debug, Default)]
pub struct WorldsState {
    /// World index, sorted by name.
    pub rows: Vec<WorldInfo>,
    /// `initial_commands` has already fired.
    requested: bool,
    /// A `Rows` event arrived at least once (otherwise "scanning").
    pub loaded: bool,
    /// A `List` round-trip is in flight (initial load or Refresh click).
    pub loading: bool,
    /// `name` whose row is asking "Confirm Reset" (two-step reset).
    pub pending_reset: Option<String>,
    /// Last operation error (until the next attempt).
    pub error: Option<String>,
    /// Bottom-right toast: newest message wins, auto-expires.
    pub toast: Option<Toast>,
}

impl WorldsState {
    /// The tab's one-time startup command: read the world index.
    pub fn initial_commands(&mut self) -> Vec<WorldsCmd> {
        if self.requested {
            return Vec::new();
        }
        self.requested = true;
        self.loading = true;
        vec![WorldsCmd::List]
    }

    /// Fold one worker outcome back into the tab.
    pub fn on_event(&mut self, ev: WorldsEvent) {
        match ev {
            WorldsEvent::Rows(rows) => {
                self.rows = rows;
                self.loaded = true;
                self.loading = false;
                self.pending_reset = None;
            }
            WorldsEvent::Done(note) => self.notify(note),
            WorldsEvent::Failed(err) => {
                self.loading = false;
                self.loaded = true;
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

    /// First step of the two-step reset: put the row in "Confirm?" mode.
    pub fn request_reset(&mut self, name: &str) {
        self.pending_reset = Some(name.to_string());
    }

    /// Second step: the command that snapshots and removes the world.
    pub fn confirm_reset(&mut self) -> Option<WorldsCmd> {
        self.pending_reset.take().map(WorldsCmd::Reset)
    }

    /// Back out of "Confirm?" mode without touching disk.
    pub fn cancel_reset(&mut self) {
        self.pending_reset = None;
    }
}

/// The Worlds tab: import toolbar and one card per live world folder.
/// Reset removes the world so the server regenerates it — the worker takes
/// a backup snapshot first, and the button is gated on the server being
/// OFFLINE.
pub fn worlds_tab(
    ui: &mut egui::Ui,
    state: &mut WorldsState,
    engine_state: ServerState,
    commands: &mut Vec<EngineCmd>,
) -> Option<WorldsAction> {
    let online = engine_state != ServerState::Offline;
    let mut action = None;

    egui::ScrollArea::vertical()
        .id_salt("worlds-tab")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            theme::card_full(ui, |ui| {
                ui.label(RichText::new("Worlds").size(18.0).strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Every folder with a level.dat. Export packs a world \
                     into a .zip; import extracts one (a safety-checked \
                     archive). Reset keeps a backup snapshot, then lets the \
                     server regenerate the world on the next start.",
                    )
                    .color(theme::MUTED),
                );
                ui.add_space(12.0);

                if let Some(err) = &state.error {
                    ui.label(RichText::new(err).size(12.0).color(theme::RED));
                    ui.add_space(6.0);
                }

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if theme::action_button(ui, "worlds-import", "Import world .zip…", true)
                        .clicked()
                    {
                        action = Some(WorldsAction::Import);
                    }
                    if online {
                        ui.label(
                            RichText::new("Stop the server to reset a world.")
                                .size(11.0)
                                .color(theme::MUTED),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if theme::refresh_button(
                            ui,
                            "worlds-refresh",
                            "Refresh",
                            !state.loading,
                        )
                        .on_hover_text("Re-scan the server folder for worlds")
                        .clicked()
                        {
                            state.error = None;
                            state.loading = true;
                            commands.push(EngineCmd::Worlds(WorldsCmd::List));
                        }
                        theme::refresh_indicator(ui, state.loading, "Refreshing…");
                    });
                });
                ui.add_space(12.0);

                if !state.loaded {
                    theme::empty_state(
                        ui,
                        icons::NavIcon::Globe,
                        "Scanning worlds…",
                        "Looking for folders with a level.dat in the server directory.",
                        120.0,
                    );
                } else if state.rows.is_empty() {
                    theme::empty_state(
                        ui,
                        icons::NavIcon::Globe,
                        "No worlds yet",
                        "They appear here the first time the server generates one.",
                        132.0,
                    );
                }

                for row in state.rows.clone() {
                    world_row(ui, state, &row, online, &mut action, commands);
                    ui.add_space(8.0);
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

/// One world card: folder name, size/modified line, and the action cell
/// (Export + two-step Reset).
fn world_row(
    ui: &mut egui::Ui,
    state: &mut WorldsState,
    row: &WorldInfo,
    online: bool,
    action: &mut Option<WorldsAction>,
    commands: &mut Vec<EngineCmd>,
) {
    egui::Frame::new()
        .fill(theme::SURFACE.gamma_multiply(0.45))
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&row.name).size(13.0).strong());
                    ui.label(
                        RichText::new(format!(
                            "{} • {}",
                            bytes_label(row.bytes),
                            relative_time(row.modified_unix),
                        ))
                        .size(11.0)
                        .color(theme::MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let confirming = state.pending_reset.as_deref() == Some(row.name.as_str());
                    if confirming {
                        let confirm = ui.add(
                            egui::Button::new(
                                RichText::new("Confirm Reset").color(egui::Color32::WHITE),
                            )
                            .fill(theme::RED),
                        );
                        let confirm = confirm.on_hover_cursor(egui::CursorIcon::PointingHand);
                        theme::hover_polish(ui, ("worlds-confirm", &row.name), &confirm, 8);
                        if confirm.clicked() {
                            if let Some(cmd) = state.confirm_reset() {
                                commands.push(EngineCmd::Worlds(cmd));
                            }
                        }
                        if theme::action_button(ui, ("worlds-cancel", &row.name), "Cancel", true)
                            .clicked()
                        {
                            state.cancel_reset();
                        }
                    } else {
                        if theme::action_button(ui, ("worlds-reset", &row.name), "Reset", !online)
                            .on_disabled_hover_text("Stop the server before resetting a world")
                            .clicked()
                        {
                            state.request_reset(&row.name);
                        }
                        if theme::action_button(
                            ui,
                            ("worlds-export", &row.name),
                            "Export .zip",
                            true,
                        )
                        .clicked()
                        {
                            *action = Some(WorldsAction::Export(row.name.clone()));
                        }
                    }
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(name: &str) -> WorldInfo {
        WorldInfo {
            name: name.into(),
            bytes: 2048,
            modified_unix: 1_700_000_000,
        }
    }

    /// One full render frame; `click` presses on frame one and releases on
    /// frame two so `clicked()` completes (egui 0.38 hit-testing rules).
    fn frame(
        ctx: &egui::Context,
        state: &mut WorldsState,
        engine_state: ServerState,
        commands: &mut Vec<EngineCmd>,
        action: &mut Option<WorldsAction>,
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
                        *action = worlds_tab(ui, state, engine_state, commands);
                    });
                },
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn initial_commands_fetch_the_list_once() {
        let mut state = WorldsState::default();
        assert_eq!(state.initial_commands(), vec![WorldsCmd::List]);
        assert!(state.initial_commands().is_empty(), "request-once guard");
    }

    #[test]
    fn events_drive_rows_and_error() {
        let mut state = WorldsState::default();
        state.request_reset("world");

        state.on_event(WorldsEvent::Rows(vec![world("world")]));
        assert_eq!(state.rows.len(), 1);
        assert!(state.loaded);
        assert!(
            state.pending_reset.is_none(),
            "a fresh index clears the confirm prompt"
        );

        state.on_event(WorldsEvent::Done("Exported world".into()));
        assert_eq!(state.toast.as_ref().unwrap().message, "Exported world");

        state.on_event(WorldsEvent::Failed("stop the server first".into()));
        assert_eq!(state.error.as_deref(), Some("stop the server first"));
    }

    #[test]
    fn reset_is_two_step() {
        let mut state = WorldsState::default();
        state.request_reset("world");
        assert_eq!(
            state.confirm_reset(),
            Some(WorldsCmd::Reset("world".into()))
        );
        assert!(state.pending_reset.is_none(), "confirm consumes the prompt");

        state.request_reset("world");
        state.cancel_reset();
        assert!(state.pending_reset.is_none());
        assert_eq!(state.confirm_reset(), None, "cancel leaves nothing to run");
    }

    #[test]
    fn the_tab_renders_headless_with_world_rows() {
        let ctx = egui::Context::default();
        let mut state = WorldsState {
            rows: vec![world("world"), world("world_nether")],
            loaded: true,
            ..Default::default()
        };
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
    fn reset_is_only_live_while_the_server_is_offline() {
        let ctx = egui::Context::default();
        let mut pos = None;
        'scan: for y in (120..520).step_by(12) {
            for x in (500..1180).step_by(20) {
                let p = egui::pos2(x as f32, y as f32);
                let mut state = WorldsState {
                    rows: vec![world("world")],
                    loaded: true,
                    ..Default::default()
                };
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
                if state.pending_reset.as_deref() == Some("world") && commands.is_empty() {
                    pos = Some(p);
                    break 'scan;
                }
            }
        }
        let pos = pos.expect("the Reset button must open the confirm prompt");

        // The same spot is dead while the server runs.
        let mut state = WorldsState {
            rows: vec![world("world")],
            loaded: true,
            ..Default::default()
        };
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
        assert!(
            state.pending_reset.is_none() && commands.is_empty(),
            "online → the reset prompt must not open"
        );
    }
}
