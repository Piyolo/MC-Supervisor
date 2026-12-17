//! Content tab — local plugin `.jar` management for the focused server:
//! list, one-click enable/disable (offline-only rename), add a picked jar,
//! open the plugins folder, and two-step delete. Pure render + state: side
//! effects go through `commands`, shell work through [`ContentAction`], and
//! every outcome comes back through [`ContentState::on_event`].

use super::hub::{bytes_label, relative_time};
use super::icons;
use super::theme;
use super::versions::Toast;
use super::worker::{ContentCmd, ContentEvent, EngineCmd};
use crate::plugins::Plugin;
use crate::process::ServerState;

use std::path::Path;

use egui::RichText;

/// Shell work the tab cannot do itself (native picker, OS file manager).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentAction {
    /// Open the native `.jar` picker; the shell copies the picks in via
    /// [`ContentCmd::Add`].
    PickJar,
    /// Reveal the plugins folder in the OS file manager.
    Reveal(std::path::PathBuf),
}

/// Everything the Content tab renders and gates on.
#[derive(Debug, Default)]
pub struct ContentState {
    /// Plugin index, sorted by name.
    pub rows: Vec<Plugin>,
    /// `initial_commands` has already fired.
    requested: bool,
    /// A `Rows` event arrived at least once (otherwise "scanning").
    pub loaded: bool,
    /// A `List` round-trip is in flight (initial load or Refresh click).
    pub loading: bool,
    /// `file_name` whose row is asking "Confirm Delete" (two-step delete).
    pub pending_delete: Option<String>,
    /// Last operation error (until the next attempt).
    pub error: Option<String>,
    /// Bottom-right toast: newest message wins, auto-expires.
    pub toast: Option<Toast>,
}

impl ContentState {
    /// The tab's one-time startup command: read the plugin index.
    pub fn initial_commands(&mut self) -> Vec<ContentCmd> {
        if self.requested {
            return Vec::new();
        }
        self.requested = true;
        self.loading = true;
        vec![ContentCmd::List]
    }

