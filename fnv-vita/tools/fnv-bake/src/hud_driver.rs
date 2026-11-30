//! Engine-side HUDMainMenu construction and HP/AP meter updates.
//!
//! This is deliberately limited to the HUD creation operations that can be
//! represented by the retained menu tree and to UpdateActorValue values 0x0c
//! and 0x10. It does not emulate the HUD's external scene objects or EXE/INI
//! globals.

use crate::menu_eval::{MenuInstance, MenuValue};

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

/// Construct the HP/AP-related portion of the HUDMainMenu tile tree.
///
/// The order and template names follow nv-rs `create_action_points` and
/// `create_hit_points`. A `None` alternate tile name is intentional: the
/// original `create_render` helper passes a null alternate-name argument.
/// Warnings describe engine state that cannot be represented from MenuInstance
/// alone; the tree instances and the trait writes that are directly supported
/// by the supplied XML are still applied.
pub fn create_hud(menu: &mut MenuInstance) -> Vec<String> {
    let mut warnings = Vec::new();

    if !menu.set_trait(
        "HUDMainMenu",
        "visible",
        MenuValue::Number(1.0),
    ) {
        warnings.push("HUDMainMenu root tile not found; root visibility was not set".to_owned());
    }
    for parent in [ACTION_POINTS_PATH, HIT_POINTS_PATH] {
        if !menu.set_trait(parent, "locus", MenuValue::Number(1.0)) {
            warnings.push(format!("HUD container '{parent}' not found; locus was not set"));
        }
    }

    // create_action_points: offsets 0xd4, 0x44, 0x48, 0x58, 0x4c, 0x50, 0x54.
    let ap_right_bracket = add_template(menu, ACTION_POINTS_PATH, "template_right_bracket", &mut warnings);
    set_number(menu, ap_right_bracket, "x", -0x25 as f64, &mut warnings);
    set_number(menu, ap_right_bracket, "brightness", 0xff as f64, &mut warnings);

    // Slot 0x44 is the meter UpdateActorValue(0x0c) actually addresses.
    let ap_actor_value_meter = add_template(menu, ACTION_POINTS_PATH, "template_meter", &mut warnings);
    set_number(menu, ap_actor_value_meter, "_originalx", 0x146 as f64, &mut warnings);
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
    set_number(menu, ap_secondary_meter, "zoom", 200.0, &mut warnings);
    set_text(menu, ap_secondary_meter, "filename", VATS_BAR_TEXTURE, &mut warnings);
    set_number(menu, ap_secondary_meter, "brightness", 0xaf as f64, &mut warnings);

    let ap_meter_background = add_template(menu, ACTION_POINTS_PATH, "template_meter_background", &mut warnings);
    // SetBrightness(role=4) writes 0x2c and then 100; the final value wins.
    set_number(menu, ap_meter_background, "brightness", 100.0, &mut warnings);

    // create_hit_points: offsets 0xd0, 0x2c, 0x30, 0x40, 0x34, 0x38, 0x3c.
    let hp_left_bracket = add_template(menu, HIT_POINTS_PATH, "template_left_bracket", &mut warnings);
    set_number(menu, hp_left_bracket, "brightness", 0xff as f64, &mut warnings);

    // Slot 0x2c is the tile UpdateActorValue(0x10) actually addresses.
    let hp_actor_value_meter = add_template(menu, HIT_POINTS_PATH, "template_meter", &mut warnings);
    set_number(menu, hp_actor_value_meter, "_originalx", 0x14 as f64, &mut warnings);
    set_number(menu, hp_actor_value_meter, "brightness", 0xaf as f64, &mut warnings);

    let hp_text = add_template(menu, HIT_POINTS_PATH, "template_justify_right_text", &mut warnings);
    set_number(menu, hp_text, "x", 0x35 as f64, &mut warnings);
    set_number(menu, hp_text, "y", 8.0, &mut warnings);
    set_number(menu, hp_text, "brightness", 0xff as f64, &mut warnings);

    let compass_window = add_template(menu, HIT_POINTS_PATH, "template_compass_window", &mut warnings);
    let mut compass_groups = Vec::new();
    if let Some(parent_index) = compass_window {
        for (y, depth) in [(0x1e, 4), (0x1e, 3), (10, 2)] {
            let group = add_template_at_index(
                menu,
                parent_index,
                "template_compass_icon_group",
                &mut warnings,
            );
            set_number(menu, group, "y", y as f64, &mut warnings);
            set_number(menu, group, "depth", depth as f64, &mut warnings);
            compass_groups.push(group);
        }
    }

    // create_hit_points' fixed compass children: 10 quest, one player, 10 markers.
    // Group slots are kept as indices so the duplicate XML child names do not
    // collapse onto the first compass_icon_group path.
    if let Some(Some(marker_group)) = compass_groups.first() {
        add_repeated_at_index(menu, *marker_group, "template_compass_icon_marker", 10, &mut warnings);
    }
    if let Some(Some(quest_group)) = compass_groups.get(1) {
        add_repeated_at_index(menu, *quest_group, "template_compass_icon_quest", 10, &mut warnings);
        let _ = add_template_at_index(menu, *quest_group, "template_compass_icon_player", &mut warnings);
    }
    if matches!(compass_groups.get(2), Some(Some(_))) {
        warnings.push(
            "compass_npc_icon instances skipped: their count is read from engine setting 0x011d32d0, which create_hud does not receive".to_owned(),
        );
    }

    warnings.push(
        "screen/bracket-dependent HUD geometry is not applied: Create reads screen and bracket dimensions plus EXE globals (including 0x0101db88, 0x01021928, 0x0101de30, 0x010240b0, and 0x010733ec); those runtime values are not exposed by MenuInstance".to_owned(),
    );
    warnings.push(
        "ActionPoints label text from setting 0x011d4da4 and CNDArrows x/y/height/visibility are not written; the source obtains the label and arrow geometry from engine settings and tile dimensions".to_owned(),
    );
    warnings.push(
        "compass display width, half-angle, and scene construction are not represented in MenuInstance; nv-rs stores compass fields at HUD offsets 0x210/0x214/0x218 and calls create_scene".to_owned(),
    );
    warnings.push(
        "other Create sections are outside this HP/AP pass: create_radiation_enemy_quest, create_region_reticle_sneak_messages, create_info_subtitles, create_hotkeys_xp_breath_explosives, create_crippled_limbs, and create_ddt_and_hardcore".to_owned(),
    );
    warnings
}

