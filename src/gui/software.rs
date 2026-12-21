//! Software tab — multi-engine server software selection, engine metadata
//! and the per-server Java runtime override.

use super::skeleton;
use super::theme;
use super::worker::EngineCmd;
use crate::engines::{self, EngineInfo};
use crate::java::Runtime;
use crate::process::ServerState;

use egui::{RichText, Sense};

/// Everything the Software tab renders.
#[derive(Debug, Default)]
pub struct SoftwareState {
    /// Active engine key for the focused server.
    pub engine: String,
    /// Attached metadata has arrived (otherwise show skeleton cards).
    pub loaded: bool,
    /// Per-server Java override stored in `workspace.json`.
    pub java_override: Option<u32>,
}

impl SoftwareState {
    /// Fold `WorkerMsg::Attached` metadata into the tab.
    pub fn sync(&mut self, engine: &str, java_override: Option<u32>) {
        self.engine = engines::normalize(engine);
        self.java_override = java_override;
        self.loaded = true;
    }

    /// Reset to the not-yet-loaded state (e.g. on server switch).
    pub fn reset(&mut self) {
        self.engine = "paper".to_string();
        self.loaded = false;
        self.java_override = None;
    }
}

/// The Software tab: engine catalog cards grouped by category, metadata for
/// the selected engine, and a Java runtime override tailored to it.
pub fn software_tab(
    ui: &mut egui::Ui,
    state: &mut SoftwareState,
    engine_state: ServerState,
    runtimes: &[Runtime],
    commands: &mut Vec<EngineCmd>,
) {
    if !state.loaded {
        egui::ScrollArea::vertical()
            .id_salt("software-tab")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::card_full(ui, |ui| {
                    ui.label(RichText::new("Software").size(18.0).strong());
                    ui.add_space(4.0);
                    skeleton::caption(ui, "Loading server software…");
                    ui.add_space(12.0);
                    skeleton::card_grid(ui, 6, 2, 74.0);
                    ui.add_space(14.0);
                    skeleton::lines(ui, 4, ui.available_width() * 0.8, 10.0);
                });
            });
        return;
    }

    let online = engine_state != ServerState::Offline;
    let selected = engines::info(&state.engine);
    let mut pick: Option<&'static str> = None;
    let mut pick_java: Option<Option<u32>> = None;

    egui::ScrollArea::vertical()
        .id_salt("software-tab")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            theme::card_full(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    super::software_icon::icon(ui, &state.engine, 22.0);
                    ui.label(RichText::new("Software").size(18.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("Active: {}", selected.name))
                                .size(12.0)
                                .color(theme::ACCENT_SOFT),
                        );
                        super::software_icon::tile(ui, &state.engine, 24.0);
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Pick the server engine. The Versions tab only lists builds for \
                         the selected software.",
                    )
                    .color(theme::MUTED),
                );
                if online {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Stop the server to change its software.")
                            .size(12.0)
                            .color(theme::AMBER),
                    );
                }
                ui.add_space(12.0);

                let categories = [
                    engines::CATEGORY_VANILLA,
                    engines::CATEGORY_PLUGIN,
                    engines::CATEGORY_MODDED,
                    engines::CATEGORY_HYBRID,
                ];
                let grid = CardGrid::measure(ui);
                for category in categories {
                    ui.label(
                        RichText::new(category.to_uppercase())
                            .size(10.5)
                            .strong()
                            .color(theme::MUTED),
                    );
                    ui.add_space(6.0);
                    engine_cards(
                        ui,
                        category,
                        state.engine.as_str(),
                        online,
                        &grid,
                        &mut pick,
                    );
                    ui.add_space(12.0);
                }
            });

            ui.add_space(10.0);
            theme::card_full(ui, |ui| {
                engine_metadata(ui, selected, state.java_override, runtimes, &mut pick_java);
            });

            ui.add_space(10.0);
            theme::card_full(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    super::software_icon::tile(ui, &state.engine, 26.0);
                    ui.label(
                        RichText::new(format!("Active: {}", selected.name))
                            .size(13.0)
                            .strong()
                            .color(theme::ACCENT_SOFT),
                    );
                    ui.label(
                        RichText::new(selected.summary)
                            .size(11.0)
                            .color(theme::MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(crate::installer::badge(selected.key))
                                .size(10.0)
                                .strong()
                                .color(theme::GREEN),
                        );
                    });
                });
            });
        });

    if let Some(engine) = pick {
        if engine != state.engine {
            state.engine = engine.to_string();
            commands.push(EngineCmd::SetEngine {
                engine: engine.to_string(),
            });
        }
    }
    if let Some(major) = pick_java {
        if major != state.java_override {
            state.java_override = major;
            commands.push(EngineCmd::SetJavaOverride { major });
        }
    }
}

