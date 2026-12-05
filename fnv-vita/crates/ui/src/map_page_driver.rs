//! Renderer-free MapMenu world-map page bindings.
//!
//! The XML owns geometry, clipping, fonts and art. This driver mirrors native
//! MapMenu writes that can be expressed through MenuInstance's named traits.
//! Marker records, the marker-type icon table, and icon paths come from the
//! original game data / executable tables supplied by the caller.
//!
//! Native reference: nv-rs `mapmenu.rs` (`map_menu_update_world_map`,
//! `add_world_map_marker`, `map_menu_add_map_icons`,
//! `map_menu_create_player_marker`, and `fn_00799dc0`).

use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

pub const MAP_MENU_FILE: &str = "menus\\main\\map_menu.xml";

// MapMenu::pTiles slots and native marker tile kinds (nv-rs mapmenu.rs).
const ID_MAP_CANVAS: i32 = 4;
const ID_PLAYER_ICON: i32 = 5;
const ID_MAP_CURSOR: i32 = 6;
const ID_SELECTED_MARKER: i32 = 11;
const MAP_MARKER_TILE_KIND: f64 = 26.0; // 0x1a, native 0xfaa
const PLAYER_MARKER_TILE_KIND: f64 = 28.0; // 0x1c, native 0xfaa

const MAP_MARKER_TEMPLATE: &str = "MapMarkerTemplate";
const PLAYER_MARKER_TEMPLATE: &str = "WorldMapQuestMarkerTemplate";
const TRAVEL_QUESTION_GMST: &str = "-sTravelQuestion";

/// One map-marker reference after the caller has resolved its native map data.
///
/// `visible` is the current MapMarkerData Visible result. `can_travel` is the
/// separate Can Travel To result. `name` is the underlying marker name used by
/// the fast-travel question; `display_name` is the `_LocationName` text (which
/// may include the native reputation title formatting).
#[derive(Debug, Clone, Copy)]
pub struct MapMarkerInput<'a> {
    pub reference_id: u32,
    pub world_xy: [f32; 2],
    pub name: &'a str,
    pub display_name: &'a str,
    /// Index into `MapPageInputs::marker_icons`, in the executable's table order.
    pub icon_type: usize,
    pub visible: bool,
    pub can_travel: bool,
}

/// Player arrow, drawn by the map XML's tile 5 (not a marker-list child).
#[derive(Debug, Clone, Copy)]
pub struct MapPlayerInput<'a> {
    pub world_xy: [f32; 2],
    pub heading: f32,
    /// Exact trait name corresponding to native trait 0xffa in map_menu.xml.
    pub heading_trait: &'a str,
    pub icon_path: &'a str,
}

/// Optional tracked-reference marker rendered with WorldMapQuestMarkerTemplate.
/// This is distinct from the ordinary player arrow on tile 5.
#[derive(Debug, Clone, Copy)]
pub struct MapPlayerMarkerInput<'a> {
    pub world_xy: [f32; 2],
    pub icon_path: &'a str,
}

/// State that MapMenu writes into its world-map page.
///
/// `scroll_xy` is the map tile native `_x` / `_y` offset. `cursor_xy` gives
/// tile 6 top-left in screen/menu coordinates, in the same coordinate space as
/// the map canvas (not normalized map coordinates). `selected_marker_ref` is
/// the reference currently highlighted by the caller hit-test.
pub struct MapPageInputs<'a> {
    pub texture_path: &'a str,
    /// Native world-map magnification, normally reset to 1.0 on a map rebuild.
    pub magnification: f32,
    pub scroll_xy: [f32; 2],
    pub player: Option<MapPlayerInput<'a>>,
    pub player_marker: Option<MapPlayerMarkerInput<'a>>,
    pub markers: &'a [MapMarkerInput<'a>],
    /// Original marker icon paths indexed by the executable's marker-icon kind.
    pub marker_icons: &'a [&'a str],
    /// Original undiscovered marker icon path (nv-rs `UNDISCOVERED_ICON_PATH`).
    pub undiscovered_icon_path: &'a str,
    pub cursor_xy: Option<[f32; 2]>,
    pub selected_marker_ref: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
struct MarkerTileBinding {
    reference_id: u32,
    tile: usize,
}

