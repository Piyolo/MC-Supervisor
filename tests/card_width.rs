//! Every dashboard card must stretch to the window width and stop at both
//! edges — never midway across a wide window (the Global Java Runtimes
//! pane treatment: one uniform stack of full-pane cards). Rendered headless
//! at the two window widths the rule was called out for (~883 and ~1720).
//!
//! The Settings tab is `App::ui_settings` (shell-owned) and renders through
//! the same `theme::card_full` path the sweep below exercises.

use std::path::Path;

use mc_supervisor::gui::worker::EngineCmd;
use mc_supervisor::gui::{dashboard, theme};
use mc_supervisor::process::{ServerState, Telemetry};

const CARD: (u8, u8, u8) = (25, 29, 36);

fn collect_cards(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
    match shape {
        egui::Shape::Rect(rs) => {
            // Sub-section pills/controls share the card fill but are not cards.
            if (rs.fill.r(), rs.fill.g(), rs.fill.b()) == CARD
                && rs.rect.width() > 100.0
                && rs.rect.height() > 50.0
            {
                out.push(rs.rect);
            }
        }
        egui::Shape::Vec(v) => {
            for s in v {
                collect_cards(s, out);
            }
        }
        _ => {}
    }
}

/// Paint one tab at `pane_w` × `pane_h` and return every card rect it drew.
fn cards_at(pane_w: f32, pane_h: f32, add: impl FnOnce(&mut egui::Ui)) -> Vec<egui::Rect> {
    let ctx = egui::Context::default();
    theme::apply(&ctx);
    let mut add = Some(add);
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(pane_w, pane_h),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                if let Some(add) = add.take() {
                    add(ui);
                }
            });
        },
    );
    let mut out = Vec::new();
    for cs in &output.shapes {
        collect_cards(&cs.shape, &mut out);
    }
    output.drop_without_applying_deltas();
    out
}

fn cards(pane_w: f32, add: impl FnOnce(&mut egui::Ui)) -> Vec<egui::Rect> {
    cards_at(pane_w, 900.0, add)
}

/// "Stretches to the window's size and not stop midway": every card spans
/// at least 95% of the window and starts at its left edge.
fn assert_stretches(tab: &str, pane_w: f32, rects: &[egui::Rect], want_cards: Option<usize>) {
    if let Some(n) = want_cards {
        assert_eq!(rects.len(), n, "{tab}: expected {n} cards, got {:?}", rects);
    }
    for r in rects {
        assert!(
            r.width() >= pane_w * 0.95,
            "{tab} @ {pane_w:.0}px: card stops midway (x {:.1}..{:.1}, w {:.1})",
            r.min.x,
            r.max.x,
            r.width()
        );
        assert!(
            r.min.x <= 16.0,
            "{tab} @ {pane_w:.0}px: card starts away from the left edge (x {:.1})",
            r.min.x
        );
    }
}

#[test]
fn every_dashboard_card_stretches_to_the_window() {
    let mut state = dashboard::DashboardState {
        server_name: "Test Server".into(),
        server_dir: "C:/server".into(),
        ..dashboard::DashboardState::default()
    };
    let tel = Telemetry::default();
    let players: Vec<String> = Vec::new();
    let mut cmds: Vec<EngineCmd> = Vec::new();
    let mut action: Option<dashboard::Action> = None;

    for pane_w in [883.0, 1720.0] {
        let rects = cards(pane_w, |ui| {
            dashboard::overview_tab(
                ui,
                &mut state,
                None,
                ServerState::Offline,
                &tel,
                &mut action,
                false,
            );
        });
        // Hero + the two stacked info cards.
        assert_stretches("Overview", pane_w, &rects, Some(3));

        let rects = cards(pane_w, |ui| {
            dashboard::players_tab(ui, &mut state, ServerState::Offline, &players, &mut cmds);
        });
        // Two-column Players layout: wide Players card on the left, Whitelist
        // and Bans stacked in the narrower right column.
        assert_eq!(rects.len(), 3, "Players @ {pane_w:.0}px: {rects:?}");
        let left = *rects
            .iter()
            .min_by(|a, b| a.min.x.total_cmp(&b.min.x))
            .unwrap();
        let mut right: Vec<egui::Rect> = rects
            .into_iter()
            .filter(|r| r.min.x > left.min.x + 20.0)
            .collect();
        right.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
        assert_eq!(right.len(), 2, "right column must stack two cards");
        assert!(
            left.min.x <= 16.0,
            "Players @ {pane_w:.0}px: left card starts away from the left edge"
        );
        assert!(
            left.width() >= pane_w * 0.50 && left.width() <= pane_w * 0.65,
            "Players @ {pane_w:.0}px: left column should be ~55-60% (w {:.1})",
            left.width()
        );
        assert!(
            right[0].width() >= pane_w * 0.33 && right[0].width() <= pane_w * 0.45,
            "Players @ {pane_w:.0}px: right column should be ~40-45% (w {:.1})",
            right[0].width()
        );
        assert!((right[0].min.x - right[1].min.x).abs() < 1.0);
        assert!((right[0].width() - right[1].width()).abs() < 1.0);
        assert!(
            right[0].max.y < right[1].min.y,
            "right cards must stack vertically without overlap"
        );
        assert!(
            right[0].min.x >= left.max.x,
            "columns must not overlap"
        );

        // Content is one tabbed explorer card with a full-pane list panel.
        let rects = cards_at(pane_w, 2400.0, |ui| {
            dashboard::content_tab(
                ui,
                &mut state.content,
                ServerState::Offline,
                Path::new("C:/server"),
                "paper",
                &mut cmds,
            );
        });
        assert_stretches("Content", pane_w, &rects, Some(1));

        let rects = cards(pane_w, |ui| {
            dashboard::worlds_tab(ui, &mut state.worlds, ServerState::Offline, &mut cmds);
        });
        assert_stretches("Worlds", pane_w, &rects, Some(1));

        let rects = cards(pane_w, |ui| {
            dashboard::backups_tab(ui, &mut state.backups, ServerState::Offline, &mut cmds);
        });
        assert_stretches("Backups", pane_w, &rects, Some(1));

        let rects = cards(pane_w, |ui| {
            dashboard::files_tab(ui, &mut state.files, ServerState::Offline, &mut cmds);
        });
        assert_stretches("Files", pane_w, &rects, Some(1));

        let rects = cards(pane_w, |ui| {
            dashboard::versions_tab(ui, &mut state.versions, ServerState::Offline, &mut cmds);
        });
        // Versions was flattened onto the main shell surface — no nested card.
        assert_stretches("Versions", pane_w, &rects, Some(0));

        // Console has no cards (terminal well + command box) — nothing may
        // stop midway there either, which the empty sweep asserts trivially.
        let rects = cards(pane_w, |ui| {
            dashboard::console_tab(ui, &mut state, ServerState::Offline, &mut action, false);
        });
        assert_stretches("Console", pane_w, &rects, None);
    }
}
