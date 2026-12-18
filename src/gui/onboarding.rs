//! Onboarding wizard: point the supervisor at a server folder, validate it,
//! and continue once every blocking check passes.
//!
//! The view is a pure function of [`Onboarding`] state plus rfd's folder
//! picker: it renders, returns the occasional [`Action`], and lets
//! [`super::app`] own the engine/config side effects.

use crate::validation::{Report, Verdict};

use egui::{Color32, RichText};

/// Row/header palette — soft enough for any egui theme, saturated enough to
/// read as "all-green" / "red rows" at a glance.
const GREEN: Color32 = Color32::from_rgb(96, 187, 96);
const AMBER: Color32 = Color32::from_rgb(232, 178, 60);
const RED: Color32 = Color32::from_rgb(230, 84, 84);

/// Side effects the shell performs when the wizard asks for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Send `EngineCmd::Validate` for the path currently in the box.
    Validate,
    /// Persist settings and move on to the dashboard.
    Continue,
}

/// Mutable state of the onboarding screen.
#[derive(Default)]
pub struct Onboarding {
    pub path: String,
    pub busy: bool,
    pub report: Option<Report>,
    /// The user's jar override; `None` means "use the report's auto-pick".
    pub picked_jar: Option<String>,
}

/// Draw the wizard; returns the action the shell must perform, if any.
pub fn show(ui: &mut egui::Ui, state: &mut Onboarding) -> Option<Action> {
    let mut action = None;

    ui.heading("Set up your server");
    ui.label(
        RichText::new("Pick the folder that holds your Minecraft server jar, then run the checks.")
            .weak(),
    );

    ui.horizontal(|ui| {
        ui.label("Server folder:");
        let response = ui.add(
            egui::TextEdit::singleline(&mut state.path)
                .hint_text("C:/servers/my-server")
                .desired_width(460.0),
        );
        if response.changed() {
            // The box no longer matches what was validated — stale results
            // must not keep Continue enabled.
            state.report = None;
            state.picked_jar = None;
        }
        let browse = ui.button("Browse…");
        super::theme::hover_polish(ui, "onboarding-browse", &browse, 6);
        if browse.clicked() {
            // Synchronous native picker: acceptable here, it only ever runs
            // from a click handler (never per-frame).
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                state.path = folder.to_string_lossy().into_owned();
                state.report = None;
                state.picked_jar = None;
            }
        }
        let validate = ui.add_enabled(!state.busy, egui::Button::new("Validate"));
        super::theme::hover_polish(ui, "onboarding-validate", &validate, 6);
        if validate.clicked() {
            state.busy = true;
            state.report = None;
            state.picked_jar = None;
            action = Some(Action::Validate);
        }
    });

    if state.busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Validating…");
        });
        // Keep the spinner turning for the whole validation.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }

    if let Some(report) = &state.report {
        ui.separator();

        let header_color = if report.failure_count() == 0 {
            GREEN
        } else {
            RED
        };
        ui.heading(RichText::new(header_text(report)).color(header_color));

        egui::ScrollArea::vertical()
            .max_height(340.0)
            .show(ui, |ui| {
                for check in &report.checks {
                    ui.horizontal_wrapped(|ui| {
                        let color = verdict_color(check.verdict);
                        let icon = RichText::new(verdict_icon(check.verdict));
                        let label = RichText::new(check.label);
                        ui.label(match color {
                            Some(c) => icon.color(c),
                            None => icon.weak(),
                        });
                        ui.label(match color {
                            Some(c) => label.color(c),
                            None => label.weak(),
                        });
                        if !check.detail.is_empty() {
                            let detail = RichText::new(format!("— {}", check.detail));
                            ui.label(match color {
                                Some(c) => detail.color(c),
                                None => detail.weak(),
                            });
                        }
                    });
                }
            });

        if report.jar_candidates.len() > 1 {
            // The auto-pick preselects; the user may override it, and the
            // override is what Continue persists.
            if state.picked_jar.is_none() {
                state.picked_jar = report.jar.clone();
            }
            ui.horizontal(|ui| {
                ui.label("Server jar:");
                let selected_text = state.picked_jar.clone().unwrap_or_default();
                let options = report
                    .jar_candidates
                    .iter()
                    .map(|c| (Some(c.clone()), c.clone()));
                if let Some(picked) = super::theme::dropdown(
                    ui,
                    "onboarding-jar",
                    0.0,
                    &selected_text,
                    &state.picked_jar,
                    options,
                ) {
                    state.picked_jar = picked;
                }
            });
        }

        let cont = ui.add_enabled(
            continue_enabled(Some(report)),
            egui::Button::new("Continue"),
        );
        super::theme::hover_polish(ui, "onboarding-continue", &cont, 6);
        if cont.clicked() {
            action = Some(Action::Continue);
        }
    }

    action
}

