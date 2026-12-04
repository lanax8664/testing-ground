//! ContainerMenu runtime writes layered over the original container_menu.xml.
//! Both list boxes use the shared row implementation in inventory_driver.
use crate::inventory_driver::{self, ListRowData, ListRows, MAX_VISIBLE_ROWS};
use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};
pub const CONTAINER_MENU_FILE: &str = "menus\\container_menu.xml";
pub const PLAYER_LIST_PATH: &str =
    "ContainerMenu/NOGLOW_BRANCH/CM_ItemsRect/CM_Items_InventoryList";
pub const CONTAINER_LIST_PATH: &str =
    "ContainerMenu/NOGLOW_BRANCH/CM_ContainerRect/CM_Container_InventoryList";
pub const CONTAINER_TITLE_PATH: &str =
    "ContainerMenu/NOGLOW_BRANCH/CM_ContainerRect/CM_ContainerTitle";
/// ContainerMenu::AttachTileByID accepts IDs 0..18 and Create requires all 19.
pub const CONTAINER_NATIVE_TILE_COUNT: usize = 19;
pub const CONTAINER_PLAYER_LIST_TILE_ID: usize = 4;
pub const CONTAINER_TITLE_TILE_ID: usize = 6;
pub const CONTAINER_ITEM_LIST_TILE_ID: usize = 8;
const CONTAINER_ITEM_CARD_LABELS: [(usize, &str); 5] = [
    (14, "-sInventoryDamage"),
    (15, "-sInventoryDamagePerSecond"),
    (16, "-sInventoryWeightUpper"),
    (17, "-sInventoryDamageResistance"),
    (18, "-sInventoryDamageThreshold"),
];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerListSide {
    Player,
    Container,
}
#[derive(Debug, Clone)]
pub struct ContainerMenuBuild {
    pub player_rows: ListRows,
    pub container_rows: ListRows,
    /// XML tiles attached by the vanilla ContainerMenu IDs 0 through 18.
    /// The array index is the executable's tile ID, not a renderer order.
    pub native_tiles: [usize; CONTAINER_NATIVE_TILE_COUNT],
    container_title: usize,
}
/// Resolve the same 19-entry `pTiles` table populated by
/// ContainerMenu::AttachTileByID. A missing slot makes vanilla Create fail.
/// Repeated IDs deliberately use the last tile, matching the native callback.
fn resolve_native_tiles(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
) -> Result<[usize; CONTAINER_NATIVE_TILE_COUNT], String> {
    let evaluated = menu.evaluate(environment).to_vec();
    let mut slots = [None; CONTAINER_NATIVE_TILE_COUNT];
    for (index, tile) in evaluated.iter().enumerate() {
        let root_name = tile.path.split('/').next().unwrap_or(tile.path.as_str());
        if !root_name.eq_ignore_ascii_case("ContainerMenu") {
            continue;
        }
        let Some(id) = tile.traits.get("id").and_then(MenuValue::as_number) else {
            continue;
        };
        if id.is_finite() && id.fract() == 0.0 && id >= 0.0
            && id < CONTAINER_NATIVE_TILE_COUNT as f64
        {
            slots[id as usize] = Some(index);
        }
    }
    let mut native_tiles = [0; CONTAINER_NATIVE_TILE_COUNT];
    for (id, index) in slots.into_iter().enumerate() {
        native_tiles[id] = index.ok_or_else(|| {
            format!("ContainerMenu native tile ID {id} is missing (vanilla requires IDs 0..18)")
        })?;
    }
    Ok(native_tiles)
}
/// The exact executable-owned item template name is passed by the caller.
/// nv-rs records its engine address but does not publish the pointed-to string.
pub fn create_container_menu(
    menu: &mut MenuInstance,
    item_template_name: &str,
    environment: &dyn MenuEnvironment,
) -> Result<(ContainerMenuBuild, Vec<String>), String> {
    // The original Create validates the complete ID table before initializing
    // the two ListBox instances. Keep XML-authored x/y geometry untouched.
    let native_tiles = resolve_native_tiles(menu, environment)?;
    for (id, path) in [
        (CONTAINER_PLAYER_LIST_TILE_ID, PLAYER_LIST_PATH),
        (CONTAINER_TITLE_TILE_ID, CONTAINER_TITLE_PATH),
        (CONTAINER_ITEM_LIST_TILE_ID, CONTAINER_LIST_PATH),
    ] {
        let path_index = menu.tile_index(path)
            .ok_or_else(|| format!("ContainerMenu tile path not found: {path}"))?;
        if native_tiles[id] != path_index {
            return Err(format!(
                "ContainerMenu native tile ID {id} does not identify {path}"
            ));
        }
    }
    let (player_rows, mut warnings) = inventory_driver::create_list_rows(
        menu, PLAYER_LIST_PATH, item_template_name, MAX_VISIBLE_ROWS, environment,
    )?;
    let (container_rows, container_warnings) = inventory_driver::create_list_rows(
        menu, CONTAINER_LIST_PATH, item_template_name, MAX_VISIBLE_ROWS, environment,
    )?;
    warnings.extend(container_warnings);
    // These are the five labels written by vanilla Create at pTiles[14..18].
    // Leave the XML seed intact when a string-table resolver has no value.
    for (id, entity) in CONTAINER_ITEM_CARD_LABELS {
        if let Some(text) = environment.resolve_game_string(entity) {
            menu.set_trait_index(native_tiles[id], "string", MenuValue::Text(text));
        }
    }
    let container_title = native_tiles[CONTAINER_TITLE_TILE_ID];
    Ok((ContainerMenuBuild {
        player_rows,
        container_rows,
        native_tiles,
        container_title,
    }, warnings))
}
/// Resolve the executable-owned ContainerMenu item template from the loaded
/// XML. A candidate is accepted only when it creates named rows under both
/// native list paths; a template that merely exists, or contains no row text,
/// is not enough. Probe on a clone so unsuccessful candidates cannot mutate
/// the menu that the caller will render.
pub fn resolve_container_item_template(
    menu: &MenuInstance,
    environment: &dyn MenuEnvironment,
) -> Result<String, String> {
    let names = menu.template_names().map(str::to_owned).collect::<Vec<_>>();
    let mut viable = Vec::new();
    for name in &names {
        let mut probe = menu.clone();
        let Ok((build, _)) = create_container_menu(&mut probe, name, environment) else {
            continue;
        };
        if build.player_rows.iter().all(|row| row.name.is_some())
            && build.container_rows.iter().all(|row| row.name.is_some())
        {
            viable.push(name.clone());
        }
    }
    match viable.as_slice() {
        [name] => Ok(name.clone()),
        [] => Err(format!(
            "no XML template creates named rows in both ContainerMenu lists; available templates: {}",
            if names.is_empty() { "<none>".to_owned() } else { names.join(", ") },
        )),
        _ => Err(format!(
            "ambiguous ContainerMenu item templates (each binds both lists): {}",
            viable.join(", "),
        )),
    }
}
pub fn set_container_title(menu: &mut MenuInstance, build: &ContainerMenuBuild, title: &str) {
    menu.set_trait_index(build.container_title, "string", MenuValue::Text(title.to_owned()));
}

