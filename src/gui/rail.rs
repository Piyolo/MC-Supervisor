//! Players / whitelist / bans management for the Players & Access tab.
//!
//! Two columns: every known player on the left (head, name, ONLINE/OFFLINE),
//! stacked Whitelist and Bans cards on the right. Player rows are draggable
//! onto either card and expose a right-click moderation menu; whitelist and
//! ban entries expose removal menus. File updates are offline-safe through
//! [`EngineCmd::Moderate`], with live server commands appended by the worker
//! when the server is running.

use super::dashboard::DashboardState;
use super::theme;
use super::worker::EngineCmd;
use crate::players::{self, PlayerEntry};
use crate::process::ServerState;

use egui::{Color32, CursorIcon, FontId, RichText, Sense};

use std::collections::{BTreeMap, HashSet};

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

/// Drag payload carried by a player row.
#[derive(Debug, Clone)]
struct DragPlayer {
    name: String,
    uuid: Option<String>,
}

#[derive(Debug, Clone)]
struct RowPlayer {
    name: String,
    uuid: Option<String>,
    online: bool,
}

const COLUMN_GAP: f32 = 12.0;
const STACK_GAP: f32 = 12.0;

/// Backwards-compatible entry point for headless render tests.
pub fn show(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    players: &[String],
) -> Vec<EngineCmd> {
    let mut commands = Vec::new();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            view(ui, state, engine_state, players, &mut commands);
        });
    commands
}

/// Two-column Players view: players list on the left (~57%), Whitelist and
/// Bans stacked on the right. The right column renders first so the left
/// card can stretch to the exact stacked height instead of leaving dead
/// space beneath it.
pub fn view(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    live: &[String],
    commands: &mut Vec<EngineCmd>,
) {
    let avail = ui.available_width();
    let usable = (avail - COLUMN_GAP).max(0.0);
    let left_w = (usable * 0.57).max(140.0);
    let right_w = (usable - left_w).max(120.0);
    let top_left = ui.cursor().min;
    let max_h = ui.available_height().max(1.0);

    let mut right_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                egui::pos2(top_left.x + left_w + COLUMN_GAP, top_left.y),
                egui::vec2(right_w, max_h),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    right_ui.set_width(right_w);
    whitelist_card(&mut right_ui, state, commands);
    let item_gap = right_ui.spacing().item_spacing.y;
    right_ui.add_space((STACK_GAP - item_gap).max(0.0));
    bans_card(&mut right_ui, state, commands);
    let right_h = right_ui.min_rect().height();

    let mut left_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                top_left,
                egui::vec2(left_w, right_h.max(1.0)),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    left_ui.set_width(left_w);
    players_card(&mut left_ui, state, engine_state, live, commands, right_h);

    ui.advance_cursor_after_rect(right_ui.min_rect().union(left_ui.min_rect()));

    drag_ghost(ui.ctx(), state);
}

fn merged_players(state: &DashboardState, live: &[String]) -> Vec<RowPlayer> {
    let live_keys: HashSet<String> = live.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut map: BTreeMap<String, RowPlayer> = BTreeMap::new();
    for p in &state.known_players {
        let key = p.name.to_ascii_lowercase();
        map.insert(
            key.clone(),
            RowPlayer {
                name: p.name.clone(),
                uuid: p.uuid.clone(),
                online: live_keys.contains(&key),
            },
        );
    }
    for name in live {
        let key = name.to_ascii_lowercase();
        map.entry(key)
            .and_modify(|row| row.online = true)
            .or_insert_with(|| RowPlayer {
                name: name.clone(),
                uuid: None,
                online: true,
            });
    }
    map.into_values().collect()
}

fn known_uuid(state: &DashboardState, name: &str) -> Option<String> {
    state
        .known_players
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
        .and_then(|p| p.uuid.clone())
}

fn add_unique_ci(list: &mut Vec<String>, name: &str) {
    if !list.iter().any(|n| n.eq_ignore_ascii_case(name)) {
        list.push(name.to_string());
    }
}

fn remove_ci(list: &mut Vec<String>, name: &str) {
    list.retain(|n| !n.eq_ignore_ascii_case(name));
}

