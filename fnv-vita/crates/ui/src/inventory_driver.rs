//! InventoryMenu runtime writes layered over the original menu XML.
//!
//! The original game creates list rows with ListBox<ItemChange *>::Initialize
//! using the `IM_InventoryListTemplate` XML template. This driver mirrors that
//! observable operation with MenuInstance::add_template_instance. The menu XML
//! remains authoritative for geometry, art, fonts and child structure.
//!
//! The vanilla InventoryMenu constructor addresses 23 root tiles; the list
//! container is root slot +0x38 and the tab line is +0x5c. Its five tabs are
//! Weapons, Apparel, Aid, Misc. and Ammo. See nv-rs
//! crates/engine-fallout-interface/src/units/fallout_interface/inventorymenu.rs
//! (`finish_create`, `InventoryMenu::Create`).
//!
//! The vanilla engine populates many item-specific traits through native
//! functions that are not part of this renderer. We bind the stable row data
//! (display name and stack count) while leaving art and marker assets in XML
//! tile names. Missing optional bindings are reported as warnings, not guessed.
use crate::menu_eval::{EvaluatedTile, MenuEnvironment, MenuInstance, MenuValue};
use crate::hud_driver::HudTileWriter;
pub const INVENTORY_MENU_FILE: &str = "menus\\main\\inventory_menu.xml";
pub const INVENTORY_LIST_PATH: &str =
    "InventoryMenu/GLOW_BRANCH/IM_MainRect/IM_InventoryList";
pub const INVENTORY_TABLINE_PATH: &str = "InventoryMenu/GLOW_BRANCH/IM_Tabline";
pub const INVENTORY_BUTTON_RECT_PATH: &str =
    "InventoryMenu/GLOW_BRANCH/IM_MainRect/IM_ButtonRect";
pub const INVENTORY_PLAYER_HEADER_PATH: &str =
    "InventoryMenu/GLOW_BRANCH/IM_MainRect/IM_HeadlineRect";
const PLAYER_HEADER_ROOT_NAMES: [&str; 5] = [
    "IM_Headline_PlayerHPInfo",
    "IM_Headline_PlayerDRInfo",
    "IM_Headline_PlayerDTInfo",
    "IM_Headline_PlayerWGInfo",
    "IM_Headline_PlayerCapsInfo",
];
pub const INVENTORY_ROW_TEMPLATE: &str = "IM_InventoryListTemplate";
pub const INVENTORY_TAB_TEMPLATE: &str = "TabButtonTemplate";
pub const MAX_VISIBLE_ROWS: usize = 14;
/// Native InventoryMenu::finish_create label slots, in object-offset order:
/// weapons' DAM/DPS/WG, then apparel's DR/DT.
/// MenuEnvironment expects the entity spelling after `&` and before `;`.
const INVENTORY_HEADER_GMST_ENTITIES: [&str; 5] = [
    "-sInventoryDamage",
    "-sInventoryDamagePerSecond",
    "-sInventoryWeightUpper",
    "-sInventoryDamageResistance",
    "-sInventoryDamageThreshold",
];
const ITEM_STATS_CARD_COUNT: usize = 13;
const ITEM_STATS_CARD_NAMES: [&str; ITEM_STATS_CARD_COUNT] = [
    "DamageResistInfo",
    "DPSInfo",
    "WeightInfo",
    "ValueInfo",
    "ConditionInfo",
    "AmmoInfo",
    "EffectsInfo",
    "ModInfoOne",
    "ModInfoTwo",
    "ModInfoThree",
    "StrengthReqInfo",
    "DAMInfo",
    "DamageThresholdInfo",
];
const ITEM_STATS_WEIGHT: usize = 2;
const ITEM_STATS_VALUE: usize = 3;
const ITEM_STATS_DAMAGE_RESISTANCE: usize = 0;
const ITEM_STATS_CONDITION: usize = 4;
const ITEM_STATS_EFFECTS: usize = 6;
const ITEM_STATS_DPS: usize = 1;
const ITEM_STATS_DAM: usize = 11;
const ITEM_STATS_DAMAGE_THRESHOLD: usize = 12;
#[derive(Debug, Clone, Copy)]
struct ItemStatsBindings {
    roots: [Option<usize>; ITEM_STATS_CARD_COUNT],
    display_height: Option<f64>,
    condition_meter: Option<usize>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryTab {
    Weapons,
    Apparel,
    Aid,
    Misc,
    Ammo,
}

impl InventoryTab {
    pub const ALL: [Self; 5] = [
        Self::Weapons,
        Self::Apparel,
        Self::Aid,
        Self::Misc,
        Self::Ammo,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Weapons => "Weapons",
            Self::Apparel => "Apparel",
            Self::Aid => "Aid",
            Self::Misc => "Misc.",
            Self::Ammo => "Ammo",
        }
    }

    /// The XML tile is named `Misc`; the visible tab caption includes a period.
    pub const fn tile_name(self) -> &'static str {
        match self {
            Self::Weapons => "Weapons",
            Self::Apparel => "Apparel",
            Self::Aid => "Aid",
            Self::Misc => "Misc",
            Self::Ammo => "Ammo",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Weapons => Self::Apparel,
            Self::Apparel => Self::Aid,
            Self::Aid => Self::Misc,
            Self::Misc => Self::Ammo,
            Self::Ammo => Self::Weapons,
        }
    }

    pub const fn previous(self) -> Self {
        match self {
            Self::Weapons => Self::Ammo,
            Self::Apparel => Self::Weapons,
            Self::Aid => Self::Apparel,
            Self::Misc => Self::Aid,
            Self::Ammo => Self::Misc,
        }
    }
}
/// Vanilla inventory tab names in their left-to-right menu order.
/// The first tuple member is the concrete child tile name; the second is the
/// text passed to the tab's text tile (Misc has a trailing period).
pub const INVENTORY_TAB_LABELS: [(&str, &str); 5] = [
    (InventoryTab::Weapons.tile_name(), InventoryTab::Weapons.label()),
    (InventoryTab::Apparel.tile_name(), InventoryTab::Apparel.label()),
    (InventoryTab::Aid.tile_name(), InventoryTab::Aid.label()),
    (InventoryTab::Misc.tile_name(), InventoryTab::Misc.label()),
    (InventoryTab::Ammo.tile_name(), InventoryTab::Ammo.label()),
];

