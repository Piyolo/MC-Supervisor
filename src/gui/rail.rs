//! Players / whitelist / bans cards for the Players & Access tab.
//!
//! Like the rest of the GUI, these are pure views: they render from
//! [`DashboardState`] plus the live player list, and return the engine
//! commands the shell must dispatch. Every moderation action is an ordinary
//! server command (`kick`, `ban`, `op`, `whitelist …`, `pardon`) followed by
//! a `FetchLists` refresh so the cards reflect what the server wrote to disk.

use super::dashboard::DashboardState;
use super::icons;
use super::theme;
use super::ui_state::controls_for;
use super::worker::EngineCmd;
use crate::process::ServerState;

use egui::RichText;

/// One moderation action on a named player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModAction {
    Kick,
    Ban,
    Op,
    Deop,
    WhitelistAdd,
    WhitelistRemove,
    Pardon,
}

impl ModAction {
    /// The exact server command line this action dispatches.
    pub fn command(self, name: &str) -> String {
        let verb = match self {
            ModAction::Kick => "kick",
            ModAction::Ban => "ban",
            ModAction::Op => "op",
            ModAction::Deop => "deop",
            ModAction::WhitelistAdd => "whitelist add",
            ModAction::WhitelistRemove => "whitelist remove",
            ModAction::Pardon => "pardon",
        };
        format!("{verb} {name}")
    }
}

/// The whitelist toggle's command: flips whatever state the file reports.
/// Unknown (missing `server.properties`) means "turn it on".
pub fn whitelist_toggle(on: Option<bool>) -> &'static str {
    if on == Some(true) {
        "whitelist off"
    } else {
        "whitelist on"
    }
}

/// Backwards-compatible stacked view (used by the headless render tests).
pub fn show(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    players: &[String],
) -> Vec<EngineCmd> {
    let mut commands: Vec<EngineCmd> = Vec::new();
    let enabled = controls_for(engine_state).moderation;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            players_card(ui, state, engine_state, players, &mut commands);
            ui.add_space(10.0);
            whitelist_card(ui, state, enabled, &mut commands);
            ui.add_space(10.0);
            bans_card(ui, state, enabled, &mut commands);
        });
    commands
}