/// Apply a moderation action: optimistic local state update plus the worker
/// command that writes the files (and sends the live command when running).
fn apply_moderation(
    state: &mut DashboardState,
    action: ModAction,
    name: &str,
    uuid: Option<&str>,
    commands: &mut Vec<EngineCmd>,
) {
    let name = name.trim().to_string();
    if name.is_empty() {
        return;
    }
    match action {
        ModAction::WhitelistAdd => add_unique_ci(&mut state.lists.whitelist, &name),
        ModAction::WhitelistRemove => remove_ci(&mut state.lists.whitelist, &name),
        ModAction::Ban => add_unique_ci(&mut state.lists.banned, &name),
        ModAction::Pardon => remove_ci(&mut state.lists.banned, &name),
        ModAction::Kick | ModAction::Op | ModAction::Deop => {}
    }
    if matches!(action, ModAction::WhitelistAdd | ModAction::Ban)
        && !state
            .known_players
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&name))
    {
        state.known_players.push(PlayerEntry {
            name: name.clone(),
            uuid: uuid.map(str::to_string),
        });
        state
            .known_players
            .sort_by_key(|p| p.name.to_ascii_lowercase());
    }
    commands.push(EngineCmd::Moderate {
        action,
        name,
        uuid: uuid.map(str::to_string),
    });
    commands.push(EngineCmd::FetchLists);
}

fn ensure_skin(
    state: &mut DashboardState,
    name: &str,
    uuid: Option<&str>,
    commands: &mut Vec<EngineCmd>,
) {
    let key = players::skin_key(name, uuid);
    if state.skins.contains_key(&key)
        || state.skins_requested.contains(&key)
        || state.skins_failed.contains(&key)
    {
        return;
    }
    state.skins_requested.insert(key.clone());
    commands.push(EngineCmd::FetchSkin {
        key,
        lookup: players::skin_lookup(name, uuid),
    });
}

fn skin_texture(ctx: &egui::Context, key: &str, rgba: &[u8]) -> egui::TextureHandle {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in rgba {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    let id = egui::Id::unique(("mc-player-head", key));
    if let Some((stored_hash, texture)) =
        ctx.data(|data| data.get_temp::<(u64, egui::TextureHandle)>(id))
    {
        if stored_hash == hash {
            return texture;
        }
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], rgba);
    let texture = ctx.load_texture(
        format!("player-head-{key}"),
        image,
        egui::TextureOptions::NEAREST,
    );
    ctx.data_mut(|data| data.insert_temp(id, (hash, texture.clone())));
    texture
}

fn default_texture(ctx: &egui::Context, name: &str) -> egui::TextureHandle {
    let id = egui::Id::unique(("mc-player-default-head", name));
    if let Some(texture) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(id)) {
        return texture;
    }
    let rgba = players::default_head_rgba(name);
    let texture = skin_texture(
        ctx,
        &format!("default-{}", name.to_ascii_lowercase()),
        &rgba,
    );
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

fn head_texture(
    ctx: &egui::Context,
    state: &DashboardState,
    name: &str,
    uuid: Option<&str>,
) -> egui::TextureHandle {
    let key = players::skin_key(name, uuid);
    if let Some(rgba) = state.skins.get(&key) {
        if rgba.len() == 64 * 64 * 4 {
            return skin_texture(ctx, &key, rgba);
        }
    }
    default_texture(ctx, name)
}

fn paint_head(ui: &egui::Ui, rect: egui::Rect, texture: &egui::TextureHandle) {
    ui.painter().image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn paint_status_badge(
    ui: &egui::Ui,
    right_center: egui::Pos2,
    text: &str,
    color: Color32,
) -> f32 {
    let font = FontId::proportional(9.5);
    let text_w = super::sidebar::text_width(ui, text, font.clone());
    let w = text_w + 12.0;
    let h = 16.0;
    let rect = egui::Rect::from_min_max(
        egui::pos2(right_center.x - w, right_center.y - h / 2.0),
        egui::pos2(right_center.x, right_center.y + h / 2.0),
    );
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, color.gamma_multiply(0.16));
    painter.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0, color.gamma_multiply(0.45)),
        egui::StrokeKind::Inside,
    );
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, font, color);
    w
}

/// Shared subtle rounded notice used by all three empty states so the
/// Players, Whitelist and Bans cards stay visually consistent.
fn empty_note(ui: &mut egui::Ui, message: &str) {
    egui::Frame::new()
        .fill(theme::SURFACE.gamma_multiply(0.35))
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(RichText::new(message).size(11.5).color(theme::MUTED)).wrap(),
            );
        });
}

