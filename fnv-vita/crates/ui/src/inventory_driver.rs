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
//! (name, count, icon) and the selected weight/value fields by matching XML
//! tile names. Missing optional bindings are reported as warnings, not guessed.

use crate::menu_eval::{EmptyMenuEnvironment, EvaluatedTile, MenuInstance, MenuValue};

pub const INVENTORY_MENU_FILE: &str = "menus\\main\\inventory_menu.xml";
pub const INVENTORY_LIST_PATH: &str =
    "InventoryMenu/GLOW_BRANCH/IM_MainRect/IM_InventoryList";
pub const INVENTORY_TABLINE_PATH: &str = "InventoryMenu/GLOW_BRANCH/IM_Tabline";
pub const INVENTORY_ROW_TEMPLATE: &str = "IM_InventoryListTemplate";
pub const MAX_VISIBLE_ROWS: usize = 14;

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

#[derive(Debug, Clone, PartialEq)]
pub struct InventoryEntry {
    pub name: String,
    pub count: i32,
    pub weight: f32,
    pub value: i32,
    pub icon_path: String,
    pub category: InventoryTab,
}

#[derive(Debug, Clone, Copy)]
struct RowBinding {
    root: usize,
    name: Option<usize>,
    count: Option<usize>,
    icon: Option<usize>,
    marker: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct InventoryMenuBuild {
    /// Root tile indices returned by AddTileFromTemplate, in row order.
    /// These are intentionally indices rather than paths: vanilla repeats the
    /// same `IM_InventoryListTemplateRect` name for every row.
    pub row_roots: Vec<usize>,
    rows: Vec<RowBinding>,
    tab_labels: [Option<usize>; 5],
    weight_value: Option<usize>,
    item_value: Option<usize>,
    row_y: f64,
    row_height: f64,
}

/// Clone the vanilla row template under the list container and discover the
/// available XML bindings. The list is allocated once and reused on selection
/// and category changes; it is not rebuilt in the frame draw path.
pub fn create_inventory_menu(
    menu: &mut MenuInstance,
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

    // Add one row first so its own local Y and height can seed the repeated
    // slots. The list parent's Y is inherited separately when `locus != 0`.
    let first = menu.add_template_instance(
        INVENTORY_LIST_PATH,
        INVENTORY_ROW_TEMPLATE,
        None,
    )?;
    let first_evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
    let row_y = first_evaluated
        .get(first)
        .and_then(|tile| tile.y.as_ref())
        .and_then(MenuValue::as_number)
        .unwrap_or(0.0);
    let row_height = first_evaluated
        .get(first)
        .and_then(|tile| tile.height.as_ref())
        .and_then(MenuValue::as_number)
        .filter(|height| height.is_finite() && *height > 1.0)
        .unwrap_or(24.0);

    let mut row_roots = Vec::with_capacity(MAX_VISIBLE_ROWS);
    row_roots.push(first);
    for _ in 1..MAX_VISIBLE_ROWS {
        let root = menu.add_template_instance(
            INVENTORY_LIST_PATH,
            INVENTORY_ROW_TEMPLATE,
            None,
        )?;
        row_roots.push(root);
    }

    let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();

    let mut warnings = Vec::new();
    let mut rows = Vec::with_capacity(row_roots.len());
    for (row_number, root) in row_roots.iter().copied().enumerate() {
        let descendants = descendant_indices(&evaluated, root);
        let name = find_descendant(&evaluated, &descendants, |tile| {
            is_text(tile) && name_contains(tile, &["itemname", "item_name", "name"])
        }).or_else(|| first_text(&evaluated, &descendants, 0));
        let count = find_descendant(&evaluated, &descendants, |tile| {
            is_text(tile) && name_contains(tile, &["count", "quantity", "stack"])
        }).or_else(|| first_text(&evaluated, &descendants, 1));
        let icon = find_descendant(&evaluated, &descendants, |tile| {
            tile.kind.eq_ignore_ascii_case("image")
                && name_contains(tile, &["itemicon", "item_icon", "icon"])
        }).or_else(|| {
            descendants
                .iter()
                .copied()
                .find(|index| evaluated.get(*index).map_or(false, |tile| tile.kind.eq_ignore_ascii_case("image")))
        });
        let marker = find_descendant(&evaluated, &descendants, |tile| {
            name_contains(tile, &["itemmarker", "item_marker", "marker"])
        });
        if name.is_none() {
            warnings.push(format!(
                "inventory row {row_number}: no text child matched the item-name binding"
            ));
        }
        if count.is_none() {
            warnings.push(format!(
                "inventory row {row_number}: no text child matched the count binding"
            ));
        }
        if icon.is_none() {
            warnings.push(format!(
                "inventory row {row_number}: no image child matched the icon binding"
            ));
        }
        rows.push(RowBinding { root, name, count, icon, marker });
        menu.set_trait_index(root, "visible", MenuValue::Number(0.0));
    }

    let mut tab_labels = [None; 5];
    for (slot, tab) in InventoryTab::ALL.iter().copied().enumerate() {
        let path = format!("{INVENTORY_TABLINE_PATH}/{}", tab.tile_name());
        let tab_root = menu.tile_index(&path).or_else(|| {
            // Some UI replacements retain the visible label as the tile name.
            menu.tile_index(&format!("{INVENTORY_TABLINE_PATH}/{}", tab.label()))
        });
        let label_index = tab_root.and_then(|root| {
            if evaluated.get(root).map_or(false, is_text) {
                Some(root)
            } else {
                let descendants = descendant_indices(&evaluated, root);
                first_text(&evaluated, &descendants, 0)
            }
        });
        tab_labels[slot] = label_index.or(tab_root);
        if tab_labels[slot].is_none() {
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
            tab_labels,
            weight_value,
            item_value,
            row_y,
            row_height,
        },
        warnings,
    ))
}