/// Online players, selection, and the per-player actions. Actions stay
/// hidden until a player is selected (no dead buttons).
pub fn players_card(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    players: &[String],
    commands: &mut Vec<EngineCmd>,
) {
    let enabled = controls_for(engine_state).moderation;
    theme::card_full(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Online Players").size(15.0).strong());
            theme::badge(ui, &players.len().to_string(), theme::GREEN);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Mirror the live engine state, not "offline" whenever the
                // actions happen to be disabled (STARTING/STOPPING are not
                // offline).
                let color = match engine_state {
                    ServerState::Online => theme::GREEN,
                    ServerState::Starting | ServerState::Draining => theme::AMBER,
                    _ => theme::MUTED,
                };
                ui.label(RichText::new(engine_state.as_str()).size(10.5).color(color));
            });
        });
        ui.add_space(6.0);

        if players.is_empty() {
            theme::empty_state(
                ui,
                icons::NavIcon::Shield,
                "No players online",
                "Players appear here as soon as they join the server.",
                96.0,
            );
            ui.add_space(8.0);
        }
        for name in players {
            let whitelisted = state.lists.whitelist.iter().any(|w| w == name);
            let label = if whitelisted {
                format!("{name}   ✦")
            } else {
                name.clone()
            };
            let selected = state.selected_player.as_deref() == Some(name.as_str());
            let response = ui.add_sized(
                [ui.available_width(), 27.0],
                egui::Button::new(RichText::new(label).monospace().size(12.5)).selected(selected),
            );
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            theme::hover_polish(ui, ("rail-player", name.as_str()), &response, 6);
            if response.clicked() {
                state.selected_player = Some(name.clone());
            }
        }

        ui.add_space(10.0);
        let selected = state.selected_player.clone();
        match selected {
            None => {
                ui.label(
                    RichText::new("Select a player to manage their access")
                        .size(11.0)
                        .color(theme::MUTED),
                );
            }
            Some(name) => {
                ui.horizontal(|ui| {
                    theme::caption(ui, "MANAGE");
                    ui.label(
                        RichText::new(&name)
                            .monospace()
                            .strong()
                            .color(theme::ACCENT_SOFT),
                    );
                });
                ui.add_space(4.0);
                let can_act = enabled;
                let mut clicked: Option<ModAction> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if theme::action_button(ui, "mod-kick", "Kick", can_act).clicked() {
                        clicked = Some(ModAction::Kick);
                    }
                    let ban = ui.add_enabled(
                        can_act,
                        egui::Button::new("Ban").fill(theme::RED.gamma_multiply(0.18)),
                    );
                    let ban = if can_act {
                        ban.on_hover_cursor(egui::CursorIcon::PointingHand)
                    } else {
                        ban
                    };
                    theme::hover_polish(ui, "mod-ban", &ban, 6);
                    if ban.clicked() {
                        clicked = Some(ModAction::Ban);
                    }
                    if theme::action_button(ui, "mod-op", "Op", can_act).clicked() {
                        clicked = Some(ModAction::Op);
                    }
                    if theme::action_button(ui, "mod-deop", "Deop", can_act).clicked() {
                        clicked = Some(ModAction::Deop);
                    }
                    if theme::action_button(ui, "mod-wl-add", "Whitelist +", can_act).clicked() {
                        clicked = Some(ModAction::WhitelistAdd);
                    }
                    if theme::action_button(ui, "mod-wl-remove", "Whitelist −", can_act)
                        .clicked()
                    {
                        clicked = Some(ModAction::WhitelistRemove);
                    }
                });
                if let Some(action) = clicked {
                    commands.push(EngineCmd::Raw(action.command(&name)));
                    commands.push(EngineCmd::FetchLists);
                }
            }
        }
    });
}

/// Whitelist state, toggle, add field, and removable entries.
pub fn whitelist_card(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    enabled: bool,
    commands: &mut Vec<EngineCmd>,
) {
    theme::card_full(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Whitelist").size(15.0).strong());
            let (text, color) = match state.lists.on {
                Some(true) => ("ON", theme::GREEN),
                Some(false) => ("OFF", theme::MUTED),
                None => ("—", theme::MUTED),
            };
            theme::badge(ui, text, color);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let toggle_label = if state.lists.on == Some(true) {
                    "Turn off"
                } else {
                    "Turn on"
                };
                if theme::action_button(ui, "whitelist-toggle", toggle_label, enabled).clicked() {
                    commands.push(EngineCmd::Raw(whitelist_toggle(state.lists.on).to_string()));
                    commands.push(EngineCmd::FetchLists);
                }
            });
        });
        ui.add_space(6.0);

        add_entry_row(
            ui,
            &mut state.whitelist_input,
            "Add player…",
            "+",
            enabled,
            commands,
            |name| ModAction::WhitelistAdd.command(name),
        );
        ui.add_space(4.0);

        let entries = state.lists.whitelist.clone();
        if entries.is_empty() {
            theme::empty_state(
                ui,
                icons::NavIcon::Shield,
                "No whitelisted players",
                "Add a player above to allow them to join.",
                96.0,
            );
        }
        for name in &entries {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).monospace().size(12.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let remove = ui
                        .add_enabled(enabled, egui::Button::new("✕"))
                        .on_hover_text("Remove from whitelist");
                    let remove = if enabled {
                        remove.on_hover_cursor(egui::CursorIcon::PointingHand)
                    } else {
                        remove
                    };
                    theme::hover_polish(ui, ("whitelist-remove", name.as_str()), &remove, 6);
                    if remove.clicked() {
                        commands.push(EngineCmd::Raw(ModAction::WhitelistRemove.command(name)));
                        commands.push(EngineCmd::FetchLists);
                    }
                });
            });
        }
    });
}