fn players_card(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    engine_state: ServerState,
    live: &[String],
    commands: &mut Vec<EngineCmd>,
    min_outer_height: f32,
) {
    let rows = merged_players(state, live);
    let online_count = rows.iter().filter(|r| r.online).count();
    let (server_text, server_color) = if engine_state == ServerState::Online {
        ("ONLINE", theme::GREEN)
    } else {
        ("OFFLINE", theme::MUTED)
    };

    theme::card_full(ui, |ui| {
        ui.set_min_height((min_outer_height - theme::CARD_CHROME_Y).max(0.0));
        ui.horizontal(|ui| {
            ui.label(RichText::new("Active & Recent Players").size(15.0).strong());
            let badge_color = if online_count > 0 {
                theme::GREEN
            } else {
                theme::MUTED
            };
            theme::badge(ui, &format!("{online_count} online"), badge_color);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(server_text)
                        .size(10.5)
                        .strong()
                        .color(server_color),
                );
            });
        });
        ui.add_space(8.0);

        if rows.is_empty() {
            empty_note(
                ui,
                "No players yet — players appear here automatically when they join the server.",
            );
            return;
        }

        for row in &rows {
            ensure_skin(state, &row.name, row.uuid.as_deref(), commands);
            let texture = head_texture(ui.ctx(), state, &row.name, row.uuid.as_deref());
            let whitelisted = state
                .lists
                .whitelist
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&row.name));
            let banned = state
                .lists
                .banned
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&row.name));
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), 34.0),
                Sense::click_and_drag(),
            );
            let response = response.on_hover_cursor(CursorIcon::Grab);
            if response.hovered() || response.dragged() {
                let fill = if response.dragged() {
                    theme::ACCENT.gamma_multiply(0.10)
                } else {
                    theme::SURFACE.gamma_multiply(0.55)
                };
                ui.painter().rect_filled(rect, 6.0, fill);
            }
            let head_rect = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.center().y - 11.0),
                egui::vec2(22.0, 22.0),
            );
            paint_head(ui, head_rect, &texture);

            let status_text = if row.online { "ONLINE" } else { "OFFLINE" };
            let status_color = if row.online {
                theme::GREEN
            } else {
                theme::MUTED
            };
            let badge_w = paint_status_badge(
                ui,
                egui::pos2(rect.right() - 4.0, rect.center().y),
                status_text,
                status_color,
            );
            let name_x = head_rect.right() + 8.0;
            let max_name_w = (rect.right() - 4.0 - badge_w - 8.0 - name_x).max(20.0);
            let galley = super::sidebar::truncated_galley(
                ui,
                &row.name,
                FontId::proportional(12.5),
                theme::TEXT,
                max_name_w,
            );
            ui.painter().galley(
                egui::pos2(name_x, rect.center().y - galley.size().y / 2.0),
                galley,
                theme::TEXT,
            );

            response.dnd_set_drag_payload(DragPlayer {
                name: row.name.clone(),
                uuid: row.uuid.clone(),
            });

            let name = row.name.clone();
            let uuid = row.uuid.clone();
            let online = row.online;
            response.context_menu(|ui| {
                let wl_label = if whitelisted {
                    "Remove from Whitelist"
                } else {
                    "Add to Whitelist"
                };
                if ui.button(RichText::new(wl_label).size(12.5)).clicked() {
                    let action = if whitelisted {
                        ModAction::WhitelistRemove
                    } else {
                        ModAction::WhitelistAdd
                    };
                    apply_moderation(state, action, &name, uuid.as_deref(), commands);
                    ui.close();
                }
                let ban_label = if banned { "Unban Player" } else { "Ban Player" };
                if ui.button(RichText::new(ban_label).size(12.5)).clicked() {
                    let action = if banned {
                        ModAction::Pardon
                    } else {
                        ModAction::Ban
                    };
                    apply_moderation(state, action, &name, uuid.as_deref(), commands);
                    ui.close();
                }
                if ui
                    .button(RichText::new("Copy Username").size(12.5))
                    .clicked()
                {
                    ui.ctx().copy_text(name.clone());
                    ui.close();
                }
                if online {
                    ui.separator();
                    if ui.button(RichText::new("Kick").size(12.5)).clicked() {
                        apply_moderation(state, ModAction::Kick, &name, uuid.as_deref(), commands);
                        ui.close();
                    }
                    if ui.button(RichText::new("Op").size(12.5)).clicked() {
                        apply_moderation(state, ModAction::Op, &name, uuid.as_deref(), commands);
                        ui.close();
                    }
                    if ui.button(RichText::new("Deop").size(12.5)).clicked() {
                        apply_moderation(state, ModAction::Deop, &name, uuid.as_deref(), commands);
                        ui.close();
                    }
                }
            });
        }
    });
}