/// Shared geometry for the whole Software catalog: one column count and one
/// exact `(card_width, card_height)` computed from the available panel width,
/// so all 11 cards scale uniformly on resize and shorter rows never stretch.
#[derive(Debug, Clone, Copy)]
struct CardGrid {
    cols: usize,
    card_w: f32,
    card_h: f32,
    summary_w: f32,
}

const CARD_PAD: f32 = 12.0;
const CARD_GAP: f32 = 10.0;
const CARD_ICON: f32 = 28.0;
const CARD_BADGE_H: f32 = 14.0;
const CARD_MIN_W: f32 = 210.0;
const CARD_MAX_COLS: usize = 4;

impl CardGrid {
    fn measure(ui: &egui::Ui) -> Self {
        let avail = ui.available_width().max(1.0);
        let cols = (((avail + CARD_GAP) / (CARD_MIN_W + CARD_GAP)).floor() as usize)
            .clamp(1, CARD_MAX_COLS);
        let card_w = ((avail - CARD_GAP * (cols as f32 - 1.0)) / cols as f32).max(120.0);
        let summary_w = (card_w - CARD_PAD * 2.0).max(1.0);
        let font = egui::FontId::proportional(10.5);
        let summary_h = engines::ENGINES
            .iter()
            .map(|info| {
                ui.painter()
                    .layout(
                        info.summary.to_string(),
                        font.clone(),
                        theme::MUTED,
                        summary_w,
                    )
                    .size()
                    .y
            })
            .fold(0.0f32, f32::max)
            .max(14.0);
        // pad + header (icon/name) + gap + wrapped summary + gap + badge + pad.
        let card_h = CARD_PAD * 2.0 + CARD_ICON + 6.0 + summary_h + 7.0 + CARD_BADGE_H;
        Self {
            cols,
            card_w,
            card_h,
            summary_w,
        }
    }
}

fn engine_cards(
    ui: &mut egui::Ui,
    category: &str,
    active: &str,
    locked: bool,
    grid: &CardGrid,
    pick: &mut Option<&'static str>,
) {
    let items: Vec<&'static EngineInfo> = engines::ENGINES
        .iter()
        .filter(|e| e.category == category)
        .collect();

    for chunk in items.chunks(grid.cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = CARD_GAP;
            for info in chunk {
                let is_active = info.key == active;
                let sense = if locked || is_active {
                    Sense::hover()
                } else {
                    Sense::click()
                };
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(grid.card_w, grid.card_h),
                    Sense::hover(),
                );
                let hovered = !locked
                    && !is_active
                    && ui
                        .ctx()
                        .pointer_hover_pos()
                        .is_some_and(|p| rect.contains(p));
                let bg = if is_active {
                    theme::SURFACE
                } else if hovered {
                    theme::CARD.gamma_multiply(1.12)
                } else {
                    theme::CARD
                };
                let stroke = if is_active {
                    egui::Stroke::new(1.2, theme::ACCENT)
                } else {
                    egui::Stroke::new(1.0, theme::BORDER)
                };
                ui.painter().rect(
                    rect,
                    egui::CornerRadius::same(10),
                    bg,
                    stroke,
                    egui::StrokeKind::Inside,
                );

                let content_rect = egui::Rect::from_min_max(
                    rect.min + egui::vec2(CARD_PAD, CARD_PAD),
                    egui::pos2(
                        rect.max.x - CARD_PAD,
                        rect.max.y - CARD_PAD - CARD_BADGE_H - 7.0,
                    ),
                );
                let mut body = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(content_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                body.set_width(grid.summary_w);
                body.spacing_mut().item_spacing.y = 0.0;
                body.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.set_height(CARD_ICON);
                    super::software_icon::tile(ui, info.key, CARD_ICON);
                    ui.add(
                        egui::Label::new(
                            RichText::new(info.name)
                                .size(14.0)
                                .strong()
                                .color(if is_active { theme::ACCENT_SOFT } else { theme::TEXT }),
                        )
                        .truncate(),
                    );
                });
                body.add_space(6.0);
                body.add(
                    egui::Label::new(
                        RichText::new(info.summary)
                            .size(10.5)
                            .color(theme::MUTED),
                    )
                    .wrap(),
                );

                let badge = if is_active {
                    "ACTIVE"
                } else {
                    crate::installer::badge(info.key)
                };
                ui.painter().text(
                    rect.max - egui::vec2(CARD_PAD, CARD_PAD),
                    egui::Align2::RIGHT_BOTTOM,
                    badge,
                    egui::FontId::proportional(9.5),
                    if is_active { theme::GREEN } else { theme::MUTED },
                );

                let response = ui.interact(
                    rect,
                    ui.make_persistent_id(("software-card", info.key)),
                    sense,
                );
                if !locked && !is_active && response.clicked() {
                    *pick = Some(info.key);
                }
                let hover = if locked && !is_active {
                    format!("{} — stop the server to switch software", info.name)
                } else {
                    format!("{} — {}", info.name, info.summary)
                };
                response.on_hover_text(hover);
            }
        });
        ui.add_space(CARD_GAP);
    }
}

