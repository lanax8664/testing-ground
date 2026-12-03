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
// Text is resolved from the game's string GameSettings; this array is only the
// native option order (StartMenu::CreateMenuElements / main-list mode).
const MAIN_MENU_GMSTS: [&str; 7] = [
    "sContinue", "sNew", "sLoad", "sSettings", "sCrew", "sDownloads", "sExit",
];
const MAIN_MENU_ITEM_COUNT: usize = MAIN_MENU_GMSTS.len();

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
        self.selected = (self.selected + MAIN_MENU_ITEM_COUNT - 1) % MAIN_MENU_ITEM_COUNT;
    }
    pub fn move_down(&mut self) {
        self.selected = (self.selected + 1) % MAIN_MENU_ITEM_COUNT;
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
    item_positions: [Option<ItemPosition>; MAIN_MENU_ITEM_COUNT],
}
impl TitleMenuView {
    pub fn empty() -> Self {
        Self {
            evaluated: Vec::new(),
            texture_indices: Vec::new(),
            text_values: Vec::new(),
            item_positions: [None; MAIN_MENU_ITEM_COUNT],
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
        populate_start_menu(&mut menu, &environment, gmst, |font| {
            renderer.line_height(font)
        })?;
        let evaluated = menu.evaluate(&environment).to_vec();
        let warnings = menu.warnings().to_vec();
        let mut texture_indices = Vec::with_capacity(evaluated.len());
        let mut text_values = Vec::with_capacity(evaluated.len());
        let mut item_positions = [None; MAIN_MENU_ITEM_COUNT];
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

/// Reproduces the initial, non-gameplay StartMenu construction performed by
/// native `CreateMenuElements` / `StartMenu::Option` and the main-mode tile
/// visibility setup. No English menu labels are synthesized here.
fn populate_start_menu<F>(
    menu: &mut MenuInstance,
    environment: &GmstMenuEnvironment<'_>,
    gmst: GmstView<'_>,
    text_height: F,
) -> Result<(), String>
where
    F: Fn(u8) -> f32,
{
    let labels: Vec<String> = MAIN_MENU_GMSTS
        .iter()
        .map(|setting| {
            gmst.get_string(setting)
                .map(str::to_owned)
                .ok_or_else(|| format!("missing start-menu string GameSetting {setting}"))
        })
        .collect::<Result<_, _>>()?;

    if !menu
        .template_names()
        .any(|name| name.eq_ignore_ascii_case("lb_item_template"))
    {
        return Err("start menu is missing native lb_item_template".to_owned());
    }

    let initial_tiles = menu.evaluate(environment).to_vec();
    let (_, main_container_path) = find_named_tile(&initial_tiles, "main_container")
        .ok_or_else(|| "start menu is missing native main_container tile".to_owned())?;

    let mut row_roots = Vec::with_capacity(MAIN_MENU_ITEM_COUNT);
    for index in 0..MAIN_MENU_ITEM_COUNT {
        let row_name = format!("main_option_{index}");
        let root = menu.add_template_instance(
            &main_container_path,
            "lb_item_template",
            Some(&row_name),
        )?;
        row_roots.push(root);
    }
    let rows = menu.evaluate(environment).to_vec();
    for (index, (root_index, label)) in row_roots.iter().copied().zip(labels.iter()).enumerate() {
        let text_index = rows
            .iter()
            .enumerate()
            .find(|(tile_index, tile)| {
                tile.kind.eq_ignore_ascii_case("text")
                    && tile_is_descendant_or_self(&rows, *tile_index, root_index)
            })
            .map(|(tile_index, _)| tile_index)
            .ok_or_else(|| format!("lb_item_template row {index} has no text tile"))?;
        // The text tile's calculated height depends on its font metrics. The
        // XML evaluator intentionally has no renderer, so supply the same
        // line advance used by Hud when the evaluated height is still empty.
        let row_height = row_height_with_font_metrics(
            &rows[root_index],
            &rows[text_index],
            &text_height,
        )
        .ok_or_else(|| "lb_item_template has no positive row height".to_owned())?;
        if positive_height(trait_number(&rows[text_index], "height")).is_none()
            && !menu.set_trait_index(
                text_index,
                "height",
                MenuValue::Number(f64::from(row_height)),
            )
        {
            return Err(format!("could not set text height for main-menu row {index}"));
        }
        if positive_height(trait_number(&rows[root_index], "height")).is_none()
            && !menu.set_trait_index(
                root_index,
                "height",
                MenuValue::Number(f64::from(row_height)),
            )
        {
            return Err(format!("could not set row height for main-menu row {index}"));
        }
        let base_y = trait_number(&rows[root_index], "y").unwrap_or(0.0);
        if !menu.set_trait_index(
            root_index,
            "y",
            MenuValue::Number(f64::from(base_y + row_height * index as f32)),
        ) {
            return Err(format!("could not position main-menu row {index}"));
        }
        if !menu.set_trait_text_index(text_index, "string", label) {
            return Err(format!("could not set main-menu row {index} text"));
        }
    }

    // Native StartMenu::TileIndex: main=0, options=2, title=3,
    // save/load=6, confirmation=7. Set both the engine's _alpha trait and
    // the renderer-facing alpha trait; visibility alone does not clear a
    // previously evaluated alpha value.
    for (name, visible) in [
        ("main_container", true),
        ("main_title", true),
        ("options_container", false),
        ("saveload_container", false),
        ("confirm_container", false),
    ] {
        let (tile_index, _) = find_named_tile(&rows, name)
            .ok_or_else(|| format!("start menu is missing native {name} tile"))?;
        let enabled = if visible { 1.0 } else { 0.0 };
        let alpha = if visible { 255.0 } else { 0.0 };
        for (trait_name, value) in [
            ("visible", enabled),
            ("_alpha", alpha),
            ("alpha", alpha),
        ] {
            if !menu.set_trait_index(tile_index, trait_name, MenuValue::Number(value)) {
                return Err(format!("could not set {trait_name} on {name}"));
            }
        }
    }
    Ok(())
}
fn positive_height(height: Option<f32>) -> Option<f32> {
    height.filter(|value| value.is_finite() && *value > 1.0)
}
fn row_height_with_font_metrics(
    root: &EvaluatedTile,
    text: &EvaluatedTile,
    text_height: &dyn Fn(u8) -> f32,
) -> Option<f32> {
    positive_height(trait_number(root, "height"))
        .or_else(|| positive_height(trait_number(text, "height")))
        .or_else(|| {
            let font = trait_number(text, "font")
                .unwrap_or(1.0)
                .trunc()
                .clamp(1.0, 9.0) as u8;
            positive_height(Some(text_height(font)))
        })
}
fn find_named_tile(tiles: &[EvaluatedTile], name: &str) -> Option<(usize, String)> {
    tiles.iter().enumerate().find_map(|(index, tile)| {
        tile.name
            .as_deref()
            .filter(|tile_name| tile_name.eq_ignore_ascii_case(name))
            .map(|_| (index, tile.path.clone()))
    })
}

fn tile_is_descendant_or_self(tiles: &[EvaluatedTile], index: usize, ancestor: usize) -> bool {
    let mut current = Some(index);
    let mut remaining = tiles.len();
    while let Some(at) = current {
        if at >= tiles.len() || remaining == 0 {
            return false;
        }
        if at == ancestor {
            return true;
        }
        current = tiles[at].parent_index;
        remaining -= 1;
    }
    false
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

    fn synthetic_gms1() -> Vec<u8> {
        let entries = [
            ("sContinue", "Continue"),
            ("sCrew", "Credits"),
            ("sDownloads", "Downloadable Content"),
            ("sExit", "Exit"),
            ("sLoad", "Load"),
            ("sNew", "New"),
            ("sSettings", "Settings"),
        ];
        let mut pool = Vec::new();
        let mut table = Vec::new();
        for (name, value) in entries {
            let name_offset = pool.len() as u32;
            pool.extend_from_slice(name.as_bytes());
            let value_offset = pool.len() as u32;
            pool.extend_from_slice(value.as_bytes());
            table.push((name_offset, name.len() as u32, value_offset, value.len() as u32));
        }

        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"GMS1");
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&(table.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(pool.len() as u32).to_le_bytes());
        for (name_offset, name_len, value_offset, value_len) in table {
            bytes.extend_from_slice(&name_offset.to_le_bytes());
            bytes.extend_from_slice(&name_len.to_le_bytes());
            bytes.push(1);
            bytes.extend_from_slice(&[0, 0, 0]);
            bytes.extend_from_slice(&value_offset.to_le_bytes());
            bytes.extend_from_slice(&value_len.to_le_bytes());
        }
        bytes.extend_from_slice(&pool);
        bytes
    }

    #[test]
    fn start_menu_creates_ordered_gmst_rows_and_hides_confirmation() {
        const MENU_XML: &[u8] = br#"
            <menu name="StartMenu">
                <rect name="main_container" x="0" y="0" locus="1" visible="1"/>
                <rect name="options_container" visible="1"/>
                <text name="main_title" visible="1" string="Start"/>
                <rect name="saveload_container" visible="1"/>
                <rect name="confirm_container" visible="1">
                    <text name="confirm_question" string="Are you sure?"/>
                    <text name="confirm_warning" string="WARNING"/>
                </rect>
                <template name="lb_item_template">
                    <rect name="item_root" x="0" y="0" width="300" height="0">
                        <text name="item_label" x="0" y="0" width="300" height="0" font="1" string="template"/>
                    </rect>
                </template>
            </menu>
        "#;
        let gmst_bytes = synthetic_gms1();
        let gmst = GmstView::parse(&gmst_bytes).unwrap();
        let environment = GmstMenuEnvironment { gmst };
        let mut menu = MenuInstance::load(
            MENU_FILE,
            960.0,
            544.0,
            |requested| {
                requested.eq_ignore_ascii_case(MENU_FILE).then(|| {
                    (MENU_XML.to_vec(), "hand-built start_menu.xml".to_owned())
                })
            },
            &environment,
        )
        .unwrap();
        populate_start_menu(&mut menu, &environment, gmst, |font| {
            if font == 1 { 24.0 } else { 0.0 }
        })
        .unwrap();
        let tiles = menu.evaluate(&environment).to_vec();
        let labels: Vec<String> = (0..MAIN_MENU_ITEM_COUNT)
            .map(|index| {
                let row_name = format!("main_option_{index}");
                let (root_index, _) = find_named_tile(&tiles, &row_name).unwrap();
                let text_index = tiles
                    .iter()
                    .enumerate()
                    .find(|(tile_index, tile)| {
                        tile.kind.eq_ignore_ascii_case("text")
                            && tile_is_descendant_or_self(&tiles, *tile_index, root_index)
                    })
                    .map(|(tile_index, _)| tile_index)
                    .unwrap();
                tiles[text_index].string.as_ref().unwrap().as_text()
            })
            .collect();
        assert_eq!(
            labels,
            [
                "Continue",
                "New",
                "Load",
                "Settings",
                "Credits",
                "Downloadable Content",
                "Exit",
            ]
        );
        for index in 0..MAIN_MENU_ITEM_COUNT {
            let row_name = format!("main_option_{index}");
            let (root_index, _) = find_named_tile(&tiles, &row_name).unwrap();
            assert_eq!(trait_number(&tiles[root_index], "height"), Some(24.0));
            assert_eq!(
                trait_number(&tiles[root_index], "y"),
                Some(24.0 * index as f32),
                "row {index} advances by the fake text line height"
            );
        }
        for (name, expected_visible) in [
            ("main_container", 1.0),
            ("main_title", 1.0),
            ("options_container", 0.0),
            ("saveload_container", 0.0),
            ("confirm_container", 0.0),
        ] {
            let (index, _) = find_named_tile(&tiles, name).unwrap();
            assert_eq!(
                tiles[index].traits.get("visible").and_then(MenuValue::as_number),
                Some(expected_visible),
                "visibility for {name}"
            );
        }
        let warning_index = find_named_tile(&tiles, "confirm_warning").unwrap().0;
        assert!(!tile_is_visible(&tiles, warning_index));
    }
}