fn whitelist_card(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    commands: &mut Vec<EngineCmd>,
) {
    let entries = state.lists.whitelist.clone();
    let card = theme::card_full(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Whitelist").size(15.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let on = state.lists.on == Some(true);
                let response = whitelist_switch(ui, on);
                let tooltip = if on {
                    "Whitelist is on — click to turn it off"
                } else {
                    "Whitelist is off — click to turn it on"
                };
                if response.on_hover_text(tooltip).clicked() {
                    let on = !on;
                    state.lists.on = Some(on);
                    commands.push(EngineCmd::SetWhitelistEnabled { on });
                    commands.push(EngineCmd::FetchLists);
                }
            });
        });
        ui.add_space(6.0);

        if let Some(name) = name_input_row(
            ui,
            &mut state.whitelist_input,
            "Add player...",
            "+",
            "whitelist-add-entry",
        ) {
            let uuid = known_uuid(state, &name);
            apply_moderation(
                state,
                ModAction::WhitelistAdd,
                &name,
                uuid.as_deref(),
                commands,
            );
        }
        ui.add_space(4.0);

        if entries.is_empty() {
            empty_note(
                ui,
                "No whitelisted players yet — drop a player here or add above.",
            );
            return;
        }
        for name in &entries {
            let uuid = known_uuid(state, name);
            ensure_skin(state, name, uuid.as_deref(), commands);
            let texture = head_texture(ui.ctx(), state, name, uuid.as_deref());
            let response = paint_entry_row(ui, &texture, name);
            let entry_name = name.clone();
            response.context_menu(|ui| {
                if ui
                    .button(RichText::new("Remove from Whitelist").size(12.5))
                    .clicked()
                {
                    apply_moderation(
                        state,
                        ModAction::WhitelistRemove,
                        &entry_name,
                        uuid.as_deref(),
                        commands,
                    );
                    ui.close();
                }
                if ui
                    .button(RichText::new("Copy Username").size(12.5))
                    .clicked()
                {
                    ui.ctx().copy_text(entry_name.clone());
                    ui.close();
                }
            });
        }
    });

    finish_drop_target(ui, &card.response, state, ModAction::WhitelistAdd, commands);
}

/// Caption-less pill toggle for the Whitelist header: green when ON, dark
/// gray when OFF, with an animated track and sliding knob.
fn whitelist_switch(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let t = theme::anim_bool(ui, "whitelist-switch-color", on, theme::ANIM_SLIDE);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(40.0, 22.0), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter_at(rect);
    let off_track = Color32::from_rgb(52, 58, 70);
    painter.rect_filled(rect, 11.0, off_track.lerp_to_gamma(theme::GREEN, t));
    painter.rect_stroke(
        rect,
        11.0,
        egui::Stroke::new(1.0, theme::BORDER.lerp_to_gamma(theme::GREEN, t)),
        egui::StrokeKind::Inside,
    );
    let knob_x = theme::anim_f32(
        ui,
        "whitelist-switch-knob",
        if on {
            rect.right() - 11.0
        } else {
            rect.left() + 11.0
        },
        theme::ANIM_SLIDE,
    );
    painter.circle_filled(
        egui::pos2(knob_x, rect.center().y),
        8.0,
        Color32::from_rgb(244, 247, 251),
    );
    response
}

fn bans_card(
    ui: &mut egui::Ui,
    state: &mut DashboardState,
    commands: &mut Vec<EngineCmd>,
) {
    let entries = state.lists.banned.clone();
    let card = theme::card_full(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Bans").size(15.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let count = entries.len();
                let color = if count == 0 { theme::MUTED } else { theme::RED };
                ui.label(
                    RichText::new(count.to_string())
                        .size(12.5)
                        .strong()
                        .color(color),
                );
            });
        });
        ui.add_space(6.0);

        if let Some(name) = name_input_row(
            ui,
            &mut state.ban_input,
            "Ban a player...",
            "Ban",
            "bans-add-entry",
        ) {
            let uuid = known_uuid(state, &name);
            apply_moderation(state, ModAction::Ban, &name, uuid.as_deref(), commands);
        }
        ui.add_space(4.0);

        if entries.is_empty() {
            empty_note(
                ui,
                "No banned players yet — drop a player here or ban above.",
            );
            return;
        }
        for name in &entries {
            let uuid = known_uuid(state, name);
            ensure_skin(state, name, uuid.as_deref(), commands);
            let texture = head_texture(ui.ctx(), state, name, uuid.as_deref());
            let response = paint_entry_row(ui, &texture, name);
            let entry_name = name.clone();
            response.context_menu(|ui| {
                if ui
                    .button(RichText::new("Unban Player").size(12.5))
                    .clicked()
                {
                    apply_moderation(
                        state,
                        ModAction::Pardon,
                        &entry_name,
                        uuid.as_deref(),
                        commands,
                    );
                    ui.close();
                }
                if ui
                    .button(RichText::new("Copy Username").size(12.5))
                    .clicked()
                {
                    ui.ctx().copy_text(entry_name.clone());
                    ui.close();
                }
            });
        }
    });

    finish_drop_target(ui, &card.response, state, ModAction::Ban, commands);
}