/// Apply the original UpdateActorValue branches for actor values 0x0c and 0x10.
///
/// Important: the original's tile-slot routing is preserved even though it
/// appears counterintuitive: 0x0c writes the meter in ActionPoints (slot 7 / +0x44),
/// while 0x10 writes the meter in HitPoints (menu +0x2c).
pub fn update_hud(menu: &mut MenuInstance, inputs: &HudInputs) {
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

fn add_template_at_index(
    menu: &mut MenuInstance,
    parent_index: usize,
    template_name: &str,
    warnings: &mut Vec<String>,
) -> Option<usize> {
    match menu.add_template_instance_at_index(parent_index, template_name, None) {
        Ok(index) => Some(index),
        Err(error) => {
            warnings.push(format!("HUD template '{template_name}' under tile index {parent_index} skipped: {error}"));
            None
        }
    }
}

fn add_repeated_at_index(
    menu: &mut MenuInstance,
    parent_index: usize,
    template_name: &str,
    count: usize,
    warnings: &mut Vec<String>,
) {
    for _ in 0..count {
        if add_template_at_index(menu, parent_index, template_name, warnings).is_none() {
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

fn update_meter(
    menu: &mut MenuInstance,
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
    use super::{create_hud, update_hud, HudInputs};
    use crate::menu_eval::{EmptyMenuEnvironment, MenuInstance, MenuValue};

    fn test_menu() -> MenuInstance {
        let xml = br#"
            <menu name="HUDMainMenu">
                <rect name="ActionPoints"><width>240</width><height>30</height></rect>
                <rect name="HitPoints"><width>240</width><height>30</height></rect>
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
        let _warnings = create_hud(&mut menu);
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
}
