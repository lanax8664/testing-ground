//! Engine-side HUDMainMenu construction and HP/AP meter updates.
//!
//! This is deliberately limited to the HUD creation operations that can be
//! represented by the retained menu tree and to UpdateActorValue values 0x0c
//! and 0x10. It does not emulate the HUD's external scene objects or EXE/INI
//! globals.

use std::collections::VecDeque;
use crate::gmst::GmstView;
use crate::menu_eval::{EmptyMenuEnvironment, MenuInstance, MenuValue};

/// c-P1: the trait writes the per-frame HUD functions perform. Implemented by
/// `MenuInstance` (string paths, full evaluator) and by
/// `menu_retained::RetainedMenu` (cached integer slots, compiled operator chains),
/// so `update_hud`, `update_hud_frame`, `update_hud_prompt` and
/// `update_hud_notifications` run unchanged against either.
pub trait HudTileWriter {
    fn tile_index(&self, path: &str) -> Option<usize>;
    fn set_trait(&mut self, tile_path: &str, trait_name: &str, value: MenuValue) -> bool;
    fn set_trait_index(&mut self, index: usize, trait_name: &str, value: MenuValue) -> bool;
    fn set_trait_text(&mut self, tile_path: &str, trait_name: &str, value: &str) -> bool;
    fn set_trait_text_index(&mut self, index: usize, trait_name: &str, value: &str) -> bool;
    fn trait_value(&self, tile_path: &str, trait_name: &str) -> Option<MenuValue>;
}
impl HudTileWriter for MenuInstance {
    fn tile_index(&self, path: &str) -> Option<usize> { MenuInstance::tile_index(self, path) }
    fn set_trait(&mut self, tile_path: &str, trait_name: &str, value: MenuValue) -> bool {
        MenuInstance::set_trait(self, tile_path, trait_name, value)
    }
    fn set_trait_index(&mut self, index: usize, trait_name: &str, value: MenuValue) -> bool {
        MenuInstance::set_trait_index(self, index, trait_name, value)
    }
    fn set_trait_text(&mut self, tile_path: &str, trait_name: &str, value: &str) -> bool {
        MenuInstance::set_trait_text(self, tile_path, trait_name, value)
    }
    fn set_trait_text_index(&mut self, index: usize, trait_name: &str, value: &str) -> bool {
        MenuInstance::set_trait_text_index(self, index, trait_name, value)
    }
    fn trait_value(&self, tile_path: &str, trait_name: &str) -> Option<MenuValue> {
        MenuInstance::trait_value(self, tile_path, trait_name)
    }
}

/// Gamebryo Tile::eTileValue IDs used by the implemented HUD paths.
///
/// All IDs below are from xNVSE's `Tile::eTileValue` in `nvse/GameTiles.h`:
/// IDs are the explicit values in that enum (which includes gaps and
/// additional entries); filename is 0x0fcc and brightness is 0x0ff5.
/// `_totalwidth`, `_imagewidth`, and `_originalx` are HUD template-defined
/// named traits, not members of this numeric enum.
pub const TILE_TRAIT_ID_NAMES: &[(u32, &str)] = &[
    (0x0fa1, "x"),         // GameTiles.h:31
    (0x0fa2, "y"),         // GameTiles.h:32
    (0x0fa3, "visible"),   // GameTiles.h:33
    (0x0fa8, "locus"),     // GameTiles.h:37
    (0x0fad, "depth"),     // GameTiles.h:42
    (0x0fb0, "height"),    // GameTiles.h:45
    (0x0fb1, "width"),     // GameTiles.h:46
    (0x0fb7, "justify"),   // GameTiles.h:53
    (0x0fb8, "zoom"),      // GameTiles.h:54
    (0x0fb9, "font"),      // GameTiles.h:55
    (0x0fcc, "filename"),  // GameTiles.h:72
    (0x0ff5, "brightness"),// GameTiles.h:107
];

const ACTION_POINTS_PATH: &str = "HUDMainMenu/ActionPoints";
const HIT_POINTS_PATH: &str = "HUDMainMenu/HitPoints";
const ACTION_POINTS_METER_PATH: &str = "HUDMainMenu/ActionPoints/meter";
const HIT_POINTS_METER_PATH: &str = "HUDMainMenu/HitPoints/meter";
const VATS_BAR_TEXTURE: &str = "Interface\\VATS\\vats_bar.dds";
// c-211 (63A part 1): marker textures from menus/prefabs/hudtemplates.xml (template_compass_icon_marker / _quest);
// only one landmark texture exists there, discovered and undiscovered markers share it
const COMPASS_LANDMARK_TEXTURE: &str = "Interface\\HUD\\glow_hud_compass_landmark.dds";
const COMPASS_DISCOVERED_TEXTURE: &str = COMPASS_LANDMARK_TEXTURE;
const COMPASS_OBJECTIVE_TEXTURE: &str = "Interface\\HUD\\glow_hud_compass_objective_marker.dds";
const COMPASS_WINDOW_PATH: &str = "HUDMainMenu/HitPoints/compass_window";
const COMPASS_LANDMARK_PATHS: [&str; COMPASS_MARKER_SLOTS] = [
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_00",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_01",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_02",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_03",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_04",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_05",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_06",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_07",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_08",
    "HUDMainMenu/HitPoints/compass_window/compass_landmark_group/compass_marker_09",
];
const COMPASS_QUEST_PATHS: [&str; COMPASS_MARKER_SLOTS] = [
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_00",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_01",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_02",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_03",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_04",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_05",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_06",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_07",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_08",
    "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_quest_09",
];
const COMPASS_PLAYER_MARKER_PATH: &str = "HUDMainMenu/HitPoints/compass_window/compass_quest_group/compass_player_marker";

const COMPASS_HALF_ANGLE_DEGREES: f32 = 70.0; // HUDMainMenu::Create stores 0x46 at +0x218.
const COMPASS_FULL_TURN_DEGREES: f32 = 360.0;
const COMPASS_STRIP_DEGREES: f32 = 360.0; // STRIP_DEGREES at 0x01073608; vanilla value not runtime-read yet.
const COMPASS_STRIP_SHIFT: f32 = 0.5; // STRIP_SHIFT at 0x01070c80; vanilla value not runtime-read yet.
const COMPASS_INNER_SHARE: f32 = 0.5; // INNER_SHARE at 0x010217d8; vanilla value not runtime-read yet.
const COMPASS_ANGLE_SCALE: f32 = 1.0; // ANGLE_SCALE at 0x010734f8; vanilla value not runtime-read yet.
const COMPASS_MAX_ALPHA: f32 = 255.0;
/// Half-degree compass steps suppress sub-pixel camera jitter.
pub const COMPASS_YAW_QUANTUM_RAD: f32 = 0.008_726_646;
pub fn quantize_compass_yaw(yaw: f32) -> f32 {
    if !yaw.is_finite() { return yaw; }
    let bucket = (yaw / COMPASS_YAW_QUANTUM_RAD).round();
    if bucket == 0.0 { 0.0 } else { bucket * COMPASS_YAW_QUANTUM_RAD }
}
/// Values read by `HUDMainMenu::UpdateActorValue` for actor values 0x0c/0x10.
///
/// `action_points_player_vcall_22c` is the raw result of the player vcall
/// `player + vtable slot 0x22c`; UpdateActorValue negates it before passing
/// the result as UpdateMeter's `minimum_images` argument.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HudInputs {
    pub health: f32,
    pub health_max: f32,
    pub action_points: f32,
    pub action_points_max: f32,
    pub action_points_player_vcall_22c: u32,
}

/// Maximum number of vanilla compass map-marker and quest-target tiles.
pub const COMPASS_MARKER_SLOTS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudMarkerKind {
    /// A world-map marker. The original hides it outside the compass strip.
    Landmark,
    /// An active quest target. The original clamps it to the compass strip edge.
    QuestTarget,
}

impl Default for HudMarkerKind {
    fn default() -> Self { Self::Landmark }
}

/// A world-space marker eligible for one of the fixed compass icon slots.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HudMarker {
    pub position: [f32; 3],
    pub kind: HudMarkerKind,
    /// Mirrors the original marker's travel/discovered state.
    pub discovered: bool,
}