/// Refresh both lists. Only the active side receives the selection marker.
/// Returns the clamped selected row index for each side.
pub fn update_container_menu(
    menu: &mut MenuInstance,
    build: &ContainerMenuBuild,
    player_items: &[ListRowData<'_>],
    container_items: &[ListRowData<'_>],
    active_side: ContainerListSide,
    selected: usize,
) -> (usize, usize) {
    let player_selected = inventory_driver::update_list_rows(
        menu,
        &build.player_rows,
        player_items,
        (active_side == ContainerListSide::Player).then_some(selected),
    );
    let container_selected = inventory_driver::update_list_rows(
        menu,
        &build.container_rows,
        container_items,
        (active_side == ContainerListSide::Container).then_some(selected),
    );
    (player_selected, container_selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::{
        EmptyMenuEnvironment, EvaluatedTile, MenuEnvironment, MenuInstance, MenuValue,
    };
    const XML: &str = r#"
<menu name="ContainerMenu">
  <rect name="NOGLOW_BRANCH">
    <rect name="CM_ItemsRect"><x>24</x><y>20</y><locus>1</locus>
      <hotrect name="CM_Items_InventoryList">
        <id>4</id><x>-15</x><y>60</y><locus>1</locus><_scroll_delta>24</_scroll_delta>
      </hotrect>
    </rect>
    <rect name="CM_ContainerRect"><x>504</x><y>20</y><locus>1</locus>
      <text name="CM_ContainerTitle"><id>6</id><string>Old title</string></text>
      <hotrect name="CM_Container_InventoryList">
        <id>8</id><x>-15</x><y>60</y><locus>1</locus><_scroll_delta>24</_scroll_delta>
      </hotrect>
    </rect>
  </rect>
  <rect name="NativeContainerTiles">
    <image name="Tile00"><id>0</id></image>
    <text name="Tile01"><id>1</id><string>Items</string></text>
    <image name="Tile02"><id>2</id></image>
    <text name="Tile03"><id>3</id><string>Weight</string></text>
    <image name="Tile05"><id>5</id></image>
    <image name="Tile07"><id>7</id></image>
    <rect name="Tile09"><id>9</id></rect>
    <text name="Tile10"><id>10</id><string>Take</string></text>
    <text name="Tile11"><id>11</id><string>Store</string></text>
    <image name="Tile12"><id>12</id></image>
    <rect name="Tile13"><id>13</id></rect>
    <text name="Tile14"><id>14</id><string>old DAM</string></text>
    <text name="Tile15"><id>15</id><string>old DPS</string></text>
    <text name="Tile16"><id>16</id><string>old WG</string></text>
    <text name="Tile17"><id>17</id><string>old DR</string></text>
    <text name="Tile18"><id>18</id><string>old DT</string></text>
  </rect>
  <template name="SyntheticContainerRow">
    <image name="ContainerRowRoot"><x>0</x><y><copy src="me()" trait="_y"/><add>2</add></y><height>20</height>
      <image name="ContainerRowMarker"><visible>0</visible></image>
      <text name="ListItemText"><string>stale child string</string></text>
    </image>
  </template>
  <template name="ListItemDecoration">
    <image name="DecorationOnly" />
  </template>
</menu>
"#;
    fn fixture() -> MenuInstance {
        MenuInstance::load(
            CONTAINER_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(CONTAINER_MENU_FILE) {
                    Some((XML.as_bytes().to_vec(), "hand-built ContainerMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        ).unwrap()
    }
    #[test]
    fn resolves_the_only_template_that_binds_both_container_lists() {
        let menu = fixture();
        assert_eq!(
            resolve_container_item_template(&menu, &EmptyMenuEnvironment).unwrap(),
            "syntheticcontainerrow",
        );
    }
    struct ContainerLabelEnvironment;
    impl MenuEnvironment for ContainerLabelEnvironment {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            let value = match entity {
                "-sInventoryDamage" => "DAM",
                "-sInventoryDamagePerSecond" => "DPS",
                "-sInventoryWeightUpper" => "WG",
                "-sInventoryDamageResistance" => "DR",
                "-sInventoryDamageThreshold" => "DT",
                _ => return None,
            };
            Some(value.to_owned())
        }
    }
    #[test]
    fn binds_vanilla_container_menu_tile_ids_and_item_card_labels() {
        let mut menu = fixture();
        let (build, warnings) = create_container_menu(
            &mut menu, "syntheticcontainerrow", &ContainerLabelEnvironment,
        ).unwrap();
        assert!(warnings.is_empty(), "unexpected row binding warnings: {warnings:?}");
        assert_eq!(build.native_tiles.len(), 19);
        assert_eq!(build.native_tiles[CONTAINER_PLAYER_LIST_TILE_ID], menu.tile_index(PLAYER_LIST_PATH).unwrap());
        assert_eq!(build.native_tiles[CONTAINER_TITLE_TILE_ID], menu.tile_index(CONTAINER_TITLE_PATH).unwrap());
        assert_eq!(build.native_tiles[CONTAINER_ITEM_LIST_TILE_ID], menu.tile_index(CONTAINER_LIST_PATH).unwrap());
        let evaluated = menu.evaluate(&ContainerLabelEnvironment).to_vec();
        for (id, expected) in [(14, "DAM"), (15, "DPS"), (16, "WG"), (17, "DR"), (18, "DT")] {
            assert_eq!(
                evaluated[build.native_tiles[id]].string.as_ref().map(MenuValue::as_text).as_deref(),
                Some(expected),
                "native item-card label slot {id}",
            );
        }
    }
    fn absolute_axis(tiles: &[EvaluatedTile], mut index: usize, y_axis: bool) -> f64 {
        let mut result = 0.0;
        loop {
            let tile = &tiles[index];
            let value = if y_axis { tile.y.as_ref() } else { tile.x.as_ref() };
            result += value.and_then(MenuValue::as_number).unwrap_or(0.0);
            match tile.parent_index {
                Some(parent) => index = parent,
                None => break,
            }
        }
        result
    }
    #[test]
    fn keeps_both_lists_side_by_side_and_advances_each_row_downward() {
        let mut menu = fixture();
        let (build, warnings) = create_container_menu(
            &mut menu, "syntheticcontainerrow", &EmptyMenuEnvironment,
        ).unwrap();
        assert!(warnings.is_empty(), "unexpected row binding warnings: {warnings:?}");
        let player = [
            ListRowData { name: "Service Rifle", count: 1 },
            ListRowData { name: "Stimpak", count: 2 },
        ];
        let container = [
            ListRowData { name: "Bobby Pin", count: 3 },
            ListRowData { name: "Scrap Metal", count: 1 },
        ];
        update_container_menu(
            &mut menu, &build, &player, &container, ContainerListSide::Container, 0,
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        let player_first = build.player_rows.row_roots[0];
        let player_second = build.player_rows.row_roots[1];
        let container_first = build.container_rows.row_roots[0];
        let container_second = build.container_rows.row_roots[1];
        let player_x = absolute_axis(&evaluated, player_first, false);
        let container_x = absolute_axis(&evaluated, container_first, false);
        assert!(player_x < container_x, "left list x={player_x}, right list x={container_x}");
        assert_eq!(absolute_axis(&evaluated, player_second, false), player_x);
        assert_eq!(absolute_axis(&evaluated, container_second, false), container_x);
        let player_y0 = absolute_axis(&evaluated, player_first, true);
        let player_y1 = absolute_axis(&evaluated, player_second, true);
        let container_y0 = absolute_axis(&evaluated, container_first, true);
        let container_y1 = absolute_axis(&evaluated, container_second, true);
        assert!(player_y1 > player_y0, "player rows did not advance: {player_y0} -> {player_y1}");
        assert!(container_y1 > container_y0, "container rows did not advance: {container_y0} -> {container_y1}");
        assert_eq!(player_y1 - player_y0, 20.0);
        assert_eq!(container_y1 - container_y0, 20.0);
    }
    #[test]
    fn creates_rows_under_both_container_menu_list_paths() {
        let mut menu = fixture();
        let template = resolve_container_item_template(&menu, &EmptyMenuEnvironment).unwrap();
        let (build, warnings) = create_container_menu(&mut menu, &template, &EmptyMenuEnvironment).unwrap();
        assert_eq!(build.player_rows.row_roots.len(), MAX_VISIBLE_ROWS);
        assert_eq!(build.container_rows.row_roots.len(), MAX_VISIBLE_ROWS);
        assert!(build.player_rows.row_roots.iter().all(|index| !build.container_rows.row_roots.contains(index)));
        assert!(warnings.is_empty(), "unexpected row binding warnings: {warnings:?}");
    }

    #[test]
    fn title_and_both_lists_update_after_container_counts_change() {
        let mut menu = fixture();
        let template = resolve_container_item_template(&menu, &EmptyMenuEnvironment).unwrap();
        let (build, warnings) = create_container_menu(&mut menu, &template, &EmptyMenuEnvironment).unwrap();
        assert!(warnings.is_empty(), "unexpected row binding warnings: {warnings:?}");
        set_container_title(&mut menu, &build, "Abandoned Shack Safe");
        let player = [ListRowData { name: "Service Rifle", count: 1 }];
        let container = [
            ListRowData { name: "Stimpak", count: 3 },
            ListRowData { name: "Bobby Pin", count: 2 },
        ];
        update_container_menu(
            &mut menu, &build, &player, &container, ContainerListSide::Container, 1,
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(
            evaluated[build.player_rows[0].name.unwrap()].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Service Rifle"),
        );
        assert_eq!(
            evaluated[build.container_rows[0].name.unwrap()].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Stimpak (3)"),
        );
        assert_eq!(
            evaluated[build.container_title].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Abandoned Shack Safe"),
        );
        assert_eq!(
            evaluated[build.player_rows.row_roots[0]].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Service Rifle"),
        );
        assert_eq!(
            evaluated[build.container_rows.row_roots[0]].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Stimpak (3)"),
        );
        assert_eq!(
            evaluated[build.container_rows.row_roots[1]].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Bobby Pin (2)"),
        );
        assert_eq!(
            evaluated[build.container_rows[1].marker.unwrap()].visible.as_ref().and_then(MenuValue::as_number),
            Some(1.0),
        );
        assert_eq!(
            evaluated[build.player_rows[0].marker.unwrap()].visible.as_ref().and_then(MenuValue::as_number),
            Some(0.0),
        );

        let after_take_one = [ListRowData { name: "Stimpak", count: 2 }, container[1]];
        let after_take_all: [ListRowData<'_>; 0] = [];
        update_container_menu(
            &mut menu, &build, &player, &after_take_one, ContainerListSide::Container, 0,
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(
            evaluated[build.container_rows.row_roots[0]].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Stimpak (2)"),
        );
        update_container_menu(
            &mut menu, &build, &player, &after_take_all, ContainerListSide::Container, 0,
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(
            evaluated[build.container_rows.row_roots[0]].visible.as_ref().and_then(MenuValue::as_number),
            Some(0.0),
        );
    }
}
