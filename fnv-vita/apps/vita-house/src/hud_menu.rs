//! Live HUDMainMenu reader and renderer for the Vita app.
//!
//! XML is loaded from the files mirrored by `ui-bake` under
//! `ux0:data/fnvhouse/ui/menus`. GMST strings are resolved from the baked
//! GMS1 table. The retained menu is evaluated only when HP/AP inputs change;
//! texture indices and text strings are cached at that point so the ordinary
//! frame draw pass does not allocate.

use std::fs;
use std::path::{Component, Path};

use ui::gmst::{GmstMenuEnvironment, GmstView};
use ui::hud_driver::{create_hud, update_hud, HudEnv, HudInputs};
use ui::menu_eval::{EvaluatedTile, MenuInstance, MenuValue};

use crate::hud::{Hud, HudQuad, HudText};

const SCREEN_W: f32 = 960.0;
const SCREEN_H: f32 = 544.0;
const VIRTUAL_H: f32 = 960.0;
const VIRTUAL_W: f32 = VIRTUAL_H * SCREEN_W / SCREEN_H;
const VIRTUAL_TO_SCREEN: f32 = SCREEN_H / VIRTUAL_H;
const MENU_FILE: &str = "menus\\main\\hud_main_menu.xml";
const GMST_FILE: &str = "gmst.gms1";