/// Per-frame inputs consumed by the compass part of HUDMainMenu::DoIdle.
/// `camera_yaw` substitutes for the actor + process heading pair until the
/// gameplay camera exposes those two original heading values separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudNotificationKind {
    Message,
    QuestAdded,
    ObjectiveDisplayed,
    ObjectiveCompleted,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudNotification {
    pub kind: HudNotificationKind,
    pub text: String,
    pub icon_path: String,
    pub duration_ms: u64,
}
impl HudNotification {
    pub fn message(text: &str, icon_path: &str, duration_ms: u64) -> Self {
        Self {
            kind: HudNotificationKind::Message,
            text: text.to_owned(),
            icon_path: icon_path.to_owned(),
            duration_ms,
        }
    }
    /// Build the native corner toast from the `sLevelUp` GameSetting.
    pub fn level_up(gmst: &GmstView<'_>) -> Self {
        Self::message(gmst.get_string("sLevelUp").unwrap_or("LEVEL UP"), "", 2_000)
    }
    pub fn quest_added(text: &str) -> Self {
        Self {
            kind: HudNotificationKind::QuestAdded,
            text: text.to_owned(),
            icon_path: String::new(),
            duration_ms: 2_000,
        }
    }
    pub fn objective(text: &str, completed: bool) -> Self {
        Self {
            kind: if completed {
                HudNotificationKind::ObjectiveCompleted
            } else {
                HudNotificationKind::ObjectiveDisplayed
            },
            text: text.to_owned(),
            icon_path: String::new(),
            duration_ms: 2_000,
        }
    }
}
/// A FIFO whose clock is supplied by its caller, making display timing testable.
/// A zero-duration corner message expires on the first update, like the game's
/// elapsed-time check against its stored message duration.
#[derive(Default)]
pub struct HudNotificationQueue {
    pending: VecDeque<HudNotification>,
    active: Option<(HudNotification, u64)>,
}
impl HudNotificationQueue {
    pub fn push(&mut self, notification: HudNotification) {
        self.pending.push_back(notification);
    }
    pub fn current(&self) -> Option<&HudNotification> {
        self.active.as_ref().map(|(notification, _)| notification)
    }
    /// Start the next queued notice or expire the current one at `now_ms`.
    /// Returns true only when the visible notice changes.
    pub fn advance(&mut self, now_ms: u64) -> bool {
        let previous = self.current().cloned();
        if self.active.as_ref().map_or(false, |(notice, started)| {
            now_ms.saturating_sub(*started) >= notice.duration_ms
        }) {
            self.active = None;
        }
        while self.active.is_none() {
            match self.pending.pop_front() {
                Some(next) if next.duration_ms != 0 => self.active = Some((next, now_ms)),
                Some(_) => {}
                None => break,
            }
        }
        previous != self.current().cloned()
    }
}
/// Original Info hot-rect text: the input verb comes from the game's GMST.
pub fn reticle_prompt_text(verb: &str, target_name: &str) -> String {
    if target_name.is_empty() { verb.to_owned() } else { format!("{verb} {target_name}") }
}
/// Per-frame inputs consumed by the compass part of HUDMainMenu::DoIdle.
/// `camera_yaw` substitutes for the actor + process heading pair until the
/// gameplay camera exposes those two original heading values separately.
#[derive(Debug, Clone, Copy)]
pub struct HudFrame<'a> {
    pub camera_yaw: f32,
    pub player_pos: [f32; 3],
    pub markers: &'a [HudMarker],
    /// Reserved for the message/subtitle pass in Request 63-A part 2.
    pub messages: &'a [&'a str],
    pub prompt: Option<&'a str>,
    /// Optional squared world-unit range for map landmarks. `None` leaves the
    /// range unconstrained until the game setting is supplied by the caller.
    pub landmark_range_squared: Option<f32>,
    /// HUD opacity multiplier from the Interface setting (1.0 is opaque).
    pub hud_opacity: f32,
}

/// Engine-side dimensions consumed by `HUDMainMenu::Create`.
///
/// `screen_w` and `screen_h` are the renderer target dimensions used by
/// `InterfaceManager::GetScreenWidth` (0x00715d40) and the height getter
/// (0x00715da0). `bracket_w` and `bracket_h` are the integer results, after
/// the same x87-to-int conversion performed by Create, of
/// `fn_007177c0` and `fn_00717820` respectively. Those helpers read runtime
/// state and Interface INI settings; they cannot be derived from resolution
/// alone, so callers should override these fields when they have live values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HudEnv {
    pub screen_w: f32,
    pub screen_h: f32,
    pub bracket_w: i32,
    pub bracket_h: i32,
}

impl Default for HudEnv {
    fn default() -> Self {
        Self {
            screen_w: 960.0,
            screen_h: 544.0,
            // Vanilla Fallout.ini [Interface] defaults. These are a baseline,
            // not a substitute for the live helper results when settings vary.
            bracket_w: 15,
            bracket_h: 15,
        }
    }
}

