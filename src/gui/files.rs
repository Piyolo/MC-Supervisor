//! Files tab — the `server.properties` form and raw config editors for the
//! focused server. Pure render + state: every side effect goes through
//! `commands`, every outcome comes back through [`FilesState::on_event`].

use super::theme;
use super::versions::Toast;
use super::worker::{EngineCmd, FilesCmd, FilesEvent};
use crate::process::ServerState;
use crate::server_files::{ServerProperties, TEXT_FILES};

use egui::RichText;

/// Everything the Files tab renders and edits.
#[derive(Debug, Default)]
pub struct FilesState {
    /// `initial_commands` has already fired.
    requested: bool,
    /// Form draft — strings so half-typed values survive editing.
    pub motd: String,
    pub port: String,
    pub gamemode: String,
    pub difficulty: String,
    pub max_players: String,
    pub online_mode: bool,
    pub pvp: bool,
    pub view_distance: String,
    /// Form validation message shown under the fields.
    pub props_error: Option<String>,
    /// Last operation error (until the next attempt).
    pub error: Option<String>,
    /// Bottom-right toast: newest message wins, auto-expires.
    pub toast: Option<Toast>,
    /// Raw editor: selected config file (one of [`TEXT_FILES`]).
    pub text_name: String,
    pub text_draft: String,
    /// The draft has unsaved edits.
    pub text_dirty: bool,
    /// A `LoadProps` round-trip is in flight (initial load or Reload click).
    pub props_loading: bool,
    /// A `LoadText` round-trip is in flight (initial load, tab switch or Reload).
    pub text_loading: bool,
}

impl FilesState {
    /// The tab's one-time startup commands: the form slice and the default
    /// config file.
    pub fn initial_commands(&mut self) -> Vec<FilesCmd> {
        if self.requested {
            return Vec::new();
        }
        self.requested = true;
        self.props_loading = true;
        self.text_loading = true;
        vec![
            FilesCmd::LoadProps,
            FilesCmd::LoadText(TEXT_FILES[0].to_string()),
        ]
    }

    /// Fold one worker outcome back into the tab.
    pub fn on_event(&mut self, ev: FilesEvent) {
        match ev {
            FilesEvent::Props(p) => {
                self.props_loading = false;
                self.fill_draft(&p);
            }
            FilesEvent::Text { name, text } => {
                self.text_name = name;
                self.text_draft = text;
                self.text_dirty = false;
                self.text_loading = false;
            }
            FilesEvent::Done(note) => self.notify(note),
            FilesEvent::Failed(err) => {
                self.props_loading = false;
                self.text_loading = false;
                self.error = Some(err);
            }
        }
    }

    /// Replace the form draft with what is on disk.
    pub fn fill_draft(&mut self, p: &ServerProperties) {
        self.motd = p.motd.clone();
        self.port = p.server_port.to_string();
        self.gamemode = p.gamemode.clone();
        self.difficulty = p.difficulty.clone();
        self.max_players = p.max_players.to_string();
        self.online_mode = p.online_mode;
        self.pvp = p.pvp;
        self.view_distance = p.view_distance.to_string();
        self.props_error = None;
    }