    /// Fold one worker outcome back into the tab.
    pub fn on_event(&mut self, ev: ContentEvent) {
        match ev {
            ContentEvent::Rows(rows) => {
                self.rows = rows;
                self.loaded = true;
                self.loading = false;
                self.pending_delete = None;
            }
            ContentEvent::Done(note) => self.notify(note),
            ContentEvent::Failed(err) => {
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
    pub fn request_delete(&mut self, file_name: &str) {
        self.pending_delete = Some(file_name.to_string());
    }

    /// Second step: the command that actually removes the plugin.
    pub fn confirm_delete(&mut self) -> Option<ContentCmd> {
        self.pending_delete.take().map(ContentCmd::Delete)
    }

    /// Back out of "Confirm?" mode without touching disk.
    pub fn cancel_delete(&mut self) {
        self.pending_delete = None;
    }
}

/// The Content tab: plugin toolbar and one card per jar. The enable/disable
/// rename and deletes are gated on the server being OFFLINE (a loaded jar is
/// locked on Windows); adding a jar is safe any time.
pub fn content_tab(
    ui: &mut egui::Ui,
    state: &mut ContentState,
    engine_state: ServerState,
    server_dir: &Path,
    commands: &mut Vec<EngineCmd>,
) -> Option<ContentAction> {
    let online = engine_state != ServerState::Offline;
    let mut action = None;

    egui::ScrollArea::vertical()
        .id_salt("content-tab")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            theme::card_full(ui, |ui| {
                ui.label(RichText::new("Content").size(18.0).strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Local plugin jars in /plugins. Enable and disable are \
                     one click — both need the server offline; adding a jar \
                     works any time and loads on the next start.",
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
                    if theme::action_button(ui, "content-add-jar", "Add Plugin JAR…", true)
                        .clicked()
                    {
                        action = Some(ContentAction::PickJar);
                    }
                    if theme::action_button(
                        ui,
                        "content-open-folder",
                        "Open plugins folder",
                        true,
                    )
                    .clicked()
                    {
                        action = Some(ContentAction::Reveal(server_dir.join("plugins")));
                    }
                    if online {
                        ui.label(
                            RichText::new("Stop the server to enable, disable or delete plugins.")
                                .size(11.0)
                                .color(theme::MUTED),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if theme::refresh_button(
                            ui,
                            "content-refresh",
                            "Refresh",
                            !state.loading,
                        )
                        .on_hover_text("Re-scan the plugins folder")
                        .clicked()
                        {
                            state.error = None;
                            state.loading = true;
                            commands.push(EngineCmd::Content(ContentCmd::List));
                        }
                        theme::refresh_indicator(ui, state.loading, "Refreshing…");
                    });
                });
                ui.add_space(12.0);

                if !state.loaded {
                    theme::empty_state(
                        ui,
                        icons::NavIcon::Package,
                        "Scanning plugins…",
                        "Reading plugin jars from the server's /plugins folder.",
                        120.0,
                    );
                } else if state.rows.is_empty() {
                    theme::empty_state(
                        ui,
                        icons::NavIcon::Package,
                        "No plugins yet",
                        "Drop .jar files into /plugins or use Add Plugin JAR…",
                        132.0,
                    );
                }

                for row in state.rows.clone() {
                    plugin_row(ui, state, &row, online, commands);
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

/// One plugin card: jar name, provenance line, and the action cell
/// (Enable/Disable + two-step Delete).
fn plugin_row(
    ui: &mut egui::Ui,
    state: &mut ContentState,
    row: &Plugin,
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
                    ui.label(RichText::new(&row.file_name).size(13.0).strong());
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
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let confirming =
                        state.pending_delete.as_deref() == Some(row.file_name.as_str());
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
                        if theme::action_button(ui, ("content-cancel", &row.file_name), "Cancel", true)
                            .clicked()
                        {
                            state.cancel_delete();
                        }
                    } else {
                        if theme::action_button(ui, ("content-delete", &row.file_name), "Delete", true)
                            .clicked()
                        {
                            state.request_delete(&row.file_name);
                        }
                        let label = if row.enabled { "Disable" } else { "Enable" };
                        if theme::action_button(
                            ui,
                            ("content-toggle", &row.file_name),
                            label,
                            !online,
                        )
                        .on_disabled_hover_text("Stop the server before changing plugins")
                        .clicked()
                        {
                            commands.push(EngineCmd::Content(ContentCmd::Toggle {
                                file_name: row.file_name.clone(),
                                enable: !row.enabled,
                            }));
                        }
                    }
                });
            });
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
                        *action =
                            content_tab(ui, state, engine_state, Path::new("C:/server"), commands);
                    });
                },
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn initial_commands_fetch_the_list_once() {
        let mut state = ContentState::default();
        assert_eq!(state.initial_commands(), vec![ContentCmd::List]);
        assert!(state.initial_commands().is_empty(), "request-once guard");
    }

    #[test]
    fn events_drive_rows_and_error() {
        let mut state = ContentState::default();
        state.request_delete("essentials.jar");

        state.on_event(ContentEvent::Rows(vec![plugin("essentials.jar", true)]));
        assert_eq!(state.rows.len(), 1);
        assert!(state.loaded);
        assert!(
            state.pending_delete.is_none(),
            "a fresh index clears the confirm prompt"
        );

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
        state.request_delete("essentials.jar");
        assert_eq!(
            state.confirm_delete(),
            Some(ContentCmd::Delete("essentials.jar".into()))
        );
        assert!(
            state.pending_delete.is_none(),
            "confirm consumes the prompt"
        );

        state.request_delete("essentials.jar");
        state.cancel_delete();
        assert!(state.pending_delete.is_none());
        assert_eq!(state.confirm_delete(), None, "cancel leaves nothing to run");
    }

    #[test]
    fn the_tab_renders_headless_with_plugin_rows() {
        let ctx = egui::Context::default();
        let mut state = ContentState {
            rows: vec![
                plugin("essentials.jar", true),
                plugin("worldedit.jar", false),
            ],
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
    fn toggling_a_plugin_is_only_live_while_the_server_is_offline() {
        let ctx = egui::Context::default();
        let want = EngineCmd::Content(ContentCmd::Toggle {
            file_name: "essentials.jar".into(),
            enable: false,
        });
        let mut pos = None;
        'scan: for y in (120..520).step_by(12) {
            for x in (500..1180).step_by(20) {
                let p = egui::pos2(x as f32, y as f32);
                let mut state = ContentState {
                    rows: vec![plugin("essentials.jar", true)],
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
                if commands == vec![want.clone()] {
                    pos = Some(p);
                    break 'scan;
                }
            }
        }
        let pos = pos.expect("the Disable button must be clickable offline");

        // The same spot is dead while the server runs.
        let mut state = ContentState {
            rows: vec![plugin("essentials.jar", true)],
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
        assert!(commands.is_empty(), "online → the toggle must not fire");
    }
}