// EXE .rdata constants used directly by HUDMainMenu::Create.
const AP_HORIZONTAL_MARGIN: f64 = 30.0; // 0x0101db88
const AP_VATS_Y_OFFSET: f64 = 3.0; // 0x01021928
const CND_ARROWS_WIDTH_SCALE: f64 = 0.75; // 0x0101de30
const CND_ARROWS_X_OFFSET: f64 = 8.0; // 0x010240b0
const ACTOR_METER_Y: f64 = 41.0; // 0x010733ec (f32 in .rdata)
// nv-rs reads 0x0101_1590 as `half`; its value is not declared in that unit.
const HUD_HALF_DIVISOR: f64 = 2.0;
const HUD_MESSAGES_Y_OFFSET: f64 = 75.0; // 0x0107_31a8
const HUD_RIGHT_EDGE_GAP: f64 = 20.0; // 0x0102_fc70
const HUD_ENEMY_HEALTH_Y_OFFSET: f64 = 40.0; // 0x0103_5810
const HUD_HOTKEYS_X_OFFSET: f64 = 15.0; // 0x0101_5a38
const HUD_BREATH_METER_Y_OFFSET: f64 = 80.0; // 0x0107_2310
/// Construct the HP/AP-related portion of the HUDMainMenu tile tree.
///
/// The order and template names follow nv-rs `create_action_points` and
/// `create_hit_points`. A `None` alternate tile name is intentional: the
/// original `create_render` helper passes a null alternate-name argument.
/// Warnings describe engine state that cannot be represented from MenuInstance
/// alone; the tree instances and the trait writes that are directly supported
/// by the supplied XML are still applied.
pub fn create_hud(menu: &mut MenuInstance, env: &HudEnv) -> Vec<String> {
    let mut warnings = Vec::new();
    let screen = interface_screen_dimensions(env, &mut warnings);
    if !menu.set_trait(
        "HUDMainMenu",
        "visible",
        MenuValue::Number(1.0),
    ) {
        warnings.push("HUDMainMenu root tile not found; root visibility was not set".to_owned());
    }
    if let Some(reticle) = add_template(menu, "HUDMainMenu/ReticleCenter", "template_reticle_center", &mut warnings) {
        let _ = menu.set_trait_index(reticle, "visible", MenuValue::Number(1.0));
    }
    let _ = add_template(menu, "HUDMainMenu/Info/justify_center_hotrect", "template_justify_center_text", &mut warnings);
    // HUDMainMenu::Create looks up QuestReminder, then creates both notice
    // tiles beneath it; they are not root-level HUDMainMenu children.
    let _ = add_template(menu, "HUDMainMenu/QuestReminder/QuestAdded", "template_justify_left_text", &mut warnings);
    let _ = add_template(menu, "HUDMainMenu/QuestReminder/QuestStages", "template_checkbox", &mut warnings);
    let _ = add_template(menu, "HUDMainMenu/QuestReminder/QuestStages", "template_filled_checkbox", &mut warnings);
    let _ = add_template(menu, "HUDMainMenu/QuestReminder/QuestStages", "template_justify_left_text", &mut warnings);
    let _ = add_template(menu, "HUDMainMenu/Messages", "template_message_bracket", &mut warnings);
    let _ = add_template(menu, "HUDMainMenu/Messages", "template_message_icon", &mut warnings);
    let _ = add_template(menu, "HUDMainMenu/Messages", "template_justify_left_text", &mut warnings);
    update_hud_prompt(menu, None);
    update_hud_notifications(menu, None, None);
    for parent in [ACTION_POINTS_PATH, HIT_POINTS_PATH] {
        if !menu.set_trait(parent, "locus", MenuValue::Number(1.0)) {
            warnings.push(format!("HUD container '{parent}' not found; locus was not set"));
        }
    }
    if let Some((screen_width, screen_height)) = screen {
        set_parent_geometry(menu, ACTION_POINTS_PATH, true, screen_width, screen_height, env, &mut warnings);
        set_parent_geometry(menu, HIT_POINTS_PATH, false, screen_width, screen_height, env, &mut warnings);
    }
    // create_action_points: offsets 0xd4, 0x44, 0x48, 0x58, 0x4c, 0x50, 0x54.
    let ap_right_bracket = add_template(menu, ACTION_POINTS_PATH, "template_right_bracket", &mut warnings);
    set_number(menu, ap_right_bracket, "x", -0x25 as f64, &mut warnings);
    set_number(menu, ap_right_bracket, "brightness", 0xff as f64, &mut warnings);

    // Slot 0x44 is the meter UpdateActorValue(0x0c) actually addresses.
    let ap_actor_value_meter = add_template(menu, ACTION_POINTS_PATH, "template_meter", &mut warnings);
    set_number(menu, ap_actor_value_meter, "_originalx", 0x146 as f64, &mut warnings);
    set_number(menu, ap_actor_value_meter, "y", ACTOR_METER_Y, &mut warnings);
    set_number(menu, ap_actor_value_meter, "brightness", 0xaf as f64, &mut warnings);
    let ap_text_top = add_template(menu, ACTION_POINTS_PATH, "template_justify_right_text", &mut warnings);
    set_number(menu, ap_text_top, "x", 0x13b as f64, &mut warnings);
    set_number(menu, ap_text_top, "y", 8.0, &mut warnings);
    set_number(menu, ap_text_top, "brightness", 0xff as f64, &mut warnings);

    let ap_text_right = add_template(menu, ACTION_POINTS_PATH, "template_justify_right_text", &mut warnings);
    set_number(menu, ap_text_right, "x", 0x13b as f64, &mut warnings);
    set_number(menu, ap_text_right, "y", 0x50 as f64, &mut warnings);
    set_number(menu, ap_text_right, "font", 7.0, &mut warnings);
    set_number(menu, ap_text_right, "brightness", 0xff as f64, &mut warnings);

    let ap_text_left = add_template(menu, ACTION_POINTS_PATH, "template_justify_right_text", &mut warnings);
    set_number(menu, ap_text_left, "x", 0x50 as f64, &mut warnings);
    set_number(menu, ap_text_left, "y", 0x50 as f64, &mut warnings);
    set_number(menu, ap_text_left, "font", 7.0, &mut warnings);
    set_number(menu, ap_text_left, "brightness", 0xff as f64, &mut warnings);

    // Slot 0x50 is a second, non-actor-value meter created by the original.
    let ap_secondary_meter = add_template(menu, ACTION_POINTS_PATH, "template_meter", &mut warnings);
    set_number(menu, ap_secondary_meter, "_originalx", 0x5a as f64, &mut warnings);
    set_number(menu, ap_secondary_meter, "_totalwidth", 0x3c as f64, &mut warnings);
    set_number(menu, ap_secondary_meter, "_imagewidth", 1.0, &mut warnings);
    set_number(menu, ap_secondary_meter, "y", 0x50 as f64 + AP_VATS_Y_OFFSET, &mut warnings);
    set_number(menu, ap_secondary_meter, "zoom", 200.0, &mut warnings);
    set_text(menu, ap_secondary_meter, "filename", VATS_BAR_TEXTURE, &mut warnings);
    set_number(menu, ap_secondary_meter, "brightness", 0xaf as f64, &mut warnings);

    let ap_meter_background = add_template(menu, ACTION_POINTS_PATH, "template_meter_background", &mut warnings);
    // SetBrightness(role=4) writes 0x2c and then 100; the final value wins.
    set_number(menu, ap_meter_background, "brightness", 100.0, &mut warnings);
    set_number(menu, ap_meter_background, "y", 0x50 as f64 + AP_VATS_Y_OFFSET, &mut warnings);
    set_condition_arrow_geometry(menu, ap_text_left, ap_secondary_meter, ap_meter_background, &mut warnings);
    if let Some((screen_width, screen_height)) = screen {
        // create_radiation_enemy_quest: right-align RadiationMeter with the
        // 20-unit gap read from EXE global 0x0102_fc70.
        let radiation_x = if let Some((width, _)) =
            evaluated_tile_size(menu, "HUDMainMenu/RadiationMeter")
        {
            Some(
                f64::from(screen_width.wrapping_sub(env.bracket_w.wrapping_mul(2)))
                    - width
                    - HUD_RIGHT_EDGE_GAP,
            )
        } else {
            warnings.push("HUD RadiationMeter dimensions could not be evaluated; horizontal placement was skipped".to_owned());
            None
        };
        set_layout_values(
            menu,
            "HUDMainMenu/RadiationMeter",
            radiation_x,
            Some(f64::from(env.bracket_h.wrapping_mul(2))),
            false,
            None,
            &mut warnings,
        );
        let hp_y = menu
            .trait_value(HIT_POINTS_PATH, "y")
            .and_then(|value| value.as_number());
        let enemy_x = if let Some((width, _)) =
            evaluated_tile_size(menu, "HUDMainMenu/EnemyHealth")
        {
            Some(f64::from(screen_width / 2) - width / HUD_HALF_DIVISOR)
        } else {
            warnings.push("HUD EnemyHealth dimensions could not be evaluated; horizontal placement was skipped".to_owned());
            None
        };
        let enemy_y = hp_y.map(|y| y + HUD_ENEMY_HEALTH_Y_OFFSET);
        if enemy_y.is_none() {
            warnings.push("HUD HitPoints y could not be evaluated; EnemyHealth vertical placement was skipped".to_owned());
        }
        set_layout_values(
            menu,
            "HUDMainMenu/EnemyHealth",
            enemy_x,
            enemy_y,
            true,
            None,
            &mut warnings,
        );
        // QuestReminder has no locus write in the original; preserve its XML
        // locus while positioning its QuestAdded and QuestStages children.
        set_layout_values(
            menu,
            "HUDMainMenu/QuestReminder",
            Some(f64::from(env.bracket_w.wrapping_mul(2).wrapping_add(0x0f))),
            Some(f64::from(env.bracket_h.wrapping_mul(2).wrapping_add(0xaa))),
            false,
            None,
            &mut warnings,
        );
        // create_region_reticle_sneak_messages: Messages sits 75 units above
        // the HitPoints root (EXE global 0x0107_31a8).
        let messages_y = hp_y.map(|y| y - HUD_MESSAGES_Y_OFFSET);
        if messages_y.is_none() {
            warnings.push("HUD HitPoints y could not be evaluated; Messages vertical placement was skipped".to_owned());
        }
        set_layout_values(
            menu,
            "HUDMainMenu/Messages",
            Some(f64::from(env.bracket_w.wrapping_mul(2).wrapping_add(0x0f))),
            messages_y,
            false,
            None,
            &mut warnings,
        );
        if let Some((width, height)) = evaluated_tile_size(menu, "HUDMainMenu/ReticleCenter") {
            let x = f64::from(screen_width / 2) - width / HUD_HALF_DIVISOR - AP_VATS_Y_OFFSET;
            let y = f64::from(screen_height / 2) - height / HUD_HALF_DIVISOR - AP_VATS_Y_OFFSET;
            set_layout_values(menu, "HUDMainMenu/ReticleCenter", Some(x), Some(y), true, Some(1.0), &mut warnings);
        } else {
            warnings.push("HUD ReticleCenter dimensions could not be evaluated; code placement was skipped".to_owned());
        }
        set_layout_values(
            menu,
            "HUDMainMenu/SneakMeter",
            Some(f64::from(screen_width / 2)),
            Some(f64::from(env.bracket_h.wrapping_mul(2))),
            true,
            Some(0.0),
            &mut warnings,
        );
        set_layout_values(
            menu,
            "HUDMainMenu/Region_Location",
            Some(f64::from(env.bracket_w.wrapping_mul(2).wrapping_sub(5))),
            Some(f64::from(env.bracket_h.wrapping_mul(2).wrapping_add(0x19))),
            true,
            None,
            &mut warnings,
        );

        // create_info_subtitles: Info is bottom-centred above the lower
        // bracket safe area; Subtitles is a child of Info, 50 units above it.
        let info_y = if let Some((width, height)) = evaluated_tile_size(menu, "HUDMainMenu/Info") {
            let x = f64::from(screen_width / 2) - width / HUD_HALF_DIVISOR;
            let top = screen_height.wrapping_sub(env.bracket_h.wrapping_mul(2));
            let y = f64::from(top) - height - AP_HORIZONTAL_MARGIN;
            set_layout_values(menu, "HUDMainMenu/Info", Some(x), Some(y), true, None, &mut warnings);
            Some(y)
        } else {
            warnings.push("HUD Info dimensions could not be evaluated; code placement was skipped".to_owned());
            None
        };
        if let (Some(info_y), Some((width, height))) =
            (info_y, evaluated_tile_size(menu, "HUDMainMenu/Info/Subtitles"))
        {
            let x = f64::from(screen_width / 2) - width / HUD_HALF_DIVISOR;
            let y = info_y - height - 50.0;
            set_layout_values(menu, "HUDMainMenu/Info/Subtitles", Some(x), Some(y), true, None, &mut warnings);
        } else {
            warnings.push("HUD Subtitles dimensions or Info position could not be evaluated; code placement was skipped".to_owned());
        }
        // create_hotkeys_xp_breath_explosives: Hotkeys is offset from AP and
        // bottom-aligned using the HP/Hotkeys heights and the 20-unit gap.
        let hotkeys_x = menu
            .trait_value(ACTION_POINTS_PATH, "x")
            .and_then(|value| value.as_number())
            .map(|x| x + HUD_HOTKEYS_X_OFFSET);
        if hotkeys_x.is_none() {
            warnings.push("HUD ActionPoints x could not be evaluated; Hotkeys horizontal placement was skipped".to_owned());
        }
        let hotkeys_y = match (
            evaluated_tile_size(menu, HIT_POINTS_PATH),
            evaluated_tile_size(menu, "HUDMainMenu/Hotkeys"),
        ) {
            (Some((_, hp_height)), Some((_, hotkeys_height))) => Some(
                f64::from(screen_height.wrapping_sub(env.bracket_h.wrapping_mul(2)))
                    - hp_height
                    - hotkeys_height
                    - HUD_RIGHT_EDGE_GAP,
            ),
            _ => {
                warnings.push("HUD HitPoints/Hotkeys dimensions could not be evaluated; Hotkeys vertical placement was skipped".to_owned());
                None
            }
        };
        set_layout_values(
            menu,
            "HUDMainMenu/Hotkeys",
            hotkeys_x,
            hotkeys_y,
            true,
            None,
            &mut warnings,
        );
        // XPMeter is bottom/right anchored by the native Create routine. The
        // 0x1007 write is the native user7 mirror of the computed y value.
        let xp_x = screen_width
            .wrapping_sub(env.bracket_w.wrapping_mul(2))
            .wrapping_sub(0x186);
        let xp_y = screen_height
            .wrapping_sub(env.bracket_h.wrapping_mul(2))
            .wrapping_sub(0x118);
        set_layout_values(
            menu,
            "HUDMainMenu/XPMeter",
            Some(f64::from(xp_x)),
            Some(f64::from(xp_y)),
            false,
            None,
            &mut warnings,
        );
        set_tile_number(menu, "HUDMainMenu/XPMeter", "user7", f64::from(xp_y));

        // BreathMeter, not XPMeter, is centered above the SneakMeter.
        let breath_y = menu
            .trait_value("HUDMainMenu/SneakMeter", "y")
            .and_then(|value| value.as_number())
            .map(|y| y + HUD_BREATH_METER_Y_OFFSET);
        if breath_y.is_none() {
            warnings.push("HUD SneakMeter y could not be evaluated; BreathMeter vertical placement was skipped".to_owned());
        }
        set_layout_values(
            menu,
            "HUDMainMenu/BreathMeter",
            Some(f64::from(screen_width / 2)),
            breath_y,
            false,
            None,
            &mut warnings,
        );
        set_layout_values(
            menu,
            "HUDMainMenu/Explosive_positioning_rect",
            Some(f64::from(screen_width / 2)),
            Some(f64::from(screen_height / 2)),
            false,
            None,
            &mut warnings,
        );
        // HUDMainMenu::Create creates six copies of template_explosive_indicator
        // under this centered rect. This is create-time work, not per-frame work.
        if let Some(parent_index) = menu.tile_index("HUDMainMenu/Explosive_positioning_rect") {
            add_repeated_named_at_index(
                menu, parent_index, "template_explosive_indicator", "explosive_indicator", 6,
                &mut warnings,
            );
        }
        // create_crippled_limbs: the root position is fixed; scaled child
        // dimensions and offsets depend on globals that are not in this port.
        set_layout_values(
            menu,
            "HUDMainMenu/crippled_limb_indicator",
            Some(f64::from(screen_width.wrapping_sub(env.bracket_w.wrapping_mul(2)).wrapping_sub(200))),
            Some(f64::from(env.bracket_h.wrapping_mul(2).wrapping_add(100))),
            false,
            None,
            &mut warnings,
        );
    }
    // create_hit_points: offsets 0xd0, 0x2c, 0x30, 0x40, 0x34, 0x38, 0x3c.
    let hp_left_bracket = add_template(menu, HIT_POINTS_PATH, "template_left_bracket", &mut warnings);
    set_number(menu, hp_left_bracket, "brightness", 0xff as f64, &mut warnings);

    // Slot 0x2c is the tile UpdateActorValue(0x10) actually addresses.
    let hp_actor_value_meter = add_template(menu, HIT_POINTS_PATH, "template_meter", &mut warnings);
    set_number(menu, hp_actor_value_meter, "_originalx", 0x14 as f64, &mut warnings);
    set_number(menu, hp_actor_value_meter, "y", ACTOR_METER_Y, &mut warnings);
    set_number(menu, hp_actor_value_meter, "brightness", 0xaf as f64, &mut warnings);
    let hp_text = add_template(menu, HIT_POINTS_PATH, "template_justify_right_text", &mut warnings);
    set_number(menu, hp_text, "x", 0x35 as f64, &mut warnings);
    set_number(menu, hp_text, "y", 8.0, &mut warnings);
    set_number(menu, hp_text, "brightness", 0xff as f64, &mut warnings);
    let compass_window = add_template(menu, HIT_POINTS_PATH, "template_compass_window", &mut warnings);
    let compass_width_raw = compass_window.and_then(|index| {
        let evaluated = menu.evaluate(&EmptyMenuEnvironment);
        evaluated.get(index)
            .and_then(|tile| tile.width.as_ref())
            .and_then(MenuValue::as_number)
    });
    let compass_width = compass_width_raw
        .map(|width| f64::from(x87_round_to_i32(width / 2.0).wrapping_sub(0x23).max(1)))
        .unwrap_or_else(|| {
            warnings.push("compass display width could not be read from compass_window; using screen-width fallback".to_owned());
            screen.map(|(width, _)| f64::from((width / 2 - 0x23).max(1))).unwrap_or(1.0)
        });
    if let Some(index) = compass_window {
        let _ = menu.set_trait_index(index, "_CompassWidth", MenuValue::Number(compass_width));
    }
    let mut compass_groups = Vec::new();
    if let Some(parent_index) = compass_window {
        for ((y, depth), group_name) in [
            ((0x1e, 4), "compass_landmark_group"),
            ((0x1e, 3), "compass_quest_group"),
            ((10, 2), "compass_actor_group"),
        ] {
            let group = add_named_template_at_index(
                menu,
                parent_index,
                "template_compass_icon_group",
                group_name,
                &mut warnings,
            );
            set_number(menu, group, "y", y as f64, &mut warnings);
            set_number(menu, group, "depth", depth as f64, &mut warnings);
            compass_groups.push(group);
        }
    }
    // create_hit_points' fixed pools: 10 landmarks, 10 quest targets, one
    // player marker. Stable alternate names make the runtime paths unique.
    if let Some(Some(marker_group)) = compass_groups.first() {
        add_repeated_named_at_index(
            menu, *marker_group, "template_compass_icon_marker", "compass_marker",
            COMPASS_MARKER_SLOTS, &mut warnings,
        );
    }
    if let Some(Some(quest_group)) = compass_groups.get(1) {
        add_repeated_named_at_index(
            menu, *quest_group, "template_compass_icon_quest", "compass_quest",
            COMPASS_MARKER_SLOTS, &mut warnings,
        );
        let _ = add_named_template_at_index(
            menu, *quest_group, "template_compass_icon_player", "compass_player_marker", &mut warnings,
        );
    }
    if matches!(compass_groups.get(2), Some(Some(_))) {
        warnings.push(
            "compass_npc_icon instances skipped: their count comes from iHUDMaxCompassNPCTicks (setting object 0x011d32d0), which this geometry-focused HudEnv does not supply".to_owned(),
        );
    }

    warnings.push(
        "ActionPoints label text from setting 0x011d4da4 remains unwritten (nv-rs passes it to 0x00403df0 but does not name its EditorID)".to_owned(),
    );
    warnings.push(
        "compass marker tiles are created; the native NiAVObject strip from create_scene is not rendered by the tile-only Vita HUD".to_owned(),
    );
    warnings.push(
        "remaining HUD placements not yet represented: dynamic crippled-limb child geometry and DDT/hardcore layout".to_owned(),
    );
    warnings
}
/// Return the evaluated XML dimensions, since HUDMainMenu::Create reads the
/// Tile width/height after XML evaluation (not merely the raw XML seed values).
fn evaluated_tile_size(menu: &mut MenuInstance, path: &str) -> Option<(f64, f64)> {
    let index = menu.tile_index(path)?;
    let evaluated = menu.evaluate(&EmptyMenuEnvironment);
    let tile = evaluated.get(index)?;
    Some((
        tile.width.as_ref()?.as_number()?,
        tile.height.as_ref()?.as_number()?,
    ))
}
/// Write only the traits that HUDMainMenu::Create writes for this tile.
fn set_layout_values(
    menu: &mut MenuInstance,
    path: &str,
    x: Option<f64>,
    y: Option<f64>,
    locus: bool,
    visible: Option<f64>,
    warnings: &mut Vec<String>,
) {
    let Some(index) = menu.tile_index(path) else {
        warnings.push(format!("HUD layout tile '{path}' not found; code placement was skipped"));
        return;
    };
    for (trait_name, value) in [
        ("x", x),
        ("y", y),
        ("locus", if locus { Some(1.0) } else { None }),
        ("visible", visible),
    ] {
        if let Some(value) = value {
            if !menu.set_trait_index(index, trait_name, MenuValue::Number(value)) {
                warnings.push(format!("HUD layout trait '{trait_name}' was not written to '{path}'"));
            }
        }
    }
}
/// Reproduce the two InterfaceManager screen getters and Create's x87-to-int
/// conversion. The renderer dimensions are integer-valued in the engine; the
/// public environment uses f32 to match the renderer's getter representation.
fn interface_screen_dimensions(env: &HudEnv, warnings: &mut Vec<String>) -> Option<(i32, i32)> {
    if !env.screen_w.is_finite() || !env.screen_h.is_finite() || env.screen_w < 1.0 || env.screen_h < 1.0 {
        warnings.push("HUD screen geometry skipped: render-target width/height must be finite and positive".to_owned());
        return None;
    }

    // The renderer getters expose integer target dimensions; nv-rs casts
    // each renderer result to i32, then to f32 before doing the ratios.
    let target_width = env.screen_w.trunc();
    let target_height = env.screen_h.trunc();
    if target_width < 1.0 || target_height < 1.0 {
        warnings.push("HUD screen geometry skipped: truncated render-target dimensions must be positive".to_owned());
        return None;
    }

    // GetScreenWidth: if target height < width, (width / height) * 960;
    // otherwise 1280. GetScreenHeight: if width < height, (height / width)
    // * 1280; otherwise 960. Both functions return f32 before Create rounds.
    let width = if target_height < target_width {
        (f64::from(target_width) / f64::from(target_height) * 960.0) as f32
    } else {
        1280.0
    };
    let height = if target_width < target_height {
        (f64::from(target_height) / f64::from(target_width) * 1280.0) as f32
    } else {
        960.0
    };
    let width = x87_round_to_i32(f64::from(width));
    let height = x87_round_to_i32(f64::from(height));
    if width == i32::MIN || height == i32::MIN {
        warnings.push("HUD screen geometry skipped: screen getter result could not be converted to i32".to_owned());
        None
    } else {
        Some((width, height))
    }
}

