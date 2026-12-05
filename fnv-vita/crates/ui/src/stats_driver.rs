//! c-289: Pip-Boy STATS page driver for menus\main\stats_menu.xml, after native
//! StatsMenu (nv-rs statsmenu.rs: stats_menu_create 007dd... / update_actor_value /
//! special_update_fn / skills_update_fn / SetCurrentPage). Writes exactly what the
//! native code writes; the XML does the layout.
//!
//! Sources (all from the original): tile slots `menu + 0x90 + 4*id` = the XML
//! `<id>`; trait 0x1004.. = user0..; format strings, template names and the body
//! part names are read from FalloutNV.exe .rdata/.data (see context c-289); GMST
//! labels by name (exe static initialisers → sStats* names); actor-value names
//! from the AVIF records (`fnv-bake av-names` → avnames.txt).
use crate::inventory_driver::{create_list_rows, update_list_rows, ListRowData, ListRows};
use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

/// ActorValue sections (exe 0066ec10 / 0066ecf0): SPECIAL = 5.., 7 values; skills = 0x20.., 14 values.
const SPECIAL_FIRST: usize = 5;
const SPECIAL_COUNT: usize = 7;
const SKILL_FIRST: usize = 0x20;
const SKILL_COUNT: usize = 14;
/// AV info flag 0x2000 (exe actor-value init table, nv-rs actorvalue.rs): only Big Guns (0x21).
const AV_HIDDEN_FROM_STATS: [usize; 1] = [0x21];
const AV_ACTION_POINTS: usize = 0x0c;
const AV_HEALTH: usize = 0x10;
const AV_XP: usize = 0x18;
const AV_LIMB_FIRST: usize = 0x19; // head .. right leg = 0x19..=0x1e
/// FalloutNV.exe 011a0a80 + 4*value (body part names).
const LIMB_NAMES: [&str; 6] = ["head", "torso", "left_arm", "right_arm", "left_leg", "right_leg"];
/// Tile ids (stats_menu.xml <id>) the native code addresses.
const ID_FACE: i32 = 24;
const ID_TITLE: i32 = 39;
const ID_CND: i32 = 28;
const ID_RAD: i32 = 29;
const ID_RAD_RESIST_LABEL: i32 = 44;
const ID_NO_EFFECTS: i32 = 45;
const ID_TABS: [i32; 5] = [0, 1, 2, 3, 4];
const ID_HEADER: [(i32, &str); 4] = [(40, "sStatsLVLAbbrev"), (41, "sStatsHP"), (42, "sStatsAP"), (43, "sStatsXP")];
const LIST_TEMPLATE: &str = "stats_list_template";

/// Player values the page shows. `base`/`current` are indexed by actor value.
pub struct StatsInputs<'a> {
    pub base: &'a [f32],
    pub current: &'a [f32],
    pub level: u32,
    /// XP needed for the next level; None at the level cap (shows sStatsXPMax).
    pub xp_required: Option<u32>,
    /// AV display names by index (AVIF FULL, else script name).
    pub av_names: &'a [String],
    /// A kind-0xa effect is active (face_10); the native check, see fn_007dfe40.
    pub face_effect_active: bool,
}

pub struct StatsMenuBindings {
    root: usize,
    face: Option<usize>,
    limbs: [(Option<usize>, Option<usize>); 6],
    special: ListRows,
    special_values: Vec<usize>,
    special_visible: usize,
    special_container: Option<usize>,
    skills: ListRows,
    skill_values: Vec<usize>,
    skill_visible: usize,
    skill_container: Option<usize>,
}

fn tile_by_id(menu: &mut MenuInstance, environment: &dyn MenuEnvironment, id: i32) -> Option<usize> {
    menu.evaluate(environment)
        .iter()
        .position(|tile| tile.traits.get("id").and_then(MenuValue::as_number) == Some(f64::from(id)))
}

fn gmst(environment: &dyn MenuEnvironment, name: &str) -> String {
    environment.resolve_game_string(&format!("-{name}")).unwrap_or_default()
}

fn value(values: &[f32], index: usize) -> f32 {
    values.get(index).copied().unwrap_or(0.0)
}