    /// Parse the form draft into [`ServerProperties`]; `Err` carries the
    /// field message shown under the form. `max-players` clamps to `1..=20`
    /// (the free-edition player cap).
    pub fn parse_draft(&self) -> Result<ServerProperties, String> {
        let server_port = self
            .port
            .trim()
            .parse::<u16>()
            .map_err(|_| "server-port must be a number between 1 and 65535".to_string())?;
        let max_players = self
            .max_players
            .trim()
            .parse::<u32>()
            .map_err(|_| "max-players must be a number".to_string())?;
        let view_distance = self
            .view_distance
            .trim()
            .parse::<u32>()
            .map_err(|_| "view-distance must be a number".to_string())?;
        Ok(ServerProperties {
            motd: self.motd.clone(),
            server_port,
            gamemode: self.gamemode.clone(),
            difficulty: self.difficulty.clone(),
            max_players: max_players.clamp(1, 20),
            online_mode: self.online_mode,
            pvp: self.pvp,
            view_distance,
        })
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
}

/// The Files tab: the structured `server.properties` form on top, the raw
/// config editors below. Saving the form clamps `max-players` to 1–20 and
/// preserves every unmanaged key and comment in the file.
pub fn files_tab(
    ui: &mut egui::Ui,
    state: &mut FilesState,
    engine_state: ServerState,
    commands: &mut Vec<EngineCmd>,
) {
    let online = engine_state != ServerState::Offline;

    egui::ScrollArea::vertical()
        .id_salt("files-tab")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let inset = ui.spacing().scroll.bar_width + 10.0;
            let content_w = (ui.available_width() - inset).max(120.0);
            ui.set_min_width(content_w);
            ui.set_max_width(content_w);
            theme::card_full(ui, |ui| {
                ui.label(RichText::new("Files").size(18.0).strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Edit server.properties through the form below, or the \
                     core config files as raw text. Changes land on disk \
                     immediately and take effect on the next start.",
                    )
                    .color(theme::MUTED),
                );
                ui.add_space(12.0);

                if let Some(err) = &state.error {
                    ui.label(RichText::new(err).size(12.0).color(theme::RED));
                    ui.add_space(6.0);
                }

                // ---- server.properties form --------------------------
                ui.label(RichText::new("server.properties").size(13.0).strong());
                ui.add_space(8.0);

                prop_field(ui, "motd", ui.available_width(), None, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.motd)
                            .desired_width(f32::INFINITY)
                            .hint_text("A Minecraft Server"),
                    );
                });
                ui.add_space(8.0);

                let gap = 12.0;
                let total_w = ui.available_width();
                // Left column: 2-col row (gamemode/difficulty) over a 3-col
                // row (max-players/view-distance/server-port). Right column:
                // world options spanning both rows.
                let right_w = (total_w * 0.30).clamp(210.0, 320.0).min(total_w * 0.45);
                let left_w = (total_w - gap - right_w).max(180.0);
                let col2 = ((left_w - gap) / 2.0).max(60.0);
                let col3 = ((left_w - gap * 2.0) / 3.0).max(50.0);
                let row2_h = 58.0;
                let left_h = 48.0 + 8.0 + row2_h;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.allocate_ui_with_layout(
                        egui::vec2(left_w, left_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                prop_field(ui, "gamemode", col2, None, |ui| {
                                    let modes = ["survival", "creative", "adventure", "spectator"]
                                        .map(|mode| (mode.to_string(), mode.to_string()));
                                    if let Some(picked) = theme::dropdown(
                                        ui,
                                        "files-gamemode",
                                        col2,
                                        &state.gamemode,
                                        &state.gamemode.clone(),
                                        modes,
                                    ) {
                                        state.gamemode = picked;
                                    }
                                });
                                prop_field(ui, "difficulty", col2, None, |ui| {
                                    let levels = ["peaceful", "easy", "normal", "hard"]
                                        .map(|level| (level.to_string(), level.to_string()));
                                    if let Some(picked) = theme::dropdown(
                                        ui,
                                        "files-difficulty",
                                        col2,
                                        &state.difficulty,
                                        &state.difficulty.clone(),
                                        levels,
                                    ) {
                                        state.difficulty = picked;
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                prop_field(
                                    ui,
                                    "max-players",
                                    col3,
                                    Some("1–20 (free edition)"),
                                    |ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut state.max_players)
                                                .desired_width(col3),
                                        );
                                    },
                                );
                                prop_field(ui, "view-distance", col3, None, |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut state.view_distance)
                                            .desired_width(col3),
                                    );
                                });
                                prop_field(ui, "server-port", col3, None, |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut state.port)
                                            .desired_width(col3),
                                    );
                                });
                            });
                        },
                    );
                    egui::Frame::new()
                        .fill(theme::SURFACE.gamma_multiply(0.35))
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            let inner_w = (right_w - 24.0).max(60.0);
                            ui.set_min_width(inner_w);
                            ui.set_max_width(inner_w);
                            ui.allocate_ui_with_layout(
                                egui::vec2(inner_w, left_h - 24.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_min_width(inner_w);
                                    ui.label(
                                        RichText::new("world options")
                                            .size(11.0)
                                            .strong()
                                            .color(theme::MUTED),
                                    );
                                    ui.add_space(10.0);
                                    let label_font = egui::FontId::proportional(11.5);
                                    let label_col_w = ["online-mode", "pvp"]
                                        .iter()
                                        .map(|label| {
                                            super::sidebar::text_width(
                                                ui,
                                                label,
                                                label_font.clone(),
                                            )
                                        })
                                        .fold(0.0f32, f32::max)
                                        + 1.0;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        let (rect, _) = ui.allocate_exact_size(
                                            egui::vec2(label_col_w, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().text(
                                            egui::pos2(rect.left(), rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            "online-mode",
                                            label_font.clone(),
                                            theme::MUTED,
                                        );
                                        if theme::toggle_switch(
                                            ui,
                                            "files-online-mode",
                                            state.online_mode,
                                        )
                                        .clicked()
                                        {
                                            state.online_mode = !state.online_mode;
                                        }
                                    });
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        let (rect, _) = ui.allocate_exact_size(
                                            egui::vec2(label_col_w, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().text(
                                            egui::pos2(rect.left(), rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            "pvp",
                                            label_font.clone(),
                                            theme::MUTED,
                                        );
                                        if theme::toggle_switch(ui, "files-pvp", state.pvp)
                                            .clicked()
                                        {
                                            state.pvp = !state.pvp;
                                        }
                                    });
                                },
                            );
                        });
                });
                ui.add_space(8.0);

                if let Some(err) = &state.props_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).size(11.0).color(theme::RED));
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if theme::action_button(ui, "files-props-save", "Save", true).clicked() {
                        match state.parse_draft() {
                            Ok(props) => {
                                state.props_error = None;
                                commands.push(EngineCmd::Files(FilesCmd::SaveProps(props)));
                            }
                            Err(msg) => state.props_error = Some(msg),
                        }
                    }
                    if online {
                        ui.label(
                            RichText::new("edits apply on the next start")
                                .size(11.0)
                                .color(theme::MUTED),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if theme::refresh_button(
                            ui,
                            "files-props-reload",
                            "Reload",
                            !state.props_loading,
                        )
                        .on_hover_text("Re-read server.properties from disk")
                        .clicked()
                        {
                            state.props_loading = true;
                            commands.push(EngineCmd::Files(FilesCmd::LoadProps));
                        }
                        theme::refresh_indicator(ui, state.props_loading, "Reloading…");
                    });
                });
                ui.add_space(14.0);

                // ---- raw config editors -----------------------------
                ui.label(RichText::new("Config files").size(13.0).strong());
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for name in TEXT_FILES {
                        let selected = state.text_name == name;
                        let tab = ui
                            .add(
                                egui::Button::new(
                                    RichText::new(name).size(12.0).color(if selected {
                                        theme::TEXT
                                    } else {
                                        theme::MUTED
                                    }),
                                )
                                .fill(if selected {
                                    theme::ACCENT.gamma_multiply(0.16)
                                } else {
                                    theme::SURFACE.gamma_multiply(0.45)
                                })
                                .stroke(egui::Stroke::new(
                                    1.0,
                                    if selected {
                                        theme::ACCENT.gamma_multiply(0.65)
                                    } else {
                                        theme::BORDER
                                    },
                                ))
                                .corner_radius(egui::CornerRadius::same(8))
                                .min_size(egui::vec2(0.0, 28.0)),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        theme::hover_polish(ui, ("files-config-tab", name), &tab, 8);
                        if tab.clicked() && !selected {
                            state.text_name = name.to_string();
                            state.text_dirty = false;
                            state.text_loading = true;
                            commands.push(EngineCmd::Files(FilesCmd::LoadText(name.to_string())));
                        }
                    }
                    if state.text_dirty {
                        ui.label(
                            RichText::new("• unsaved changes")
                                .size(11.0)
                                .color(theme::AMBER),
                        );
                    }
                });
                ui.add_space(8.0);
                let editor_frame = egui::Frame::new()
                    .fill(theme::INPUT)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::TextEdit::multiline(&mut state.text_draft)
                                .desired_rows(16)
                                .desired_width(f32::INFINITY)
                                .code_editor()
                                .frame(egui::Frame::NONE),
                        )
                    });
                if editor_frame.inner.changed() {
                    state.text_dirty = true;
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if theme::action_button(ui, "files-text-save", "Save", true).clicked() {
                        let name = state.text_name.clone();
                        let text = state.text_draft.clone();
                        state.text_dirty = false;
                        commands.push(EngineCmd::Files(FilesCmd::SaveText { name, text }));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if theme::refresh_button(
                            ui,
                            "files-text-reload",
                            "Reload",
                            !state.text_loading,
                        )
                        .on_hover_text("Re-read the selected config file from disk")
                        .clicked()
                        {
                            state.text_loading = true;
                            commands.push(EngineCmd::Files(FilesCmd::LoadText(
                                state.text_name.clone(),
                            )));
                        }
                        theme::refresh_indicator(ui, state.text_loading, "Reloading…");
                    });
                });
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