fn set_parent_geometry(
    menu: &mut MenuInstance,
    parent_path: &str,
    is_action_points: bool,
    screen_width: i32,
    screen_height: i32,
    env: &HudEnv,
    warnings: &mut Vec<String>,
) {
    let Some(parent_index) = menu.tile_index(parent_path) else {
        warnings.push(format!("HUD container '{parent_path}' not found; geometry was not written"));
        return;
    };
    // Create reads evaluated Tile values, not the XML seed map: widths and
    // heights may themselves be <copy> or other operators.
    let (width, height) = {
        let evaluated = menu.evaluate(&EmptyMenuEnvironment);
        let Some(tile) = evaluated.get(parent_index) else {
            warnings.push(format!("HUD container '{parent_path}' has no evaluated tile; geometry was not written"));
            return;
        };
        (
            tile.width.as_ref().and_then(MenuValue::as_number),
            tile.height.as_ref().and_then(MenuValue::as_number),
        )
    };
    let left = screen_width.wrapping_sub(env.bracket_w.wrapping_mul(2));
    let top = screen_height.wrapping_sub(env.bracket_h.wrapping_mul(2));

    if let Some(width) = width {
        let x = if is_action_points {
            (f64::from(left) - width + AP_HORIZONTAL_MARGIN) as f32
        } else {
            env.bracket_w.wrapping_mul(2).wrapping_add(10) as u32 as f32
        };
        if !menu.set_trait(parent_path, "x", MenuValue::Number(f64::from(x))) {
            warnings.push(format!("HUD parent '{parent_path}' x position was not written"));
        }
    } else {
        warnings.push(format!("HUD parent '{parent_path}' has no numeric width; x position was not written"));
    }

    if let Some(height) = height {
        let y = (f64::from(top) - height) as f32;
        if !menu.set_trait(parent_path, "y", MenuValue::Number(f64::from(y))) {
            warnings.push(format!("HUD parent '{parent_path}' y position was not written"));
        }
    } else {
        warnings.push(format!("HUD parent '{parent_path}' has no numeric height; y position was not written"));
    }
}