/// Apply the native `Interface::InitializeTabline` spacing to existing tab
/// children. `text_width` is supplied by the renderer so this crate does not
/// depend on any font or graphics implementation.
///
/// The vanilla `TabButtonTemplate` uses `_horbuf` on both sides of its text;
/// its rendered width is therefore measured text width plus two margins.
/// The original then truncates each button width before accumulating it and
/// before advancing the next button's position.
pub fn layout_tabline(
    menu: &mut dyn HudTileWriter,
    tabline_path: &str,
    labels: &[(&str, &str)],
    text_width: &dyn Fn(&str) -> f32,
) -> Result<(), String> {
    let tabline = menu.tile_index(tabline_path).ok_or_else(|| {
        format!("inventory tab line not found: {tabline_path}")
    })?;
    let line_width = menu
        .trait_value(tabline_path, "width")
        .and_then(|value| value.as_number())
        .map(|width| width as f32)
        .filter(|width| width.is_finite() && *width >= 0.0)
        .ok_or_else(|| format!("inventory tab line has no finite width: {tabline_path}"))?;

    let mut buttons = Vec::with_capacity(labels.len());
    let mut total_width = 0i32;
    for (tile_name, label) in labels.iter().copied() {
        let path = format!("{tabline_path}/{tile_name}");
        let button = menu.tile_index(&path).ok_or_else(|| {
            format!("inventory tab button not found: {path}")
        })?;
        let horizontal_buffer = menu
            .trait_value(&path, "_horbuf")
            .and_then(|value| value.as_number())
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or_else(|| format!("inventory tab button has no finite _horbuf: {path}"))?;
        let measured_width = text_width(label);
        if !measured_width.is_finite() || measured_width < 0.0 {
            return Err(format!("inventory tab text width is invalid for {label:?}"));
        }
        let width = measured_width + horizontal_buffer * 2.0;
        if !width.is_finite() || width < 0.0 || f64::from(width) > f64::from(i32::MAX) {
            return Err(format!("inventory tab button width is out of range: {path}"));
        }
        let integer_width = width.trunc() as i32;
        if !menu.set_trait_index(button, "width", MenuValue::Number(f64::from(width))) {
            return Err(format!("could not set inventory tab button width: {path}"));
        }
        total_width = total_width.wrapping_add(integer_width);
        buttons.push((button, integer_width));
    }

    // nv-rs reproduces the original x87 subtract/divide followed by _ftol2:
    // (tabline width - sum(truncated button widths)) / (count + 1).
    let share = ((f64::from(line_width) - f64::from(total_width))
        / (labels.len() as f64 + 1.0))
        .trunc();
    if !share.is_finite() || share < f64::from(i32::MIN) || share > f64::from(i32::MAX) {
        return Err(format!("inventory tabline gap is out of range: {tabline_path}"));
    }
    let left_line_length = share as i32;
    if !menu.set_trait_index(
        tabline,
        "_LeftLineLength",
        MenuValue::Number(f64::from(left_line_length)),
    ) || !menu.set_trait_index(
        tabline,
        "_ButtonCount",
        MenuValue::Number(labels.len() as f64),
    ) {
        return Err(format!("could not set inventory tabline traits: {tabline_path}"));
    }
    let mut position = left_line_length;
    for (button, integer_width) in buttons {
        // TabButtonText and the other button children use local coordinates.
        // Make the positioned hotrect their locus so draw coordinates inherit
        // this tab's x/y in both the Vita and retained-menu renderers.
        if !menu.set_trait_index(button, "locus", MenuValue::Number(1.0)) {
            return Err(format!("could not enable inventory tab button locus: {tabline_path}"));
        }
        if !menu.set_trait_index(button, "x", MenuValue::Number(f64::from(position))) {
            return Err(format!("could not set inventory tab button x: {tabline_path}"));
        }
        position = position
            .wrapping_add(integer_width)
            .wrapping_add(left_line_length);
    }
    Ok(())
}
/// Optional item-specific values used by the inventory detail panel.
/// Weapon fields mirror `game::items::WeaponInfo` from `items.it1` v3.
/// Condition is a normalized meter value in the inclusive range 0.0..=1.0.
/// Apparel resistance and aid effects are optional until their data is baked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InventoryItemStats {
    pub base_damage: Option<i16>,
    pub attack_shots_per_sec: Option<f32>,
    pub damage_resistance: Option<f32>,
    pub condition: Option<f32>,
    pub effects: Option<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct InventoryEntry {
    pub name: String,
    pub count: i32,
    pub weight: f32,
    pub value: i32,
    pub icon_path: String,
    pub category: InventoryTab,
    pub stats: InventoryItemStats,
}
#[derive(Debug, Clone, Copy)]
pub struct RowBinding {
    pub root: usize,
    pub name: Option<usize>,
    pub count: Option<usize>,
    pub marker: Option<usize>,
}
/// A fixed set of instantiated rows shared by InventoryMenu and ContainerMenu.
/// The XML remains authoritative for each row's template and child structure;
/// the driver applies ListBox's cumulative `_y` and computed height traits.
#[derive(Debug, Clone)]
pub struct ListRows {
    pub row_roots: Vec<usize>,
    rows: Vec<RowBinding>,
    row_height: f64,
    list_root: usize,
    list_path: String,
    scrollbar_root: Option<usize>,
    scrollbar_path: Option<String>,
    viewport_height: f64,
}
impl std::ops::Deref for ListRows {
    type Target = [RowBinding];
    fn deref(&self) -> &Self::Target { &self.rows }
}
#[derive(Debug, Clone, Copy, Default)]
struct InventoryButtonBindings {
    equip: Option<usize>,
    drop_item: Option<usize>,
    repair: Option<usize>,
    hotkey: Option<usize>,
    modify: Option<usize>,
    equip_text: Option<usize>,
    drop_text: Option<usize>,
    repair_text: Option<usize>,
    hotkey_text: Option<usize>,
    modify_text: Option<usize>,
    repair_hint: Option<usize>,
    modify_hint: Option<usize>,
}
fn inventory_button_bindings(menu: &MenuInstance) -> InventoryButtonBindings {
    let path = |name: &str| format!("{INVENTORY_BUTTON_RECT_PATH}/{name}");
    let text = |name: &str| menu.tile_index(&format!("{}/button_text", path(name)));
    let hint = |name: &str| menu.tile_index(&format!("{}/PCShortcutLabel", path(name)));
    let equip = menu.tile_index(&path("IM_EquipButton"));
    let drop_item = menu.tile_index(&path("IM_DropButton"));
    let repair = menu.tile_index(&path("IM_RepairButton"));
    let hotkey = menu.tile_index(&path("IM_HotkeyButton"));
    let modify = menu.tile_index(&path("IM_ModButton"));
    InventoryButtonBindings {
        equip,
        drop_item,
        repair,
        hotkey,
        modify,
        equip_text: text("IM_EquipButton"),
        drop_text: text("IM_DropButton"),
        repair_text: text("IM_RepairButton"),
        hotkey_text: text("IM_HotkeyButton"),
        modify_text: text("IM_ModButton"),
        repair_hint: hint("IM_RepairButton"),
        modify_hint: hint("IM_ModButton"),
    }
}
fn bind_inventory_button_labels(
    menu: &mut MenuInstance,
    buttons: InventoryButtonBindings,
    environment: &dyn MenuEnvironment,
) {
    for (index, entity) in [
        (buttons.equip_text, "-sInventoryEquip"),
        (buttons.drop_text, "-sInventoryDrop"),
        (buttons.repair_text, "-sInventoryRepair"),
        (buttons.hotkey_text, "-sInventoryHotKey"),
        (buttons.modify_text, "-sInventoryMod"),
        (buttons.repair_hint, "-sPCMenuHintR"),
        (buttons.modify_hint, "-sPCMenuHintX"),
    ] {
        if let (Some(index), Some(text)) = (index, environment.resolve_game_string(entity)) {
            menu.set_trait_index(index, "string", MenuValue::Text(text));
        }
    }
}
/// Renderer-independent row payload. The caller owns the names and counts.
#[derive(Debug, Clone, Copy)]
pub struct ListRowData<'a> {
    pub name: &'a str,
    pub count: i32,
}
#[derive(Debug, Clone, Copy, Default)]
struct PlayerHeaderBindings {
    roots: [Option<usize>; 5],
    value_texts: [Option<usize>; 5],
}
/// Values written to the five native Player*Info headline roots.
/// The order here is HP, DR, DT, carried weight, and caps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayerHeaderValues {
    pub hp: String,
    pub dr: String,
    pub dt: String,
    pub weight: String,
    pub caps: String,
}
impl PlayerHeaderValues {
    fn slots(&self) -> [&str; 5] {
        [&self.hp, &self.dr, &self.dt, &self.weight, &self.caps]
    }
}
#[derive(Debug, Clone)]
pub struct InventoryMenuBuild {
    /// Root tile indices returned by AddTileFromTemplate, in row order.
    /// These are intentionally indices rather than paths: vanilla repeats the
    /// same `IM_InventoryListTemplateRect` name for every row.
    pub row_roots: Vec<usize>,
    rows: ListRows,
    tabline: usize,
    /// String GMSTs resolved for native header slots +0x60..+0x70.
    pub header_labels: [Option<String>; 5],
    tab_labels: [Option<usize>; 5],
    weight_value: Option<usize>,
    item_value: Option<usize>,
    item_stats: ItemStatsBindings,
    buttons: InventoryButtonBindings,
    player_header: PlayerHeaderBindings,
}
impl InventoryMenuBuild {
    /// Main-menu tile index of a discovered tab label, in vanilla tab order.
    pub fn tab_label_tile_index(&self, slot: usize) -> Option<usize> {
        self.tab_labels.get(slot).copied().flatten()
    }
}
/// Clone the vanilla row template under the list container and discover the
/// available XML bindings. The list is allocated once and reused on selection
/// and category changes; it is not rebuilt in the frame draw path.
pub fn create_inventory_menu(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
) -> Result<(InventoryMenuBuild, Vec<String>), String> {
    if menu.tile_index(INVENTORY_LIST_PATH).is_none() {
        return Err(format!(
            "InventoryMenu list container not found: {INVENTORY_LIST_PATH}"
        ));
    }
    if menu.tile_index(INVENTORY_TABLINE_PATH).is_none() {
        return Err(format!(
            "InventoryMenu tab line not found: {INVENTORY_TABLINE_PATH}"
        ));
    }

    let (rows, mut warnings) = create_list_rows(
        menu,
        INVENTORY_LIST_PATH,
        INVENTORY_ROW_TEMPLATE,
        MAX_VISIBLE_ROWS,
        environment,
    )?;
    let row_roots = rows.row_roots.clone();
    let tabline = menu.tile_index(INVENTORY_TABLINE_PATH).ok_or_else(|| {
        format!("InventoryMenu tab line not found: {INVENTORY_TABLINE_PATH}")
    })?;
    menu.set_trait_index(
        tabline,
        "_buttoncount",
        MenuValue::Number(InventoryTab::ALL.len() as f64),
    );
    menu.set_trait_index(tabline, "_CurrentTab", MenuValue::Number(0.0));

    // The vanilla XML declares TabButtonTemplate but has no concrete children
    // under IM_Tabline. The port instantiates the menu-owned template here
    // using the known tab names and the menu-owned template structure.
    let mut tab_buttons = [None; 5];
    for (slot, tab) in InventoryTab::ALL.iter().copied().enumerate() {
        let path = format!("{INVENTORY_TABLINE_PATH}/{}", tab.tile_name());
        let existing = menu.tile_index(&path).or_else(|| {
            menu.tile_index(&format!("{INVENTORY_TABLINE_PATH}/{}", tab.label()))
        });
        let tab_root = match existing {
            Some(root) => Some(root),
            None => match menu.add_template_instance(
                INVENTORY_TABLINE_PATH,
                INVENTORY_TAB_TEMPLATE,
                Some(tab.tile_name()),
            ) {
                Ok(root) => Some(root),
                Err(error) => {
                    warnings.push(format!(
                        "inventory tab {}: could not instantiate {}: {error}",
                        tab.label(), INVENTORY_TAB_TEMPLATE
                    ));
                    None
                }
            },
        };
        tab_buttons[slot] = tab_root;
        if let Some(root) = tab_root {
            // TabButtonTemplate compares parent _CurrentTab with this listindex.
            menu.set_trait_index(root, "listindex", MenuValue::Number(slot as f64));
            menu.set_trait_index(root, "string", MenuValue::Text(tab.label().to_owned()));
        } else {
            warnings.push(format!("inventory tab tile not found: {path}"));
        }
    }
    let evaluated = menu.evaluate(environment).to_vec();
    let player_header = find_player_header_bindings(menu, &evaluated);
    for (slot, root_name) in PLAYER_HEADER_ROOT_NAMES.iter().copied().enumerate() {
        if let Some(root) = player_header.roots[slot] {
            // These are the player status-line tiles, not the selected-item cards.
            // Start hidden until the caller supplies the current player values.
            menu.set_trait_index(root, "visible", MenuValue::Number(0.0));
            menu.set_trait_index(root, "_Value", MenuValue::Text(String::new()));
            if let Some(text) = player_header.value_texts[slot] {
                menu.set_trait_index(text, "string", MenuValue::Text(String::new()));
            }
        } else {
            warnings.push(format!("inventory player header tile not found: {root_name}"));
        }
    }
    let mut tab_labels = [None; 5];
    for (slot, tab) in InventoryTab::ALL.iter().copied().enumerate() {
        let path = format!("{INVENTORY_TABLINE_PATH}/{}", tab.tile_name());
        let tab_root = tab_buttons[slot];
        let label_index = tab_root.and_then(|root| {
            if evaluated.get(root).map_or(false, is_text) {
                Some(root)
            } else {
                let descendants = descendant_indices(&evaluated, root);
                first_text(&evaluated, &descendants, 0)
            }
        });
        tab_labels[slot] = label_index.or(tab_root);
        if tab_root.is_some() && label_index.is_none() {
            warnings.push(format!("inventory tab {} has no text child in {INVENTORY_TAB_TEMPLATE}", tab.label()));
        } else if tab_root.is_none() {
            warnings.push(format!("inventory tab tile not found: {path}"));
        }
    }

    let row_roots_copy = row_roots.clone();
    let outside_rows = |index: usize| {
        !row_roots_copy
            .iter()
            .copied()
            .any(|root| is_descendant_or_self(&evaluated, index, root))
    };
    let weight_value = evaluated.iter().enumerate().find_map(|(index, tile)| {
        (outside_rows(index)
            && is_text(tile)
            && name_contains(tile, &["itemweight", "item_weight", "weight", "wg"]))
            .then_some(index)
    });
    let item_value = evaluated.iter().enumerate().find_map(|(index, tile)| {
        (outside_rows(index)
            && is_text(tile)
            // `value` is also a substring of the vanilla `IM_ItemWeightValue`
            // tile name. Do not let the broad fallback claim the weight tile.
            && Some(index) != weight_value
            && name_contains(tile, &["itemvalue", "item_value", "value", "val"]))
            .then_some(index)
    });
    if weight_value.is_none() {
        warnings.push("inventory selected-item weight tile was not identified by name".to_owned());
    }
    if item_value.is_none() {
        warnings.push("inventory selected-item value tile was not identified by name".to_owned());
    }
    let mut item_stats_roots = [None; ITEM_STATS_CARD_COUNT];
    for (index, tile) in evaluated.iter().enumerate() {
        if !outside_rows(index) || !tile.kind.eq_ignore_ascii_case("rect") {
            continue;
        }
        let Some(name) = tile.name.as_deref() else {
            continue;
        };
        let Some(card_slot) = ITEM_STATS_CARD_NAMES
            .iter()
            .position(|candidate| name.eq_ignore_ascii_case(candidate))
        else {
            continue;
        };
        if item_stats_roots[card_slot].is_none() {
            item_stats_roots[card_slot] = Some(index);
        }
    }
    let condition_meter = item_stats_roots[ITEM_STATS_CONDITION].and_then(|root| {
        let descendants = descendant_indices(&evaluated, root);
        find_descendant(&evaluated, &descendants, |tile| {
            tile.name.as_deref().map_or(false, |name| {
                name.eq_ignore_ascii_case("ConditionMeter")
            })
        })
    });
    let item_stats_display_height = item_stats_roots
        .iter()
        .flatten()
        .find_map(|root| {
            let parent = evaluated.get(*root)?.parent_index?;
            evaluated.get(parent)?.height.as_ref().and_then(MenuValue::as_number)
        })
        .filter(|height| height.is_finite() && *height > 0.0);
    for (card_slot, card_name) in ITEM_STATS_CARD_NAMES.iter().enumerate() {
        if item_stats_roots[card_slot].is_none() {
            warnings.push(format!("inventory item stat card tile not found: {card_name}"));
        }
    }
    let buttons = inventory_button_bindings(menu);
    bind_inventory_button_labels(menu, buttons, environment);
    // The native card filler has not been ported yet. Start with every card
    // hidden so an XML default or a previous selection cannot expose stale data.
    for root in item_stats_roots.iter().flatten().copied() {
        menu.set_trait_index(root, "visible", MenuValue::Number(0.0));
        menu.set_trait_index(root, "_Title", MenuValue::Text(String::new()));
        menu.set_trait_index(root, "_Value", MenuValue::Text(String::new()));
    }
    for (slot, index) in tab_labels.iter().copied().enumerate() {
        if let Some(index) = index {
            menu.set_trait_index(
                index,
                "string",
                MenuValue::Text(InventoryTab::ALL[slot].label().to_owned()),
            );
        }
    }

    Ok((
        InventoryMenuBuild {
            row_roots,
            rows,
            tabline,
            header_labels: resolve_inventory_header_labels(environment),
            tab_labels,
            weight_value,
            item_value,
            item_stats: ItemStatsBindings {
                roots: item_stats_roots,
                display_height: item_stats_display_height,
                condition_meter,
            },
            buttons,
            player_header,
        },
        warnings,
    ))
}
fn resolve_inventory_header_labels(
    environment: &dyn MenuEnvironment,
) -> [Option<String>; 5] {
    INVENTORY_HEADER_GMST_ENTITIES
        .map(|entity| environment.resolve_game_string(entity))
}
fn player_header_slot(name: &str) -> Option<usize> {
    let lower = name.to_ascii_lowercase();
    let suffix = lower
        .strip_prefix("im_headline_player")?
        .strip_suffix("info")?;
    match suffix {
        "hp" | "health" => Some(0),
        "dr" | "damageresist" | "damageresistance" => Some(1),
        "dt" | "damagethreshold" => Some(2),
        "wg" | "weight" | "inventoryweight" => Some(3),
        "caps" | "gold" => Some(4),
        _ => None,
    }
}
fn find_player_header_bindings(
    menu: &MenuInstance,
    tiles: &[EvaluatedTile],
) -> PlayerHeaderBindings {
    let mut bindings = PlayerHeaderBindings::default();
    let Some(headline) = menu.tile_index(INVENTORY_PLAYER_HEADER_PATH) else {
        return bindings;
    };
    for (index, tile) in tiles.iter().enumerate() {
        if tile.parent_index != Some(headline) {
            continue;
        }
        let Some(slot) = tile.name.as_deref().and_then(player_header_slot) else {
            continue;
        };
        if bindings.roots[slot].is_some() {
            continue;
        }
        bindings.roots[slot] = Some(index);
        let descendants = descendant_indices(tiles, index);
        bindings.value_texts[slot] = find_descendant(tiles, &descendants, |child| {
            is_text(child)
                && child.name.as_deref().map_or(false, |name| {
                    name.eq_ignore_ascii_case("CI_ValueText")
                })
        })
        .or_else(|| first_text(tiles, &descendants, 0));
    }
    bindings
}
/// Write the five player status values independently of the selected tab.
/// Runtime traits intentionally override the XML's initial/copy formulas.
pub fn update_player_header_menu(
    menu: &mut dyn HudTileWriter,
    build: &InventoryMenuBuild,
    values: &PlayerHeaderValues,
) {
    for (slot, value) in values.slots().into_iter().enumerate() {
        if let Some(root) = build.player_header.roots[slot] {
            menu.set_trait_index(root, "visible", MenuValue::Number(1.0));
            menu.set_trait_index(root, "_Value", MenuValue::Text(value.to_owned()));
            if let Some(text) = build.player_header.value_texts[slot] {
                menu.set_trait_index(text, "string", MenuValue::Text(value.to_owned()));
            }
        }
    }
}
/// Instantiate a reusable set of list rows beneath any menu list container.
/// Native ListBox assigns each row a cumulative `_y` user trait and sets its
/// height. The XML derives the rendered Y from `_y`; row art and child geometry
/// remain owned by the menu template.
pub fn create_list_rows(
    menu: &mut MenuInstance,
    list_path: &str,
    template_name: &str,
    capacity: usize,
    environment: &dyn MenuEnvironment,
) -> Result<(ListRows, Vec<String>), String> {
    let list_root = menu.tile_index(list_path)
        .ok_or_else(|| format!("list container not found: {list_path}"))?;
    let initial_evaluated = menu.evaluate(environment).to_vec();
    let list_descendants = descendant_indices(&initial_evaluated, list_root);
    // ListBox::pScrollBar = the list's lb_scrollbar (list_box_template.xml sibling(lb_scrollbar)).
    let mut scrollbar_root = find_descendant(&initial_evaluated, &list_descendants, |tile| {
        name_contains(tile, &["scrollbar"])
    });
    if scrollbar_root.is_none() {
        if let Some(parent) = initial_evaluated.get(list_root).and_then(|tile| tile.parent_index) {
            let siblings = descendant_indices(&initial_evaluated, parent);
            let mut candidates = siblings.into_iter().filter(|index| {
                *index != list_root
                    && initial_evaluated.get(*index)
                        .map_or(false, |tile| name_contains(tile, &["scrollbar"]))
            });
            let candidate = candidates.next();
            if candidates.next().is_none() {
                scrollbar_root = candidate;
            }
        }
    }
    let scrollbar_path = scrollbar_root.and_then(|index| {
        initial_evaluated.get(index).map(|tile| tile.path.clone())
    });
    let viewport_height = initial_evaluated
        .get(list_root)
        .and_then(|tile| tile.height.as_ref())
        .and_then(MenuValue::as_number)
        .filter(|height| height.is_finite() && *height > 0.0)
        .unwrap_or(0.0);
    let mut row_roots = Vec::with_capacity(capacity);
    if capacity == 0 {
        return Ok((ListRows {
            row_roots, rows: Vec::new(), row_height: 24.0,
            list_root, list_path: list_path.to_owned(), scrollbar_root,
            scrollbar_path, viewport_height,
        }, Vec::new()));
    }
    let first = menu.add_template_instance(list_path, template_name, None)?;
    let first_evaluated = menu.evaluate(environment).to_vec();
    let first_tile = first_evaluated.get(first);
    let explicit_row_height = first_tile
        .and_then(|tile| tile.height.as_ref())
        .and_then(MenuValue::as_number)
        .filter(|height| height.is_finite() && *height > 1.0);
    let first_descendants = descendant_indices(&first_evaluated, first);
    let first_text_tile = first_text(&first_evaluated, &first_descendants, 0)
        .and_then(|index| first_evaluated.get(index));
    let wrapped_text_height = first_text_tile
        .and_then(|tile| tile.height.as_ref())
        .and_then(MenuValue::as_number)
        .filter(|height| height.is_finite() && *height > 1.0)
        // c-269 (I5): the template text has no string yet; a one-line item
        // name measures as the font's line (TileText size, ui::text_layout).
        // NVForever pipboy.md/barter-menu.md [observed]: rows 51-52 apart.
        .or_else(|| {
            let tile = first_text_tile?;
            let number = |name: &str| tile.traits.get(name).and_then(MenuValue::as_number);
            environment
                .text_size(number("font").unwrap_or(1.0), "", number("wrapwidth").unwrap_or(0.0), 0.0)
                .map(|(_, height)| height)
        })
        .filter(|height| height.is_finite() && *height > 1.0);
    let vertical_spacing = first_tile
        .and_then(|tile| tile.traits.get("_verticalspacing"))
        .and_then(MenuValue::as_number)
        .filter(|spacing| spacing.is_finite())
        .unwrap_or(0.0);
    let row_height = explicit_row_height
        .or_else(|| wrapped_text_height.map(|height| height + vertical_spacing)
            .filter(|height| height.is_finite() && *height > 1.0))
        // The native path measures wrapped text with FontManager. This
        // renderer-free crate has no font metrics, so use a single-line
        // fallback rather than treating _scroll_delta as a row height.
        .unwrap_or(24.0);
    row_roots.push(first);
    for _ in 1..capacity {
        row_roots.push(menu.add_template_instance(list_path, template_name, None)?);
    }
    let evaluated = menu.evaluate(environment).to_vec();
    let mut rows = Vec::with_capacity(row_roots.len());
    let mut warnings = Vec::new();
    for (row_number, root) in row_roots.iter().copied().enumerate() {
        let descendants = descendant_indices(&evaluated, root);
        let name = find_descendant(&evaluated, &descendants, |tile| {
            is_text(tile) && tile.name.as_deref().map_or(false, |name| name.eq_ignore_ascii_case("ListItemText"))
        })
        .or_else(|| find_descendant(&evaluated, &descendants, |tile| {
            is_text(tile) && name_contains(tile, &["itemname", "item_name", "name"])
        }))
        .or_else(|| first_text(&evaluated, &descendants, 0));
        let count = find_descendant(&evaluated, &descendants, |tile| {
            is_text(tile) && name_contains(tile, &["count", "quantity", "stack"])
        });
        let marker = find_descendant(&evaluated, &descendants, |tile| {
            name_contains(tile, &["itemmarker", "item_marker", "marker"])
        });
        if name.is_none() {
            warnings.push(format!("list row {row_number}: no text child matched the item-name binding"));
        }
        rows.push(RowBinding { root, name, count, marker });
        menu.set_trait_index(root, "visible", MenuValue::Number(0.0));
    }
    Ok((ListRows {
        row_roots, rows, row_height, list_root,
        list_path: list_path.to_owned(), scrollbar_root, scrollbar_path,
        viewport_height,
    }, warnings))
}
/// Update an existing row set. `selected == None` leaves every row unselected;
/// otherwise the index is relative to the complete `entries` slice.
pub fn update_list_rows(
    menu: &mut dyn HudTileWriter,
    rows: &ListRows,
    entries: &[ListRowData<'_>],
    selected: Option<usize>,
) -> usize {
    let selected = match selected {
        Some(index) if !entries.is_empty() => Some(index.min(entries.len() - 1)),
        _ => None,
    };
    let viewport_height = menu.trait_value(&rows.list_path, "height")
        .and_then(|value| value.as_number())
        .filter(|height| height.is_finite() && *height > 0.0)
        .or_else(|| {
            if rows.viewport_height.is_finite() && rows.viewport_height > 0.0 {
                Some(rows.viewport_height)
            } else {
                None
            }
        })
        .unwrap_or(rows.row_height * rows.rows.len().max(1) as f64);
    let scroll_path = rows.scrollbar_path.as_deref().unwrap_or(&rows.list_path);
    let number = |menu: &dyn HudTileWriter, path: &str, name: &str| menu.trait_value(path, name).and_then(|value| value.as_number());
    // c-298: the original ListBox (crate::list_box): SetTotalListHeight → steps + _scroll_delta,
    // then ScrollToHighlight steps the scrollbar value by ±1. Rows are a reused tile pool
    // (perf), so the visible page starts at the first entry under the scroll offset.
    let total_height = (entries.len() as f64 * rows.row_height) as f32;
    let list_height = crate::list_box::set_total_list_height(total_height, viewport_height as f32, entries.len() as u32);
    if let Some(delta) = list_height.delta {
        menu.set_trait_index(rows.list_root, "_scroll_delta", MenuValue::Number(f64::from(delta)));
    }
    let delta = number(&*menu, &rows.list_path, "_scroll_delta").unwrap_or(0.0) as f32;
    let visible_items = rows.scrollbar_path.as_deref()
        .and_then(|path| number(&*menu, path, "_number_of_visible_items")).unwrap_or(1.0) as f32;
    let max_value = list_height.steps as f32 - visible_items;
    let mut value = crate::list_box::clamp_value(
        number(&*menu, scroll_path, "_current_value").unwrap_or(0.0) as f32, list_height.steps as f32, visible_items);
    if let Some(index) = selected {
        value = crate::list_box::scroll_to_highlight(
            value, (index as f64 * rows.row_height) as f32, rows.row_height as f32,
            viewport_height as f32, delta, max_value).0;
    }
    let offset = f64::from(value) * f64::from(delta);
    let requested_start = if rows.row_height.is_finite() && rows.row_height > 0.0 {
        (offset.max(0.0) / rows.row_height).floor() as usize
    } else {
        0
    };
    let page_start = requested_start.min(entries.len().saturating_sub(rows.rows.len()));
    if let Some(scrollbar) = rows.scrollbar_root {
        menu.set_trait_index(scrollbar, "_number_of_items", MenuValue::Number(f64::from(list_height.steps)));
        menu.set_trait_index(scrollbar, "_current_value", MenuValue::Number(f64::from(value)));
    }
    menu.set_trait_index(
        rows.list_root,
        "_highlight_y",
        MenuValue::Number(selected.map_or(-1.0, |index| index as f64 * rows.row_height - offset)),
    );
    menu.set_trait_index(
        rows.list_root,
        "_selected_height",
        MenuValue::Number(if selected.is_some() { rows.row_height } else { 0.0 }),
    );
    for (slot, row) in rows.rows.iter().enumerate() {
        let entry_index = page_start + slot;
        let entry = entries.get(entry_index);
        menu.set_trait_index(row.root, "visible", MenuValue::Number(if entry.is_some() { 1.0 } else { 0.0 }));
        menu.set_trait_index(row.root, "_y", MenuValue::Number(entry_index as f64 * rows.row_height));
        menu.set_trait_index(row.root, "height", MenuValue::Number(rows.row_height));
        if let Some(entry) = entry {
            let display_name = if entry.count > 1 { format!("{} ({})", entry.name, entry.count) } else { entry.name.to_owned() };
            if let Some(index) = row.name {
                let name = if row.count.is_some() { entry.name } else { display_name.as_str() };
                menu.set_trait_index(index, "string", MenuValue::Text(name.to_owned()));
            }
            menu.set_trait_index(row.root, "string", MenuValue::Text(display_name));
            if let Some(index) = row.count {
                let count_text = if entry.count > 1 { format!("x{}", entry.count) } else { String::new() };
                menu.set_trait_index(index, "string", MenuValue::Text(count_text));
            }
            let is_selected = selected == Some(entry_index);
            if let Some(index) = row.marker {
                menu.set_trait_index(index, "visible", MenuValue::Number(if is_selected { 1.0 } else { 0.0 }));
            } else {
                menu.set_trait_index(row.root, "alpha", MenuValue::Number(if is_selected { 255.0 } else { 190.0 }));
            }
        }
    }
    selected.unwrap_or(0)
}
/// Fill the already-created row slots for one category. `selected` is the
/// category-local item index, matching the menu's highlighted list item.
/// Returns the clamped selected index (zero when the category is empty).
pub fn update_inventory_menu(
    menu: &mut dyn HudTileWriter,
    entries: &[InventoryEntry],
    build: &InventoryMenuBuild,
    selected: usize,
    tab: InventoryTab,
) -> usize {
    let category_count = entries.iter().filter(|entry| entry.category == tab).count();
    let selected = if category_count == 0 {
        0
    } else {
        selected.min(category_count - 1)
    };
    let row_entries: Vec<ListRowData<'_>> = entries.iter()
        .filter(|entry| entry.category == tab)
        .map(|entry| ListRowData { name: &entry.name, count: entry.count })
        .collect();
    update_list_rows(menu, &build.rows, &row_entries, Some(selected));
    let selected_entry = entries.iter().filter(|entry| entry.category == tab).nth(selected);
    // The current entry has no native CanUse, worn, form-type, or repair-group
    // peer fields; category is only a conservative CanUse approximation.
    let can_use = selected_entry.map_or(false, |entry| matches!(
        entry.category,
        InventoryTab::Weapons | InventoryTab::Apparel | InventoryTab::Aid
    ));
    let repairable = selected_entry.map_or(false, inventory_entry_repairable);
    let button_state = inventory_button_state(selected_entry.is_some(), can_use, repairable, tab);
    apply_inventory_button_state(menu, build.buttons, button_state);
    if let Some(entry) = selected_entry {
        if let Some(index) = build.weight_value {
            menu.set_trait_index(
                index,
                "string",
                MenuValue::Text(format!("WG {:.2}", entry.weight)),
            );
        }
        if let Some(index) = build.item_value {
            menu.set_trait_index(
                index,
                "string",
                MenuValue::Text(format!("VAL {}", entry.value)),
            );
        }
    } else {
        if let Some(index) = build.weight_value {
            menu.set_trait_index(index, "string", MenuValue::Text(String::new()));
        }
        if let Some(index) = build.item_value {
            menu.set_trait_index(index, "string", MenuValue::Text(String::new()));
        }
    }
    let current_tab = InventoryTab::ALL.iter()
        .position(|candidate| *candidate == tab)
        .unwrap_or(0);
    menu.set_trait_index(build.tabline, "_CurrentTab", MenuValue::Number(current_tab as f64));
    for (slot, index) in build.tab_labels.iter().copied().enumerate() {
        if let Some(index) = index {
            menu.set_trait_index(
                index,
                "alpha",
                MenuValue::Number(if InventoryTab::ALL[slot] == tab { 255.0 } else { 190.0 }),
            );
        }
    }
    selected
}
/// `InventoryMenu::UpdateButtons` (nv-rs inventorymenu.rs 00781680): the code
/// writes only each action button's `target` (trait 0xfaf) — the XML decides
/// visibility (`_Has360Controller`, `_KeyringOpen`) and placement (`_y`), and
/// dims an untargetable button through its `_line_alpha`. Button tiles by id:
/// 6 Equip = the menu's can-use, 7 Drop = 1, 9 Hot Key = not ammo, 19 Mod = 1,
/// 8 Repair = repairable; with no item selected all five are 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct InventoryButtonState {
    equip: bool,
    drop_item: bool,
    repair: bool,
    hotkey: bool,
    modify: bool,
}
fn inventory_button_state(
    selected: bool,
    can_use: bool,
    repairable: bool,
    tab: InventoryTab,
) -> InventoryButtonState {
    if !selected {
        return InventoryButtonState::default();
    }
    InventoryButtonState {
        equip: can_use,
        drop_item: true,
        repair: repairable,
        hotkey: tab != InventoryTab::Ammo,
        modify: true,
    }
}
/// The native repair test has a stack-count path and a repair-group peer path.
/// InventoryEntry contains enough information to recognize the stack path.
fn inventory_entry_repairable(entry: &InventoryEntry) -> bool {
    matches!(entry.category, InventoryTab::Weapons | InventoryTab::Apparel)
        && entry.count > 1
        && entry.stats.condition.map_or(false, |condition| {
            condition.is_finite() && condition < 1.0
        })
}
fn apply_inventory_button_state(
    menu: &mut dyn HudTileWriter,
    buttons: InventoryButtonBindings,
    state: InventoryButtonState,
) {
    for (index, target) in [
        (buttons.equip, state.equip),
        (buttons.drop_item, state.drop_item),
        (buttons.repair, state.repair),
        (buttons.hotkey, state.hotkey),
        (buttons.modify, state.modify),
    ] {
        if let Some(index) = index {
            menu.set_trait_index(index, "target", MenuValue::Number(if target { 1.0 } else { 0.0 }));
        }
    }
}
/// Fill the stats cards backed by the current item catalog. Other cards stay
/// hidden until their source data is added to the baked item/runtime tables.
/// `weight_title` and `value_title` are the original sWeight/sValue GMST strings.
pub fn update_item_stats_menu(
    menu: &mut dyn HudTileWriter,
    entries: &[InventoryEntry],
    build: &InventoryMenuBuild,
    selected: usize,
    tab: InventoryTab,
    weight_title: Option<&str>,
    value_title: Option<&str>,
) {
    let selected_entry = entries.iter().filter(|entry| entry.category == tab).nth(selected);
    // These are the item-info columns in inventory_menu.xml. Weight and
    // Value are common; the other roots are selected by the five vanilla tabs.
    // The per-item stat values not present in InventoryEntry remain blank.
    let visible_for_tab = |slot: usize| {
        let Some(entry) = selected_entry else { return false };
        match tab {
            InventoryTab::Weapons => match slot {
                ITEM_STATS_DAM => entry.stats.base_damage.is_some(),
                ITEM_STATS_DPS => entry.stats.base_damage.is_some()
                    && entry.stats.attack_shots_per_sec.map_or(false, |rate| rate.is_finite()),
                ITEM_STATS_WEIGHT | ITEM_STATS_VALUE => true,
                ITEM_STATS_CONDITION => entry.stats.condition.map_or(false, |value| value.is_finite()),
                _ => false,
            },
            InventoryTab::Apparel => match slot {
                ITEM_STATS_DAMAGE_RESISTANCE => entry.stats.damage_resistance
                    .map_or(false, |value| value.is_finite()),
                ITEM_STATS_WEIGHT | ITEM_STATS_VALUE => true,
                _ => false,
            },
            InventoryTab::Aid => slot == ITEM_STATS_EFFECTS
                && entry.stats.effects.as_ref().map_or(false, |value| !value.trim().is_empty()),
            InventoryTab::Misc | InventoryTab::Ammo => slot == ITEM_STATS_VALUE,
        }
    };
    // PopulateItemStatsDisplay writes trait 0xFA2 (tile Y) on cells 6..9.
    // Its base is (display height / 2) - 20; weapon and armor form flags
    // 0x10/0x20 double that base. InventoryEntry carries the baked WEAP/ARMO
    // category but not mod-slot state, so height_a/height_b remain zero here.
    if let Some(display_height) = build.item_stats.display_height {
        let extent = display_height as f32;
        let mut base_y = ((f64::from(extent) / 2.0) - 20.0) as f32;
        if matches!(tab, InventoryTab::Weapons | InventoryTab::Apparel) {
            base_y += base_y;
        }
        for card_slot in 6..=9 {
            if let Some(root) = build.item_stats.roots[card_slot] {
                menu.set_trait_index(root, "y", MenuValue::Number(f64::from(base_y)));
            }
        }
    }
    for (card_slot, root) in build.item_stats.roots.iter().copied().enumerate() {
        let Some(root) = root else {
            continue;
        };
        let visible = visible_for_tab(card_slot);
        menu.set_trait_index(root, "visible", MenuValue::Number(if visible { 1.0 } else { 0.0 }));
        if !visible {
            menu.set_trait_index(root, "_Title", MenuValue::Text(String::new()));
            menu.set_trait_index(root, "_Value", MenuValue::Text(String::new()));
            continue;
        }
        let header_title = match card_slot {
            ITEM_STATS_DAM => build.header_labels[0].as_deref().or(Some("DAM")),
            ITEM_STATS_DPS => build.header_labels[1].as_deref().or(Some("DPS")),
            ITEM_STATS_WEIGHT => build.header_labels[2].as_deref().or(weight_title),
            ITEM_STATS_DAMAGE_RESISTANCE => build.header_labels[3].as_deref().or(Some("DR")),
            ITEM_STATS_DAMAGE_THRESHOLD => build.header_labels[4].as_deref(),
            ITEM_STATS_VALUE => value_title,
            ITEM_STATS_CONDITION => Some("CND"),
            ITEM_STATS_EFFECTS => Some("EFFECTS"),
            _ => None,
        };
        if let Some(title) = header_title {
            menu.set_trait_index(root, "_Title", MenuValue::Text(title.to_owned()));
        }
        // The native PopulateItemStatsDisplay body is not translated in nv-rs.
        // Keep DAM integral, round DPS to tenths, and DR to whole points; exact
        // vanilla item-panel rounding remains unverified.
        let card = match card_slot {
            ITEM_STATS_DAM => selected_entry.and_then(|entry| {
                entry.stats.base_damage.map(|damage| {
                    (build.header_labels[0].as_deref().unwrap_or("DAM"), damage.to_string())
                })
            }),
            ITEM_STATS_DPS => selected_entry.and_then(|entry| {
                let damage = entry.stats.base_damage?;
                let rate = entry.stats.attack_shots_per_sec.filter(|rate| rate.is_finite())?;
                Some((
                    build.header_labels[1].as_deref().unwrap_or("DPS"),
                    format!("{:.1}", f32::from(damage) * rate),
                ))
            }),
            ITEM_STATS_DAMAGE_RESISTANCE => selected_entry.and_then(|entry| {
                entry.stats.damage_resistance
                    .filter(|resistance| resistance.is_finite())
                    .map(|resistance| (
                        build.header_labels[3].as_deref().unwrap_or("DR"),
                        format!("{:.0}", resistance),
                    ))
            }),
            ITEM_STATS_WEIGHT => selected_entry.and_then(|entry| {
                Some((
                    build.header_labels[2].as_deref().or(weight_title).unwrap_or(""),
                    format!("{:.2}", entry.weight),
                ))
            }),
            ITEM_STATS_VALUE => selected_entry.and_then(|entry| {
                Some((value_title.unwrap_or(""), entry.value.to_string()))
            }),
            ITEM_STATS_EFFECTS => selected_entry.and_then(|entry| {
                entry.stats.effects.as_ref().map(|effects| ("EFFECTS", effects.clone()))
            }),
            _ => None,
        };
        if let Some((title, value)) = card {
            menu.set_trait_index(root, "_Title", MenuValue::Text(title.to_owned()));
            menu.set_trait_index(root, "_Value", MenuValue::Text(value));
        } else {
            menu.set_trait_index(root, "_Value", MenuValue::Text(String::new()));
        }
    }
    if let Some(meter) = build.item_stats.condition_meter {
        let condition = selected_entry
            .and_then(|entry| entry.stats.condition)
            .filter(|condition| condition.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        menu.set_trait_index(meter, "_value", MenuValue::Number(f64::from(condition)));
    }
}

/// Return the rendered virtual-screen position using the same parent-locus
/// rule as the Vita HUD tile renderer. The XML traits remain parent-local.
pub fn inventory_tile_position(tiles: &[EvaluatedTile], index: usize) -> (f64, f64) {
    let Some(tile) = tiles.get(index) else { return (0.0, 0.0) };
    let number = |tile: &EvaluatedTile, name: &str| {
        tile.traits.get(name).and_then(MenuValue::as_number).unwrap_or(0.0)
    };
    let mut x = number(tile, "x");
    let mut y = number(tile, "y");
    let mut parent = tile.parent_index;
    let mut remaining = tiles.len();
    while let Some(at) = parent {
        if at >= tiles.len() || remaining == 0 { break; }
        let ancestor = &tiles[at];
        if number(ancestor, "locus") != 0.0 {
            x += number(ancestor, "x");
            y += number(ancestor, "y");
        }
        parent = ancestor.parent_index;
        remaining -= 1;
    }
    (x, y)
}

fn is_text(tile: &EvaluatedTile) -> bool {
    tile.kind.eq_ignore_ascii_case("text")
}

fn name_contains(tile: &EvaluatedTile, needles: &[&str]) -> bool {
    tile.name.as_deref().map_or(false, |name| {
        let name = name.to_ascii_lowercase();
        needles.iter().any(|needle| name.contains(needle))
    })
}

fn descendant_indices(tiles: &[EvaluatedTile], root: usize) -> Vec<usize> {
    (0..tiles.len())
        .filter(|index| *index != root && is_descendant(tiles, *index, root))
        .collect()
}

fn is_descendant(tiles: &[EvaluatedTile], index: usize, ancestor: usize) -> bool {
    let mut parent = tiles.get(index).and_then(|tile| tile.parent_index);
    let mut budget = tiles.len();
    while let Some(current) = parent {
        if current == ancestor {
            return true;
        }
        if budget == 0 {
            break;
        }
        budget -= 1;
        parent = tiles.get(current).and_then(|tile| tile.parent_index);
    }
    false
}

fn is_descendant_or_self(tiles: &[EvaluatedTile], index: usize, ancestor: usize) -> bool {
    index == ancestor || is_descendant(tiles, index, ancestor)
}

fn find_descendant<F>(
    tiles: &[EvaluatedTile],
    descendants: &[usize],
    mut predicate: F,
) -> Option<usize>
where
    F: FnMut(&EvaluatedTile) -> bool,
{
    descendants
        .iter()
        .copied()
        .find(|index| tiles.get(*index).map_or(false, |tile| predicate(tile)))
}

fn first_text(tiles: &[EvaluatedTile], descendants: &[usize], ordinal: usize) -> Option<usize> {
    descendants
        .iter()
        .copied()
        .filter(|index| tiles.get(*index).map_or(false, is_text))
        .nth(ordinal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::EmptyMenuEnvironment;
    const FIXTURE_XML: &str = r#"
<menu name="InventoryMenu">
  <rect name="GLOW_BRANCH">
    <rect name="IM_MainRect">
      <rect name="IM_InventoryList"><x>12</x><y>40</y><locus>1</locus></rect>
      <rect name="IM_Details">
        <text name="IM_ItemWeightValue"><string>WG 0</string></text>
        <text name="IM_ItemValueValue"><string>VAL 0</string></text>
      </rect>
      <rect name="IM_HeadlineRect">
        <rect name="IM_Headline_PlayerHPInfo"><visible>0</visible><_Value>old HP</_Value>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="IM_Headline_PlayerDRInfo"><visible>0</visible><_Value>old DR</_Value>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="IM_Headline_PlayerDTInfo"><visible>0</visible><_Value>old DT</_Value>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="IM_Headline_PlayerWGInfo"><visible>0</visible><_Value>old weight</_Value>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="IM_Headline_PlayerCapsInfo"><visible>0</visible><_Value>old caps</_Value>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
      </rect>
      <rect name="ItemStats"><height>240</height>
        <rect name="DamageResistInfo"><visible>0</visible><_Title></_Title><_Value></_Value>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="DPSInfo"><visible>0</visible><_Title></_Title><_Value></_Value>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="WeightInfo"><x>12</x><y>16</y><visible>0</visible><_Title></_Title><_Value></_Value>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="ValueInfo"><x>34</x><y>16</y><visible>0</visible><_Title></_Title><_Value></_Value>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="ConditionInfo"><visible>0</visible><_Title></_Title><user6>0</user6>
          <rect name="ConditionMeter"><_solidmeter>0</_solidmeter><_showbackground>1</_showbackground><_value>0</_value></rect>
          <image name="CNDArrows"></image>
        </rect>
        <rect name="AmmoInfo"><visible>0</visible><_Title></_Title>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
        </rect>
        <rect name="EffectsInfo"><visible>0</visible><_Title></_Title><_Value></_Value>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="ModInfoOne"><visible>0</visible><_Title></_Title><_Value></_Value></rect>
        <rect name="ModInfoTwo"><visible>0</visible><_Title></_Title><_Value></_Value></rect>
        <rect name="ModInfoThree"><visible>0</visible><_Title></_Title><_Value></_Value></rect>
        <rect name="StrengthReqInfo"><visible>0</visible><_Title></_Title><_Value></_Value>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="DAMInfo"><visible>0</visible><_Title></_Title><_Value></_Value>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
        <rect name="DamageThresholdInfo"><visible>0</visible><_Title></_Title><_Value></_Value>
          <text name="CI_TitleText"><string><copy src="parent()" trait="_Title"/></string></text>
          <text name="CI_ValueText"><string><copy src="parent()" trait="_Value"/></string></text>
        </rect>
      </rect>
      <rect name="IM_ButtonRect">
        <image name="IM_EquipButton"><visible>1</visible>
          <text name="button_text"><string>&amp;-sInventoryEquip;</string></text>
        </image>
        <image name="IM_DropButton"><visible>1</visible>
          <text name="button_text"><string>&amp;-sInventoryDrop;</string></text>
        </image>
        <image name="IM_RepairButton"><visible>1</visible>
          <text name="button_text"><string>&amp;-sInventoryRepair;</string></text>
          <text name="PCShortcutLabel"><string>&amp;-sPCMenuHintR;</string></text>
        </image>
        <image name="IM_HotkeyButton"><visible>1</visible>
          <text name="button_text"><string>&amp;-sInventoryHotKey;</string></text>
        </image>
        <image name="IM_ModButton"><visible>1</visible>
          <text name="button_text"><string>&amp;-sInventoryMod;</string></text>
          <text name="PCShortcutLabel"><string>&amp;-sPCMenuHintX;</string></text>
        </image>
      </rect>
    </rect>
    <rect name="IM_Tabline">
      <text name="Weapons"><string>Weapons</string></text>
      <text name="Apparel"><string>Apparel</string></text>
      <text name="Aid"><string>Aid</string></text>
      <text name="Misc"><string>Misc.</string></text>
      <text name="Ammo"><string>Ammo</string></text>
    </rect>
  </rect>
  <template name="IM_InventoryListTemplate">
    <image name="IM_InventoryListTemplateRect"><x>0</x><y><copy src="me()" trait="_y"/><add>2</add></y><height>20</height>
      <image name="IM_Template_ItemIcon"><width>18</width><height>18</height></image>
      <rect name="IM_Template_ItemMarker"><visible>0</visible></rect>
      <text name="IM_Template_ItemName"><string></string></text>
      <text name="IM_Template_ItemCount"><string></string></text>
    </image>
  </template>
</menu>
"#;

    fn fixture_menu() -> MenuInstance {
        MenuInstance::load(
            INVENTORY_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(INVENTORY_MENU_FILE) {
                    Some((FIXTURE_XML.as_bytes().to_vec(), "hand-built inventory fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap()
    }
    struct InventoryHeaderEnvironment;
    impl MenuEnvironment for InventoryHeaderEnvironment {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            let value = match entity {
                "-sInventoryDamage" => "DAM",
                "-sInventoryDamagePerSecond" => "DPS",
                "-sInventoryWeightUpper" => "WG",
                "-sInventoryDamageResistance" => "DR",
                "-sInventoryDamageThreshold" => "DT",
                "-sInventoryEquip" => "Equip",
                "-sInventoryDrop" => "Drop",
                "-sInventoryRepair" => "Repair",
                "-sInventoryHotKey" => "Hot Key",
                "-sInventoryMod" => "Mod",
                "-sPCMenuHintR" => "R",
                "-sPCMenuHintX" => "X",
                _ => return None,
            };
            Some(value.to_owned())
        }
    }

    #[test]
    fn create_resolves_five_native_inventory_header_gmsts_in_slot_order() {
        let mut menu = fixture_menu();
        let (build, _warnings) =
            create_inventory_menu(&mut menu, &InventoryHeaderEnvironment).unwrap();
        assert_eq!(
            build.header_labels,
            [
                Some("DAM".to_owned()),
                Some("DPS".to_owned()),
                Some("WG".to_owned()),
                Some("DR".to_owned()),
                Some("DT".to_owned()),
            ]
        );
    }

    fn entry(name: &str, category: InventoryTab, value: i32) -> InventoryEntry {
        InventoryEntry {
            name: name.to_owned(),
            count: 1,
            weight: 2.5,
            value,
            icon_path: format!("textures\\interface\\icons\\{}.dds", name.replace(' ', "_")),
            category,
            stats: InventoryItemStats::default(),
        }
    }
    fn vanilla_row_fixture_menu() -> MenuInstance {
        const XML: &str = r#"
<menu name="InventoryMenu">
  <rect name="GLOW_BRANCH">
    <rect name="IM_MainRect">
      <hotrect name="IM_InventoryList">
        <_scroll_delta>26</_scroll_delta>
        <_enabled>1</_enabled>
        <locus>1</locus>
      </hotrect>
      <image name="lb_scrollbar"><_current_value>0</_current_value></image>
    </rect>
    <rect name="IM_Tabline">
      <text name="Weapons"><string>Weapons</string></text>
      <text name="Apparel"><string>Apparel</string></text>
      <text name="Aid"><string>Aid</string></text>
      <text name="Misc"><string>Misc.</string></text>
      <text name="Ammo"><string>Ammo</string></text>
    </rect>
  </rect>
  <template name="IM_InventoryListTemplate">
    <hotrect name="IM_InventoryListTemplateRect">
      <y><copy src="me()" trait="_y"/><add>2</add></y>
      <height>0</height>
      <width>393</width>
      <target>1</target>
      <visible>1</visible>
      <text name="ListItemText">
        <string><copy src="parent()" trait="string"/></string>
        <wrapwidth>300</wrapwidth>
        <x>40</x>
        <y>20</y>
      </text>
      <image name="IM_Template_ItemMarker">
        <filename>square_filled.dds</filename>
        <visible>0</visible>
      </image>
    </hotrect>
  </template>
</menu>
"#;
        MenuInstance::load(
            INVENTORY_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(INVENTORY_MENU_FILE) {
                    Some((XML.as_bytes().to_vec(), "hand-built vanilla row fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap()
    }
    #[test]
    fn vanilla_single_text_row_displays_names_and_stack_counts() {
        let mut menu = vanilla_row_fixture_menu();
        let (build, warnings) = create_inventory_menu(&mut menu, &EmptyMenuEnvironment).unwrap();
        assert!(!warnings.iter().any(|warning| {
            warning.contains("item-name binding") || warning.contains("count binding")
        }), "row binding warnings: {warnings:?}");
        let mut items = vec![
            entry("10mm Pistol", InventoryTab::Weapons, 50),
            entry("Service Rifle", InventoryTab::Weapons, 120),
            entry("Armored Vault Suit", InventoryTab::Apparel, 80),
            entry("Combat Armor", InventoryTab::Apparel, 150),
            entry("Stimpak", InventoryTab::Aid, 75),
            entry("Sunset Sarsaparilla", InventoryTab::Aid, 5),
        ];
        items[1].count = 2;
        items[4].count = 3;

        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 1, InventoryTab::Weapons), 1);
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        let first = &evaluated[build.row_roots[0]];
        let second = &evaluated[build.row_roots[1]];
        assert_eq!(first.string.as_ref().map(MenuValue::as_text).as_deref(), Some("10mm Pistol"));
        assert_eq!(second.string.as_ref().map(MenuValue::as_text).as_deref(), Some("Service Rifle (2)"));
        assert_eq!(evaluated[build.rows[1].name.unwrap()].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Service Rifle (2)"));
        assert_eq!(build.rows[1].count, None, "vanilla row has no separate count text child");
        assert_eq!(
            evaluated[build.rows[1].marker.unwrap()].filename.as_ref().map(MenuValue::as_text).as_deref(),
            Some("square_filled.dds")
        );
        assert_eq!(second.y.as_ref().and_then(MenuValue::as_number), Some(26.0));
        assert_eq!(evaluated[build.rows[1].marker.unwrap()].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[build.row_roots[2]].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));

        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 0, InventoryTab::Aid), 0);
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(evaluated[build.row_roots[0]].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Stimpak (3)"));
        assert_eq!(evaluated[build.row_roots[1]].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Sunset Sarsaparilla"));
        assert_eq!(evaluated[build.row_roots[2]].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
    }
    #[test]
    fn creates_template_rows_and_binds_three_items_with_stable_positions() {
        let mut menu = fixture_menu();
        let (build, warnings) = create_inventory_menu(&mut menu, &EmptyMenuEnvironment).unwrap();
        assert_eq!(build.row_roots.len(), MAX_VISIBLE_ROWS);
        assert!(warnings.is_empty(), "unexpected fixture warnings: {warnings:?}");
        let items = vec![
            entry("10mm Pistol", InventoryTab::Weapons, 50),
            entry("Service Rifle", InventoryTab::Weapons, 120),
            entry("9mm Pistol", InventoryTab::Weapons, 40),
        ];
        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 1, InventoryTab::Weapons), 1);
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        let first = &evaluated[build.row_roots[0]];
        let second = &evaluated[build.row_roots[1]];
        let third = &evaluated[build.row_roots[2]];
        assert_eq!(first.visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(second.visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(third.visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(first.y.as_ref().and_then(MenuValue::as_number), Some(2.0));
        assert_eq!(second.y.as_ref().and_then(MenuValue::as_number), Some(22.0));
        assert_eq!(third.y.as_ref().and_then(MenuValue::as_number), Some(42.0));
        assert_eq!(evaluated[build.row_roots[0]].traits.get("_y").and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[build.row_roots[1]].traits.get("_y").and_then(MenuValue::as_number), Some(20.0));
        assert_eq!(evaluated[build.row_roots[2]].traits.get("_y").and_then(MenuValue::as_number), Some(40.0));
        assert_eq!(inventory_tile_position(&evaluated, build.row_roots[0]).1, 42.0);
        assert_eq!(inventory_tile_position(&evaluated, build.row_roots[1]).1, 62.0);
        assert_eq!(inventory_tile_position(&evaluated, build.row_roots[2]).1, 82.0);
        let name_index = build.rows[1].name.unwrap();
        assert_eq!(evaluated[name_index].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Service Rifle"));
        let count_index = build.rows[1].count.unwrap();
        assert_eq!(evaluated[count_index].string.as_ref().map(MenuValue::as_text).as_deref(), Some(""));
        let weight_index = build.weight_value.unwrap();
        let value_index = build.item_value.unwrap();
        assert_ne!(weight_index, value_index, "weight and value must bind distinct tiles");
        assert_eq!(evaluated[weight_index].string.as_ref().map(MenuValue::as_text).as_deref(), Some("WG 2.50"));
        assert_eq!(evaluated[value_index].string.as_ref().map(MenuValue::as_text).as_deref(), Some("VAL 120"));
    }

    #[test]
    fn category_selection_and_empty_categories_are_bounded() {
        let mut menu = fixture_menu();
        let (build, _) = create_inventory_menu(&mut menu, &EmptyMenuEnvironment).unwrap();
        let items = vec![entry("Stimpak", InventoryTab::Aid, 75)];
        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 99, InventoryTab::Aid), 0);
        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 0, InventoryTab::Weapons), 0);
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(evaluated[build.row_roots[0]].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
    }

    #[test]
    fn creates_vanilla_named_tab_buttons_and_filters_rows() {
        const XML: &str = r#"
<menu name="InventoryMenu">
  <rect name="GLOW_BRANCH">
    <rect name="IM_MainRect">
      <hotrect name="IM_InventoryList">
        <_scroll_delta>26</_scroll_delta>
        <_enabled>1</_enabled>
        <locus>1</locus>
      </hotrect>
      <rect name="IM_ItemInfoRect">
        <text name="IM_ItemWeightValue"><string>WG 0</string></text>
        <text name="IM_ItemValueValue"><string>VAL 0</string></text>
      </rect>
    </rect>
    <rect name="IM_Tabline">
      <width>855</width>
      <height>60</height>
      <_buttoncount>0</_buttoncount>
      <_currenttab>0</_currenttab>
      <_leftlinelength>0</_leftlinelength>
      <_enabled>1</_enabled>
    </rect>
  </rect>
  <template name="IM_InventoryListTemplate">
    <hotrect name="IM_InventoryListTemplateRect">
      <x>32</x><y>2</y><width>393</width><height>0</height>
      <target>1</target><visible>1</visible>
      <text name="ListItemText">
        <string><copy src="parent()" trait="string"/></string>
        <wrapwidth>300</wrapwidth><x>40</x><y>20</y>
      </text>
      <image name="IM_Template_ItemMarker">
        <filename>square_filled.dds</filename>
        <visible>0</visible>
      </image>
    </hotrect>
  </template>
  <template name="TabButtonTemplate">
    <hotrect name="TabButton">
      <width>100</width><height>60</height><target>1</target>
      <_selected>
        <copy src="parent()" trait="_CurrentTab"/>
        <eq src="me()" trait="listindex"/>
      </_selected>
      <text name="TabButtonText">
        <string><copy src="parent()" trait="string"/></string>
      </text>
    </hotrect>
  </template>
</menu>
"#;
        let mut menu = MenuInstance::load(
            INVENTORY_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(INVENTORY_MENU_FILE) {
                    Some((XML.as_bytes().to_vec(), "hand-built tab template fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap();
        let (build, warnings) = create_inventory_menu(&mut menu, &EmptyMenuEnvironment).unwrap();
        assert!(!warnings.iter().any(|warning| {
            warning.contains("tab tile not found")
                || warning.contains("could not instantiate")
                || warning.contains("has no text child")
        }), "tab creation warnings: {warnings:?}");
        for (slot, tab) in InventoryTab::ALL.iter().copied().enumerate() {
            let path = format!("{INVENTORY_TABLINE_PATH}/{}", tab.tile_name());
            assert!(menu.tile_index(&path).is_some(), "missing tab {path}");
            assert_eq!(
                menu.trait_value(&path, "listindex").and_then(|value| value.as_number()),
                Some(slot as f64)
            );
        }

        let mut items = vec![
            entry("10mm Pistol", InventoryTab::Weapons, 50),
            entry("Service Rifle", InventoryTab::Weapons, 120),
            entry("Armored Vault Suit", InventoryTab::Apparel, 80),
            entry("Combat Armor", InventoryTab::Apparel, 150),
            entry("Stimpak", InventoryTab::Aid, 75),
            entry("Sunset Sarsaparilla", InventoryTab::Aid, 5),
        ];
        items[3].count = 2;
        assert_eq!(
            update_inventory_menu(&mut menu, &items, &build, 1, InventoryTab::Apparel),
            1
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(
            evaluated[build.tabline].traits.get("_currenttab").and_then(MenuValue::as_number),
            Some(1.0)
        );
        for (slot, tab) in InventoryTab::ALL.iter().copied().enumerate() {
            let label = build.tab_labels[slot].expect("template text child should be discovered");
            assert_eq!(
                evaluated[label].string.as_ref().map(MenuValue::as_text).as_deref(),
                Some(tab.label())
            );
        }
        assert_eq!(
            evaluated[build.tab_labels[1].unwrap()].traits.get("alpha").and_then(MenuValue::as_number),
            Some(255.0)
        );
        let apparel_root = menu.tile_index(&format!("{INVENTORY_TABLINE_PATH}/Apparel")).unwrap();
        let weapons_root = menu.tile_index(&format!("{INVENTORY_TABLINE_PATH}/Weapons")).unwrap();
        assert!(evaluated[apparel_root].traits.get("_selected").is_some_and(MenuValue::is_true));
        assert!(!evaluated[weapons_root].traits.get("_selected").is_some_and(MenuValue::is_true));
        assert_eq!(
            evaluated[build.rows[0].name.unwrap()].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Armored Vault Suit")
        );
        assert_eq!(
            evaluated[build.rows[1].name.unwrap()].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Combat Armor (2)")
        );
        assert_eq!(evaluated[build.row_roots[0]].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[build.row_roots[1]].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[build.row_roots[2]].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[build.rows[0].marker.unwrap()].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[build.rows[1].marker.unwrap()].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
    }

    #[test]
    fn item_stats_fill_weapon_apparel_and_aid_cards_from_entry() {
        let mut menu = fixture_menu();
        let (build, warnings) = create_inventory_menu(&mut menu, &EmptyMenuEnvironment).unwrap();
        assert!(
            !warnings.iter().any(|warning| warning.contains("item stat card tile not found")),
            "stats card bindings: {warnings:?}"
        );
        let mut items = vec![
            entry("10mm Pistol", InventoryTab::Weapons, 120),
            entry("Stimpak", InventoryTab::Aid, 75),
            entry("Armored Vault Suit", InventoryTab::Apparel, 80),
        ];
        items[0].stats = InventoryItemStats {
            base_damage: Some(23),
            attack_shots_per_sec: Some(1.234),
            condition: Some(0.75),
            ..InventoryItemStats::default()
        };
        items[1].stats.effects = Some("Restore 30 HP".to_owned());
        items[2].stats.damage_resistance = Some(15.4);
        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 0, InventoryTab::Weapons), 0);
        update_item_stats_menu(
            &mut menu,
            &items,
            &build,
            0,
            InventoryTab::Weapons,
            Some("Weight"),
            Some("Value"),
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        let effects = build.item_stats.roots[6].unwrap();
        let mod_one = build.item_stats.roots[7].unwrap();
        let mod_two = build.item_stats.roots[8].unwrap();
        let mod_three = build.item_stats.roots[9].unwrap();
        assert_eq!(evaluated[effects].y.as_ref().and_then(MenuValue::as_number), Some(200.0));
        assert_eq!(evaluated[mod_one].y.as_ref().and_then(MenuValue::as_number), Some(200.0));
        assert_eq!(evaluated[mod_two].y.as_ref().and_then(MenuValue::as_number), Some(200.0));
        assert_eq!(evaluated[mod_three].y.as_ref().and_then(MenuValue::as_number), Some(200.0));
        let weight_info = build.item_stats.roots[ITEM_STATS_WEIGHT].unwrap();
        let value_info = build.item_stats.roots[ITEM_STATS_VALUE].unwrap();
        assert_eq!(evaluated[weight_info].x.as_ref().and_then(MenuValue::as_number), Some(12.0));
        assert_eq!(evaluated[weight_info].y.as_ref().and_then(MenuValue::as_number), Some(16.0));
        assert_eq!(evaluated[value_info].x.as_ref().and_then(MenuValue::as_number), Some(34.0));
        assert_eq!(evaluated[value_info].y.as_ref().and_then(MenuValue::as_number), Some(16.0));
        let weight = build.item_stats.roots[ITEM_STATS_WEIGHT].unwrap();
        let value = build.item_stats.roots[ITEM_STATS_VALUE].unwrap();
        assert_eq!(evaluated[weight].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[value].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[weight].traits.get("_title").map(MenuValue::as_text).as_deref(), Some("Weight"));
        assert_eq!(evaluated[weight].traits.get("_value").map(MenuValue::as_text).as_deref(), Some("2.50"));
        assert_eq!(evaluated[value].traits.get("_title").map(MenuValue::as_text).as_deref(), Some("Value"));
        assert_eq!(evaluated[value].traits.get("_value").map(MenuValue::as_text).as_deref(), Some("120"));
        let dam = build.item_stats.roots[ITEM_STATS_DAM].unwrap();
        let dps = build.item_stats.roots[ITEM_STATS_DPS].unwrap();
        let condition = build.item_stats.roots[ITEM_STATS_CONDITION].unwrap();
        assert_eq!(evaluated[dam].traits.get("_value").map(MenuValue::as_text).as_deref(), Some("23"));
        assert_eq!(evaluated[dps].traits.get("_value").map(MenuValue::as_text).as_deref(), Some("28.4"));
        let condition_meter = build.item_stats.condition_meter.unwrap();
        assert_eq!(evaluated[condition].traits.get("_title").map(MenuValue::as_text).as_deref(), Some("CND"));
        assert_eq!(evaluated[condition_meter].traits.get("_value").and_then(MenuValue::as_number), Some(0.75));
        for (slot, root) in build.item_stats.roots.iter().copied().enumerate() {
            if inventory_stat_visible(InventoryTab::Weapons, slot, true) {
                continue;
            }
            if let Some(root) = root {
                assert_eq!(evaluated[root].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
            }
        }
        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 0, InventoryTab::Aid), 0);
        update_item_stats_menu(
            &mut menu,
            &items,
            &build,
            0,
            InventoryTab::Aid,
            Some("Weight"),
            Some("Value"),
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(evaluated[weight].traits.get("_value").map(MenuValue::as_text).as_deref(), Some(""));
        assert_eq!(evaluated[weight].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[value].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[effects].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[effects].traits.get("_title").map(MenuValue::as_text).as_deref(), Some("EFFECTS"));
        assert_eq!(evaluated[effects].traits.get("_value").map(MenuValue::as_text).as_deref(), Some("Restore 30 HP"));
        assert_eq!(evaluated[effects].y.as_ref().and_then(MenuValue::as_number), Some(100.0));
        assert_eq!(evaluated[mod_one].y.as_ref().and_then(MenuValue::as_number), Some(100.0));
        assert_eq!(evaluated[mod_two].y.as_ref().and_then(MenuValue::as_number), Some(100.0));
        assert_eq!(evaluated[mod_three].y.as_ref().and_then(MenuValue::as_number), Some(100.0));
        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 0, InventoryTab::Apparel), 0);
        update_item_stats_menu(&mut menu, &items, &build, 0, InventoryTab::Apparel, Some("Weight"), Some("Value"));
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        let resistance = build.item_stats.roots[ITEM_STATS_DAMAGE_RESISTANCE].unwrap();
        assert_eq!(evaluated[effects].y.as_ref().and_then(MenuValue::as_number), Some(200.0));
        assert_eq!(evaluated[mod_one].y.as_ref().and_then(MenuValue::as_number), Some(200.0));
        assert_eq!(evaluated[mod_two].y.as_ref().and_then(MenuValue::as_number), Some(200.0));
        assert_eq!(evaluated[mod_three].y.as_ref().and_then(MenuValue::as_number), Some(200.0));
        assert_eq!(evaluated[resistance].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[resistance].traits.get("_title").map(MenuValue::as_text).as_deref(), Some("DR"));
        assert_eq!(evaluated[resistance].traits.get("_value").map(MenuValue::as_text).as_deref(), Some("15"));
        assert_eq!(evaluated[weight].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[value].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
    }
    #[test]
    fn player_header_roots_are_visible_with_native_values_on_every_tab() {
        let mut menu = fixture_menu();
        let (build, warnings) = create_inventory_menu(&mut menu, &InventoryHeaderEnvironment).unwrap();
        assert!(warnings.iter().all(|warning| !warning.contains("player header tile not found")), "{warnings:?}");
        assert!(build.player_header.roots.iter().all(Option::is_some));
        let items = vec![
            entry("10mm Pistol", InventoryTab::Weapons, 50),
            entry("Combat Armor", InventoryTab::Apparel, 80),
            entry("Stimpak", InventoryTab::Aid, 75),
            entry("Scrap Metal", InventoryTab::Misc, 4),
            entry("9mm Round", InventoryTab::Ammo, 1),
        ];
        let values = PlayerHeaderValues {
            hp: "45/50".to_owned(),
            dr: "25".to_owned(),
            dt: "12".to_owned(),
            weight: "46/70".to_owned(),
            caps: "1250".to_owned(),
        };
        let expected = values.slots();
        let headline = menu.tile_index(INVENTORY_PLAYER_HEADER_PATH).unwrap();
        for tab in InventoryTab::ALL {
            update_inventory_menu(&mut menu, &items, &build, 0, tab);
            update_item_stats_menu(
                &mut menu, &items, &build, 0, tab, Some("Weight"), Some("Value"),
            );
            update_player_header_menu(&mut menu, &build, &values);
            let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
            let visible_header_count = evaluated.iter().filter(|tile| {
                tile.parent_index == Some(headline)
                    && tile.name.as_deref().and_then(player_header_slot).is_some()
                    && tile.visible.as_ref().and_then(MenuValue::as_number) == Some(1.0)
            }).count();
            assert_eq!(visible_header_count, 5, "tab {:?}", tab);
            for slot in 0..PLAYER_HEADER_ROOT_NAMES.len() {
                let root = build.player_header.roots[slot].unwrap();
                assert_eq!(
                    evaluated[root].visible.as_ref().and_then(MenuValue::as_number),
                    Some(1.0),
                    "{} on {:?}", PLAYER_HEADER_ROOT_NAMES[slot], tab,
                );
                assert_eq!(
                    evaluated[root].traits.get("_value").map(MenuValue::as_text).as_deref(),
                    Some(expected[slot]),
                    "{} value on {:?}", PLAYER_HEADER_ROOT_NAMES[slot], tab,
                );
                let text = build.player_header.value_texts[slot].unwrap();
                assert_eq!(
                    evaluated[text].string.as_ref().map(MenuValue::as_text).as_deref(),
                    Some(expected[slot]),
                    "{} text on {:?}", PLAYER_HEADER_ROOT_NAMES[slot], tab,
                );
            }
        }
    }
    #[test]
    fn category_headers_and_action_prompts_follow_selected_item_state() {
        let mut menu = fixture_menu();
        let (build, warnings) = create_inventory_menu(&mut menu, &InventoryHeaderEnvironment).unwrap();
        assert!(warnings.iter().all(|warning| !warning.contains("item stat card tile not found")));
        let mut items = vec![
            entry("10mm Pistol", InventoryTab::Weapons, 50),
            entry("Combat Armor", InventoryTab::Apparel, 80),
            entry("Stimpak", InventoryTab::Aid, 75),
            entry("Scrap Metal", InventoryTab::Misc, 4),
            entry("9mm Round", InventoryTab::Ammo, 1),
        ];
        items[0].stats = InventoryItemStats { base_damage: Some(12), attack_shots_per_sec: Some(2.0), condition: Some(0.6), ..InventoryItemStats::default() };
        items[1].stats.damage_resistance = Some(20.0);
        items[2].stats.effects = Some("Restore 30 HP".to_owned());
        let expected: [&[usize]; 5] = [
            &[
                ITEM_STATS_DPS, ITEM_STATS_WEIGHT, ITEM_STATS_VALUE, ITEM_STATS_DAM,
                ITEM_STATS_CONDITION,
            ],
            &[
                ITEM_STATS_DAMAGE_RESISTANCE, ITEM_STATS_WEIGHT, ITEM_STATS_VALUE,
            ],
            &[ITEM_STATS_EFFECTS],
            &[ITEM_STATS_VALUE],
            &[ITEM_STATS_VALUE],
        ];
        for (tab_index, tab) in InventoryTab::ALL.iter().copied().enumerate() {
            update_inventory_menu(&mut menu, &items, &build, 0, tab);
            update_item_stats_menu(&mut menu, &items, &build, 0, tab, Some("WG"), Some("VAL"));
            let evaluated = menu.evaluate(&InventoryHeaderEnvironment).to_vec();
            for (slot, root) in build.item_stats.roots.iter().copied().enumerate() {
                if let Some(root) = root {
                    let visible = evaluated[root].visible.as_ref().and_then(MenuValue::as_number) == Some(1.0);
                    assert_eq!(visible, expected[tab_index].contains(&slot), "tab {:?}, card {}", tab, ITEM_STATS_CARD_NAMES[slot]);
                    if visible {
                        let title = match slot {
                            ITEM_STATS_DAM => "DAM",
                            ITEM_STATS_DPS => "DPS",
                            ITEM_STATS_WEIGHT => "WG",
                            ITEM_STATS_DAMAGE_RESISTANCE => "DR",
                            ITEM_STATS_DAMAGE_THRESHOLD => "DT",
                            ITEM_STATS_VALUE => "VAL",
                            ITEM_STATS_CONDITION => "CND",
                            ITEM_STATS_EFFECTS => "EFFECTS",
                            _ => unreachable!("only native header roots are visible"),
                        };
                        assert_eq!(
                            evaluated[root].traits.get("_title").map(MenuValue::as_text).as_deref(),
                            Some(title),
                            "tab {:?}, title for {}",
                            tab,
                            ITEM_STATS_CARD_NAMES[slot],
                        );
                    }
                }
            }
            let target = |index: Option<usize>| evaluated[index.unwrap()].traits.get("target").and_then(MenuValue::as_number);
            assert_eq!(target(build.buttons.equip), Some(if matches!(tab, InventoryTab::Weapons | InventoryTab::Apparel | InventoryTab::Aid) { 1.0 } else { 0.0 }));
            assert_eq!(target(build.buttons.drop_item), Some(1.0), "Drop is targetable for a selected {:?} item", tab);
            assert_eq!(target(build.buttons.repair), Some(0.0), "single-count fixture item is not repairable on {:?}", tab);
            assert_eq!(target(build.buttons.hotkey), Some(if tab == InventoryTab::Ammo { 0.0 } else { 1.0 }));
            assert_eq!(target(build.buttons.modify), Some(1.0));
        }
        let repair_available = inventory_button_state(true, true, true, InventoryTab::Weapons);
        assert!(repair_available.repair && repair_available.equip && repair_available.drop_item);
        let disabled_equip = inventory_button_state(true, false, false, InventoryTab::Misc);
        assert!(!disabled_equip.equip);
        let none = inventory_button_state(false, true, true, InventoryTab::Weapons);
        assert!(!none.equip && !none.repair && !none.drop_item && !none.modify && !none.hotkey);
    }
    /// c-269 (I5): UpdateButtons writes only `target`; the XML keeps each
    /// button's visibility (controller/keyring) and placement (`_y`). The old
    /// driver re-stacked and re-showed every button → overlapping prompts.
    #[test]
    fn action_buttons_get_only_target_writes() {
        let mut menu = fixture_menu();
        let (build, _) = create_inventory_menu(&mut menu, &InventoryHeaderEnvironment).unwrap();
        let before = menu.evaluate(&InventoryHeaderEnvironment).to_vec();
        let mut weapon = entry("Service Rifle", InventoryTab::Weapons, 50);
        weapon.count = 2;
        weapon.stats.condition = Some(0.6);
        update_inventory_menu(&mut menu, &[weapon], &build, 0, InventoryTab::Weapons);
        let after = menu.evaluate(&InventoryHeaderEnvironment).to_vec();
        for (label, index, target) in [
            ("Equip", build.buttons.equip.unwrap(), 1.0),
            ("Drop", build.buttons.drop_item.unwrap(), 1.0),
            ("Repair", build.buttons.repair.unwrap(), 1.0),
            ("Hot Key", build.buttons.hotkey.unwrap(), 1.0),
            ("Mod", build.buttons.modify.unwrap(), 1.0),
        ] {
            assert_eq!(after[index].y, before[index].y, "{label} keeps its XML y");
            assert_eq!(after[index].visible, before[index].visible, "{label} keeps its XML visibility");
            assert_eq!(after[index].traits.get("target").and_then(MenuValue::as_number), Some(target), "{label} target");
        }
    }
    #[test]
    fn vanilla_prompt_strings_bind_to_their_own_text_tiles() {
        let mut menu = fixture_menu();
        let (build, _) = create_inventory_menu(&mut menu, &InventoryHeaderEnvironment).unwrap();
        let evaluated = menu.evaluate(&InventoryHeaderEnvironment).to_vec();
        for (index, expected) in [
            (build.buttons.equip_text, "Equip"),
            (build.buttons.drop_text, "Drop"),
            (build.buttons.repair_text, "Repair"),
            (build.buttons.hotkey_text, "Hot Key"),
            (build.buttons.modify_text, "Mod"),
            (build.buttons.repair_hint, "R"),
            (build.buttons.modify_hint, "X"),
        ] {
            let index = index.expect("button text binding should exist in the fixture");
            assert_eq!(
                evaluated[index].string.as_ref().map(MenuValue::as_text).as_deref(),
                Some(expected)
            );
        }
    }

    fn inventory_stat_visible(tab: InventoryTab, slot: usize, selected: bool) -> bool {
        if !selected { return false; }
        match tab {
            InventoryTab::Weapons => matches!(slot,
                ITEM_STATS_DPS | ITEM_STATS_WEIGHT | ITEM_STATS_VALUE | ITEM_STATS_DAM
                    | ITEM_STATS_CONDITION
            ),
            InventoryTab::Apparel => matches!(slot,
                ITEM_STATS_DAMAGE_RESISTANCE | ITEM_STATS_WEIGHT | ITEM_STATS_VALUE
            ),
            InventoryTab::Aid => slot == ITEM_STATS_EFFECTS,
            InventoryTab::Misc | InventoryTab::Ammo => slot == ITEM_STATS_VALUE,
        }
    }

    #[test]
    fn tabline_layout_uses_measured_widths_and_native_even_gaps() {
        const XML: &str = r#"
<menu name="InventoryMenu">
  <rect name="GLOW_BRANCH">
    <rect name="IM_Tabline">
      <width>855</width><height>60</height>
      <_buttoncount>0</_buttoncount><_leftlinelength>0</_leftlinelength>
    </rect>
  </rect>
  <template name="TabButtonTemplate">
    <hotrect name="TabButton">
      <width>100</width><height>60</height><_horbuf>35</_horbuf>
      <text name="TabButtonText">
        <x>8</x><y>12</y><font>2</font><string><copy src="parent()" trait="string"/></string>
      </text>
    </hotrect>
  </template>
</menu>
"#;
        let mut menu = MenuInstance::load(
            INVENTORY_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(INVENTORY_MENU_FILE) {
                    Some((XML.as_bytes().to_vec(), "hand-built tabline layout fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap();
        for (index, (tile_name, label)) in INVENTORY_TAB_LABELS.iter().copied().enumerate() {
            let button = menu
                .add_template_instance(
                    INVENTORY_TABLINE_PATH,
                    INVENTORY_TAB_TEMPLATE,
                    Some(tile_name),
                )
                .unwrap();
            assert!(menu.set_trait_index(button, "listindex", MenuValue::Number(index as f64)));
            assert!(menu.set_trait_index(button, "string", MenuValue::Text(label.to_owned())));
        }

        let fake_text_width = |label: &str| match label {
            "Weapons" => 50.5,
            "Apparel" => 60.8,
            "Aid" => 20.25,
            "Misc." => 32.5,
            "Ammo" => 35.5,
            _ => 0.0,
        };
        layout_tabline(
            &mut menu,
            INVENTORY_TABLINE_PATH,
            &INVENTORY_TAB_LABELS,
            &fake_text_width,
        )
        .unwrap();

        assert_eq!(
            menu.trait_value(INVENTORY_TABLINE_PATH, "_LeftLineLength")
                .and_then(|value| value.as_number()),
            Some(51.0),
        );
        assert_eq!(
            menu.trait_value(INVENTORY_TABLINE_PATH, "_ButtonCount")
                .and_then(|value| value.as_number()),
            Some(5.0),
        );
        let expected_x = [51.0, 222.0, 403.0, 544.0, 697.0];
        let mut previous_x = f64::NEG_INFINITY;
        for ((tile_name, _), expected) in INVENTORY_TAB_LABELS.iter().zip(expected_x) {
            let path = format!("{INVENTORY_TABLINE_PATH}/{tile_name}");
            let x = menu
                .trait_value(&path, "x")
                .and_then(|value| value.as_number())
                .unwrap();
            let width = menu
                .trait_value(&path, "width")
                .and_then(|value| value.as_number())
                .unwrap();
            assert_eq!(x, expected, "wrong x for {path}");
            assert!(x > previous_x, "tabs must move left-to-right: {path}");
            assert!(x + width <= 855.0, "tab extends past tabline: {path}");
            previous_x = x;
        }

        // Check the coordinates consumed by the actual retained draw-list
        // builder. Moving only the hotrect is insufficient when it is not a
        // locus: its text child would remain at the same screen position.
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        let mut draw_items = Vec::new();
        crate::menu_retained::build_draw_items(&evaluated, &mut draw_items);
        let mut previous_caption_x = f32::NEG_INFINITY;
        for ((tile_name, _), button_x) in INVENTORY_TAB_LABELS.iter().zip(expected_x) {
            let label_path = format!("{INVENTORY_TABLINE_PATH}/{tile_name}/TabButtonText");
            let label_index = menu.tile_index(&label_path).expect("tab caption exists");
            let caption = &draw_items[label_index];
            assert_eq!(caption.kind, crate::menu_retained::DrawKind::Text);
            assert_eq!(caption.x, (button_x + 8.0) as f32, "wrong rendered x for {label_path}");
            assert_eq!(caption.y, 12.0, "wrong rendered y for {label_path}");
            assert!(caption.x > previous_caption_x, "tab captions must be distinct: {label_path}");
            previous_caption_x = caption.x;
        }
    }
}