/// Native StatsMenu::Create: labels, list boxes, then UpdateAllActorValues.
pub fn create_stats_menu(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    inputs: &StatsInputs<'_>,
) -> Result<(StatsMenuBindings, Vec<String>), String> {
    let root = menu.tile_index("StatsMenu").ok_or("StatsMenu root not found")?;
    let tiles = menu.evaluate(environment).to_vec();
    let by_id = |id: i32| tiles.iter().position(|t| t.traits.get("id").and_then(MenuValue::as_number) == Some(f64::from(id)));
    let path_of = |id: i32| by_id(id).map(|i| tiles[i].path.clone());
    // Strings the native code writes once (setting → tile string / title).
    let mut writes: Vec<(usize, &str, String)> = Vec::new();
    if let Some(i) = by_id(ID_TITLE) { writes.push((i, "string", gmst(environment, "sStats"))); }
    for (id, name) in [(ID_CND, "sStatsCNDAbbrev"), (ID_RAD, "sStatsRADAbbrev"), (ID_RAD_RESIST_LABEL, "sStatsRadResist"), (ID_NO_EFFECTS, "sStatsNoEffects")] {
        if let Some(i) = by_id(id) { writes.push((i, "string", gmst(environment, name))); }
    }
    for (id, name) in ID_TABS.iter().zip(["sStatsStatus", "sStatsSpecial", "sStatsSkills", "sStatsPerks", "sStatsGeneral"]) {
        if let Some(i) = by_id(*id) { writes.push((i, "string", gmst(environment, name))); }
    }
    for (id, name) in ID_HEADER {
        if let Some(i) = by_id(id) { writes.push((i, "_Title", gmst(environment, name))); }
    }
    for (index, name, text) in writes {
        menu.set_trait_index(index, name, MenuValue::Text(text));
    }
    menu.set_trait_index(root, "user9", MenuValue::Text(gmst(environment, "sStatsCrippled")));
    menu.set_trait_index(root, "user10", MenuValue::Text(gmst(environment, "sStatsEFFAbbrev")));
    menu.set_trait_index(root, "user0", MenuValue::Number(0.0)); // page 0 (SetCurrentPage)

    let mut warnings = Vec::new();
    let special_ids: Vec<usize> = (SPECIAL_FIRST..SPECIAL_FIRST + SPECIAL_COUNT).collect();
    let skill_ids: Vec<usize> = (SKILL_FIRST..SKILL_FIRST + SKILL_COUNT)
        .filter(|av| !AV_HIDDEN_FROM_STATS.contains(av))
        .collect();
    let special_path = path_of(6).ok_or("stats_special_container (id 6) not found")?;
    let skills_path = path_of(7).ok_or("stats_skills_container (id 7) not found")?;
    let (special, w) = create_list_rows(menu, &special_path, LIST_TEMPLATE, special_ids.len(), environment)?;
    warnings.extend(w);
    let (skills, w) = create_list_rows(menu, &skills_path, LIST_TEMPLATE, skill_ids.len(), environment)?;
    // ListBox shows _number_of_visible_items rows (XML); the rest scroll.
    let evaluated = menu.evaluate(environment).to_vec();
    let number = |index: usize, name: &str| evaluated.get(index).and_then(|t| t.traits.get(name)).and_then(MenuValue::as_number);
    let fit = |path: &str, rows: &ListRows| -> usize {
        let (Some(container), Some(&first)) = (menu_index(&evaluated, path), rows.row_roots.first()) else { return rows.row_roots.len() };
        let _ = first;
        number(container, "_number_of_visible_items").filter(|n| *n >= 1.0).map_or(rows.row_roots.len(), |n| (n as usize).min(rows.row_roots.len()))
    };
    let special_visible = fit(&special_path, &special);
    let skill_visible = fit(&skills_path, &skills);
    warnings.extend(w);
    let face = tile_by_id(menu, environment, ID_FACE);
    let mut limbs = [(None, None); 6];
    for (slot, limb) in limbs.iter_mut().enumerate() {
        let image = 0x0c + 2 * slot as i32;
        *limb = (tile_by_id(menu, environment, image), tile_by_id(menu, environment, image + 1));
    }
    let mut bindings = StatsMenuBindings {
        root,
        face,
        limbs,
        special,
        special_values: special_ids,
        special_visible,
        special_container: menu.tile_index(&special_path),
        skills,
        skill_values: skill_ids,
        skill_visible,
        skill_container: menu.tile_index(&skills_path),
    };
    update_stats_menu(menu, &mut bindings, inputs);
    Ok((bindings, warnings))
}

/// Native SetCurrentPage: the menu tile's user0 is the page (0..=4).
pub fn set_stats_page(menu: &mut MenuInstance, bindings: &StatsMenuBindings, page: u32) {
    if page <= 4 {
        menu.set_trait_index(bindings.root, "user0", MenuValue::Number(f64::from(page)));
    }
}