/// Recreate CNDArrows geometry from the evaluated AP child traits. The
/// original reads these values by HUD tile slot; keep the returned template
/// indices so repeated same-named children are not confused by path lookup.
fn set_condition_arrow_geometry(
    menu: &mut MenuInstance,
    label_index: Option<usize>,
    secondary_meter_index: Option<usize>,
    background_index: Option<usize>,
    warnings: &mut Vec<String>,
) {
    let Some(parent_index) = menu.tile_index(ACTION_POINTS_PATH) else {
        warnings.push("CNDArrows geometry skipped: ActionPoints tile not found".to_owned());
        return;
    };
    let (Some(label_index), Some(secondary_meter_index), Some(background_index)) =
        (label_index, secondary_meter_index, background_index)
    else {
        warnings.push("CNDArrows geometry skipped: one or more AP child templates were not created".to_owned());
        return;
    };

    let evaluated = menu.evaluate(&EmptyMenuEnvironment);
    let values = (
        evaluated.get(parent_index).and_then(|tile| tile.x.as_ref()).and_then(MenuValue::as_number),
        evaluated.get(parent_index).and_then(|tile| tile.y.as_ref()).and_then(MenuValue::as_number),
        evaluated.get(label_index).and_then(|tile| tile.x.as_ref()).and_then(MenuValue::as_number),
        evaluated.get(secondary_meter_index).and_then(|tile| tile.x.as_ref()).and_then(MenuValue::as_number),
        evaluated.get(background_index).and_then(|tile| tile.width.as_ref()).and_then(MenuValue::as_number),
        evaluated.get(secondary_meter_index).and_then(|tile| tile.y.as_ref()).and_then(MenuValue::as_number),
        evaluated.get(background_index).and_then(|tile| tile.height.as_ref()).and_then(MenuValue::as_number),
    );
    let (
        Some(parent_x),
        Some(parent_y),
        Some(label_x),
        Some(meter_x),
        Some(background_width),
        Some(meter_y),
        Some(background_height),
    ) = values
    else {
        warnings.push("CNDArrows geometry skipped: required AP child traits did not evaluate to numeric values".to_owned());
        return;
    };

    // HUDMainMenu::Create: x = parentX + labelX + meterX + backgroundWidth*0.75 + 8.
    // y = parentY + secondaryMeterY; height = backgroundHeight; visible = 0.
    let x = (parent_x + label_x + meter_x + background_width * CND_ARROWS_WIDTH_SCALE + CND_ARROWS_X_OFFSET) as f32;
    let y = (parent_y + meter_y) as f32;
    let height = background_height as f32;
    for (trait_name, value) in [("x", x), ("y", y), ("height", height), ("visible", 0.0)] {
        if !menu.set_trait("HUDMainMenu/CNDArrows", trait_name, MenuValue::Number(f64::from(value))) {
            warnings.push(format!("CNDArrows tile not found; {trait_name} was not written"));
            break;
        }
    }
}

/// Apply the original UpdateActorValue branches for actor values 0x0c and 0x10.
///
/// Important: the original's tile-slot routing is preserved even though it
/// appears counterintuitive: 0x0c writes the meter in ActionPoints (slot 7 / +0x44),
/// while 0x10 writes the meter in HitPoints (menu +0x2c).
pub fn update_hud<M: HudTileWriter + ?Sized>(menu: &mut M, inputs: &HudInputs) {
    let health_max = if inputs.health_max < 0.0 { 0.0 } else { inputs.health_max };
    let health_current = if inputs.health < 0.0 { 0.0 } else { inputs.health };
    let mut health_fraction = if health_max != 0.0 {
        (f64::from(health_current) / f64::from(health_max)) as f32
    } else {
        0.0
    };
    if health_fraction > 1.0 {
        health_fraction = 1.0;
    }
    update_meter(menu, ACTION_POINTS_METER_PATH, health_fraction, 1, 0, 0);

    // The AP branch does not clamp its maximum to zero, unlike the HP branch.
    let ap_current = if inputs.action_points < 0.0 { 0.0 } else { inputs.action_points };
    let mut ap_fraction = if inputs.action_points_max != 0.0 {
        (f64::from(ap_current) / f64::from(inputs.action_points_max)) as f32
    } else {
        0.0
    };
    if ap_fraction > 1.0 {
        ap_fraction = 1.0;
    }
    let minimum_images = if inputs.action_points_player_vcall_22c == 0 { 1 } else { 0 };
    update_meter(menu, HIT_POINTS_METER_PATH, ap_fraction, 0, minimum_images, 0);
}

/// Apply the compass part of HUDMainMenu::DoIdle to the retained tile tree.
///
/// `update_compass` writes the strip offset to an external NiAVObject, and
/// writes `_Heading`, `_Distance`, `visible`, `alpha`, and `filename` on the
/// icon tiles. The retained menu has no scene-object handle, so this stores
/// the normalized strip value as `_StripOffset` for a future scene renderer.
pub fn update_hud_frame<M: HudTileWriter + ?Sized>(menu: &mut M, frame: &HudFrame<'_>) {
    update_hud_prompt(menu, frame.prompt);
    // c-217: the strip uses the game heading (clockwise from north, +Y); camera_yaw is CCW from +X (owner: compass inverted)
    let camera_yaw = quantize_compass_yaw(frame.camera_yaw);
    let strip_offset = compass_strip_offset(std::f32::consts::FRAC_PI_2 - camera_yaw); // game heading (clockwise from +Y); c-227: v79 negation reverted, the wrong-way part was the markers
    let _ = menu.set_trait(
        COMPASS_WINDOW_PATH,
        "_StripOffset",
        MenuValue::Number(f64::from(strip_offset)),
    );

    let display_width = menu
        .trait_value(COMPASS_WINDOW_PATH, "_CompassWidth")
        .and_then(|value| value.as_number())
        .unwrap_or(85.0) as f32;

    // Reuse the same fixed pool tiles every frame; unused slots are hidden
    // exactly as UpdateCompass does after exhausting each pool.
    for path in COMPASS_LANDMARK_PATHS.iter().chain(COMPASS_QUEST_PATHS.iter()) {
        let _ = menu.set_trait(path, "visible", MenuValue::Number(0.0));
    }
    let _ = menu.set_trait(COMPASS_PLAYER_MARKER_PATH, "visible", MenuValue::Number(0.0));

    let max_alpha = frame.hud_opacity * COMPASS_MAX_ALPHA;
    let mut landmark_slot = 0usize;
    let mut quest_slot = 0usize;
    for marker in frame.markers {
        let dx = marker.position[0] - frame.player_pos[0];
        let dy = marker.position[1] - frame.player_pos[1];
        let dz = marker.position[2] - frame.player_pos[2];
        let distance_squared = dx * dx + dy * dy + dz * dz;
        if !distance_squared.is_finite() {
            continue;
        }
        if marker.kind == HudMarkerKind::Landmark
            && frame.landmark_range_squared.is_some_and(|range| range.is_finite() && distance_squared > range)
        {
            continue;
        }

        let (path, clamp_to_edge, texture) = match marker.kind {
            HudMarkerKind::Landmark => {
                let Some(path) = COMPASS_LANDMARK_PATHS.get(landmark_slot).copied() else { continue };
                landmark_slot += 1;
                (
                    path,
                    false,
                    if marker.discovered { COMPASS_DISCOVERED_TEXTURE } else { COMPASS_LANDMARK_TEXTURE },
                )
            }
            HudMarkerKind::QuestTarget => {
                let Some(path) = COMPASS_QUEST_PATHS.get(quest_slot).copied() else { continue };
                quest_slot += 1;
                (path, true, COMPASS_OBJECTIVE_TEXTURE)
            }
        };
        let Some(x) = compass_marker_x(
            marker.position,
            frame.player_pos,
            camera_yaw,
            display_width,
            COMPASS_HALF_ANGLE_DEGREES,
            clamp_to_edge,
        ) else {
            continue;
        };

        let alpha = if marker.kind == HudMarkerKind::Landmark {
            let inner_width = display_width * 2.0 * COMPASS_INNER_SHARE;
            let outer_width = display_width * 2.0;
            if x > inner_width {
                ((outer_width - x) / (outer_width - inner_width) * max_alpha)
                    .clamp(0.0, max_alpha.max(0.0))
            } else {
                max_alpha
            }
        } else {
            max_alpha
        };
        let _ = menu.set_trait(path, "_Heading", MenuValue::Number(f64::from(x)));
        let _ = menu.set_trait(path, "_Distance", MenuValue::Number(f64::from(distance_squared)));
        let _ = menu.set_trait(path, "alpha", MenuValue::Number(f64::from(alpha)));
        let _ = menu.set_trait_text(path, "filename", texture);
        let _ = menu.set_trait(path, "visible", MenuValue::Number(1.0));
    }
}