/// Fill the already-created row slots for one category. `selected` is the
/// category-local item index, matching the menu's highlighted list item.
/// Returns the clamped selected index (zero when the category is empty).
pub fn update_inventory_menu(
    menu: &mut MenuInstance,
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
    let page_start = (selected / MAX_VISIBLE_ROWS) * MAX_VISIBLE_ROWS;

    for (slot, row) in build.rows.iter().enumerate() {
        let entry = entries
            .iter()
            .filter(|entry| entry.category == tab)
            .nth(page_start + slot);
        menu.set_trait_index(
            row.root,
            "visible",
            MenuValue::Number(if entry.is_some() { 1.0 } else { 0.0 }),
        );
        menu.set_trait_index(
            row.root,
            "y",
            MenuValue::Number(build.row_y + build.row_height * slot as f64),
        );
        if let Some(entry) = entry {
            if let Some(index) = row.name {
                menu.set_trait_index(index, "string", MenuValue::Text(entry.name.clone()));
            }
            if let Some(index) = row.count {
                menu.set_trait_index(index, "string", MenuValue::Text(format!("x{}", entry.count)));
            }
            if let Some(index) = row.icon {
                menu.set_trait_index(index, "filename", MenuValue::Text(entry.icon_path.clone()));
            }
            let is_selected = page_start + slot == selected;
            if let Some(index) = row.marker {
                menu.set_trait_index(
                    index,
                    "visible",
                    MenuValue::Number(if is_selected { 1.0 } else { 0.0 }),
                );
            } else {
                menu.set_trait_index(
                    row.root,
                    "alpha",
                    MenuValue::Number(if is_selected { 255.0 } else { 190.0 }),
                );
            }
        }
    }

    let selected_entry = entries.iter().filter(|entry| entry.category == tab).nth(selected);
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

    const FIXTURE_XML: &str = r#"
<menu name="InventoryMenu">
  <rect name="GLOW_BRANCH">
    <rect name="IM_MainRect">
      <rect name="IM_InventoryList"><x>12</x><y>40</y><locus>1</locus></rect>
      <rect name="IM_Details">
        <text name="IM_ItemWeightValue"><string>WG 0</string></text>
        <text name="IM_ItemValueValue"><string>VAL 0</string></text>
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
    <image name="IM_InventoryListTemplateRect"><x>0</x><y>2</y><height>20</height>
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

    fn entry(name: &str, category: InventoryTab, value: i32) -> InventoryEntry {
        InventoryEntry {
            name: name.to_owned(),
            count: 1,
            weight: 2.5,
            value,
            icon_path: format!("textures\\interface\\icons\\{}.dds", name.replace(' ', "_")),
            category,
        }
    }

    #[test]
    fn creates_template_rows_and_binds_three_items_with_stable_positions() {
        let mut menu = fixture_menu();
        let (build, warnings) = create_inventory_menu(&mut menu).unwrap();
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
        assert_eq!(inventory_tile_position(&evaluated, build.row_roots[0]).1, 42.0);
        assert_eq!(inventory_tile_position(&evaluated, build.row_roots[1]).1, 62.0);
        assert_eq!(inventory_tile_position(&evaluated, build.row_roots[2]).1, 82.0);
        let name_index = build.rows[1].name.unwrap();
        assert_eq!(evaluated[name_index].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Service Rifle"));
        let count_index = build.rows[1].count.unwrap();
        assert_eq!(evaluated[count_index].string.as_ref().map(MenuValue::as_text).as_deref(), Some("x1"));
        let weight_index = build.weight_value.unwrap();
        let value_index = build.item_value.unwrap();
        assert_ne!(weight_index, value_index, "weight and value must bind distinct tiles");
        assert_eq!(evaluated[weight_index].string.as_ref().map(MenuValue::as_text).as_deref(), Some("WG 2.50"));
        assert_eq!(evaluated[value_index].string.as_ref().map(MenuValue::as_text).as_deref(), Some("VAL 120"));
    }

    #[test]
    fn category_selection_and_empty_categories_are_bounded() {
        let mut menu = fixture_menu();
        let (build, _) = create_inventory_menu(&mut menu).unwrap();
        let items = vec![entry("Stimpak", InventoryTab::Aid, 75)];
        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 99, InventoryTab::Aid), 0);
        assert_eq!(update_inventory_menu(&mut menu, &items, &build, 0, InventoryTab::Weapons), 0);
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(evaluated[build.row_roots[0]].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
    }
}