fn finish_drop_target(
    ui: &mut egui::Ui,
    card: &egui::Response,
    state: &mut DashboardState,
    action: ModAction,
    commands: &mut Vec<EngineCmd>,
) {
    let ctx = ui.ctx().clone();
    if !egui::DragAndDrop::has_payload_of_type::<DragPlayer>(&ctx) {
        return;
    }
    if !card.container_contains_pointer() {
        return;
    }
    theme::dashed_border(
        ui.painter(),
        card.rect.shrink(0.5),
        10.0,
        theme::ACCENT,
        6.0,
        4.0,
    );
    if ctx.input(|i| i.pointer.any_released()) {
        if let Some(drag) = egui::DragAndDrop::take_payload::<DragPlayer>(&ctx) {
            apply_moderation(state, action, &drag.name, drag.uuid.as_deref(), commands);
        }
    }
}

fn paint_entry_row(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    name: &str,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, theme::SURFACE.gamma_multiply(0.55));
    }
    let head_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 4.0, rect.center().y - 10.0),
        egui::vec2(20.0, 20.0),
    );
    paint_head(ui, head_rect, texture);
    let name_x = head_rect.right() + 8.0;
    let max_name_w = (rect.right() - 6.0 - name_x).max(20.0);
    let galley = super::sidebar::truncated_galley(
        ui,
        name,
        FontId::proportional(12.5),
        theme::TEXT,
        max_name_w,
    );
    ui.painter().galley(
        egui::pos2(name_x, rect.center().y - galley.size().y / 2.0),
        galley,
        theme::TEXT,
    );
    response
}

fn name_input_row(
    ui: &mut egui::Ui,
    input: &mut String,
    hint: &str,
    button: &str,
    id: &str,
) -> Option<String> {
    let mut submitted = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let btn_w = super::sidebar::text_width(ui, button, FontId::proportional(12.0)) + 24.0;
        let width = (ui.available_width() - btn_w - 8.0).max(60.0);
        let edit = ui.add(
            egui::TextEdit::singleline(input)
                .hint_text(hint)
                .desired_width(width),
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let trimmed = input.trim().to_string();
        let valid = players::is_valid_username(&trimmed);
        if theme::action_button(ui, id, button, valid).clicked() || (enter && valid) {
            submitted = Some(trimmed);
            input.clear();
        }
    });
    submitted
}