/// Heading strip normalization from nv-rs `update_compass`: truncate whole
/// turns, remap the remaining degrees through STRIP_DEGREES, subtract the
/// strip shift, then wrap a negative offset by one.
fn compass_strip_offset(camera_yaw: f32) -> f32 {
    if !camera_yaw.is_finite() {
        return 0.0;
    }
    let degrees = camera_yaw.to_degrees();
    let offset_degrees = degrees.rem_euclid(COMPASS_FULL_TURN_DEGREES); // c-226: also correct for negative angles
    let normalized = offset_degrees / COMPASS_STRIP_DEGREES;
    (normalized - COMPASS_STRIP_SHIFT).rem_euclid(1.0)
}

/// The typed compass maps [-half,+half] linearly onto [0,2*HUD_WIDTH].
/// Landmarks outside the strip are hidden; quest arrows are edge-clamped.
fn compass_marker_x(
    marker: [f32; 3],
    player: [f32; 3],
    camera_yaw: f32,
    display_width: f32,
    half_angle_degrees: f32,
    clamp_to_edge: bool,
) -> Option<f32> {
    if !camera_yaw.is_finite() || !display_width.is_finite() || display_width <= 0.0
        || !half_angle_degrees.is_finite() || half_angle_degrees <= 0.0
    {
        return None;
    }
    let dx = marker[0] - player[0];
    let dy = marker[1] - player[1];
    if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
        return None;
    }
    let bearing = dy.atan2(dx);
    // `cam.yaw` is accumulated by the camera controls and is not kept within
    // one revolution. Normalize the full difference, not just one +/- 2*pi
    // step, before applying the game's signed compass angle.
    let relative = (camera_yaw.rem_euclid(std::f32::consts::TAU) - bearing
        + std::f32::consts::PI)
        .rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let mut angle_degrees = relative.to_degrees() * COMPASS_ANGLE_SCALE;
    if clamp_to_edge {
        angle_degrees = angle_degrees.clamp(-half_angle_degrees, half_angle_degrees);
    } else if angle_degrees.abs() >= half_angle_degrees {
        return None;
    }
    Some(((angle_degrees + half_angle_degrees) / (2.0 * half_angle_degrees)) * (2.0 * display_width))
}
/// Write the original Info/justify_center_hotrect target prompt.
pub fn update_hud_prompt<M: HudTileWriter + ?Sized>(menu: &mut M, prompt: Option<&str>) {
    let parent = "HUDMainMenu/Info/justify_center_hotrect";
    set_tile_number(menu, parent, "visible", if prompt.is_some() { 1.0 } else { 0.0 });
    // c-245: the box's own string (text_box.xml default " Button Text ") is copied by its button_text child and was
    // drawn under the prompt; the prompt itself is shown by justify_center_text below, so blank the placeholder.
    if let Some(index) = menu.tile_index(parent) {
        let _ = menu.set_trait_text_index(index, "string", "");
    }
    let path = "HUDMainMenu/Info/justify_center_hotrect/justify_center_text";
    if let Some(index) = menu.tile_index(path) {
        let visible = prompt.is_some();
        let _ = menu.set_trait_index(index, "visible", MenuValue::Number(if visible { 1.0 } else { 0.0 }));
        if let Some(text) = prompt {
            let _ = menu.set_trait_text_index(index, "string", text);
            let _ = menu.set_trait_index(index, "alpha", MenuValue::Number(255.0));
        }
    }
}
fn set_tile_number<M: HudTileWriter + ?Sized>(menu: &mut M, path: &str, name: &str, value: f64) {
    if let Some(index) = menu.tile_index(path) {
        let _ = menu.set_trait_index(index, name, MenuValue::Number(value));
    }
}
fn set_tile_text<M: HudTileWriter + ?Sized>(menu: &mut M, path: &str, value: &str) {
    if let Some(index) = menu.tile_index(path) {
        let _ = menu.set_trait_text_index(index, "string", value);
        let _ = menu.set_trait_index(index, "visible", MenuValue::Number(1.0));
        let _ = menu.set_trait_index(index, "alpha", MenuValue::Number(255.0));
    }
}
fn hide_tile<M: HudTileWriter + ?Sized>(menu: &mut M, path: &str) {
    set_tile_number(menu, path, "visible", 0.0);
}
/// Update Messages, QuestAdded and QuestStages independently; the game keeps
/// corner messages and quest notices in separate queues.
pub fn update_hud_notifications<M: HudTileWriter + ?Sized>(
    menu: &mut M,
    message: Option<&HudNotification>,
    quest: Option<&HudNotification>,
) {
    let message_text = "HUDMainMenu/Messages/justify_left_text";
    let message_icon = "HUDMainMenu/Messages/message_icon";
    let message_bracket = "HUDMainMenu/Messages/message_bracket";
    let quest_name = "HUDMainMenu/QuestReminder/QuestAdded/justify_left_text";
    let objective_text = "HUDMainMenu/QuestReminder/QuestStages/justify_left_text";
    let checkbox = "HUDMainMenu/QuestReminder/QuestStages/checkbox";
    let filled_checkbox = "HUDMainMenu/QuestReminder/QuestStages/filled_checkbox";
    for path in [message_text, message_icon, message_bracket, quest_name, objective_text, checkbox, filled_checkbox] {
        hide_tile(menu, path);
    }
    if let Some(notice) = message.filter(|notice| notice.kind == HudNotificationKind::Message) {
        set_tile_text(menu, message_text, &notice.text);
        set_tile_number(menu, message_icon, "visible", 1.0);
        set_tile_number(menu, message_icon, "alpha", 255.0);
        if !notice.icon_path.is_empty() {
            if let Some(index) = menu.tile_index(message_icon) {
                let _ = menu.set_trait_text_index(index, "filename", &notice.icon_path);
            }
        }
        set_tile_number(menu, message_bracket, "visible", 1.0);
        set_tile_number(menu, message_bracket, "alpha", 255.0);
    }
    if let Some(notice) = quest {
        match notice.kind {
            HudNotificationKind::QuestAdded => set_tile_text(menu, quest_name, &notice.text),
            HudNotificationKind::ObjectiveDisplayed => {
                set_tile_text(menu, objective_text, &notice.text);
                set_tile_number(menu, checkbox, "visible", 1.0);
                set_tile_number(menu, checkbox, "alpha", 255.0);
            }
            HudNotificationKind::ObjectiveCompleted => {
                set_tile_text(menu, objective_text, &notice.text);
                set_tile_number(menu, filled_checkbox, "visible", 1.0);
                set_tile_number(menu, filled_checkbox, "alpha", 255.0);
            }
            HudNotificationKind::Message => {}
        }
    }
}
fn add_template(
    menu: &mut MenuInstance,
    parent_path: &str,
    template_name: &str,
    warnings: &mut Vec<String>,
) -> Option<usize> {
    match menu.add_template_instance(parent_path, template_name, None) {
        Ok(index) => Some(index),
        Err(error) => {
            warnings.push(format!("HUD template '{template_name}' under '{parent_path}' skipped: {error}"));
            None
        }
    }
}

fn add_named_template_at_index(
    menu: &mut MenuInstance,
    parent_index: usize,
    template_name: &str,
    tile_name: &str,
    warnings: &mut Vec<String>,
) -> Option<usize> {
    match menu.add_template_instance_at_index(parent_index, template_name, Some(tile_name)) {
        Ok(index) => Some(index),
        Err(error) => {
            warnings.push(format!("HUD template '{template_name}' under tile index {parent_index} skipped: {error}"));
            None
        }
    }
}
fn add_repeated_named_at_index(
    menu: &mut MenuInstance,
    parent_index: usize,
    template_name: &str,
    tile_name_prefix: &str,
    count: usize,
    warnings: &mut Vec<String>,
) {
    for index in 0..count {
        let tile_name = format!("{tile_name_prefix}_{index:02}");
        if add_named_template_at_index(menu, parent_index, template_name, &tile_name, warnings).is_none() {
            break;
        }
    }
}

fn set_number(
    menu: &mut MenuInstance,
    tile_index: Option<usize>,
    trait_name: &str,
    value: f64,
    warnings: &mut Vec<String>,
) {
    if let Some(index) = tile_index {
        if !menu.set_trait_index(index, trait_name, MenuValue::Number(value)) {
            warnings.push(format!("HUD trait '{trait_name}' was not written to tile index {index}"));
        }
    }
}

fn set_text(
    menu: &mut MenuInstance,
    tile_index: Option<usize>,
    trait_name: &str,
    value: &str,
    warnings: &mut Vec<String>,
) {
    if let Some(index) = tile_index {
        if !menu.set_trait_index(index, trait_name, MenuValue::Text(value.to_owned())) {
            warnings.push(format!("HUD trait '{trait_name}' was not written to tile index {index}"));
        }
    }
}