/// Bans list with an add field and per-entry unban.
pub fn bans_card(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    enabled: bool,
    commands: &mut Vec<EngineCmd>,
) {
    theme::card_full(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Bans").size(15.0).strong());
            theme::badge(ui, &state.lists.banned.len().to_string(), theme::RED);
        });
        ui.add_space(6.0);

        add_entry_row(
            ui,
            &mut state.ban_input,
            "Ban a player…",
            "Ban",
            enabled,
            commands,
            |name| ModAction::Ban.command(name),
        );
        ui.add_space(4.0);

        let entries = state.lists.banned.clone();
        if entries.is_empty() {
            theme::empty_state(
                ui,
                icons::NavIcon::Shield,
                "No banned players",
                "Ban a player above to keep them off the server.",
                96.0,
            );
        }
        for name in &entries {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).monospace().size(12.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let unban = ui
                        .add_enabled(enabled, egui::Button::new("✕"))
                        .on_hover_text("Unban");
                    let unban = if enabled {
                        unban.on_hover_cursor(egui::CursorIcon::PointingHand)
                    } else {
                        unban
                    };
                    theme::hover_polish(ui, ("bans-remove", name.as_str()), &unban, 6);
                    if unban.clicked() {
                        commands.push(EngineCmd::Raw(ModAction::Pardon.command(name)));
                        commands.push(EngineCmd::FetchLists);
                    }
                });
            });
        }
    });
}

/// Shared "type a name + press button" row for whitelist-add and ban-add.
fn add_entry_row(
    ui: &mut egui::Ui,
    input: &mut String,
    hint: &str,
    button: &str,
    enabled: bool,
    commands: &mut Vec<EngineCmd>,
    build: impl Fn(&str) -> String,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let width = (ui.available_width() - 78.0).max(100.0);
        ui.add(
            egui::TextEdit::singleline(input)
                .hint_text(hint)
                .desired_width(width),
        );
        let name = input.trim().to_string();
        if theme::action_button(
            ui,
            ("rail-add-entry", hint),
            button,
            enabled && !name.is_empty(),
        )
        .clicked()
        {
            commands.push(EngineCmd::Raw(build(&name)));
            commands.push(EngineCmd::FetchLists);
            input.clear();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moderation_actions_build_the_exact_server_commands() {
        assert_eq!(ModAction::Kick.command("Steve"), "kick Steve");
        assert_eq!(ModAction::Ban.command("badkid123"), "ban badkid123");
        assert_eq!(ModAction::Op.command("Alex"), "op Alex");
        assert_eq!(ModAction::Deop.command("Alex"), "deop Alex");
        assert_eq!(
            ModAction::WhitelistAdd.command("Steve"),
            "whitelist add Steve"
        );
        assert_eq!(
            ModAction::WhitelistRemove.command("Steve"),
            "whitelist remove Steve"
        );
        assert_eq!(ModAction::Pardon.command("badkid123"), "pardon badkid123");
    }

    #[test]
    fn whitelist_toggle_flips_the_reported_state() {
        assert_eq!(whitelist_toggle(Some(true)), "whitelist off");
        assert_eq!(whitelist_toggle(Some(false)), "whitelist on");
        assert_eq!(whitelist_toggle(None), "whitelist on");
    }

    #[test]
    fn rail_renders_headless_without_dispatching_anything() {
        let ctx = egui::Context::default();
        let mut state = DashboardState::default();
        state.lists.on = Some(true);
        state.lists.whitelist = vec!["Steve".to_string()];
        state.lists.banned = vec!["badkid123".to_string()];
        state.selected_player = Some("Steve".to_string());
        let players = vec!["Steve".to_string(), "Alex".to_string()];

        let mut commands = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            commands = show(ui, &mut state, ServerState::Online, &players);
        });
        output.drop_without_applying_deltas();

        assert!(commands.is_empty(), "rendering alone dispatches nothing");
        assert_eq!(state.selected_player.as_deref(), Some("Steve"));
    }
}
