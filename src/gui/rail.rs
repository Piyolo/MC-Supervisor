//! Right-hand players / whitelist / bans rail (Task 9).
//!
//! Like the rest of the GUI, [`show`] is a pure view: it renders from
//! [`DashboardState`] plus the live player list, and returns the engine
//! commands the shell must dispatch. Every moderation action is an ordinary
//! server command (`kick`, `ban`, `op`, `whitelist …`, `pardon`) followed by
//! a `FetchLists` refresh so the rail reflects what the server actually
//! wrote to disk.

use super::dashboard::DashboardState;
use super::worker::EngineCmd;

use egui::{Color32, RichText};

/// Default width of the rail in points (spec §5.5: ~260 px).
pub const RAIL_WIDTH: f32 = 260.0;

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

/// Draw the rail; returns the commands to dispatch, in order. Every
/// moderation action appends a trailing [`EngineCmd::FetchLists`].
///
/// `enabled` is `controls_for(state).moderation` — moderation is a server
/// command, so it is only available while the server is up (spec §5.6). The
/// two lists still render while offline because they are just files.
pub fn show(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    enabled: bool,
    players: &[String],
) -> Vec<EngineCmd> {
    let mut commands: Vec<EngineCmd> = Vec::new();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            players_section(ui, state, enabled, players, &mut commands);
            ui.separator();
            whitelist_section(ui, state, enabled, &mut commands);
            ui.separator();
            bans_section(ui, state, enabled, &mut commands);
        });
    commands
}

fn players_section(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    enabled: bool,
    players: &[String],
    commands: &mut Vec<EngineCmd>,
) {
    ui.heading(format!("Players ({})", players.len()));
    if players.is_empty() {
        ui.label(RichText::new("No players online").weak());
    }
    for name in players {
        let whitelisted = state.lists.whitelist.iter().any(|w| w == name);
        let label = if whitelisted {
            format!("{name} ✦")
        } else {
            name.clone()
        };
        let selected = state.selected_player.as_deref() == Some(name.as_str());
        if ui.selectable_label(selected, label).clicked() {
            state.selected_player = Some(name.clone());
        }
    }

    ui.add_space(4.0);
    let selected = state.selected_player.clone();
    let can_act = enabled && selected.is_some();
    let mut clicked: Option<ModAction> = None;
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(can_act, egui::Button::new("Kick")).clicked() {
            clicked = Some(ModAction::Kick);
        }
        if ui.add_enabled(can_act, egui::Button::new("Ban")).clicked() {
            clicked = Some(ModAction::Ban);
        }
        if ui.add_enabled(can_act, egui::Button::new("Op")).clicked() {
            clicked = Some(ModAction::Op);
        }
        if ui.add_enabled(can_act, egui::Button::new("Deop")).clicked() {
            clicked = Some(ModAction::Deop);
        }
        if ui
            .add_enabled(can_act, egui::Button::new("WL +"))
            .clicked()
        {
            clicked = Some(ModAction::WhitelistAdd);
        }
        if ui
            .add_enabled(can_act, egui::Button::new("WL −"))
            .clicked()
        {
            clicked = Some(ModAction::WhitelistRemove);
        }
    });
    if let (Some(action), Some(name)) = (clicked, selected) {
        commands.push(EngineCmd::Raw(action.command(&name)));
        commands.push(EngineCmd::FetchLists);
    }
}

fn whitelist_section(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    enabled: bool,
    commands: &mut Vec<EngineCmd>,
) {
    ui.horizontal(|ui| {
        ui.heading("Whitelist");
        let (text, color) = match state.lists.on {
            Some(true) => ("ON", Color32::from_rgb(96, 187, 96)),
            Some(false) => ("OFF", Color32::from_gray(140)),
            None => ("—", Color32::from_gray(140)),
        };
        ui.label(RichText::new(text).strong().color(color));
        let toggle_label = if state.lists.on == Some(true) { "Turn off" } else { "Turn on" };
        if ui
            .add_enabled(enabled, egui::Button::new(toggle_label))
            .clicked()
        {
            commands.push(EngineCmd::Raw(whitelist_toggle(state.lists.on).to_string()));
            commands.push(EngineCmd::FetchLists);
        }
    });

    add_entry_row(ui, &mut state.whitelist_input, "Add player", "+", enabled, commands, |name| {
        ModAction::WhitelistAdd.command(name)
    });

    let entries = state.lists.whitelist.clone();
    if entries.is_empty() {
        ui.label(RichText::new("No whitelisted players").weak());
    }
    for name in &entries {
        ui.horizontal(|ui| {
            ui.label(name);
            if ui
                .add_enabled(enabled, egui::Button::new("✕"))
                .on_hover_text("Remove from whitelist")
                .clicked()
            {
                commands.push(EngineCmd::Raw(ModAction::WhitelistRemove.command(name)));
                commands.push(EngineCmd::FetchLists);
            }
        });
    }
}

fn bans_section(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    enabled: bool,
    commands: &mut Vec<EngineCmd>,
) {
    ui.heading(format!("Bans ({})", state.lists.banned.len()));
    add_entry_row(ui, &mut state.ban_input, "Ban player", "Ban", enabled, commands, |name| {
        ModAction::Ban.command(name)
    });

    let entries = state.lists.banned.clone();
    if entries.is_empty() {
        ui.label(RichText::new("No banned players").weak());
    }
    for name in &entries {
        ui.horizontal(|ui| {
            ui.label(name);
            if ui
                .add_enabled(enabled, egui::Button::new("✕"))
                .on_hover_text("Unban")
                .clicked()
            {
                commands.push(EngineCmd::Raw(ModAction::Pardon.command(name)));
                commands.push(EngineCmd::FetchLists);
            }
        });
    }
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
        ui.add(
            egui::TextEdit::singleline(input)
                .hint_text(hint)
                .desired_width(140.0),
        );
        let name = input.trim().to_string();
        if ui
            .add_enabled(enabled && !name.is_empty(), egui::Button::new(button))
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
            commands = show(ui, &mut state, true, &players);
        });
        output.drop_without_applying_deltas();

        assert!(commands.is_empty(), "rendering alone dispatches nothing");
        assert_eq!(state.selected_player.as_deref(), Some("Steve"));
    }
}