fn update_meter<M: HudTileWriter + ?Sized>(
    menu: &mut M,
    tile_path: &str,
    mut fraction: f32,
    anchor: i32,
    minimum_images: i32,
    x_offset: i32,
) {
    let Some(total_width) = menu.trait_value(tile_path, "_totalwidth").and_then(|v| v.as_number()) else {
        return;
    };
    let Some(image_width) = menu.trait_value(tile_path, "_imagewidth").and_then(|v| v.as_number()) else {
        return;
    };
    let Some(original_x) = menu.trait_value(tile_path, "_originalx").and_then(|v| v.as_number()) else {
        return;
    };

    // UpdateMeter itself clamps to [0, 1]. Its values are converted through
    // the original x87/FISTP helper, whose default rounding mode is ties-even.
    if f64::from(fraction) > 1.0 {
        fraction = 1.0;
    } else if f64::from(fraction) < 0.0 {
        fraction = 0.0;
    }
    let width = x87_round_to_i32(total_width);
    let image = x87_round_to_i32(image_width);
    let original_x = x87_round_to_i32(original_x);
    let scale = if anchor == 2 { image.wrapping_shl(1) } else { image };
    let quotient = x87_round_to_i32(
        f64::from(width) * f64::from(fraction) / f64::from(scale),
    );
    let mut displayed_width = quotient.wrapping_mul(scale);
    let minimum_width = image.wrapping_mul(minimum_images);
    if displayed_width < minimum_width {
        displayed_width = minimum_width;
    }

    let mut position = original_x;
    if anchor == 1 {
        position = position.wrapping_sub(displayed_width);
    } else if anchor == 2 {
        position = position.wrapping_sub(displayed_width / 2);
    }
    position = position.wrapping_add(x_offset);

    let _ = menu.set_trait(
        tile_path,
        "width",
        MenuValue::Number(f64::from(displayed_width as u32)),
    );
    let _ = menu.set_trait(
        tile_path,
        "x",
        MenuValue::Number(f64::from(position)),
    );
}

fn x87_round_to_i32(value: f64) -> i32 {
    if !value.is_finite() {
        return i32::MIN;
    }
    let lower = value.floor();
    let fraction = value - lower;
    let rounded = if fraction < 0.5 {
        lower
    } else if fraction > 0.5 || lower % 2.0 != 0.0 {
        lower + 1.0
    } else {
        lower
    };
    if rounded < f64::from(i32::MIN) || rounded > f64::from(i32::MAX) {
        i32::MIN
    } else {
        rounded as i32
    }
}