/// Player values are not connected to the app's world/player state yet.
/// Keep these as explicit placeholders until that API exists.
pub fn placeholder_inputs() -> HudInputs {
    HudInputs {
        health: 100.0,                    // PLACEHOLDER: player current HP
        health_max: 100.0,                // PLACEHOLDER: player maximum HP
        action_points: 80.0,              // PLACEHOLDER: player current AP
        action_points_max: 80.0,          // PLACEHOLDER: player maximum AP
        action_points_player_vcall_22c: 0, // PLACEHOLDER: unknown player vcall result
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HudDrawStats {
    pub tiles_drawn: usize,
    pub textures_missing: usize,
}

pub struct HudMenu {
    menu: MenuInstance,
    gmst_bytes: Vec<u8>,
    evaluated: Vec<EvaluatedTile>,
    texture_indices: Vec<Option<u32>>,
    text_values: Vec<Option<String>>,
    last_inputs: Option<HudInputs>,
    textures_missing: usize,
    /// First five distinct missing names, retained so later input changes do
    /// not print the same missing resource repeatedly.
    missing_texture_names: Vec<String>,
}

impl HudMenu {
    /// Load the baked XML + GMST inputs and create the engine's HP/AP tile tree.
    /// The caller must have initialized the GL context; this function itself
    /// does not touch GL resources.
    pub fn load(data_dir: &str) -> Result<(Self, Vec<String>), String> {
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let environment = GmstMenuEnvironment { gmst };

        let menu_root = root.join("ui").join("menus");
        let mut menu = MenuInstance::load(
            MENU_FILE,
            f64::from(VIRTUAL_W),
            f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested),
            &environment,
        )?;

        // HudEnv takes the renderer target dimensions (960x544). The
        // create_hud screen getters convert that aspect ratio to the same
        // 960-high virtual space used by MenuInstance above. Bracket values
        // retain the vanilla Interface.ini baseline until that INI is ported.
        let hud_env = HudEnv {
            screen_w: SCREEN_W,
            screen_h: SCREEN_H,
            bracket_w: 15,
            bracket_h: 15,
        };
        let mut warnings = create_hud(&mut menu, &hud_env);
        // Seed the two actor-meter runtime slots before entering the frame loop.
        // The per-frame update then replaces existing numeric values in place.
        update_hud(&mut menu, &placeholder_inputs());
        let evaluated = menu.evaluate(&environment).to_vec();
        warnings.extend(menu.warnings().iter().cloned());

        Ok((
            Self {
                menu,
                gmst_bytes,
                evaluated,
                texture_indices: Vec::new(),
                text_values: Vec::new(),
                last_inputs: None,
                textures_missing: 0,
                missing_texture_names: Vec::with_capacity(5),
            },
            warnings,
        ))
    }

    /// Apply live inputs and draw the evaluated HUD. `update_hud` is called on
    /// every frame; the expensive XML trait fold and cache rebuild happen only
    /// when the supplied inputs differ from the previous frame.
    pub fn frame(&mut self, renderer: &mut Hud, inputs: &HudInputs) -> HudDrawStats {
        update_hud(&mut self.menu, inputs);
        if self.last_inputs != Some(*inputs) {
            self.re_evaluate(renderer, *inputs);
        }
        self.draw(renderer)
    }

    fn re_evaluate(&mut self, renderer: &Hud, inputs: HudInputs) {
        // The GMS1 bytes were fully validated in load(); parsing a borrowed view
        // here avoids a self-referential struct while keeping the table zero-copy.
        let gmst = GmstView::parse(&self.gmst_bytes)
            .expect("GMS1 bytes changed after successful HUD load");
        let environment = GmstMenuEnvironment { gmst };
        let next = self.menu.evaluate(&environment).to_vec();

        self.texture_indices.clear();
        self.texture_indices.reserve(next.len());
        self.text_values.clear();
        self.text_values.reserve(next.len());
        self.textures_missing = 0;

        for (index, tile) in next.iter().enumerate() {
            let texture = if tile.kind.eq_ignore_ascii_case("image")
                && tile_is_visible(&next, index)
            {
                let filename = tile.filename.as_ref().and_then(value_as_str);
                let found = filename.and_then(|path| renderer.texture_index(path));
                if found.is_none() {
                    self.textures_missing += 1;
                    let shown = filename.unwrap_or("<unset filename>");
                    if self.missing_texture_names.len() < 5
                        && !self.missing_texture_names.iter().any(|name| name.as_str() == shown)
                    {
                        self.missing_texture_names.push(shown.to_owned());
                        eprintln!("hud menu: missing image texture '{shown}'");
                    }
                }
                found
            } else {
                None
            };
            self.texture_indices.push(texture);
            self.text_values.push(tile.string.as_ref().map(MenuValue::as_text));
        }

        self.evaluated = next;
        self.last_inputs = Some(inputs);
    }

    fn draw(&self, renderer: &mut Hud) -> HudDrawStats {
        let mut stats = HudDrawStats {
            tiles_drawn: 0,
            textures_missing: self.textures_missing,
        };

        for (index, tile) in self.evaluated.iter().enumerate() {
            if !tile_is_visible(&self.evaluated, index) {
                continue;
            }
            // An image without a VUI1 texture row is never a drawable white
            // quad; keep the resource requirement explicit before geometry.
            if tile.kind.eq_ignore_ascii_case("image")
                && self.texture_indices.get(index).copied().flatten().is_none()
            {
                continue;
            }
            let (virtual_x, virtual_y) = tile_position(&self.evaluated, index);
            let x = virtual_x_to_screen(virtual_x);
            let y = virtual_y * VIRTUAL_TO_SCREEN;
            let alpha = trait_number(tile, "alpha").unwrap_or(255.0);
            let rgb = [
                trait_channel(tile, "red"),
                trait_channel(tile, "green"),
                trait_channel(tile, "blue"),
            ];

            if tile.kind.eq_ignore_ascii_case("image") {
                let Some(texture) = self.texture_indices.get(index).copied().flatten() else {
                    continue;
                };
                let natural_size = renderer.texture_size(texture).unwrap_or((0.0, 0.0));
                let width = trait_number(tile, "width").unwrap_or(natural_size.0);
                let height = trait_number(tile, "height").unwrap_or(natural_size.1);
                let zoom = trait_number(tile, "zoom").unwrap_or(100.0) / 100.0;
                if width <= 0.0 || height <= 0.0 || zoom <= 0.0 {
                    continue;
                }
                renderer.quad(&HudQuad {
                    texture,
                    x,
                    y,
                    w: width * zoom * VIRTUAL_TO_SCREEN,
                    h: height * zoom * VIRTUAL_TO_SCREEN,
                    alpha,
                    rgb,
                });
                stats.tiles_drawn += 1;
            } else if tile.kind.eq_ignore_ascii_case("text") {
                let Some(text) = self.text_values.get(index).and_then(Option::as_deref) else {
                    continue;
                };
                if text.is_empty() {
                    continue;
                }
                let font = trait_number(tile, "font")
                    .unwrap_or(1.0)
                    .trunc()
                    .clamp(1.0, 9.0) as u8;
                if renderer.line_height(font) <= 0.0 {
                    continue;
                }
                let justify = trait_number(tile, "justify")
                    .unwrap_or(1.0)
                    .trunc() as u8;
                renderer.text(&HudText {
                    font,
                    x,
                    y,
                    text,
                    alpha,
                    rgb,
                    justify,
                });
                stats.tiles_drawn += 1;
            }
        }
        stats
    }
}

fn read_menu_file(menu_root: &Path, requested: &str) -> Option<(Vec<u8>, String)> {
    let relative = menu_relative_path(requested)?;
    let path = menu_root.join(relative);
    let bytes = fs::read(&path).ok()?;
    Some((bytes, path.display().to_string()))
}

fn menu_relative_path(requested: &str) -> Option<String> {
    let normalized = requested.replace('/', "\\");
    let relative = normalized.get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case("menus\\"))
        .and_then(|_| normalized.get(6..))?;
    if relative.is_empty() {
        return None;
    }
    let portable = relative.replace('\\', "/");
    let path = Path::new(&portable);
    if path.components().any(|component| !matches!(component, Component::Normal(_))) {
        return None;
    }
    Some(portable)
}