fn engine_metadata(
    ui: &mut egui::Ui,
    info: &'static EngineInfo,
    java_override: Option<u32>,
    runtimes: &[Runtime],
    pick_java: &mut Option<Option<u32>>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        super::software_icon::tile(ui, info.key, 24.0);
        ui.label(RichText::new(info.name).size(16.0).strong());
        ui.add_space(2.0);
        ui.label(RichText::new(info.category).size(11.0).color(theme::MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(crate::installer::badge(info.key))
                    .size(10.0)
                    .strong()
                    .color(theme::MUTED),
            );
        });
    });
    ui.add_space(6.0);
    ui.label(RichText::new(info.summary).color(theme::TEXT));
    ui.add_space(8.0);
    for note in info.notes {
        ui.label(RichText::new(format!("• {note}")).size(12.0).color(theme::MUTED));
    }
    ui.add_space(8.0);
    ui.label(
        RichText::new(format!(
            "Content folders: {}",
            info.content
                .iter()
                .map(|c| format!("/{c}"))
                .collect::<Vec<_>>()
                .join("  ")
        ))
        .size(12.0)
        .color(theme::MUTED),
    );

    ui.add_space(14.0);
    ui.label(RichText::new("JAVA RUNTIME").size(10.5).strong().color(theme::MUTED));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let selected_text = match java_override {
            Some(m) => format!("Java {m} (override)"),
            None => "Automatic (engine default)".to_string(),
        };
        egui::ComboBox::from_id_salt("software-java-override")
            .selected_text(selected_text)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(java_override.is_none(), "Automatic (engine default)")
                    .clicked()
                {
                    *pick_java = Some(None);
                }
                let mut majors: Vec<u32> = runtimes.iter().map(|r| r.major).collect();
                for fallback in [8, 17, 21, 25] {
                    if !majors.contains(&fallback) {
                        majors.push(fallback);
                    }
                }
                majors.sort_unstable();
                majors.dedup();
                for major in majors {
                    if ui
                        .selectable_label(java_override == Some(major), format!("Java {major}"))
                        .clicked()
                    {
                        *pick_java = Some(Some(major));
                    }
                }
            });
        ui.label(
            RichText::new("Applies to this server on the next start.")
                .size(11.0)
                .color(theme::MUTED),
        );
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new(format!(
            "{} needs Java {} on the versions you launch (from the Minecraft version).",
            info.name,
            engines::required_java(info.key, "1.21.11")
        ))
        .size(11.0)
        .color(theme::MUTED),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(
        state: &mut SoftwareState,
        clicks: Vec<Vec<egui::Event>>,
    ) -> (Vec<(egui::Pos2, String)>, Vec<EngineCmd>) {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1600.0));
        let mut commands = Vec::new();
        let mut texts = Vec::new();
        for events in clicks {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::CentralPanel::default().show(ui, |ui| {
                        software_tab(
                            ui,
                            state,
                            ServerState::Offline,
                            &[],
                            &mut commands,
                        );
                    });
                },
            );
            texts.clear();
            fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, String)>) {
                match shape {
                    egui::Shape::Text(t) => out.push((t.pos, t.galley.text().to_string())),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut texts);
            }
            output.drop_without_applying_deltas();
        }
        (texts, commands)
    }

    #[test]
    fn not_loaded_renders_the_skeleton_and_all_engines_render_when_loaded() {
        let mut state = SoftwareState::default();
        let (texts, commands) = render(&mut state, vec![Vec::new()]);
        assert!(commands.is_empty());
        assert!(
            texts.iter().any(|(_, t)| t.contains("Loading server software")),
            "skeleton caption missing: {texts:?}"
        );

        state.sync("paper", None);
        let (texts, commands) = render(&mut state, vec![Vec::new()]);
        assert!(commands.is_empty(), "rendering alone sends nothing");
        for info in engines::ENGINES {
            assert!(
                texts.iter().any(|(_, t)| t == info.name),
                "{} card missing from the catalog",
                info.name
            );
        }
        assert!(texts
            .iter()
            .any(|(_, t)| t == "Active: Paper"));
        assert!(texts
            .iter()
            .any(|(_, t)| t.contains("Best plugin ecosystem compatibility")));
        assert!(texts
            .iter()
            .any(|(_, t)| t == "Content folders: /plugins"));
        assert!(!texts.iter().any(|(_, t)| t.contains("PLANNING ONLY")));
        assert!(texts.iter().any(|(_, t)| t == "INSTALLER"));
        assert!(texts.iter().any(|(_, t)| t == "MODPACK"));
    }

    #[test]
    fn clicking_an_engine_card_emits_set_engine() {
        let mut state = SoftwareState::default();
        state.sync("paper", None);
        let (texts, _) = render(&mut state, vec![Vec::new()]);
        let (pos, _) = texts
            .iter()
            .find(|(_, t)| t == "Fabric")
            .expect("Fabric card painted");
        let click_at = *pos + egui::vec2(40.0, 30.0);
        let down = vec![
            egui::Event::PointerMoved(click_at),
            egui::Event::PointerButton {
                pos: click_at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let up = vec![egui::Event::PointerButton {
            pos: click_at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let (_, commands) = render(&mut state, vec![Vec::new(), down, up]);
        assert_eq!(
            commands,
            vec![EngineCmd::SetEngine {
                engine: "fabric".to_string()
            }]
        );
        assert_eq!(state.engine, "fabric");
    }

    fn render_frame(
        state: &mut SoftwareState,
        size: egui::Vec2,
    ) -> (Vec<(egui::Rect, String)>, Vec<egui::Rect>) {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut commands = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    software_tab(ui, state, ServerState::Offline, &[], &mut commands);
                });
            },
        );
        let mut texts = Vec::new();
        let mut rects = Vec::new();
        fn walk(
            shape: &egui::Shape,
            texts: &mut Vec<(egui::Rect, String)>,
            rects: &mut Vec<egui::Rect>,
        ) {
            match shape {
                egui::Shape::Text(t) => texts.push((
                    egui::Rect::from_min_size(t.pos, t.galley.size()),
                    t.galley.text().to_string(),
                )),
                egui::Shape::Rect(r) => rects.push(r.rect),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, texts, rects)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts, &mut rects);
        }
        output.drop_without_applying_deltas();
        (texts, rects)
    }

    #[test]
    fn all_engine_cards_share_uniform_size_and_never_overflow() {
        let mut state = SoftwareState::default();
        state.sync("paper", None);
        for width in [760.0f32, 1000.0, 1280.0, 1600.0, 1920.0] {
            let (texts, rects) = render_frame(&mut state, egui::vec2(width, 3200.0));
            let mut cards = Vec::new();
            for info in engines::ENGINES {
                let (name_rect, _) = texts
                    .iter()
                    .find(|(_, t)| t == info.name)
                    .unwrap_or_else(|| panic!("{} card missing at {width}px", info.name));
                let card = rects
                    .iter()
                    .filter(|r| {
                        r.width() >= 140.0
                            && r.height() >= 60.0
                            && r.height() <= 200.0
                            && r.contains(name_rect.center())
                    })
                    .min_by(|a, b| a.area().partial_cmp(&b.area()).unwrap())
                    .copied()
                    .unwrap_or_else(|| panic!("{} card rect missing at {width}px", info.name));
                cards.push((info.name, card));
            }
            let first = cards[0].1;
            for (name, card) in &cards {
                assert!(
                    (card.width() - first.width()).abs() <= 0.5,
                    "{name} width {:.1} differs from {:.1} at {width}px",
                    card.width(),
                    first.width()
                );
                assert!(
                    (card.height() - first.height()).abs() <= 0.5,
                    "{name} height {:.1} differs from {:.1} at {width}px",
                    card.height(),
                    first.height()
                );
                assert!(
                    card.min.x >= 0.0 && card.max.x <= width + 0.5,
                    "{name} card escapes the panel at {width}px: {card:?}"
                );
                for (text_rect, text) in &texts {
                    if card.contains(text_rect.center()) {
                        assert!(
                            text_rect.min.x >= card.min.x + CARD_PAD - 1.5
                                && text_rect.max.x <= card.max.x - CARD_PAD + 1.5
                                && text_rect.min.y >= card.min.y + CARD_PAD - 1.5
                                && text_rect.max.y <= card.max.y - CARD_PAD + 1.5,
                            "{name} text {text:?} overflows its card at {width}px: \
                             text {text_rect:?} card {card:?}"
                        );
                    }
                }
            }
        }
    }
}