#[cfg(test)]
mod hud_driver_tests {
    use super::{compass_marker_x, compass_strip_offset, create_hud, reticle_prompt_text, update_hud, HudEnv, HudInputs, HudNotification, HudNotificationKind, HudNotificationQueue};
    use crate::menu_eval::{EmptyMenuEnvironment, MenuInstance, MenuValue};
    use crate::gmst::GmstView;
    #[test]
    fn corner_message_queue_is_fifo_and_uses_supplied_clock() {
        let mut queue = HudNotificationQueue::default();
        queue.push(HudNotification::message("first", "", 1_000));
        queue.push(HudNotification::message("second", "", 500));
        assert!(queue.advance(100));
        assert_eq!(queue.current().map(|notice| notice.text.as_str()), Some("first"));
        assert!(!queue.advance(1_099));
        assert!(queue.advance(1_100));
        assert_eq!(queue.current().map(|notice| notice.text.as_str()), Some("second"));
        assert!(queue.advance(1_600));
        assert!(queue.current().is_none());
    }
    #[test]
    fn level_up_notification_uses_slevelup_gmst_string() {
        let settings = [
            ("sLevelUp", "LEVEL UP"),
            ("sLevelUpPerkCounter", "CHOOSE 1 PERK"),
            ("sLevelUpTitleText", "WELCOME TO LEVEL 2"),
        ];
        let mut pool = Vec::new();
        let mut rows = Vec::new();
        for (name, value) in settings {
            let name_offset = pool.len() as u32;
            pool.extend_from_slice(name.as_bytes());
            let value_offset = pool.len() as u32;
            pool.extend_from_slice(value.as_bytes());
            rows.push((name_offset, name.len() as u32, value_offset, value.len() as u32));
        }
        let mut bytes = b"GMS1".to_vec();
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(pool.len() as u32).to_le_bytes());
        for (name_offset, name_len, value_offset, value_len) in rows {
            bytes.extend_from_slice(&name_offset.to_le_bytes());
            bytes.extend_from_slice(&name_len.to_le_bytes());
            bytes.push(1);
            bytes.extend_from_slice(&[0, 0, 0]);
            bytes.extend_from_slice(&value_offset.to_le_bytes());
            bytes.extend_from_slice(&value_len.to_le_bytes());
        }
        bytes.extend_from_slice(&pool);
        let gmst = GmstView::parse(&bytes).unwrap();
        let notice = HudNotification::level_up(&gmst);
        assert_eq!(notice.kind, HudNotificationKind::Message);
        assert_eq!(notice.text, "LEVEL UP");
        assert_eq!(notice.duration_ms, 2_000);
    }
    #[test]
    fn reticle_prompt_uses_game_verb_for_item_and_npc_targets() {
        assert_eq!(reticle_prompt_text("Take", "Sunset Sarsaparilla"), "Take Sunset Sarsaparilla");
        assert_eq!(reticle_prompt_text("Talk", "Doc Mitchell"), "Talk Doc Mitchell");
    }
    #[test]
    fn container_reticle_prompt_uses_open_game_setting() {
        // Hand-build the exact one-entry GMS1 layout: header, 20-byte row, pool.
        let name = "sTargetTypeOpen";
        let value = "Open";
        let mut bytes = b"GMS1".to_vec();
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&((name.len() + value.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
        bytes.push(1); // string
        bytes.extend_from_slice(&[0, 0, 0]);
        bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(value.len() as u32).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(value.as_bytes());

        let gmst = GmstView::parse(&bytes).unwrap();
        let verb = gmst.get_string("sTargetTypeOpen").unwrap();
        assert_eq!(reticle_prompt_text(verb, "Dresser"), "Open Dresser");
        assert_eq!(gmst.get_string("sOpen"), None);
    }
    fn test_menu() -> MenuInstance {
        let xml = br#"
            <menu name="HUDMainMenu">
                <rect name="ActionPoints"><width>240</width><height>30</height></rect>
                <rect name="HitPoints"><width>240</width><height>30</height></rect>
                <rect name="Info">
                    <width>320</width><height>80</height>
                    <rect name="justify_center_hotrect"><width>320</width><height>18</height></rect>
                    <rect name="Subtitles"><width>320</width><height>20</height></rect>
                </rect>
                <rect name="Messages"><width>400</width><height>80</height></rect>
                <rect name="QuestReminder"><width>400</width><height>200</height>
                    <rect name="QuestStages"><width>100</width><height>50</height></rect>
                    <rect name="QuestAdded"><width>100</width><height>150</height></rect>
                </rect>
                <rect name="ReticleCenter"><width>63</width><height>75</height></rect>
                <rect name="SneakMeter"><width>356</width><height>34</height></rect>
                <rect name="RadiationMeter"><width>80</width><height>20</height></rect>
                <rect name="EnemyHealth"><width>350</width><height>52</height></rect>
                <rect name="Region_Location"><width>300</width><height>60</height></rect>
                <rect name="XPMeter"><width>512</width><height>256</height></rect>
                <rect name="BreathMeter"><width>64</width><height>64</height></rect>
                <rect name="Hotkeys"><width>300</width><height>80</height></rect>
                <rect name="Explosive_positioning_rect"><width>1</width><height>1</height></rect>
                <rect name="crippled_limb_indicator"><width>200</width><height>200</height></rect>
                <template name="template_meter">
                    <image name="meter">
                        <_totalwidth>100</_totalwidth>
                        <_imagewidth>10</_imagewidth>
                        <_originalx>100</_originalx>
                        <width>100</width>
                        <image name="fill">
                            <width><copy src="parent" trait="width"/></width>
                        </image>
                    </image>
                </template>
                <template name="template_explosive_indicator">
                    <image name="explosive_indicator">
                        <width>151</width>
                        <height>187</height>
                        <x>-75</x>
                        <y>-93</y>
                        <zoom>120</zoom>
                        <visible>1</visible>
                        <alpha>0</alpha>
                    </image>
                </template>
            </menu>
        "#
        .to_vec();
        MenuInstance::load(
            "menus\\main\\hud_main_menu.xml",
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case("menus\\main\\hud_main_menu.xml") {
                    Some((xml.clone(), "hand-built HUD test XML".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .expect("hand-built HUD XML should load")
    }

    #[test]
    fn create_hud_adds_meter_templates_and_update_changes_copied_width() {
        let mut menu = test_menu();
        let _warnings = create_hud(&mut menu, &HudEnv::default());
        assert!(menu.tile_index("HUDMainMenu/ActionPoints/meter").is_some());
        assert!(menu.tile_index("HUDMainMenu/HitPoints/meter").is_some());

        update_hud(
            &mut menu,
            &HudInputs {
                health: 50.0,
                health_max: 100.0,
                action_points: 30.0,
                action_points_max: 60.0,
                action_points_player_vcall_22c: 0,
            },
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment);
        let copied_fill = evaluated
            .iter()
            .find(|tile| tile.path == "HUDMainMenu/ActionPoints/meter/fill")
            .expect("meter's dependent fill child should exist");
        assert_eq!(copied_fill.width.as_ref().and_then(MenuValue::as_number), Some(50.0));
    }

    #[test]
    fn create_hud_sets_meter_y_for_nonzero_render_target() {
        let mut menu = test_menu();
        let env = HudEnv {
            screen_w: 960.0,
            screen_h: 544.0,
            bracket_w: 15,
            bracket_h: 15,
        };
        let _warnings = create_hud(&mut menu, &env);
        let ap_meter_y = menu
            .trait_value("HUDMainMenu/ActionPoints/meter", "y")
            .and_then(|value| value.as_number());
        let hp_meter_y = menu
            .trait_value("HUDMainMenu/HitPoints/meter", "y")
            .and_then(|value| value.as_number());
        assert_eq!(ap_meter_y, Some(41.0));
        assert_eq!(hp_meter_y, Some(41.0));
        assert_eq!(menu.trait_value("HUDMainMenu/ActionPoints", "x").and_then(|value| value.as_number()), Some(1454.0));
        assert_eq!(menu.trait_value("HUDMainMenu/HitPoints", "x").and_then(|value| value.as_number()), Some(40.0));
        assert_eq!(menu.trait_value("HUDMainMenu/ActionPoints", "y").and_then(|value| value.as_number()), Some(900.0));
        assert_eq!(menu.trait_value("HUDMainMenu/HitPoints", "y").and_then(|value| value.as_number()), Some(900.0));
    }
    #[test]
    fn create_hud_places_xp_breath_and_explosive_tiles_like_native_create() {
        let mut menu = test_menu();
        let env = HudEnv {
            screen_w: 960.0,
            screen_h: 544.0,
            bracket_w: 15,
            bracket_h: 15,
        };
        let _warnings = create_hud(&mut menu, &env);

        // 960x544 scales to the native 1694x960 HUD coordinate space.
        assert_eq!(menu.trait_value("HUDMainMenu/XPMeter", "x").and_then(|v| v.as_number()), Some(1274.0));
        assert_eq!(menu.trait_value("HUDMainMenu/XPMeter", "y").and_then(|v| v.as_number()), Some(650.0));
        assert_eq!(menu.trait_value("HUDMainMenu/XPMeter", "user7").and_then(|v| v.as_number()), Some(650.0));

        // BreathMeter uses SneakMeter.y + 0x01072310 (80), not XPMeter's edge formula.
        assert_eq!(menu.trait_value("HUDMainMenu/BreathMeter", "x").and_then(|v| v.as_number()), Some(847.0));
        assert_eq!(menu.trait_value("HUDMainMenu/BreathMeter", "y").and_then(|v| v.as_number()), Some(110.0));

        assert_eq!(menu.trait_value("HUDMainMenu/Explosive_positioning_rect", "x").and_then(|v| v.as_number()), Some(847.0));
        assert_eq!(menu.trait_value("HUDMainMenu/Explosive_positioning_rect", "y").and_then(|v| v.as_number()), Some(480.0));
        for index in 0..6 {
            let path = format!("HUDMainMenu/Explosive_positioning_rect/explosive_indicator_{index:02}");
            assert!(menu.tile_index(&path).is_some(), "missing {path}");
            assert_eq!(menu.trait_value(&path, "x").and_then(|v| v.as_number()), Some(-75.0));
            assert_eq!(menu.trait_value(&path, "y").and_then(|v| v.as_number()), Some(-93.0));
        }
        assert!(menu.tile_index("HUDMainMenu/Explosive_positioning_rect/explosive_indicator_06").is_none());
    }
    #[test]
    fn create_hud_places_info_and_subtitles_above_the_bottom_bracket() {
        let mut menu = test_menu();
        let env = HudEnv {
            screen_w: 960.0,
            screen_h: 544.0,
            bracket_w: 15,
            bracket_h: 15,
        };
        let _warnings = create_hud(&mut menu, &env);
        // The game uses a 1694x960 HUD coordinate space for a 960x544 target.
        let info_x = menu.trait_value("HUDMainMenu/Info", "x").and_then(|v| v.as_number());
        let info_y = menu.trait_value("HUDMainMenu/Info", "y").and_then(|v| v.as_number());
        assert_eq!(info_x, Some(687.0));
        assert_eq!(info_y, Some(820.0));
        assert_eq!(menu.trait_value("HUDMainMenu/Info", "locus").and_then(|v| v.as_number()), Some(1.0));

        let subtitles_y = menu.trait_value("HUDMainMenu/Info/Subtitles", "y").and_then(|v| v.as_number());
        assert_eq!(subtitles_y, Some(750.0));
        let subtitles_x = menu.trait_value("HUDMainMenu/Info/Subtitles", "x").and_then(|v| v.as_number());
        assert_eq!(subtitles_x, Some(687.0));
        assert_eq!(menu.trait_value("HUDMainMenu/Messages", "x").and_then(|v| v.as_number()), Some(45.0));
        assert_eq!(menu.trait_value("HUDMainMenu/RadiationMeter", "y").and_then(|v| v.as_number()), Some(30.0));
        assert_eq!(menu.trait_value("HUDMainMenu/EnemyHealth", "x").and_then(|v| v.as_number()), Some(672.0));
        assert_eq!(menu.trait_value("HUDMainMenu/Region_Location", "x").and_then(|v| v.as_number()), Some(25.0));
        assert_eq!(menu.trait_value("HUDMainMenu/Region_Location", "y").and_then(|v| v.as_number()), Some(55.0));
        assert_eq!(menu.trait_value("HUDMainMenu/XPMeter", "x").and_then(|v| v.as_number()), Some(1274.0)); // c-250: V1 ports create_hotkeys_xp_breath_explosives (XPMeter beside Hotkeys);
        assert_eq!(menu.trait_value("HUDMainMenu/Hotkeys", "locus").and_then(|v| v.as_number()), Some(1.0));
        assert_eq!(menu.trait_value("HUDMainMenu/Explosive_positioning_rect", "x").and_then(|v| v.as_number()), Some(847.0));
        assert_eq!(menu.trait_value("HUDMainMenu/Explosive_positioning_rect", "y").and_then(|v| v.as_number()), Some(480.0));
        assert_eq!(menu.trait_value("HUDMainMenu/crippled_limb_indicator", "x").and_then(|v| v.as_number()), Some(1464.0));
        assert_eq!(menu.trait_value("HUDMainMenu/crippled_limb_indicator", "y").and_then(|v| v.as_number()), Some(130.0));
        let bottom_safe_edge = 960.0 - 2.0 * f64::from(env.bracket_h);
        assert!(info_y.unwrap() + 80.0 < bottom_safe_edge);

        assert_eq!(menu.trait_value("HUDMainMenu/QuestReminder", "x").and_then(|v| v.as_number()), Some(45.0));
        assert_eq!(menu.trait_value("HUDMainMenu/QuestReminder", "y").and_then(|v| v.as_number()), Some(200.0));
        assert_eq!(menu.tile_index("HUDMainMenu/QuestReminder/QuestAdded").is_some(), true);
        assert_eq!(menu.tile_index("HUDMainMenu/QuestReminder/QuestStages").is_some(), true);
    }
    #[test]
    fn compass_strip_offset_matches_four_cardinal_headings() {
        let headings = [
            0.0,
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
            std::f32::consts::PI * 1.5,
        ];
        let expected = [0.5, 0.75, 0.0, 0.25];
        for (heading, expected) in headings.into_iter().zip(expected) {
            assert!((compass_strip_offset(heading) - expected).abs() < 0.0001);
        }
    }

    #[test]
    fn compass_landmark_ahead_is_centered_and_behind_is_hidden() {
        let player = [0.0, 0.0, 0.0];
        let center = compass_marker_x([100.0, 0.0, 0.0], player, 0.0, 85.0, 70.0, false);
        let behind = compass_marker_x([-100.0, 0.0, 0.0], player, 0.0, 85.0, 70.0, false);
        assert_eq!(center, Some(85.0));
        assert_eq!(behind, None);
    }
}
#[cfg(test)]
mod compass_side_tests {
    use super::*;
    #[test]
    fn marker_thirty_degrees_right_is_visible_tracks_turns_and_wraps_yaw() {
        // Looking along +Y (maths yaw = pi/2); +X is camera-right.
        let yaw = std::f32::consts::FRAC_PI_2;
        let width = 85.0;
        let centre = width; // [-70,+70] degrees maps to [0, 2*width]
        let marker = [50.0, 86.60254, 0.0]; // 30 degrees to the right of +Y
        let right = compass_marker_x(marker, [0.0; 3], yaw, width, 70.0, false).unwrap();
        let expected = centre + width * (30.0 / 70.0);
        assert!((right - expected).abs() < 0.01, "right marker x={right}, expected {expected}");

        // The game camera turns right by decreasing yaw; the marker must move left.
        let after_turn = compass_marker_x(marker, [0.0; 3], yaw - 0.2, width, 70.0, false).unwrap();
        assert!(after_turn < right, "turning right moved the marker from {right} to {after_turn}");

        // Main-loop camera yaw is unbounded, so multiple full turns must preserve the bearing.
        let after_full_turns = compass_marker_x(
            marker, [0.0; 3], yaw + std::f32::consts::TAU * 3.0, width, 70.0, false,
        ).unwrap();
        assert!((after_full_turns - right).abs() < 0.01, "multi-turn yaw changed x from {right} to {after_full_turns}");

        let behind = compass_marker_x([0.0, -100.0, 0.0], [0.0; 3], yaw, width, 70.0, false);
        assert_eq!(behind, None, "a marker behind the camera must be hidden");
    }
}