/// Retained tile indices while the Pip-Boy world-map page remains open.
///
/// `fast_travel_prompt` is returned to the caller because native fast-travel
/// confirmation is presented by the menu/message layer, not by the map canvas.
#[derive(Debug, Clone)]
pub struct MapPageBindings {
    map_canvas: usize,
    player_anchor: usize,
    player_marker: Option<usize>,
    cursor: usize,
    selected_marker_value: usize,
    marker_tiles: Vec<MarkerTileBinding>,
    pub selected_marker_name: Option<String>,
    pub fast_travel_prompt: Option<String>,
}

fn tile_by_id(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    id: i32,
) -> Option<(usize, String)> {
    menu.evaluate(environment)
        .iter()
        .enumerate()
        .find(|(_, tile)| {
            tile.traits
                .get("id")
                .and_then(MenuValue::as_number)
                == Some(f64::from(id))
        })
        .map(|(index, tile)| (index, tile.path.clone()))
}

fn write_number(
    menu: &mut MenuInstance,
    tile: usize,
    trait_name: &str,
    value: f32,
) -> Result<(), String> {
    if !value.is_finite() {
        return Err(format!("non-finite map value for {trait_name}"));
    }
    if !menu.set_trait_index(tile, trait_name, MenuValue::Number(f64::from(value))) {
        return Err(format!("map tile index {tile} is no longer valid"));
    }
    Ok(())
}

fn write_text(
    menu: &mut MenuInstance,
    tile: usize,
    trait_name: &str,
    value: &str,
) -> Result<(), String> {
    if !menu.set_trait_index(tile, trait_name, MenuValue::Text(value.to_owned())) {
        return Err(format!("map tile index {tile} is no longer valid"));
    }
    Ok(())
}

fn map_point<I>(
    info: &I,
    world_xy: [f32; 2],
    world_to_map: &dyn Fn(&I, [f32; 2]) -> [f32; 2],
) -> Result<[f32; 2], String> {
    if !world_xy[0].is_finite() || !world_xy[1].is_finite() {
        return Err("non-finite world-map input coordinate".to_owned());
    }
    let point = world_to_map(info, world_xy);
    if !point[0].is_finite() || !point[1].is_finite() {
        return Err("world_to_map returned a non-finite coordinate".to_owned());
    }
    Ok(point)
}

/// Build the native world-map page bindings and instantiate its map markers.
///
/// The world-to-map callback is the engine's projection seam. At this pinned
/// commit there is no `map_driver.rs`, so the projection is supplied by caller.
pub fn create_map_page<I>(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    info: &I,
    inputs: &MapPageInputs<'_>,
    world_to_map: &dyn Fn(&I, [f32; 2]) -> [f32; 2],
) -> Result<(MapPageBindings, Vec<String>), String> {
    if menu.tile_index("MapMenu").is_none() {
        return Err("MapMenu root not found".to_owned());
    }
    let (_, map_canvas_path) = tile_by_id(menu, environment, ID_MAP_CANVAS)
        .ok_or("MapMenu map canvas tile id 4 not found")?;

    let player_marker = if inputs.player_marker.is_some() {
        Some(menu.add_template_instance(
            &map_canvas_path,
            PLAYER_MARKER_TEMPLATE,
            Some("WorldMapPlayerMarker"),
        )?)
    } else {
        None
    };

    let mut marker_tiles = Vec::with_capacity(inputs.markers.len());
    for (index, marker) in inputs.markers.iter().enumerate() {
        let tile_name = format!("WorldMapMarker_{:08X}_{index}", marker.reference_id);
        let tile = menu.add_template_instance(
            &map_canvas_path,
            MAP_MARKER_TEMPLATE,
            Some(&tile_name),
        )?;
        marker_tiles.push(MarkerTileBinding {
            reference_id: marker.reference_id,
            tile,
        });
    }

    // Adding template instances splices the flattened tile tree below tile 4;
    // resolve sibling slots again after all insertions so their indices stay valid.
    let (map_canvas, _) = tile_by_id(menu, environment, ID_MAP_CANVAS)
        .ok_or("MapMenu map canvas tile id 4 disappeared after template insertion")?;
    let (player_anchor, _) = tile_by_id(menu, environment, ID_PLAYER_ICON)
        .ok_or("MapMenu player icon tile id 5 not found")?;
    let (cursor, _) = tile_by_id(menu, environment, ID_MAP_CURSOR)
        .ok_or("MapMenu cursor tile id 6 not found")?;
    let (selected_marker_value, _) = tile_by_id(menu, environment, ID_SELECTED_MARKER)
        .ok_or("MapMenu selected-marker tile id 11 not found")?;

    let mut bindings = MapPageBindings {
        map_canvas,
        player_anchor,
        player_marker,
        cursor,
        selected_marker_value,
        marker_tiles,
        selected_marker_name: None,
        fast_travel_prompt: None,
    };
    let warnings = update_map_page(
        menu,
        environment,
        &mut bindings,
        info,
        inputs,
        world_to_map,
    )?;
    Ok((bindings, warnings))
}