/// One labelled form field in the balanced `server.properties` grid.
fn prop_field<R>(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    hint: Option<&str>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(width, if hint.is_some() { 58.0 } else { 48.0 }),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.label(RichText::new(label).size(11.0).strong().color(theme::MUTED));
            ui.add_space(3.0);
            let result = add(ui);
            if let Some(hint) = hint {
                ui.add_space(2.0);
                ui.label(RichText::new(hint).size(10.0).color(theme::MUTED));
            }
            result
        },
    )
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> FilesState {
        let mut state = FilesState::default();
        state.fill_draft(&ServerProperties::default());
        state
    }

    /// One full render frame; `click` presses on frame one and releases on
    /// frame two so `clicked()` completes (egui 0.38 hit-testing rules).
    fn frame(
        ctx: &egui::Context,
        state: &mut FilesState,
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
                        files_tab(ui, state, ServerState::Offline, commands);
                    });
                },
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn initial_commands_load_the_form_and_the_default_file() {
        let mut state = FilesState::default();
        assert_eq!(
            state.initial_commands(),
            vec![
                FilesCmd::LoadProps,
                FilesCmd::LoadText("bukkit.yml".to_string())
            ]
        );
        assert!(state.initial_commands().is_empty(), "request-once guard");
    }

    #[test]
    fn events_drive_the_drafts() {
        let mut state = draft();
        state.text_dirty = true;

        state.on_event(FilesEvent::Props(ServerProperties {
            motd: "hi".into(),
            server_port: 25570,
            max_players: 12,
            ..Default::default()
        }));
        assert_eq!(state.motd, "hi");
        assert_eq!(state.port, "25570");
        assert_eq!(state.max_players, "12");

        state.on_event(FilesEvent::Text {
            name: "spigot.yml".into(),
            text: "settings: {}".into(),
        });
        assert_eq!(state.text_name, "spigot.yml");
        assert_eq!(state.text_draft, "settings: {}");
        assert!(!state.text_dirty, "a fresh load clears the dirty flag");

        state.on_event(FilesEvent::Done("Saved spigot.yml".into()));
        assert_eq!(state.toast.as_ref().unwrap().message, "Saved spigot.yml");
        state.on_event(FilesEvent::Failed("disk full".into()));
        assert_eq!(state.error.as_deref(), Some("disk full"));
    }

    #[test]
    fn the_draft_parses_validates_and_clamps() {
        let mut state = draft();
        assert_eq!(
            state.parse_draft().unwrap().server_port,
            25565,
            "default draft parses"
        );

        state.port = "not a port".into();
        assert!(
            state.parse_draft().unwrap_err().contains("server-port"),
            "the port error names the field"
        );

        state.port = "25570".into();
        state.max_players = "999".into();
        assert_eq!(
            state.parse_draft().unwrap().max_players,
            20,
            "max-players clamps to the free cap"
        );
        state.max_players = "0".into();
        assert_eq!(state.parse_draft().unwrap().max_players, 1, "and up from 0");

        state.max_players = "10".into();
        state.view_distance = "wide".into();
        assert!(
            state.parse_draft().unwrap_err().contains("view-distance"),
            "the view-distance error names the field"
        );
    }

    #[test]
    fn server_properties_grid_keeps_rows_aligned_and_world_options_beside() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        for width in [640.0f32, 900.0, 1400.0] {
            let mut state = draft();
            state.motd = "Motd".into();
            state.text_draft = "settings: {}".into();
            let mut commands = Vec::new();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0));
            let mut pane_right = 0.0f32;
            let mut page_gutter = 0.0f32;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        pane_right = ui.max_rect().right();
                        page_gutter = ui.spacing().scroll.bar_width + 10.0;
                        files_tab(ui, &mut state, ServerState::Offline, &mut commands);
                    });
                },
            );
            fn texts(output: &egui::FullOutput) -> Vec<(egui::Pos2, egui::Vec2, String)> {
                fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, egui::Vec2, String)>) {
                    match shape {
                        egui::Shape::Text(t) => {
                            out.push((t.pos, t.galley.size(), t.galley.text().to_string()))
                        }
                        egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                        _ => {}
                    }
                }
                let mut out = Vec::new();
                for clipped in &output.shapes {
                    walk(&clipped.shape, &mut out);
                }
                out
            }
            let painted = texts(&output);
            let mut shapes: Vec<(egui::Rect, u8, egui::Color32)> = Vec::new();
            fn walk_rects(shape: &egui::Shape, out: &mut Vec<(egui::Rect, u8, egui::Color32)>) {
                match shape {
                    egui::Shape::Rect(r) => {
                        out.push((r.rect, r.corner_radius.nw, r.fill));
                    }
                    egui::Shape::Vec(v) => {
                        v.iter().for_each(|s| walk_rects(s, out));
                    }
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk_rects(&clipped.shape, &mut shapes);
            }
            output.drop_without_applying_deltas();
            let find = |label: &str| -> (egui::Pos2, egui::Vec2) {
                painted
                    .iter()
                    .find(|(_, _, t)| t == label)
                    .map(|(p, s, _)| (*p, *s))
                    .unwrap_or_else(|| panic!("{label:?} painted at {width}px: {painted:?}"))
            };
            let motd = find("motd");
            let gamemode = find("gamemode");
            let difficulty = find("difficulty");
            let max_players = find("max-players");
            let view_distance = find("view-distance");
            let server_port = find("server-port");
            let world = find("world options");
            let online = find("online-mode");
            let pvp = find("pvp");

            // Row 1 full-width motd, then gamemode + difficulty side by side.
            assert!(motd.0.y < gamemode.0.y);
            assert!((gamemode.0.y - difficulty.0.y).abs() < 1.0);
            assert!(difficulty.0.x > gamemode.0.x + 40.0);
            // Bottom row: three fields share one baseline; the helper under
            // max-players does not push the other fields down.
            assert!((max_players.0.y - view_distance.0.y).abs() < 1.0);
            assert!((max_players.0.y - server_port.0.y).abs() < 1.0);
            assert!(max_players.0.y > gamemode.0.y + 30.0);
            let helper = find("1–20 (free edition)");
            assert!(helper.0.y > max_players.0.y + 24.0);
            // World options sits in the right column beside both left rows.
            assert!(world.0.x > server_port.0.x + 40.0);
            assert!((world.0.y - gamemode.0.y).abs() < 20.0);
            assert!(online.0.x > world.0.x - 2.0);
            assert!(pvp.0.y > online.0.y + 20.0);
            assert!(
                pvp.0.y < helper.0.y + 30.0,
                "right panel spans both left rows"
            );

            // World options card stretches flush with the motd input above
            // and the Reload action below.
            let world_frame = shapes
                .iter()
                .find(|(r, rad, fill)| {
                    *rad == 10 && *fill == theme::SURFACE.gamma_multiply(0.35) && r.height() > 80.0
                })
                .map(|(r, _, _)| *r)
                .expect("world options frame painted");
            let widest_input = shapes
                .iter()
                .filter(|(r, _, fill)| {
                    *fill == theme::INPUT && r.height() >= 18.0 && r.height() <= 30.0
                })
                .map(|(r, _, _)| *r)
                .max_by(|a, b| a.width().partial_cmp(&b.width()).unwrap())
                .expect("motd input painted");
            let reload = shapes
                .iter()
                .filter(|(r, rad, fill)| {
                    *rad == 8
                        && *fill == theme::SURFACE
                        && r.height() >= 20.0
                        && r.height() <= 34.0
                        && r.width() > 40.0
                })
                .map(|(r, _, _)| *r)
                .max_by(|a, b| a.max.x.partial_cmp(&b.max.x).unwrap())
                .expect("Reload button painted");
            assert!(
                world_frame.max.x >= widest_input.max.x - 0.5
                    && world_frame.max.x <= widest_input.max.x + 2.5,
                "world options right edge aligns flush with motd input at {width}px \
                 ({:.1} vs {:.1})",
                world_frame.max.x,
                widest_input.max.x
            );
            assert!(
                (world_frame.max.x - reload.max.x).abs() <= 0.75,
                "world options and Reload share one right edge at {width}px \
                 ({:.1} vs {:.1})",
                world_frame.max.x,
                reload.max.x
            );
            assert!(
                reload.max.x <= pane_right - page_gutter + 1.0,
                "the card content keeps a right inset clear of the vertical \
                 scrollbar at {width}px (right {:.1}, pane {:.1}, gutter {:.1})",
                reload.max.x,
                pane_right,
                page_gutter
            );

            // online-mode and pvp switches stack in one aligned column.
            let mut tracks: Vec<egui::Rect> = shapes
                .iter()
                .filter(|(r, rad, _)| {
                    *rad == 9 && (r.width() - 36.0).abs() < 0.5 && (r.height() - 18.0).abs() < 0.5
                })
                .map(|(r, _, _)| *r)
                .collect();
            tracks.sort_by(|a, b| a.min.y.partial_cmp(&b.min.y).unwrap());
            tracks.dedup_by(|a, b| {
                (a.min.x - b.min.x).abs() < 0.5 && (a.min.y - b.min.y).abs() < 0.5
            });
            assert_eq!(tracks.len(), 2, "two toggle tracks at {width}px");
            assert!(
                (tracks[0].min.x - tracks[1].min.x).abs() < 0.5,
                "online-mode and pvp toggles share one column at {width}px \
                 ({:.1} vs {:.1})",
                tracks[0].min.x,
                tracks[1].min.x
            );
            assert!(tracks[0].min.x > online.0.x + 20.0);
        }
    }

    #[test]
    fn the_tab_renders_headless_with_the_form_and_editor() {
        let ctx = egui::Context::default();
        let mut state = draft();
        state.text_draft = "settings: {}".into();
        let mut commands = Vec::new();
        frame(&ctx, &mut state, &mut commands, None);
        assert!(commands.is_empty(), "no click → no command");
    }
}