/// Native UpdateAllActorValues (HP, AP, XP, limbs, SPECIAL, skills).
pub fn update_stats_menu(menu: &mut MenuInstance, bindings: &mut StatsMenuBindings, inputs: &StatsInputs<'_>) {
    let root = bindings.root;
    let pair = |av: usize| format!("{}/{}", value(inputs.current, av) as i32, value(inputs.base, av) as i32);
    menu.set_trait_index(root, "user5", MenuValue::Text(pair(AV_HEALTH)));
    menu.set_trait_index(root, "user6", MenuValue::Text(pair(AV_ACTION_POINTS)));
    let xp = match inputs.xp_required {
        Some(required) => format!("{}/{}", value(inputs.current, AV_XP) as i32, required),
        None => String::new(),
    };
    menu.set_trait_index(root, "user7", MenuValue::Text(xp));
    menu.set_trait_index(root, "user8", MenuValue::Number(f64::from(inputs.level)));

    // Face (fn_007dfe40): 10 under the special effect, else the missing-health fifth, 0..=4.
    let base_health = value(inputs.base, AV_HEALTH);
    let face = if inputs.face_effect_active {
        10
    } else if base_health > 0.0 {
        (((base_health - value(inputs.current, AV_HEALTH)) / base_health * 5.0) as i32).clamp(0, 4)
    } else {
        0
    };
    if let Some(tile) = bindings.face {
        menu.set_trait_index(tile, "filename", MenuValue::Text(format!("Interface\\Stats\\face_{face:02}.dds")));
    }
    for (slot, (image, meter)) in bindings.limbs.iter().enumerate() {
        let fraction = value(inputs.current, AV_LIMB_FIRST + slot) / 100.0;
        let file = if fraction > 0.0 {
            format!("Interface\\Stats\\{}.dds", LIMB_NAMES[slot])
        } else {
            format!("Interface\\Stats\\{}_broken.dds", LIMB_NAMES[slot])
        };
        if let Some(tile) = image { menu.set_trait_index(*tile, "filename", MenuValue::Text(file)); }
        if let Some(tile) = meter { menu.set_trait_index(*tile, "_Value", MenuValue::Number(f64::from(fraction))); }
    }
    fill_rows(menu, &bindings.special, &bindings.special_values, bindings.special_visible, bindings.special_container, inputs, false);
    fill_rows(menu, &bindings.skills, &bindings.skill_values, bindings.skill_visible, bindings.skill_container, inputs, true);
}

/// special_update_fn / skills_update_fn: user1 = clamped current value; user0/user2 =
/// the (+)/(-) marker when the value differs from the base.
/// Skills: the caller adds the AV_DERIVE_SKILL term (modified - unmodified SPECIAL) to `current`
/// (c-298, game::actor_values::derive_skill); the marker difference is current - base.
fn fill_rows(menu: &mut MenuInstance, rows: &ListRows, avs: &[usize], visible: usize, container: Option<usize>, inputs: &StatsInputs<'_>, skills: bool) {
    let names: Vec<String> = avs.iter().map(|&av| inputs.av_names.get(av).cloned().unwrap_or_default()).collect();
    let entries: Vec<ListRowData<'_>> = names.iter().map(|name| ListRowData { name, count: 1 }).collect();
    update_list_rows(menu, rows, &entries, None);
    for &row in rows.row_roots.iter().skip(visible) {
        menu.set_trait_index(row, "visible", MenuValue::Number(0.0));
    }
    // UpdateAllActorValues clears the container's user0; show_change sets it (any (+)/(-) row widens the list).
    let mut any_change = false;
    for (slot, &av) in avs.iter().enumerate() {
        let Some(&row) = rows.row_roots.get(slot) else { break };
        // GetClampedActorValue (exe 0066ef20 + 0066f... clamp): AV flag 0x10 (skills) → 0..100,
        // flag 0x8 with 0x8000 (SPECIAL) → 1..10; then floor (00406ce0) and ftol.
        let (low, high) = if skills { (0.0, 100.0) } else { (1.0, 10.0) };
        let current = value(inputs.current, av).min(high).max(low).floor() as i32;
        let base = value(inputs.base, av) as i32;
        menu.set_trait_index(row, "user1", MenuValue::Number(f64::from(current)));
        let change = current - base;
        menu.set_trait_index(row, "user0", MenuValue::Number(if change != 0 { 1.0 } else { 0.0 }));
        any_change |= change != 0;
        if change != 0 {
            menu.set_trait_index(row, "user2", MenuValue::Text(if change > 0 { "(+)" } else { "(-)" }.to_owned()));
        }
    }
    if let Some(container) = container {
        menu.set_trait_index(container, "user0", MenuValue::Number(if any_change { 1.0 } else { 0.0 }));
    }
}

fn menu_index(tiles: &[crate::menu_eval::EvaluatedTile], path: &str) -> Option<usize> {
    tiles.iter().position(|tile| tile.path == path)
}

/// Textures the native code sets at run time (exe formats face_%02d / %s / %s_broken),
/// for the UI baker: the XML alone does not name them.
pub fn code_set_texture_paths() -> Vec<String> {
    let mut paths: Vec<String> = [0, 1, 2, 3, 4, 10].iter().map(|face| format!("Interface\\Stats\\face_{face:02}.dds")).collect();
    for limb in LIMB_NAMES {
        paths.push(format!("Interface\\Stats\\{limb}.dds"));
        paths.push(format!("Interface\\Stats\\{limb}_broken.dds"));
    }
    paths
}