/// Update an existing map page. Recreate it when the marker list's length or
/// reference ordering changes; native MapMenu rebuilds its marker children
/// when the root-map marker list is rebuilt.
pub fn update_map_page<I>(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    bindings: &mut MapPageBindings,
    info: &I,
    inputs: &MapPageInputs<'_>,
    world_to_map: &dyn Fn(&I, [f32; 2]) -> [f32; 2],
) -> Result<Vec<String>, String> {
    if inputs.markers.len() != bindings.marker_tiles.len() {
        return Err("map marker count changed; recreate the MapMenu page".to_owned());
    }
    for (marker, tile) in inputs.markers.iter().zip(&bindings.marker_tiles) {
        if marker.reference_id != tile.reference_id {
            return Err("map marker order changed; recreate the MapMenu page".to_owned());
        }
    }
    if inputs.player_marker.is_some() != bindings.player_marker.is_some() {
        return Err("tracked player marker presence changed; recreate the MapMenu page".to_owned());
    }
    if inputs.texture_path.is_empty() {
        return Err("world-map texture path is empty".to_owned());
    }
    if !(inputs.magnification.is_finite() && inputs.magnification > 0.0) {
        return Err("world-map magnification must be finite and positive".to_owned());
    }

    let mut warnings = Vec::new();
    // MapMenu::UpdateWorldMap writes tile 4's texture; XML supplies geometry.
    // DoGamepad changes these named map-view traits.
    write_text(menu, bindings.map_canvas, "filename", inputs.texture_path)?;
    write_number(menu, bindings.map_canvas, "_Magnification", inputs.magnification)?;
    write_number(menu, bindings.map_canvas, "_x", inputs.scroll_xy[0])?;
    write_number(menu, bindings.map_canvas, "_y", inputs.scroll_xy[1])?;
    write_number(menu, bindings.map_canvas, "visible", 1.0)?;

    // Tile 5 is the ordinary player arrow. Its XML id stays 5; only the
    // separate WorldMapQuestMarkerTemplate child receives kind 0x1c.
    if let Some(player) = inputs.player {
        let point = map_point(info, player.world_xy, world_to_map)?;
        write_number(menu, bindings.player_anchor, "visible", 1.0)?;
        write_number(menu, bindings.player_anchor, "_x", point[0])?;
        write_number(menu, bindings.player_anchor, "_y", point[1])?;
        write_text(menu, bindings.player_anchor, "filename", player.icon_path)?;
        if !player.heading_trait.is_empty() {
            write_number(menu, bindings.player_anchor, player.heading_trait, player.heading)?;
        }
    } else {
        write_number(menu, bindings.player_anchor, "visible", 0.0)?;
    }

    if let (Some(tile), Some(player_marker)) = (bindings.player_marker, inputs.player_marker) {
        let point = map_point(info, player_marker.world_xy, world_to_map)?;
        write_number(menu, tile, "visible", 1.0)?;
        write_number(menu, tile, "_x", point[0])?;
        write_number(menu, tile, "_y", point[1])?;
        write_number(menu, tile, "id", PLAYER_MARKER_TILE_KIND as f32)?;
        write_text(menu, tile, "filename", player_marker.icon_path)?;
    }

    let selected = inputs
        .selected_marker_ref
        .and_then(|reference_id| {
            inputs
                .markers
                .iter()
                .enumerate()
                .find(|(_, marker)| marker.reference_id == reference_id && marker.visible)
        });
    let mut visible_index = 0usize;
    for (marker, binding) in inputs.markers.iter().zip(&bindings.marker_tiles) {
        let tile = binding.tile;
        let point = map_point(info, marker.world_xy, world_to_map)?;
        let current_index = if marker.visible {
            let index = visible_index;
            visible_index += 1;
            index
        } else {
            0
        };
        let is_selected = selected
            .map(|(_, selected_marker)| selected_marker.reference_id == marker.reference_id)
            .unwrap_or(false);
        let icon_path = if marker.can_travel {
            match inputs.marker_icons.get(marker.icon_type) {
                Some(path) if !path.is_empty() => *path,
                _ => {
                    warnings.push(format!(
                        "marker {:08X} has unmapped icon type {}; using undiscovered icon",
                        marker.reference_id, marker.icon_type
                    ));
                    inputs.undiscovered_icon_path
                }
            }
        } else {
            inputs.undiscovered_icon_path
        };

        // Native id 0x1a identifies map-marker children. Native user4 (0x1004)
        // is cleared when Can Travel To is false.
        write_number(menu, tile, "id", MAP_MARKER_TILE_KIND as f32)?;
        write_number(menu, tile, "visible", if marker.visible { 1.0 } else { 0.0 })?;
        write_number(menu, tile, "_x", point[0])?;
        write_number(menu, tile, "_y", point[1])?;
        write_number(menu, tile, "_MarkerIndex", current_index as f32)?;
        write_number(menu, tile, "user4", if marker.can_travel { 1.0 } else { 0.0 })?;
        write_number(menu, tile, "_selected", if is_selected { 1.0 } else { 0.0 })?;
        write_text(menu, tile, "filename", icon_path)?;
        write_text(menu, tile, "_LocationName", marker.display_name)?;
        write_text(menu, tile, "string", marker.name)?;
    }

    let (selected_display_name, selected_name, can_travel) = match selected {
        Some((_, marker)) => (
            Some(marker.display_name),
            Some(marker.name),
            marker.can_travel,
        ),
        None => (None, None, false),
    };
    write_text(
        menu,
        bindings.cursor,
        "_Title",
        selected_display_name.unwrap_or(""),
    )?;
    // MapMenu's tile 11 `_Value` follows the highlighted marker's user4 flag;
    // it is not the marker-list index.
    write_number(
        menu,
        bindings.selected_marker_value,
        "_Value",
        if can_travel { 1.0 } else { 0.0 },
    )?;
    if let Some(cursor_xy) = inputs.cursor_xy {
        write_number(menu, bindings.cursor, "_x", cursor_xy[0])?;
        write_number(menu, bindings.cursor, "_y", cursor_xy[1])?;
        write_number(menu, bindings.cursor, "visible", 1.0)?;
    }

    bindings.selected_marker_name = selected_display_name.map(str::to_owned);
    bindings.fast_travel_prompt = if can_travel {
        match (environment.resolve_game_string(TRAVEL_QUESTION_GMST), selected_name) {
            (Some(prefix), Some(name)) => Some(format!("{prefix} {name}?")),
            _ => {
                warnings.push("sTravelQuestion is unavailable; fast-travel prompt omitted".to_owned());
                None
            }
        }
    } else {
        None
    };
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::{EmptyMenuEnvironment, EvaluatedTile};

    const FIXTURE_XML: &str = r#"
<menu name="MapMenu">
  <image name="MapCanvas"><id>4</id><filename></filename><_Magnification>1</_Magnification><_x>0</_x><_y>0</_y></image>
  <image name="PlayerIcon"><id>5</id><visible>0</visible><filename></filename><_x>0</_x><_y>0</_y><_heading>0</_heading></image>
  <image name="MapCursor"><id>6</id><visible>0</visible><_Title></_Title><_x>0</_x><_y>0</_y></image>
  <text name="SelectedMarker"><id>11</id><_Value>0</_Value></text>
  <template name="MapMarkerTemplate">
    <image name="Marker"><id>26</id><filename></filename><_LocationName></_LocationName>
      <_MarkerIndex>0</_MarkerIndex><_selected>0</_selected><user4>1</user4>
      <_x>0</_x><_y>0</_y><string></string>
    </image>
  </template>
  <template name="WorldMapQuestMarkerTemplate">
    <image name="PlayerMarker"><id>28</id><filename></filename><visible>0</visible>
      <_x>0</_x><_y>0</_y>
    </image>
  </template>
</menu>
"#;

    struct TravelEnvironment;
    impl MenuEnvironment for TravelEnvironment {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            match entity {
                TRAVEL_QUESTION_GMST => Some("Do you want to travel to".to_owned()),
                _ => None,
            }
        }
    }

    fn fixture_menu() -> MenuInstance {
        MenuInstance::load(
            MAP_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(MAP_MENU_FILE) {
                    Some((FIXTURE_XML.as_bytes().to_vec(), "hand-built map-menu fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap()
    }

fn number(tiles: &[EvaluatedTile], index: usize, name: &str) -> f64 {
    tiles
        .get(index)
        .and_then(|tile| {
            tile.traits
                .iter()
                .find(|(trait_name, _)| trait_name.eq_ignore_ascii_case(name))
                .and_then(|(_, value)| value.as_number())
        })
        .unwrap_or_else(|| panic!("evaluated tile {index} is missing numeric trait {name:?}"))
}

fn text(tiles: &[EvaluatedTile], index: usize, name: &str) -> String {
    tiles
        .get(index)
        .and_then(|tile| {
            tile.traits
                .iter()
                .find(|(trait_name, _)| trait_name.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_text())
        })
        .unwrap_or_else(|| panic!("evaluated tile {index} is missing text trait {name:?}"))
}

#[test]
fn world_map_fixture_binds_texture_markers_player_cursor_and_travel_prompt() {
    let mut menu = fixture_menu();
    let markers = [
        MapMarkerInput {
            reference_id: 0x100,
            world_xy: [20.0, 40.0],
            name: "Goodsprings",
            display_name: "Goodsprings",
            icon_type: 0,
            visible: true,
            can_travel: true,
        },
        MapMarkerInput {
            reference_id: 0x200,
            world_xy: [80.0, 60.0],
            name: "Camp McCarran",
            display_name: "Camp McCarran",
            icon_type: 1,
            visible: true,
            can_travel: false,
        },
    ];
    let icons = ["Interface\\Map\\settlement.dds", "Interface\\Map\\camp.dds"];
    let inputs = MapPageInputs {
        texture_path: "Interface\\WorldMap\\Wasteland.dds",
        magnification: 1.25,
        scroll_xy: [0.125, -0.25],
        player: Some(MapPlayerInput {
            world_xy: [50.0, 25.0],
            heading: 90.0,
            heading_trait: "_heading",
            icon_path: "Interface\\Map\\PlayerArrow.dds",
        }),
        player_marker: Some(MapPlayerMarkerInput {
            world_xy: [75.0, 50.0],
            icon_path: "Interface\\Map\\PlayerMarker.dds",
        }),
        markers: &markers,
        marker_icons: &icons,
        undiscovered_icon_path: "Interface\\Map\\Undiscovered.dds",
        cursor_xy: Some([120.0, 180.0]),
        selected_marker_ref: Some(0x100),
    };
    let project = |_info: &(), xy: [f32; 2]| [xy[0] / 100.0, xy[1] / 100.0];
    let (mut bindings, warnings) = create_map_page(
        &mut menu,
        &TravelEnvironment,
        &(),
        &inputs,
        &project,
    )
    .unwrap();
    assert!(warnings.is_empty());

    let evaluated = menu.evaluate(&TravelEnvironment).to_vec();
    assert_eq!(text(&evaluated, bindings.map_canvas, "filename"), inputs.texture_path);
    assert!((number(&evaluated, bindings.map_canvas, "_Magnification") - 1.25).abs() < 1e-5);
    assert!((number(&evaluated, bindings.map_canvas, "_x") - 0.125).abs() < 1e-5);
    assert!((number(&evaluated, bindings.map_canvas, "_y") - -0.25).abs() < 1e-5);
    assert!((number(&evaluated, bindings.player_anchor, "id") - 5.0).abs() < 1e-5);
    assert!((number(&evaluated, bindings.player_anchor, "_x") - 0.5).abs() < 1e-5);
    assert!((number(&evaluated, bindings.player_anchor, "_y") - 0.25).abs() < 1e-5);
    assert!((number(&evaluated, bindings.player_anchor, "_heading") - 90.0).abs() < 1e-5);
    assert_eq!(
        text(&evaluated, bindings.player_anchor, "filename"),
        "Interface\\Map\\PlayerArrow.dds"
    );

    let player_marker = bindings.player_marker.unwrap();
    assert_eq!(number(&evaluated, player_marker, "id"), PLAYER_MARKER_TILE_KIND);
    assert!((number(&evaluated, player_marker, "_x") - 0.75).abs() < 1e-5);
    assert!((number(&evaluated, player_marker, "_y") - 0.5).abs() < 1e-5);
    assert_eq!(
        text(&evaluated, player_marker, "filename"),
        "Interface\\Map\\PlayerMarker.dds"
    );

    let discovered = bindings.marker_tiles[0].tile;
    assert_eq!(number(&evaluated, discovered, "id"), MAP_MARKER_TILE_KIND);
    assert!((number(&evaluated, discovered, "_x") - 0.2).abs() < 1e-6); // c-327: f32 trait storage
    assert!((number(&evaluated, discovered, "_y") - 0.4).abs() < 1e-5);
    assert!((number(&evaluated, discovered, "user4") - 1.0).abs() < 1e-5);
    assert!((number(&evaluated, discovered, "_selected") - 1.0).abs() < 1e-5);
    assert_eq!(text(&evaluated, discovered, "filename"), icons[0]);
    assert_eq!(text(&evaluated, discovered, "_LocationName"), "Goodsprings");

    let camp = bindings.marker_tiles[1].tile;
    assert!((number(&evaluated, camp, "visible") - 1.0).abs() < 1e-5);
    assert_eq!(text(&evaluated, camp, "filename"), inputs.undiscovered_icon_path);
    assert!((number(&evaluated, camp, "user4") - 0.0).abs() < 1e-5);
    assert!((number(&evaluated, bindings.cursor, "_x") - 120.0).abs() < 1e-5);
    assert!((number(&evaluated, bindings.cursor, "_y") - 180.0).abs() < 1e-5);
    assert_eq!(text(&evaluated, bindings.cursor, "_Title"), "Goodsprings");
    assert!((number(&evaluated, bindings.selected_marker_value, "_Value") - 1.0).abs() < 1e-5);
    assert_eq!(bindings.selected_marker_name.as_deref(), Some("Goodsprings"));
    assert_eq!(
        bindings.fast_travel_prompt.as_deref(),
        Some("Do you want to travel to Goodsprings?")
    );

    let no_travel_inputs = MapPageInputs {
        selected_marker_ref: Some(0x200),
        ..inputs
    };
    assert!(update_map_page(
        &mut menu,
        &TravelEnvironment,
        &mut bindings,
        &(),
        &no_travel_inputs,
        &project,
    )
    .unwrap()
    .is_empty());
    let no_travel_evaluated = menu.evaluate(&TravelEnvironment).to_vec();
    assert_eq!(
        text(&no_travel_evaluated, bindings.cursor, "_Title"),
        "Camp McCarran"
    );
    assert!((number(&no_travel_evaluated, bindings.selected_marker_value, "_Value") - 0.0).abs() < 1e-5);
    assert!(bindings.fast_travel_prompt.is_none());
}

    #[test]
    fn update_rejects_marker_reordering_without_rebuilding_templates() {
        let mut menu = fixture_menu();
        let markers = [MapMarkerInput {
            reference_id: 0x100,
            world_xy: [1.0, 2.0],
            name: "Test Marker",
            display_name: "Test Marker",
            icon_type: 0,
            visible: true,
            can_travel: true,
        }];
        let icons = ["Interface\\Map\\settlement.dds"];
        let inputs = MapPageInputs {
            texture_path: "Interface\\WorldMap\\Wasteland.dds",
            magnification: 1.0,
            scroll_xy: [0.0, 0.0],
            player: None,
            player_marker: None,
            markers: &markers,
            marker_icons: &icons,
            undiscovered_icon_path: "Interface\\Map\\Undiscovered.dds",
            cursor_xy: None,
            selected_marker_ref: None,
        };
        let project = |_info: &(), xy: [f32; 2]| xy;
        let (mut bindings, _) = create_map_page(
            &mut menu,
            &TravelEnvironment,
            &(),
            &inputs,
            &project,
        )
        .unwrap();
        let reordered = [MapMarkerInput { reference_id: 0x101, ..markers[0] }];
        let changed = MapPageInputs { markers: &reordered, ..inputs };
        assert!(update_map_page(
            &mut menu,
            &TravelEnvironment,
            &mut bindings,
            &(),
            &changed,
            &project,
        )
        .unwrap_err()
        .contains("order changed"));
    }
}