fn value_as_str(value: &MenuValue) -> Option<&str> {
    match value {
        MenuValue::Text(text) => Some(text.as_str()),
        MenuValue::Number(_) => None,
    }
}

fn trait_number(tile: &EvaluatedTile, name: &str) -> Option<f32> {
    let value = tile.traits.get(name)?.as_number()?;
    value.is_finite().then_some(value as f32)
}

fn trait_channel(tile: &EvaluatedTile, name: &str) -> u8 {
    trait_number(tile, name)
        .unwrap_or(255.0)
        .clamp(0.0, 255.0) as u8
}

fn tile_is_visible(tiles: &[EvaluatedTile], index: usize) -> bool {
    let mut current = Some(index);
    let mut remaining = tiles.len();
    while let Some(at) = current {
        if at >= tiles.len() || remaining == 0 {
            return false;
        }
        let tile = &tiles[at];
        if trait_number(tile, "visible").map_or(false, |visible| visible == 0.0) {
            return false;
        }
        current = tile.parent_index;
        remaining -= 1;
    }
    true
}

/// Tile x/y is local to its parent unless that parent has `locus != 0`.
fn tile_position(tiles: &[EvaluatedTile], index: usize) -> (f32, f32) {
    let Some(tile) = tiles.get(index) else { return (0.0, 0.0) };
    let mut x = trait_number(tile, "x").unwrap_or(0.0);
    let mut y = trait_number(tile, "y").unwrap_or(0.0);
    let mut parent = tile.parent_index;
    let mut remaining = tiles.len();
    while let Some(at) = parent {
        if at >= tiles.len() || remaining == 0 {
            break;
        }
        let ancestor = &tiles[at];
        if trait_number(ancestor, "locus").unwrap_or(0.0) != 0.0 {
            x += trait_number(ancestor, "x").unwrap_or(0.0);
            y += trait_number(ancestor, "y").unwrap_or(0.0);
        }
        parent = ancestor.parent_index;
        remaining -= 1;
    }
    (x, y)
}

fn virtual_x_to_screen(x: f32) -> f32 {
    (x - VIRTUAL_W * 0.5) * VIRTUAL_TO_SCREEN + SCREEN_W * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn tile(name: &str, parent_index: Option<usize>, traits: &[(&str, f64)]) -> EvaluatedTile {
        let mut values = BTreeMap::new();
        for (key, value) in traits {
            values.insert((*key).to_owned(), MenuValue::Number(*value));
        }
        EvaluatedTile {
            path: name.to_owned(),
            name: Some(name.to_owned()),
            kind: "image".to_owned(),
            x: None,
            y: None,
            width: None,
            height: None,
            visible: None,
            alpha: None,
            depth: None,
            filename: None,
            string: None,
            parent_index,
            traits: values,
        }
    }

    #[test]
    fn menu_paths_are_relative_to_menus_and_reject_traversal() {
        assert_eq!(menu_relative_path("menus\\main\\hud_main_menu.xml"), Some("main/hud_main_menu.xml".to_owned()));
        assert_eq!(menu_relative_path("MENUS/main/globals.xml"), Some("main/globals.xml".to_owned()));
        assert_eq!(menu_relative_path("menus\\..\\outside.xml"), None);
        assert_eq!(menu_relative_path("other\\hud.xml"), None);
    }

    #[test]
    fn virtual_viewport_maps_edges_and_center_to_the_960_by_544_screen() {
        assert!((virtual_x_to_screen(0.0)).abs() < 0.01);
        assert!((virtual_x_to_screen(VIRTUAL_W * 0.5) - 480.0).abs() < 0.01);
        assert!((virtual_x_to_screen(VIRTUAL_W) - SCREEN_W).abs() < 0.01);
        assert!((VIRTUAL_H * VIRTUAL_TO_SCREEN - SCREEN_H).abs() < 0.01);
    }

    #[test]
    fn positions_inherit_only_through_locus_parents_and_visibility_inherits() {
        let parent = tile("root/parent", None, &[("x", 100.0), ("y", 200.0), ("locus", 1.0), ("visible", 1.0)]);
        let child = tile("root/parent/child", Some(0), &[("x", 10.0), ("y", 20.0), ("visible", 1.0)]);
        let mut tiles = vec![parent, child];
        assert_eq!(tile_position(&tiles, 1), (110.0, 220.0));
        assert!(tile_is_visible(&tiles, 1));
        tiles[0].traits.insert("visible".to_owned(), MenuValue::Number(0.0));
        assert!(!tile_is_visible(&tiles, 1));
        tiles[0].traits.insert("locus".to_owned(), MenuValue::Number(0.0));
        tiles[0].traits.insert("visible".to_owned(), MenuValue::Number(1.0));
        assert_eq!(tile_position(&tiles, 1), (10.0, 20.0));
    }
}