/// Continue is offered only when a report exists and nothing in it blocks
/// launch — the single source of truth behind the button's enable state.
pub fn continue_enabled(report: Option<&Report>) -> bool {
    report.is_some_and(|r| !r.has_blocking_failures())
}

/// The jar Continue will persist: the user's override, else the report's
/// auto-pick.
pub fn selected_jar(state: &Onboarding) -> Option<&str> {
    state
        .picked_jar
        .as_deref()
        .or_else(|| state.report.as_ref()?.jar.as_deref())
}

/// Summary line above the results.
pub fn header_text(report: &Report) -> String {
    match report.failure_count() {
        0 => "Ready to launch".to_string(),
        1 => "Fix 1 issue".to_string(),
        n => format!("Fix {n} issues"),
    }
}

fn verdict_icon(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Pass => "✅",
        Verdict::Warn => "⚠",
        Verdict::Fail => "❌",
        Verdict::Skipped => "-",
    }
}

fn verdict_color(verdict: Verdict) -> Option<Color32> {
    match verdict {
        Verdict::Pass => Some(GREEN),
        Verdict::Warn => Some(AMBER),
        Verdict::Fail => Some(RED),
        Verdict::Skipped => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validation::{Check, CheckId};

    fn check(verdict: Verdict) -> Check {
        Check {
            id: CheckId::JarFound,
            label: "Server jar found",
            verdict,
            detail: String::new(),
        }
    }

    fn report_with(checks: Vec<Check>) -> Report {
        Report {
            server_dir: std::path::PathBuf::from("C:/servers/test"),
            checks,
            jar: None,
            jar_candidates: Vec::new(),
            java_version: Some(21),
            port: 25565,
            xmx_mb: Some(3072),
        }
    }

    // -- Continue rule (brief Step 2 / ruling 5) ---------------------------

    #[test]
    fn continue_needs_a_report_and_no_blocking_failure() {
        assert!(!continue_enabled(None), "no report → disabled");

        let blocking = report_with(vec![check(Verdict::Fail)]);
        assert!(
            !continue_enabled(Some(&blocking)),
            "blocking failure → disabled"
        );

        let warning_only = report_with(vec![check(Verdict::Pass), check(Verdict::Warn)]);
        assert!(
            continue_enabled(Some(&warning_only)),
            "warn-only report → enabled"
        );
    }

    // -- Jar selection (ruling 5) ------------------------------------------

    #[test]
    fn selected_jar_prefers_the_override_then_the_report_pick() {
        let mut state = Onboarding::default();
        assert_eq!(selected_jar(&state), None, "nothing validated yet");

        state.report = Some(report_with(vec![check(Verdict::Pass)]));
        state.report.as_mut().unwrap().jar = Some("server.jar".into());
        state.report.as_mut().unwrap().jar_candidates =
            vec!["paper.jar".into(), "server.jar".into()];
        assert_eq!(
            selected_jar(&state),
            Some("server.jar"),
            "falls back to the report's auto-pick"
        );

        state.picked_jar = Some("paper.jar".into());
        assert_eq!(
            selected_jar(&state),
            Some("paper.jar"),
            "the user's override wins"
        );
    }

    // -- Header (brief Step 2) ---------------------------------------------

    #[test]
    fn header_says_ready_or_counts_failures() {
        let clean = report_with(vec![check(Verdict::Pass), check(Verdict::Warn)]);
        assert_eq!(header_text(&clean), "Ready to launch");

        let one = report_with(vec![check(Verdict::Fail)]);
        assert_eq!(header_text(&one), "Fix 1 issue");

        let two = report_with(vec![check(Verdict::Fail), check(Verdict::Fail)]);
        assert_eq!(header_text(&two), "Fix 2 issues");
    }

    // -- Icons (brief Step 2) ----------------------------------------------

    #[test]
    fn verdict_icons_match_the_brief() {
        assert_eq!(verdict_icon(Verdict::Pass), "✅");
        assert_eq!(verdict_icon(Verdict::Warn), "⚠");
        assert_eq!(verdict_icon(Verdict::Fail), "❌");
        assert_eq!(verdict_icon(Verdict::Skipped), "-");
    }
}
