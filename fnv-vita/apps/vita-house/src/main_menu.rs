use std::fs;
use std::path::{Component, Path};

use ui::gmst::{GmstMenuEnvironment, GmstView};
use ui::menu_eval::{EvaluatedTile, MenuInstance, MenuValue};

use crate::hud::{Hud, HudQuad, HudText};

const SCREEN_W: f32 = 960.0;
const SCREEN_H: f32 = 544.0;
const VIRTUAL_H: f32 = 960.0;
const VIRTUAL_W: f32 = VIRTUAL_H * SCREEN_W / SCREEN_H;
const VIRTUAL_TO_SCREEN: f32 = SCREEN_H / VIRTUAL_H;
const MENU_FILE: &str = "menus\\options\\start_menu.xml"; // c-236: the real path (was main\\, not found → blank screen)
const GMST_FILE: &str = "gmst.gms1";
const ITEM_LABELS: [&str; 7] = ["Continue", "New", "Load", "Settings", "Credits", "Downloadable Content", "Quit"];

type ItemPosition = (f32, f32, u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Continue,
    New,
    Quit,
}

/// The title-menu controls are a pure state machine. Original labels and art
/// remain sourced from StartMenu XML; this type owns only focus and actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainMenuState {
    selected: usize,
    can_continue: bool,
}

impl MainMenuState {
    pub fn new(can_continue: bool) -> Self {
        Self {
            selected: if can_continue { 0 } else { 1 },
            can_continue,
        }
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn can_continue(&self) -> bool {
        self.can_continue
    }

    pub fn move_up(&mut self) {
        self.selected = (self.selected + ITEM_LABELS.len() - 1) % ITEM_LABELS.len();
    }

    pub fn move_down(&mut self) {
        self.selected = (self.selected + 1) % ITEM_LABELS.len();
    }

    /// `None` means the selected vanilla menu row is not wired by this port.
    pub fn activate(&self) -> Option<MenuAction> {
        match self.selected {
            0 if self.can_continue => Some(MenuAction::Continue),
            1 => Some(MenuAction::New),
            6 => Some(MenuAction::Quit),
            _ => None,
        }
    }
}

/// Draws the evaluated vanilla StartMenu XML and adds only a focus marker.
/// No menu labels or background artwork are synthesized here.
pub struct TitleMenuView {
    evaluated: Vec<EvaluatedTile>,
    texture_indices: Vec<Option<u32>>,
    text_values: Vec<Option<String>>,
    item_positions: [Option<ItemPosition>; 7],
}

impl TitleMenuView {
    pub fn empty() -> Self {
        Self {
            evaluated: Vec::new(),
            texture_indices: Vec::new(),
            text_values: Vec::new(),
            item_positions: [None; 7],
        }
    }

    pub fn load(data_dir: &str, renderer: &Hud) -> Result<(Self, Vec<String>), String> {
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
        let evaluated = menu.evaluate(&environment).to_vec();
        let warnings = menu.warnings().to_vec();
        let mut texture_indices = Vec::with_capacity(evaluated.len());
        let mut text_values = Vec::with_capacity(evaluated.len());
        let mut item_positions = [None; 7];

        for (index, tile) in evaluated.iter().enumerate() {
            let texture = if tile.kind.eq_ignore_ascii_case("image") {
                tile.filename
                    .as_ref()
                    .map(MenuValue::as_text)
                    .and_then(|path| renderer.texture_index(&path))
            } else {
                None
            };
            texture_indices.push(texture);

            let text = tile.string.as_ref().map(MenuValue::as_text);
            if tile.kind.eq_ignore_ascii_case("text") && tile_is_visible(&evaluated, index) {
                if let Some(label) = text.as_deref() {
                    if let Some(item) = menu_item_index(label) {
                        let (virtual_x, virtual_y) = tile_position(&evaluated, index);
                        let font = trait_number(tile, "font")
                            .unwrap_or(1.0)
                            .trunc()
                            .clamp(1.0, 9.0) as u8;
                        item_positions[item] = Some((
                            virtual_x_to_screen(virtual_x),
                            virtual_y * VIRTUAL_TO_SCREEN,
                            font,
                        ));
                    }
                }
            }
            text_values.push(text);
        }

        Ok((
            Self {
                evaluated,
                texture_indices,
                text_values,
                item_positions,
            },
            warnings,
        ))
    }

    /// Queue the original StartMenu image/text tiles, then mark the selected
    /// wired row. Call `Hud::begin` before this and `Hud::flush` after it.
    pub fn draw(&self, renderer: &mut Hud, state: &MainMenuState) {
        for (index, tile) in self.evaluated.iter().enumerate() {
            if !tile_is_visible(&self.evaluated, index) {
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
                if width > 0.0 && height > 0.0 && zoom > 0.0 {
                    renderer.quad(&HudQuad {
                        texture,
                        x,
                        y,
                        w: width * zoom * VIRTUAL_TO_SCREEN,
                        h: height * zoom * VIRTUAL_TO_SCREEN,
                        alpha,
                        rgb,
                    });
                }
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
                if renderer.line_height(font) > 0.0 {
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
                }
            }
        }

        if let Some((x, y, font)) = self.item_positions[state.selected_index()] {
            renderer.text(&HudText {
                font,
                x: x - 25.0,
                y,
                text: ">",
                alpha: 255.0,
                rgb: [255, 232, 160],
                justify: 1,
            });
        }
    }
}

fn menu_item_index(text: &str) -> Option<usize> {
    let normalized = text
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_uppercase)
        .collect::<String>();
    match normalized.as_str() {
        "CONTINUE" => Some(0),
        "NEW" | "NEWGAME" => Some(1),
        "LOAD" | "LOADGAME" => Some(2),
        "SETTINGS" => Some(3),
        "CREDITS" => Some(4),
        "DOWNLOADCONTENT" | "DOWNLOADABLECONTENT" => Some(5),
        "QUIT" | "QUITGAME" | "EXIT" | "EXITGAME" => Some(6),
        _ => None,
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
    let relative = normalized
        .get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case("menus\\"))
        .and_then(|_| normalized.get(6..))?;
    if relative.is_empty() {
        return None;
    }
    let portable = relative.replace('\\', "/");
    let path = Path::new(&portable);
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return None;
    }
    Some(portable)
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
    let Some(tile) = tiles.get(index) else {
        return (0.0, 0.0);
    };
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

    #[test]
    fn initial_selection_depends_on_quicksave_presence() {
        assert_eq!(MainMenuState::new(true).selected_index(), 0);
        assert_eq!(MainMenuState::new(false).selected_index(), 1);
    }

    #[test]
    fn navigation_wraps_and_only_wired_actions_activate() {
        let mut state = MainMenuState::new(true);
        state.move_up();
        assert_eq!(state.selected_index(), 6);
        assert_eq!(state.activate(), Some(MenuAction::Quit));
        state.move_down();
        assert_eq!(state.selected_index(), 0);
        assert_eq!(state.activate(), Some(MenuAction::Continue));
        state.move_down();
        assert_eq!(state.activate(), Some(MenuAction::New));
        for _ in 0..4 {
            state.move_down();
            assert_eq!(state.activate(), None);
        }
        state.move_down();
        assert_eq!(state.activate(), Some(MenuAction::Quit));
    }

    #[test]
    fn continue_is_inactive_without_a_quicksave() {
        let mut state = MainMenuState::new(false);
        state.move_up();
        assert_eq!(state.selected_index(), 0);
        assert_eq!(state.activate(), None);
        state.move_down();
        assert_eq!(state.activate(), Some(MenuAction::New));
    }
}
