//! Backups tab — world snapshots for the focused server: list, take,
//! restore (both offline-only) and two-step delete, with toast feedback.
//! Pure render + state: every side effect goes through `commands`, and
//! every outcome comes back through [`BackupsState::on_event`].

use super::hub::{bytes_label, relative_time};
use super::icons;
use super::theme;
use super::versions::Toast;
use super::worker::{BackupsCmd, BackupsEvent, EngineCmd};
use crate::backups::{Reason, Snapshot};
use crate::process::ServerState;

use egui::RichText;

/// Everything the Backups tab renders and gates on.
#[derive(Debug, Default)]
pub struct BackupsState {
    /// Snapshot index, newest first.
    pub rows: Vec<Snapshot>,
    /// `initial_commands` has already fired.
    requested: bool,
    /// A `Rows` event arrived at least once (otherwise "scanning").
    pub loaded: bool,
    /// A `List` round-trip is in flight (initial load or Refresh click).
    pub loading: bool,
    /// A snapshot/restore job is running.
    pub busy: bool,
    /// `id` whose row is asking "Confirm Delete" (two-step delete).
    pub pending_delete: Option<String>,
    /// Last job error (until the next attempt).
    pub error: Option<String>,
    /// Bottom-right toast: newest message wins, auto-expires.
    pub toast: Option<Toast>,
}

impl BackupsState {
    /// The tab's one-time startup command: read the snapshot index.
    pub fn initial_commands(&mut self) -> Vec<BackupsCmd> {
        if self.requested {
            return Vec::new();
        }
        self.requested = true;
        self.loading = true;
        vec![BackupsCmd::List]
    }