fn drag_ghost(ctx: &egui::Context, state: &DashboardState) {
    let Some(drag) = egui::DragAndDrop::payload::<DragPlayer>(ctx) else {
        return;
    };
    let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    let texture = head_texture(ctx, state, &drag.name, drag.uuid.as_deref());
    egui::Area::new(egui::Id::unique("players-drag-ghost"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(pos + egui::vec2(14.0, 12.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0, theme::ACCENT))
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (head_rect, _) =
                            ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::hover());
                        paint_head(ui, head_rect, &texture);
                        ui.label(
                            RichText::new(&drag.name)
                                .size(12.0)
                                .strong()
                                .color(theme::TEXT),
                        );
                    });
                });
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
    fn rail_renders_two_columns_headless_without_moderation_commands() {
        let ctx = egui::Context::default();
        let mut state = DashboardState::default();
        state.lists.on = Some(true);
        state.lists.whitelist = vec!["Steve".to_string()];
        state.lists.banned = vec!["badkid123".to_string()];
        state.known_players = vec![
            PlayerEntry {
                name: "Steve".to_string(),
                uuid: None,
            },
            PlayerEntry {
                name: "Alex".to_string(),
                uuid: None,
            },
        ];
        for name in ["Steve", "Alex", "badkid123"] {
            let key = players::skin_key(name, None);
            state.skins.insert(key, players::default_head_rgba(name));
        }
        let players = vec!["Steve".to_string()];

        let mut commands = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            commands = show(ui, &mut state, ServerState::Online, &players);
        });
        output.drop_without_applying_deltas();

        assert!(commands.is_empty(), "rendering alone dispatches nothing");
        assert!(!state.lists_synced);
    }

    #[test]
    fn apply_moderation_updates_optimistically_and_emits_worker_commands() {
        let mut state = DashboardState::default();
        state.known_players = vec![PlayerEntry {
            name: "Steve".to_string(),
            uuid: Some("aaaaaaaa-0000-0000-0000-000000000000".to_string()),
        }];
        let mut commands = Vec::new();
        apply_moderation(
            &mut state,
            ModAction::WhitelistAdd,
            "Steve",
            Some("aaaaaaaa-0000-0000-0000-000000000000"),
            &mut commands,
        );
        assert_eq!(state.lists.whitelist, vec!["Steve"]);
        assert!(matches!(
            commands.first(),
            Some(EngineCmd::Moderate {
                action: ModAction::WhitelistAdd,
                ..
            })
        ));
        assert!(matches!(commands.get(1), Some(EngineCmd::FetchLists)));

        commands.clear();
        apply_moderation(&mut state, ModAction::Ban, "Steve", None, &mut commands);
        assert_eq!(state.lists.banned, vec!["Steve"]);
        commands.clear();
        apply_moderation(&mut state, ModAction::Pardon, "Steve", None, &mut commands);
        assert!(state.lists.banned.is_empty());
        commands.clear();
        apply_moderation(
            &mut state,
            ModAction::WhitelistRemove,
            "Steve",
            None,
            &mut commands,
        );
        assert!(state.lists.whitelist.is_empty());
    }

    #[test]
    fn merged_players_combines_known_and_live_case_insensitively() {
        let mut state = DashboardState::default();
        state.known_players = vec![
            PlayerEntry {
                name: "Steve".to_string(),
                uuid: Some("aaaaaaaa-0000-0000-0000-000000000000".to_string()),
            },
            PlayerEntry {
                name: "Alex".to_string(),
                uuid: None,
            },
        ];
        let rows = merged_players(&state, &["steve".to_string(), "NewOne".to_string()]);
        let names: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["Alex", "NewOne", "Steve"]);
        assert!(!rows[0].online);
        assert!(rows[1].online);
        assert!(rows[2].online);
        assert_eq!(
            rows[2].uuid.as_deref(),
            Some("aaaaaaaa-0000-0000-0000-000000000000")
        );
    }

    type TextShape = (egui::Rect, String, Color32);

    fn render(
        ctx: &egui::Context,
        state: &mut DashboardState,
        engine_state: ServerState,
        live: &[String],
        events: Vec<egui::Event>,
    ) -> (
        Vec<TextShape>,
        Vec<(egui::Rect, Color32)>,
        Vec<EngineCmd>,
    ) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let mut commands = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    commands = show(ui, state, engine_state, live);
                });
            },
        );
        let mut texts = Vec::new();
        let mut rects = Vec::new();
        fn walk(
            shape: &egui::Shape,
            texts: &mut Vec<TextShape>,
            rects: &mut Vec<(egui::Rect, Color32)>,
        ) {
            match shape {
                egui::Shape::Text(t) => {
                    let section_color = t
                        .galley
                        .job
                        .sections
                        .first()
                        .map(|section| section.format.color)
                        .filter(|color| *color != Color32::PLACEHOLDER);
                    texts.push((
                        egui::Rect::from_min_size(t.pos, t.galley.size()),
                        t.galley.text().to_string(),
                        t.override_text_color
                            .or(section_color)
                            .unwrap_or(t.fallback_color),
                    ));
                }
                egui::Shape::Rect(r) => rects.push((r.rect, r.fill)),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, texts, rects)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts, &mut rects);
        }
        output.drop_without_applying_deltas();
        (texts, rects, commands)
    }

    fn toggle_rect(rects: &[(egui::Rect, Color32)]) -> egui::Rect {
        rects
            .iter()
            .find(|(r, fill)| {
                *fill == Color32::from_rgb(52, 58, 70)
                    && (r.width() - 40.0).abs() <= 0.6
                    && (r.height() - 22.0).abs() <= 0.6
            })
            .map(|(r, _)| *r)
            .expect("minimalist whitelist pill toggle missing")
    }

    #[test]
    fn players_headers_use_a_pure_toggle_and_plain_right_aligned_ban_count() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = DashboardState::default();
        state.lists.on = Some(false);
        state.lists.banned = vec!["badkid123".to_string()];
        state.known_players = vec![PlayerEntry {
            name: "badkid123".to_string(),
            uuid: None,
        }];
        state.skins.insert(
            players::skin_key("badkid123", None),
            players::default_head_rgba("badkid123"),
        );
        let (texts, rects, _) = render(&ctx, &mut state, ServerState::Offline, &[], Vec::new());

        for forbidden in [
            "ON", "OFF", "—", "Turn on", "Turn off", "Enabled", "Disabled",
        ] {
            assert!(
                !texts.iter().any(|(_, text, _)| text == forbidden),
                "whitelist header must not render {forbidden:?}"
            );
        }
        let find = |needle: &str| -> (egui::Rect, Color32) {
            texts
                .iter()
                .find(|(_, text, _)| text == needle)
                .map(|(r, _, color)| (*r, *color))
                .unwrap_or_else(|| panic!("{needle:?} label missing"))
        };
        let (whitelist, _) = find("Whitelist");
        let toggle = toggle_rect(&rects);
        assert!(
            toggle.min.x > whitelist.max.x + 50.0,
            "pill toggle sits on the right side of the Whitelist header: {toggle:?} vs {whitelist:?}"
        );

        let (bans, _) = find("Bans");
        let (count_rect, count_color) = find("1");
        assert_eq!(
            count_color,
            theme::RED,
            "non-zero Bans count uses plain red/coral text"
        );
        assert!(
            count_rect.min.x > bans.max.x + 50.0,
            "ban count sits on the right side opposite Bans: {count_rect:?} vs {bans:?}"
        );
        let bans_card = rects
            .iter()
            .filter(|(r, fill)| {
                *fill == theme::CARD
                    && r.contains(bans.center())
                    && r.height() > 80.0
                    && r.height() < 500.0
            })
            .map(|(r, _)| *r)
            .min_by(|a, b| a.area().partial_cmp(&b.area()).unwrap())
            .expect("Bans card background");
        assert!(
            count_rect.max.x <= bans_card.max.x && bans_card.max.x - count_rect.max.x < 40.0,
            "count is right-aligned inside the Bans header: {count_rect:?} vs {bans_card:?}"
        );
        assert!(
            !rects.iter().any(|(r, _)| {
                r.contains(count_rect.center())
                    && r.area() < bans_card.area() * 0.5
                    && r.width() < 80.0
            }),
            "ban count must be plain text with no pill/box background"
        );

        state.lists.banned.clear();
        let (texts, _, _) = render(&ctx, &mut state, ServerState::Offline, &[], Vec::new());
        let (_, zero_color) = texts
            .iter()
            .find(|(_, text, _)| text == "0")
            .map(|(r, _, color)| (*r, *color))
            .expect("zero Bans count");
        assert_eq!(
            zero_color,
            theme::MUTED,
            "zero Bans count renders muted"
        );
    }

    #[test]
    fn whitelist_toggle_slider_clicks_to_flip_and_refresh_whitelist() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = DashboardState::default();
        state.lists.on = Some(false);
        let (_, rects, _) = render(&ctx, &mut state, ServerState::Offline, &[], Vec::new());
        let pos = toggle_rect(&rects).center();

        let _ = render(
            &ctx,
            &mut state,
            ServerState::Offline,
            &[],
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let (_, _, commands) = render(
            &ctx,
            &mut state,
            ServerState::Offline,
            &[],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(state.lists.on, Some(true));
        assert!(
            commands.contains(&EngineCmd::SetWhitelistEnabled { on: true }),
            "slider click turns the whitelist on: {commands:?}"
        );
        assert!(
            commands.contains(&EngineCmd::FetchLists),
            "slider click refreshes the whitelist state: {commands:?}"
        );
    }

    #[test]
    fn players_page_header_columns_and_empty_states_align() {
        #[derive(Clone)]
        struct RectInfo {
            rect: egui::Rect,
            fill: Color32,
            corner: egui::CornerRadius,
            stroke: egui::Stroke,
        }

        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = DashboardState::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut commands = Vec::new();
                    crate::gui::dashboard::players_tab(
                        ui,
                        &mut state,
                        ServerState::Offline,
                        &[],
                        &mut commands,
                    );
                });
            },
        );

        let mut texts: Vec<TextShape> = Vec::new();
        let mut rects: Vec<RectInfo> = Vec::new();
        fn walk(
            shape: &egui::Shape,
            texts: &mut Vec<TextShape>,
            rects: &mut Vec<RectInfo>,
        ) {
            match shape {
                egui::Shape::Text(t) => {
                    let section_color = t
                        .galley
                        .job
                        .sections
                        .first()
                        .map(|section| section.format.color)
                        .filter(|color| *color != Color32::PLACEHOLDER);
                    texts.push((
                        egui::Rect::from_min_size(t.pos, t.galley.size()),
                        t.galley.text().to_string(),
                        t.override_text_color
                            .or(section_color)
                            .unwrap_or(t.fallback_color),
                    ));
                }
                egui::Shape::Rect(r) => rects.push(RectInfo {
                    rect: r.rect,
                    fill: r.fill,
                    corner: r.corner_radius,
                    stroke: r.stroke,
                }),
                egui::Shape::Vec(v) => v
                    .iter()
                    .for_each(|s| walk(s, texts, rects)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts, &mut rects);
        }
        output.drop_without_applying_deltas();

        let text_of = |needle: &str| -> (egui::Rect, Color32) {
            texts
                .iter()
                .find(|(_, text, _)| text == needle)
                .map(|(rect, _, color)| (*rect, *color))
                .unwrap_or_else(|| panic!("{needle:?} missing"))
        };
        let (title, _) = text_of("Players");
        let (subtitle, subtitle_color) =
            text_of("Manage online players, whitelist access, and bans");
        let (refresh, _) = text_of("⟳ Refresh");
        assert_eq!(subtitle_color, theme::MUTED);
        assert!(
            title.max.x < refresh.min.x && subtitle.max.x < refresh.min.x,
            "page title and subtitle sit left of Refresh: {title:?}, {subtitle:?}, {refresh:?}"
        );
        assert!(
            refresh.max.x > screen.right() - 80.0,
            "Refresh stays at the right edge: {refresh:?}"
        );
        let block_mid = (title.center().y + subtitle.center().y) / 2.0;
        assert!(
            (refresh.center().y - block_mid).abs() <= 4.0,
            "Refresh aligns vertically with the title block: {refresh:?} vs {block_mid:.1}"
        );
        let (_, _) = text_of("Active & Recent Players");
        let (_, _) = text_of("0 online");
        let (_, offline_color) = text_of("OFFLINE");
        assert_eq!(offline_color, theme::MUTED);

        let mut cards: Vec<egui::Rect> = rects
            .iter()
            .filter(|r| {
                r.fill == theme::CARD
                    && r.corner == egui::CornerRadius::same(10)
                    && r.rect.width() > 100.0
                    && r.rect.height() > 50.0
            })
            .map(|r| r.rect)
            .collect();
        cards.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
        assert_eq!(cards.len(), 3, "expected Players, Whitelist and Bans cards");
        let left = *cards
            .iter()
            .min_by(|a, b| a.min.x.total_cmp(&b.min.x))
            .unwrap();
        let mut right: Vec<egui::Rect> = cards
            .into_iter()
            .filter(|r| r.min.x > left.min.x + 20.0)
            .collect();
        right.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
        assert_eq!(right.len(), 2);
        assert!(
            (left.max.y - right[1].max.y).abs() <= 1.0,
            "Players card bottom aligns with Bans bottom: left {:.1}, bans {:.1}",
            left.max.y,
            right[1].max.y
        );
        let column_gap = right[0].min.x - left.max.x;
        let stack_gap = right[1].min.y - right[0].max.y;
        assert!(
            (12.0..=16.0).contains(&column_gap),
            "column gap should be 12-16px, got {column_gap:.1}"
        );
        assert!(
            (12.0..=16.0).contains(&stack_gap),
            "Whitelist/Bans gap should be 12-16px, got {stack_gap:.1}"
        );

        let note_fill = theme::SURFACE.gamma_multiply(0.35);
        let notes: Vec<RectInfo> = rects
            .iter()
            .filter(|r| {
                r.fill == note_fill
                    && r.corner == egui::CornerRadius::same(8)
                    && r.stroke.color == theme::BORDER
                    && r.rect.width() > 60.0
                    && r.rect.height() > 20.0
            })
            .cloned()
            .collect();
        assert_eq!(notes.len(), 3, "one rounded empty-state notice per card");
        let mut pads = Vec::new();
        for message in [
            "No players yet — players appear here automatically when they join the server.",
            "No whitelisted players yet — drop a player here or add above.",
            "No banned players yet — drop a player here or ban above.",
        ] {
            let (text_rect, color) = text_of(message);
            assert_eq!(color, theme::MUTED);
            let note = notes
                .iter()
                .find(|n| n.rect.contains(text_rect.center()))
                .unwrap_or_else(|| panic!("empty-state container missing for {message:?}"));
            pads.push((text_rect.min.y - note.rect.min.y, note.rect.max.y - text_rect.max.y));
        }
        for (top, bottom) in &pads {
            assert!(
                (*top - pads[0].0).abs() <= 1.0 && (*bottom - pads[0].1).abs() <= 1.0,
                "empty-state padding differs across cards: {pads:?}"
            );
        }
    }
}