    /// Fold one worker outcome back into the tab.
    pub fn on_event(&mut self, ev: BackupsEvent) {
        match ev {
            BackupsEvent::Rows(rows) => {
                self.rows = rows;
                self.loaded = true;
                self.loading = false;
                self.pending_delete = None;
            }
            BackupsEvent::Done(note) => {
                self.busy = false;
                self.notify(note);
            }
            BackupsEvent::Failed(err) => {
                self.busy = false;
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

    /// First step of the two-step delete: put the row in "Confirm?" mode.
    pub fn request_delete(&mut self, id: &str) {
        self.pending_delete = Some(id.to_string());
    }

    /// Second step: the command that actually removes the snapshot.
    pub fn confirm_delete(&mut self) -> Option<BackupsCmd> {
        self.pending_delete.take().map(BackupsCmd::Delete)
    }

    /// Back out of "Confirm?" mode without touching disk.
    pub fn cancel_delete(&mut self) {
        self.pending_delete = None;
    }
}

/// The Backups tab: snapshot toolbar and one card per snapshot. Restores
/// replace the live worlds (after an automatic safety snapshot), so both
/// `Snapshot now` and `Restore` are gated on the server being OFFLINE.
pub fn backups_tab(
    ui: &mut egui::Ui,
    state: &mut BackupsState,
    engine_state: ServerState,
    commands: &mut Vec<EngineCmd>,
) {
    let online = engine_state != ServerState::Offline;

    egui::ScrollArea::vertical()
        .id_salt("backups-tab")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            theme::card_full(ui, |ui| {
                ui.label(RichText::new("Backups").size(18.0).strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "World snapshots with restore support. Version switches \
                     leave an automatic snapshot behind; restores keep a \
                     safety copy of the current worlds first.",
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
                    let can_snapshot = !online && !state.busy;
                    if theme::action_button(
                        ui,
                        "backups-snapshot-now",
                        "Snapshot now",
                        can_snapshot,
                    )
                    .on_disabled_hover_text(if state.busy {
                        "A snapshot job is already running"
                    } else {
                        "Stop the server to take a snapshot"
                    })
                    .clicked()
                    {
                        state.busy = true;
                        state.error = None;
                        commands.push(EngineCmd::Backups(BackupsCmd::Snapshot));
                    }
                    if online {
                        ui.label(
                            RichText::new("Stop the server to snapshot or restore worlds.")
                                .size(11.0)
                                .color(theme::MUTED),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if theme::refresh_button(
                            ui,
                            "backups-refresh",
                            "Refresh",
                            !state.busy && !state.loading,
                        )
                        .on_hover_text("Re-scan backup snapshots for this server")
                        .clicked()
                        {
                            state.error = None;
                            state.loading = true;
                            commands.push(EngineCmd::Backups(BackupsCmd::List));
                        }
                        theme::refresh_indicator(ui, state.loading, "Refreshing…");
                    });
                });
                ui.add_space(12.0);

                if !state.loaded {
                    theme::empty_state(
                        ui,
                        icons::NavIcon::SnapshotClock,
                        "Scanning snapshots…",
                        "Reading the backup index from the server folder.",
                        120.0,
                    );
                } else if state.rows.is_empty() {
                    theme::empty_state(
                        ui,
                        icons::NavIcon::SnapshotClock,
                        "No snapshots yet",
                        "Snapshots taken before version switches and restores \
                         land here, one folder per switch.",
                        132.0,
                    );
                }

                for row in state.rows.clone() {
                    snapshot_row(ui, state, &row, online, commands);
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
}

/// One snapshot card: id, provenance line, and the action cell (Restore +
/// two-step Delete; legacy jars are delete-only).
fn snapshot_row(
    ui: &mut egui::Ui,
    state: &mut BackupsState,
    row: &Snapshot,
    online: bool,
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
                    ui.label(RichText::new(&row.id).size(13.0).strong());
                    let worlds = if row.worlds.is_empty() {
                        "Legacy jar snapshot — delete only".to_string()
                    } else {
                        format!("Worlds: {}", row.worlds.join(", "))
                    };
                    ui.label(
                        RichText::new(format!(
                            "{} • {} • {} • {}",
                            reason_label(row.reason),
                            relative_time(row.created_unix),
                            bytes_label(row.bytes),
                            worlds,
                        ))
                        .size(11.0)
                        .color(theme::MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let confirming = state.pending_delete.as_deref() == Some(row.id.as_str());
                    if confirming {
                        let confirm = ui.add(
                            egui::Button::new(
                                RichText::new("Confirm Delete").color(egui::Color32::WHITE),
                            )
                            .fill(theme::RED),
                        );
                        let confirm = confirm.on_hover_cursor(egui::CursorIcon::PointingHand);
                        theme::hover_polish(ui, ("backups-confirm", &row.id), &confirm, 8);
                        if confirm.clicked() {
                            if let Some(cmd) = state.confirm_delete() {
                                commands.push(EngineCmd::Backups(cmd));
                            }
                        }
                        if theme::action_button(ui, ("backups-cancel", &row.id), "Cancel", true)
                            .clicked()
                        {
                            state.cancel_delete();
                        }
                    } else {
                        if theme::action_button(ui, ("backups-delete", &row.id), "Delete", true)
                            .clicked()
                        {
                            state.request_delete(&row.id);
                        }
                        if row.is_worlds {
                            let can_restore = !online && !state.busy;
                            if theme::action_button(
                                ui,
                                ("backups-restore", &row.id),
                                "Restore",
                                can_restore,
                            )
                            .on_disabled_hover_text(if state.busy {
                                "A snapshot job is already running"
                            } else {
                                "Stop the server to restore worlds"
                            })
                            .clicked()
                            {
                                state.busy = true;
                                state.error = None;
                                commands
                                    .push(EngineCmd::Backups(BackupsCmd::Restore(row.id.clone())));
                            }
                        }
                    }
                });
            });
        });
}

fn reason_label(reason: Reason) -> &'static str {
    match reason {
        Reason::PreSwitch => "Before version switch",
        Reason::PreRestore => "Safety copy",
        Reason::Manual => "Manual",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worlds_row(id: &str) -> Snapshot {
        Snapshot {
            id: id.into(),
            reason: Reason::Manual,
            created_unix: 1_700_000_000,
            bytes: 2048,
            worlds: vec!["world".into()],
            is_worlds: true,
        }
    }

    fn jar_row(id: &str) -> Snapshot {
        Snapshot {
            id: id.into(),
            reason: Reason::PreSwitch,
            created_unix: 1_700_000_100,
            bytes: 40_000_000,
            worlds: Vec::new(),
            is_worlds: false,
        }
    }

    /// One full render frame; `click` presses on frame one and releases on
    /// frame two so `clicked()` completes (egui 0.38 hit-testing rules).
    fn frame(
        ctx: &egui::Context,
        state: &mut BackupsState,
        engine_state: ServerState,
        commands: &mut Vec<EngineCmd>,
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
                        backups_tab(ui, state, engine_state, commands);
                    });
                },
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn initial_commands_fetch_the_list_once() {
        let mut state = BackupsState::default();
        assert_eq!(state.initial_commands(), vec![BackupsCmd::List]);
        assert!(state.initial_commands().is_empty(), "request-once guard");
    }

    #[test]
    fn events_drive_rows_toasts_and_errors() {
        let mut state = BackupsState {
            busy: true,
            ..Default::default()
        };
        state.request_delete("worlds-1");

        state.on_event(BackupsEvent::Rows(vec![worlds_row("worlds-1")]));
        assert_eq!(state.rows.len(), 1);
        assert!(state.loaded);
        assert!(
            state.pending_delete.is_none(),
            "a fresh index clears the confirm prompt"
        );

        state.busy = true;
        state.on_event(BackupsEvent::Done("Snapshot worlds-2 created".into()));
        assert!(!state.busy);
        assert_eq!(
            state.toast.as_ref().unwrap().message,
            "Snapshot worlds-2 created"
        );

        state.busy = true;
        state.on_event(BackupsEvent::Failed("stop the server first".into()));
        assert!(!state.busy);
        assert_eq!(state.error.as_deref(), Some("stop the server first"));
    }

    #[test]
    fn delete_is_two_step() {
        let mut state = BackupsState::default();
        state.request_delete("worlds-1");
        assert_eq!(state.pending_delete.as_deref(), Some("worlds-1"));
        assert_eq!(
            state.confirm_delete(),
            Some(BackupsCmd::Delete("worlds-1".into()))
        );
        assert!(
            state.pending_delete.is_none(),
            "confirm consumes the prompt"
        );

        state.request_delete("worlds-1");
        state.cancel_delete();
        assert!(state.pending_delete.is_none());
        assert_eq!(state.confirm_delete(), None, "cancel leaves nothing to run");
    }

    #[test]
    fn the_tab_renders_headless_with_snapshot_rows() {
        let ctx = egui::Context::default();
        let mut state = BackupsState {
            rows: vec![worlds_row("worlds-1"), jar_row("paper-1.20.4.jar")],
            loaded: true,
            ..Default::default()
        };
        let mut commands = Vec::new();
        frame(&ctx, &mut state, ServerState::Offline, &mut commands, None);
        assert!(commands.is_empty(), "no click → no command");
    }

    #[test]
    fn snapshot_now_is_only_live_while_the_server_is_offline() {
        let ctx = egui::Context::default();
        let mut pos = None;
        'scan: for y in (30..190).step_by(8) {
            for x in (10..230).step_by(12) {
                let p = egui::pos2(x as f32, y as f32);
                let mut state = BackupsState {
                    loaded: true,
                    ..Default::default()
                };
                let mut commands = Vec::new();
                frame(
                    &ctx,
                    &mut state,
                    ServerState::Offline,
                    &mut commands,
                    Some(p),
                );
                if commands == vec![EngineCmd::Backups(BackupsCmd::Snapshot)] {
                    pos = Some(p);
                    break 'scan;
                }
            }
        }
        let pos = pos.expect("the enabled Snapshot now button must be clickable");

        // The same spot is dead while the server runs…
        let mut state = BackupsState {
            loaded: true,
            ..Default::default()
        };
        let mut commands = Vec::new();
        frame(
            &ctx,
            &mut state,
            ServerState::Online,
            &mut commands,
            Some(pos),
        );
        assert!(commands.is_empty(), "online → Snapshot now must not fire");
        assert!(!state.busy);

        // …and while another snapshot job is already running.
        let mut state = BackupsState {
            loaded: true,
            busy: true,
            ..Default::default()
        };
        let mut commands = Vec::new();
        frame(
            &ctx,
            &mut state,
            ServerState::Offline,
            &mut commands,
            Some(pos),
        );
        assert!(commands.is_empty(), "busy → Snapshot now must not fire");
    }

    #[test]
    fn the_delete_button_needs_a_confirm_click() {
        let ctx = egui::Context::default();
        let mut found = None;
        'scan: for y in (120..520).step_by(12) {
            for x in (500..1180).step_by(20) {
                let p = egui::pos2(x as f32, y as f32);
                let mut state = BackupsState {
                    rows: vec![worlds_row("worlds-1")],
                    loaded: true,
                    ..Default::default()
                };
                let mut commands = Vec::new();
                // Online disables Restore, so only Delete can react.
                frame(
                    &ctx,
                    &mut state,
                    ServerState::Online,
                    &mut commands,
                    Some(p),
                );
                if state.pending_delete.as_deref() == Some("worlds-1") && commands.is_empty() {
                    found = Some(p);
                    break 'scan;
                }
            }
        }
        let found = found.expect("the Delete button must open the confirm prompt");

        // The prompt replaces the button with two wider ones; re-scan the
        // neighborhood for the click that actually emits the delete.
        let mut confirmed = None;
        'confirm: for dy in (-14..=14).step_by(7) {
            for dx in (-220..=40).step_by(8) {
                let p = egui::pos2(found.x + dx as f32, found.y + dy as f32);
                let mut state = BackupsState {
                    rows: vec![worlds_row("worlds-1")],
                    loaded: true,
                    ..Default::default()
                };
                state.request_delete("worlds-1");
                let mut commands = Vec::new();
                frame(
                    &ctx,
                    &mut state,
                    ServerState::Online,
                    &mut commands,
                    Some(p),
                );
                if commands == vec![EngineCmd::Backups(BackupsCmd::Delete("worlds-1".into()))] {
                    assert!(
                        state.pending_delete.is_none(),
                        "confirm consumes the prompt"
                    );
                    confirmed = Some(p);
                    break 'confirm;
                }
            }
        }
        confirmed.expect("Confirm Delete must emit the delete command");
    }
}
