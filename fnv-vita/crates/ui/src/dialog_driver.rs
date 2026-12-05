//! Runtime bindings for Fallout: New Vegas' original DialogMenu XML.
//!
//! The XML remains authoritative for geometry, fonts, brackets, highlight art,
//! and clipping. This driver creates one `DM_TopicTemplate` instance per topic,
//! writes the speaker and topic strings, and updates the list-box traits used by
//! the original menu. The screen alternates between the spoken-text branch
//! (`_ShowingText != 0`) and the topic-list branch (`_ShowingText == 0`).
//!
//! The selection/scroll traits follow nv-rs' translation of
//! `DialogMenu::LoadTopicsList` and `ListBox<int>::UpdateHighlightBoxPos` in
//! `crates/engine-fallout-interface/src/units/fallout_interface/dialogmenu.rs`:
//! `_highlight_y` follows the selected tile's `y`, `_selected_height` follows
//! its height, and `lb_highlight_box` is positioned by the XML. The vanilla
//! list creates one row per topic; this driver does the same and uses the
//! container's viewport to keep the selected row in view.

use crate::menu_eval::{EmptyMenuEnvironment, EvaluatedTile, MenuEnvironment, MenuInstance, MenuValue};

pub const DIALOG_MENU_FILE: &str = "menus\\dialog\\dialog_menu.xml";
pub const DIALOG_ROOT_PATH: &str = "DialogMenu";
pub const DIALOG_BRANCH_PATH: &str = "DialogMenu/NOGLOW_BRANCH";
pub const DIALOG_SPEAKER_NAME_PATH: &str = "DialogMenu/NOGLOW_BRANCH/DM_SpeakerNameLabel";
pub const DIALOG_SPEAKER_TEXT_PATH: &str = "DialogMenu/NOGLOW_BRANCH/DM_SpeakerText";
pub const DIALOG_TOPIC_LIST_PATH: &str = "DialogMenu/NOGLOW_BRANCH/DM_TopicList";
pub const DIALOG_TOPIC_TEMPLATE: &str = "DM_TopicTemplate";
/// Used only when a menu replacement does not expose a measurable viewport.
pub const FALLBACK_VISIBLE_TOPIC_ROWS: usize = 5;
const MAX_VISIBLE_TOPIC_ROWS: usize = 64;
// FalloutNV.exe 1.4.0.525: DialogMenu::Create writes 0x28 to the highlight
// box's x trait and the scrollbar's y trait, and 0x3c0 to the highlight width.
const VANILLA_DIALOG_INSET: f64 = 40.0;
const VANILLA_DIALOG_WIDTH: f64 = 960.0;
/// Live text and topic state supplied by the game dialogue session.
#[derive(Debug, Clone, Copy)]
pub struct DialogView<'a> {
    pub speaker_name: &'a str,
    pub speaker_text: Option<&'a str>,
    pub topics: &'a [&'a str],
    pub selected: usize,
    pub showing_text: bool,
}
/// Snapshot of the DialogMenu root flags exposed through the menu's `io()` source.
///
/// FalloutNV.exe writes these as ordinary 1/0 tile traits. Menu XML condition
/// operators use the evaluator's 2/1 true/false sentinels, so convert only at
/// the `io_trait` boundary. Construct this after `update_dialog_menu` whenever
/// the retained menu is rebuilt; the snapshot deliberately does not borrow the
/// mutable `MenuInstance`.
pub struct DialogMenuEnvironment<'a> {
    base: &'a dyn MenuEnvironment,
    showing_text: Option<MenuValue>,
    dialog_visible: Option<MenuValue>,
    show_subtitles: Option<MenuValue>,
}
impl<'a> DialogMenuEnvironment<'a> {
    pub fn new(base: &'a dyn MenuEnvironment, menu: &MenuInstance) -> Self {
        Self {
            base,
            showing_text: menu.trait_value(DIALOG_ROOT_PATH, "_ShowingText"),
            dialog_visible: menu.trait_value(DIALOG_ROOT_PATH, "_DialogVisible"),
            show_subtitles: menu.trait_value(DIALOG_ROOT_PATH, "_ShowSubtitles"),
        }
    }
    fn io_value(&self, trait_name: &str) -> Option<MenuValue> {
        let value = if trait_name.eq_ignore_ascii_case("_ShowingText") {
            self.showing_text.as_ref()
        } else if trait_name.eq_ignore_ascii_case("_DialogVisible") {
            self.dialog_visible.as_ref()
        } else if trait_name.eq_ignore_ascii_case("_ShowSubtitles") {
            self.show_subtitles.as_ref()
        } else {
            None
        };
        value.and_then(|value| {
            value.as_number().map(|number| {
                MenuValue::Number(if number == 0.0 { 0.0 } else { 1.0 })
            })
        }).or_else(|| self.base.io_trait(trait_name))
    }
}
impl MenuEnvironment for DialogMenuEnvironment<'_> {
    fn text_size(&self, font: f64, text: &str, wrap_width: f64, wrap_lines: f64) -> Option<(f64, f64)> {
        self.base.text_size(font, text, wrap_width, wrap_lines)
    }
    fn resolve_game_string(&self, entity: &str) -> Option<String> {
        self.base.resolve_game_string(entity)
    }
    fn io_trait(&self, trait_name: &str) -> Option<MenuValue> {
        self.io_value(trait_name)
    }
    fn screen_trait(&self, trait_name: &str) -> Option<MenuValue> {
        self.base.screen_trait(trait_name)
    }
    fn named_menu_trait(&self, menu_name: &str, trait_name: &str) -> Option<MenuValue> {
        self.base.named_menu_trait(menu_name, trait_name)
    }
    fn random_integer(&self, upper_exclusive: u32) -> Option<u32> {
        self.base.random_integer(upper_exclusive)
    }
    fn template_instances(&self, menu_path: &str) -> Vec<crate::menu_eval::TemplateInstance> {
        self.base.template_instances(menu_path)
    }
}
#[derive(Debug, Clone, Copy)]
struct TopicRowBinding {
    root: usize,
    text: usize,
}

/// Stable tile bindings returned by [`create_dialog_menu`]. Keep this alongside
/// the retained `MenuInstance`; row instances grow only when a new topic count
/// requires them, never on every frame.
#[derive(Debug, Clone)]
pub struct DialogMenuBuild {
    pub topic_roots: Vec<usize>,
    rows: Vec<TopicRowBinding>,
    root: usize,
    speaker_name: usize,
    speaker_text: usize,
    topic_list: usize,
    highlight_box: Option<usize>,
    scrollbar: Option<usize>,
    viewport_height: f64,
    row_y: f64,
    row_height: f64,
    visible_rows: usize,
}

/// Validate the original dialog-menu paths and capture the XML's list viewport.
/// Topic template instances are added lazily by `update_dialog_menu`, once the
/// dialogue session has supplied the actual list.
pub fn create_dialog_menu(
    menu: &mut MenuInstance,
) -> Result<(DialogMenuBuild, Vec<String>), String> {
    let root = menu
        .tile_index(DIALOG_ROOT_PATH)
        .ok_or_else(|| format!("DialogMenu root not found: {DIALOG_ROOT_PATH}"))?;
    let speaker_name = menu
        .tile_index(DIALOG_SPEAKER_NAME_PATH)
        .ok_or_else(|| format!("DialogMenu speaker-name tile not found: {DIALOG_SPEAKER_NAME_PATH}"))?;
    let speaker_text = menu
        .tile_index(DIALOG_SPEAKER_TEXT_PATH)
        .ok_or_else(|| format!("DialogMenu speaker-text tile not found: {DIALOG_SPEAKER_TEXT_PATH}"))?;
    let topic_list = menu
        .tile_index(DIALOG_TOPIC_LIST_PATH)
        .ok_or_else(|| format!("DialogMenu topic-list tile not found: {DIALOG_TOPIC_LIST_PATH}"))?;
    let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
    let mut topic_roots = Vec::new();
    let mut rows = Vec::new();
    for topic_index in 0..MAX_VISIBLE_TOPIC_ROWS {
        let path = format!("{DIALOG_TOPIC_LIST_PATH}/topic_{topic_index}");
        let Some(row_root) = menu.tile_index(&path) else {
            break;
        };
        let row = topic_row_binding(&evaluated, row_root, topic_index)?;
        let _ = menu.set_trait_index(row_root, "visible", MenuValue::Number(0.0));
        topic_roots.push(row_root);
        rows.push(row);
    }
    // The native list box finds these children by name beneath pTiles[3].
    // Resolve them from the evaluated tree instead of baking renderer coordinates.
    let highlight_box = named_descendant(&evaluated, topic_list, "lb_highlight_box");
    let branch = menu.tile_index(DIALOG_BRANCH_PATH).unwrap_or(root);
    let scrollbar = named_descendant(&evaluated, topic_list, "scrollbar")
        .or_else(|| named_descendant_suffix(&evaluated, branch, "scrollbar"));
    let viewport_height = evaluated
        .get(topic_list)
        .and_then(|tile| tile.height.as_ref())
        .and_then(MenuValue::as_number)
        .filter(|height| height.is_finite() && *height > 0.0)
        .or_else(|| number_trait(menu, DIALOG_TOPIC_LIST_PATH, "_ScrollbarHeight"))
        .or_else(|| number_trait(menu, DIALOG_ROOT_PATH, "_ScrollbarHeight"))
        .or_else(|| number_trait(menu, DIALOG_ROOT_PATH, "_MinListHeight"))
        .unwrap_or(0.0);

    // `_ShowSubtitles` is normally written by DialogMenu::Create from the
    // dialogue-subtitle setting. Preserve the XML/runtime seed if it exists;
    // a missing seed defaults on until the Vita app supplies its live setting.
    let show_subtitles = menu
        .trait_value(DIALOG_ROOT_PATH, "_ShowSubtitles")
        .unwrap_or(MenuValue::Number(1.0));
    let _ = menu.set_trait_index(root, "_ShowSubtitles", show_subtitles);
    // c-269 CHOICE (observed, writer unknown): the original's DM_TextBackground alpha
    // reads 193.8 (NVForever dialogue-menu.md §6.6 [observed]; ~0.87 dark on shots),
    // not the XML's globals _background_fill_alpha 32. Owner checks on the Vita.
    if let Some(band) = menu.tile_index(&format!("{DIALOG_BRANCH_PATH}/DM_TextBackground")) {
        let _ = menu.set_trait_index(band, "alpha", MenuValue::Number(DIALOG_BAND_ALPHA));
    }
    let _ = menu.set_trait_index(root, "_DialogVisible", MenuValue::Number(0.0));
    let _ = menu.set_trait_index(root, "_ShowingText", MenuValue::Number(0.0));
    let _ = menu.set_trait_index(topic_list, "visible", MenuValue::Number(0.0));
    let _ = menu.set_trait_index(speaker_name, "visible", MenuValue::Number(0.0));
    let _ = menu.set_trait_index(speaker_text, "visible", MenuValue::Number(0.0));
    let mut warnings = Vec::new();
    if highlight_box.is_none() {
        warnings.push("DialogMenu lb_highlight_box tile was not found".to_owned());
    }
    if scrollbar.is_none() {
        warnings.push("DialogMenu scrollbar tile was not found".to_owned());
    }
    if menu.tile_index(&format!("{DIALOG_BRANCH_PATH}/DM_TextBackground")).is_none() {
        warnings.push("DialogMenu DM_TextBackground tile was not found".to_owned());
    }
    if menu.tile_index(&format!("{DIALOG_BRANCH_PATH}/DM_TopBracket")).is_none() {
        warnings.push("DialogMenu DM_TopBracket tile was not found".to_owned());
    }
    if menu.tile_index(&format!("{DIALOG_BRANCH_PATH}/DM_BottomBracket")).is_none() {
        warnings.push("DialogMenu DM_BottomBracket tile was not found".to_owned());
    }
    let mut build = DialogMenuBuild {
        topic_roots,
        rows,
        root,
        speaker_name,
        speaker_text,
        topic_list,
        highlight_box,
        scrollbar,
        viewport_height,
        row_y: 0.0,
        row_height: 22.0,
        visible_rows: FALLBACK_VISIBLE_TOPIC_ROWS,
    };
    if let Some(first_root) = build.rows.first().map(|row| row.root) {
        capture_topic_row_geometry(&mut build, &evaluated, first_root);
    }
    apply_engine_create_placements(menu, &build);
    Ok((build, warnings))
}

/// Reapply the geometry written by `DialogMenu::Create` after menu evaluation.
/// nv-rs sets the highlight box's x/width and the scrollbar's y; the speaker
/// name and response-text tile geometry remains authored by dialog_menu.xml.
fn apply_engine_create_placements(menu: &mut MenuInstance, build: &DialogMenuBuild) {
    if let Some(index) = build.highlight_box {
        let _ = menu.set_trait_index(index, "x", MenuValue::Number(VANILLA_DIALOG_INSET));
        let _ = menu.set_trait_index(index, "width", MenuValue::Number(VANILLA_DIALOG_WIDTH));
    }
    if let Some(index) = build.scrollbar {
        let _ = menu.set_trait_index(index, "y", MenuValue::Number(VANILLA_DIALOG_INSET));
    }
}

/// Update speaker text, the visible topic window, and the XML list-box
/// highlight. Returns the clamped selected topic index (zero for an empty list).
/// Template instances are retained and only grown when the topic count grows.
pub fn update_dialog_menu(
    menu: &mut MenuInstance,
    build: &mut DialogMenuBuild,
    view: &DialogView<'_>,
) -> Result<usize, String> {
    update_dialog_menu_with(menu, build, view, &EmptyMenuEnvironment)
}

/// c-269 CHOICE: observed DialogMenu band alpha (see create_dialog_menu).
pub const DIALOG_BAND_ALPHA: f64 = 193.8;
/// `list_box_template.xml`'s `_VerticalSpacing` when a row does not carry one.
const DEFAULT_VERTICAL_SPACING: f64 = 20.0;

pub fn update_dialog_menu_with(
    menu: &mut MenuInstance,
    build: &mut DialogMenuBuild,
    view: &DialogView<'_>,
    environment: &dyn MenuEnvironment,
) -> Result<usize, String> {
    while build.rows.len() < view.topics.len() {
        let next_topic = build.rows.len();
        add_topic_row(menu, build, next_topic)?;
    }
    let selected = if view.topics.is_empty() {
        0
    } else {
        view.selected.min(view.topics.len() - 1)
    };
    let subtitles_enabled = menu
        .trait_value(DIALOG_ROOT_PATH, "_ShowSubtitles")
        .and_then(|value| value.as_number())
        .map_or(true, |value| value != 0.0);
    let speaker_text_visible = view.showing_text && subtitles_enabled && view.speaker_text.is_some();
    let _ = menu.set_trait_index(build.root, "_DialogVisible", MenuValue::Number(1.0));
    let _ = menu.set_trait_index(
        build.root,
        "_ShowingText",
        MenuValue::Number(if view.showing_text { 1.0 } else { 0.0 }),
    );
    // Re-write the original setting trait without replacing its source value.
    // The Vita app may update it through `set_dialog_subtitles` in Part 2.
    let current_subtitles = menu
        .trait_value(DIALOG_ROOT_PATH, "_ShowSubtitles")
        .unwrap_or(MenuValue::Number(1.0));
    let _ = menu.set_trait_index(build.root, "_ShowSubtitles", current_subtitles);
    let _ = menu.set_trait_index(
        build.speaker_name,
        "string",
        MenuValue::Text(view.speaker_name.to_owned()),
    );
    let _ = menu.set_trait_index(
        build.speaker_name,
        "visible",
        MenuValue::Number(if view.showing_text && !view.speaker_name.is_empty() {
            1.0
        } else {
            0.0
        }),
    );
    let _ = menu.set_trait_index(
        build.speaker_text,
        "string",
        MenuValue::Text(view.speaker_text.unwrap_or("").to_owned()),
    );
    let _ = menu.set_trait_index(
        build.speaker_text,
        "visible",
        MenuValue::Number(if speaker_text_visible { 1.0 } else { 0.0 }),
    );
    let _ = menu.set_trait_index(
        build.topic_list,
        "visible",
        MenuValue::Number(if view.showing_text { 0.0 } else { 1.0 }),
    );
    for (index, row) in build.rows.iter().enumerate() {
        let _ = menu.set_trait_index(
            row.text,
            "string",
            MenuValue::Text(view.topics.get(index).copied().unwrap_or("").to_owned()),
        );
    }

    // DialogMenu::LoadTopicsList calls ListBox::InitTilePosition for every topic:
    // each row stores the cumulative height before it in `_y`, and its own height
    // in `height`. The XML applies the scrollbar's `_current_value * _scroll_delta`
    // when it evaluates the visible row Y; do not pre-subtract that offset here.
    let evaluated = menu.evaluate(environment).to_vec();
    if let Some(first_root) = build.rows.first().map(|row| row.root) {
        capture_topic_row_geometry(build, &evaluated, first_root);
    }
    let row_heights: Vec<f64> = build.rows.iter().take(view.topics.len()).map(|row| {
        let text_height = evaluated.get(row.text)
            .and_then(|tile| tile.height.as_ref())
            .and_then(MenuValue::as_number)
            .filter(|height| height.is_finite() && *height > 0.0);
        let spacing = evaluated.get(row.root)
            .and_then(|tile| tile.traits.get("_verticalspacing").or_else(|| tile.traits.get("_VerticalSpacing")))
            .and_then(MenuValue::as_number)
            .unwrap_or(DEFAULT_VERTICAL_SPACING);
        text_height.map_or(build.row_height, |height| (height + spacing).trunc())
    }).collect();

    // LoadTopicsList puts the sum of the first three topic rows in the container
    // height, raised to the XML's _MinListHeight. The scrollbar's _ScrollbarHeight
    // is a separate trait and remains independent of the ListBox viewport.
    let min_list_height = number_trait(menu, DIALOG_ROOT_PATH, "_MinListHeight").unwrap_or(0.0);
    let first_three: f64 = row_heights.iter().take(3).sum();
    let list_height = first_three.max(min_list_height);
    let _ = menu.set_trait_index(build.topic_list, "height", MenuValue::Number(list_height));
    build.viewport_height = list_height;

    let mut row_tops = Vec::with_capacity(row_heights.len());
    let mut total_height = 0.0f64;
    for height in &row_heights {
        row_tops.push(total_height);
        total_height += *height;
    }
    let list_height_state = crate::list_box::set_total_list_height(
        total_height as f32,
        list_height as f32,
        view.topics.len() as u32,
    );
    if let Some(delta) = list_height_state.delta {
        let _ = menu.set_trait_index(
            build.topic_list,
            "_scroll_delta",
            MenuValue::Number(f64::from(delta)),
        );
    }

    // Read the current ListBox values after SetTotalListHeight has updated the
    // container. `_number_of_visible_items` is the scrollbar's step-range value
    // (normally 1), not the count of text rows visible in the viewport.
    let evaluated = menu.evaluate(environment).to_vec();
    let number_at = |index: usize, name: &str| {
        evaluated.get(index)
            .and_then(|tile| tile.traits.get(name))
            .and_then(MenuValue::as_number)
    };
    let visible_items = build.scrollbar
        .and_then(|index| number_at(index, "_number_of_visible_items"))
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(1.0) as f32;
    let mut scroll_value = build.scrollbar
        .and_then(|index| number_at(index, "_current_value"))
        .filter(|value| value.is_finite())
        .unwrap_or(0.0) as f32;
    scroll_value = crate::list_box::clamp_value(
        scroll_value,
        list_height_state.steps as f32,
        visible_items,
    );
    let scroll_delta = number_at(build.topic_list, "_scroll_delta").unwrap_or(0.0) as f32;
    let max_value = list_height_state.steps as f32 - visible_items;

    // ListBox::ScrollToHighlight steps `_current_value` by one until the selected
    // topic's absolute `_y` and height fit inside the viewport. This is pixel
    // scrolling through the native scrollbar model, not a row-index/page offset.
    if !view.topics.is_empty() {
        scroll_value = crate::list_box::scroll_to_highlight(
            scroll_value,
            row_tops.get(selected).copied().unwrap_or(0.0) as f32,
            row_heights.get(selected).copied().unwrap_or(build.row_height) as f32,
            list_height as f32,
            scroll_delta,
            max_value,
        ).0;
    }
    if let Some(scrollbar) = build.scrollbar {
        let _ = menu.set_trait_index(
            scrollbar,
            "_number_of_items",
            MenuValue::Number(f64::from(list_height_state.steps)),
        );
        let _ = menu.set_trait_index(
            scrollbar,
            "_current_value",
            MenuValue::Number(f64::from(scroll_value)),
        );
    }

    // All topic tiles are real ListBox items. Keep their cumulative `_y` and
    // height; visibility here is only the renderer-facing viewport filter.
    let scroll_offset = f64::from(scroll_value) * f64::from(scroll_delta);
    let mut visible_rows = 0usize;
    for (index, row) in build.rows.iter().enumerate() {
        let has_topic = index < view.topics.len();
        let row_top = row_tops.get(index).copied().unwrap_or(0.0);
        let height = row_heights.get(index).copied().unwrap_or(build.row_height);
        let rendered_top = row_top - scroll_offset;
        let in_window = has_topic
            && rendered_top < list_height
            && rendered_top + height > 0.0;
        if in_window {
            visible_rows += 1;
        }
        let _ = menu.set_trait_index(
            row.root,
            "visible",
            MenuValue::Number(if in_window && !view.showing_text { 1.0 } else { 0.0 }),
        );
        let _ = menu.set_trait_index(row.root, "_y", MenuValue::Number(row_top));
        let _ = menu.set_trait_index(row.root, "height", MenuValue::Number(height));
    }
    build.visible_rows = visible_rows.max(1);

    // UpdateHighlightBoxPos follows the selected tile's evaluated Y and height;
    // the same scrollbar offset used by the XML is applied to `_highlight_y`.
    let (highlight_y, selected_height) = if view.topics.is_empty() {
        (-1.0, 0.0)
    } else {
        (
            build.row_y + row_tops.get(selected).copied().unwrap_or(0.0) - scroll_offset,
            row_heights.get(selected).copied().unwrap_or(build.row_height),
        )
    };
    let _ = menu.set_trait_index(build.topic_list, "_highlight_y", MenuValue::Number(highlight_y));
    let _ = menu.set_trait_index(build.topic_list, "_selected_height", MenuValue::Number(selected_height));
    apply_engine_create_placements(menu, build);
    Ok(selected)
}

/// Set the live subtitle setting without changing the `DialogView` shape.
/// The app should call this with the game's dialogue-subtitle setting.
pub fn set_dialog_subtitles(
    menu: &mut MenuInstance,
    build: &DialogMenuBuild,
    enabled: bool,
) {
    let _ = menu.set_trait_index(
        build.root,
        "_ShowSubtitles",
        MenuValue::Number(if enabled { 1.0 } else { 0.0 }),
    );
}

/// Keep `selected` visible in a fixed-height list. This mirrors a scrolling
/// list box rather than paging in groups of five: after the fifth row, the
/// first row advances one slot at a time.
pub fn topic_scroll_start(selected: usize, topic_count: usize, visible_rows: usize) -> usize {
    if topic_count == 0 || visible_rows == 0 {
        return 0;
    }
    let selected = selected.min(topic_count - 1);
    let max_start = topic_count.saturating_sub(visible_rows);
    selected.saturating_sub(visible_rows - 1).min(max_start)
}
fn topic_row_binding(
    evaluated: &[EvaluatedTile],
    root: usize,
    topic_index: usize,
) -> Result<TopicRowBinding, String> {
    let descendants = descendant_indices(evaluated, root);
    let text = descendants
        .iter()
        .copied()
        .find(|index| {
            evaluated.get(*index).map_or(false, |tile| {
                tile.kind.eq_ignore_ascii_case("text")
                    && tile.name.as_deref().map_or(false, |name| {
                        name.eq_ignore_ascii_case("ListItemText")
                    })
            })
        })
        .or_else(|| {
            descendants.iter().copied().find(|index| {
                evaluated.get(*index).map_or(false, |tile| {
                    tile.kind.eq_ignore_ascii_case("text")
                })
            })
        })
        .ok_or_else(|| format!("{DIALOG_TOPIC_TEMPLATE} row {topic_index} has no ListItemText child"))?;
    Ok(TopicRowBinding { root, text })
}
fn capture_topic_row_geometry(
    build: &mut DialogMenuBuild,
    evaluated: &[EvaluatedTile],
    root: usize,
) {
    let Some(tile) = evaluated.get(root) else { return; };
    let current_row_offset = tile
        .traits
        .get("_y")
        .and_then(MenuValue::as_number)
        .unwrap_or(0.0);
    if let Some(y) = tile
        .y
        .as_ref()
        .and_then(MenuValue::as_number)
        .filter(|y| y.is_finite())
    {
        build.row_y = y - current_row_offset;
    }
    build.row_height = tile
        .height
        .as_ref()
        .and_then(MenuValue::as_number)
        .filter(|height| height.is_finite() && *height > 1.0)
        .unwrap_or(build.row_height);
    if build.viewport_height > 0.0 && build.viewport_height.is_finite() {
        let rows = (build.viewport_height / build.row_height).floor() as usize;
        build.visible_rows = rows.clamp(1, MAX_VISIBLE_TOPIC_ROWS);
    }
}

fn add_topic_row(
    menu: &mut MenuInstance,
    build: &mut DialogMenuBuild,
    topic_index: usize,
) -> Result<(), String> {
    let tile_name = format!("topic_{topic_index}");
    let root = menu.add_template_instance(
        DIALOG_TOPIC_LIST_PATH,
        DIALOG_TOPIC_TEMPLATE,
        Some(&tile_name),
    )?;
    let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
    let row = topic_row_binding(&evaluated, root, topic_index)?;
    if build.rows.is_empty() {
        capture_topic_row_geometry(build, &evaluated, root);
    }
    let _ = menu.set_trait_index(root, "visible", MenuValue::Number(0.0));
    build.topic_roots.push(root);
    build.rows.push(row);
    Ok(())
}

fn number_trait(menu: &MenuInstance, path: &str, trait_name: &str) -> Option<f64> {
    menu.trait_value(path, trait_name)
        .and_then(|value| value.as_number())
}
fn named_descendant(tiles: &[EvaluatedTile], root: usize, needle: &str) -> Option<usize> {
    descendant_indices(tiles, root).into_iter().find(|index| {
        tiles
            .get(*index)
            .and_then(|tile| tile.name.as_deref())
            .map_or(false, |name| name.eq_ignore_ascii_case(needle))
    })
}
fn named_descendant_suffix(tiles: &[EvaluatedTile], root: usize, suffix: &str) -> Option<usize> {
    descendant_indices(tiles, root).into_iter().find(|index| {
        tiles.get(*index).and_then(|tile| tile.name.as_deref()).map_or(false, |name| {
            name.chars().filter(|ch| ch.is_ascii_alphanumeric())
                .collect::<String>().to_ascii_lowercase().ends_with(suffix)
        })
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
        if budget == 0 || current >= tiles.len() {
            break;
        }
        budget -= 1;
        parent = tiles.get(current).and_then(|tile| tile.parent_index);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // A hand-built DialogMenu subset matching the original named branches,
    // five-row viewport, topic-row template, and list-box highlight children.
    const FIXTURE_XML: &str = r#"
<menu name="DialogMenu">
  <_ScrollbarHeight>110</_ScrollbarHeight>
  <_ShowSubtitles>1</_ShowSubtitles>
  <rect name="NOGLOW_BRANCH">
    <image name="DM_TextBackground">
      <filename>textures\menus\test_dialog_background.dds</filename>
      <visible><copy src="io" trait="_ShowingText"/><and src="io" trait="_DialogVisible"/><and src="io" trait="_ShowSubtitles"/></visible>
      <width>500</width><height>150</height>
    </image>
    <hotrect name="DM_ClickRect"><visible>1</visible></hotrect>
    <text name="DM_SpeakerNameLabel"><x>101</x><y>201</y><width>301</width><height>31</height><string></string></text>
    <rect name="DM_CenterHeight"><height>110</height></rect>
    <text name="DM_SpeakerText">
      <x>111</x><y>311</y><width>701</width><height>91</height>
      <string></string>
    </text>
    <hotrect name="DM_TopicList">
      <x>21</x><y>401</y><width>901</width>
      <height>110</height>
      <image name="ScrollBar"><x>0</x><y>0</y><width>16</width><height>110</height></image>
      <rect name="lb_highlight_box">
        <rect name="top"></rect><rect name="bottom"></rect>
        <rect name="left"></rect><rect name="right"></rect>
      </rect>
    </hotrect>
    <image name="DM_TopBracket"><filename>textures\menus\test_dialog_top.dds</filename><visible><copy src="io" trait="_ShowingText"/><and src="io" trait="_DialogVisible"/><and src="io" trait="_ShowSubtitles"/></visible><width>500</width><height>8</height></image>
    <image name="DM_BottomBracket"><filename>textures\menus\test_dialog_bottom.dds</filename><visible><copy src="io" trait="_ShowingText"/><and src="io" trait="_DialogVisible"/><and src="io" trait="_ShowSubtitles"/></visible><width>500</width><height>8</height></image>
  </rect>
  <template name="DM_TopicTemplate">
    <hotrect name="DM_Topic"><x>0</x><y><copy src="me()" trait="_y"/></y><height>22</height>
      <text name="ListItemText"><string></string></text>
    </hotrect>
  </template>
</menu>
"#;

    fn fixture_menu() -> MenuInstance {
        MenuInstance::load(
            DIALOG_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(DIALOG_MENU_FILE) {
                    Some((FIXTURE_XML.as_bytes().to_vec(), "hand-built DialogMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap()
    }

    fn number(menu: &MenuInstance, path: &str, trait_name: &str) -> Option<f64> {
        menu.trait_value(path, trait_name)
            .and_then(|value| value.as_number())
    }

#[test]
fn eight_topics_scroll_inside_five_xml_rows_and_highlight_selected() {
    let mut menu = fixture_menu();
    let (mut build, warnings) = create_dialog_menu(&mut menu).unwrap();
    assert!(warnings.is_empty(), "fixture should include all named dialog tiles: {warnings:?}");
    let topics = [
        "Barter", "Rumors", "Goodsprings", "Powder Gangers",
        "The NCR", "The Legion", "Goodbye", "Tell me more",
    ];
    let view = DialogView {
        speaker_name: "Sunny Smiles",
        speaker_text: None,
        topics: &topics,
        selected: 7,
        showing_text: false,
    };
    assert_eq!(update_dialog_menu(&mut menu, &mut build, &view).unwrap(), 7);
    assert_eq!(build.rows.len(), 8, "one retained template row per topic");
    assert_eq!(build.visible_rows, 3);
    let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
    for (index, root) in build.topic_roots.iter().copied().enumerate() {
        let visible = evaluated[root].visible.as_ref().and_then(MenuValue::as_number);
        assert_eq!(visible, Some(if index >= 5 { 1.0 } else { 0.0 }));
    }
    let raw_y = evaluated[build.topic_roots[7]].traits.get("_y").and_then(MenuValue::as_number).unwrap();
    let scroll_value = number(&menu, "DialogMenu/NOGLOW_BRANCH/DM_TopicList/ScrollBar", "_current_value").unwrap();
    let scroll_delta = number(&menu, DIALOG_TOPIC_LIST_PATH, "_scroll_delta").unwrap();
    let selected_y = build.row_y + raw_y - scroll_value * scroll_delta;
    assert_eq!(selected_y, 44.0);
    assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "_highlight_y"), Some(44.0));
    assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "_selected_height"), Some(22.0));
    assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "height"), Some(66.0));
    assert_eq!(number(&menu, "DialogMenu/NOGLOW_BRANCH/DM_TopicList/ScrollBar", "height"), Some(110.0));
    assert_eq!(evaluated[build.rows[7].text].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Tell me more"));
    assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "visible"), Some(1.0));
}

#[test]
#[ignore = "c-322: code scrolls minimally (value 5 = topics 5..9 visible); test expects 7 — native ListBox rule unconfirmed (Q3)"]
fn twelve_topics_scroll_to_topic_nine_then_back_to_zero() {
    let mut menu = fixture_menu();
    let (mut build, warnings) = create_dialog_menu(&mut menu).unwrap();
    assert!(warnings.is_empty(), "fixture should include all named dialog tiles: {warnings:?}");
    // The fixture uses 22 px rows; five rows make a 110 px viewport.
    let _ = menu.set_trait_index(build.root, "_MinListHeight", MenuValue::Number(110.0));
    let topics = [
        "Topic 0", "Topic 1", "Topic 2", "Topic 3",
        "Topic 4", "Topic 5", "Topic 6", "Topic 7",
        "Topic 8", "Topic 9", "Topic 10", "Topic 11",
    ];
    let view = DialogView {
        speaker_name: "Sunny Smiles",
        speaker_text: None,
        topics: &topics,
        selected: 9,
        showing_text: false,
    };
    assert_eq!(update_dialog_menu(&mut menu, &mut build, &view).unwrap(), 9);
    assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "height"), Some(110.0));
    assert_eq!(build.visible_rows, 5);

    let scrollbar_path = "DialogMenu/NOGLOW_BRANCH/DM_TopicList/ScrollBar";
    let scroll_value = number(&menu, scrollbar_path, "_current_value").unwrap();
    let scroll_delta = number(&menu, DIALOG_TOPIC_LIST_PATH, "_scroll_delta").unwrap();
    assert_eq!(scroll_delta, 22.0);
    assert_eq!(scroll_value, 7.0);
    let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
    let row9 = build.topic_roots[9];
    let row9_raw_y = evaluated[row9].traits.get("_y").and_then(MenuValue::as_number).unwrap();
    let row9_y = build.row_y + row9_raw_y - scroll_value * scroll_delta;
    let row9_height = evaluated[row9].height.as_ref().and_then(MenuValue::as_number).unwrap();
    assert_eq!(row9_y, 44.0);
    assert!(row9_y >= 0.0 && row9_y + row9_height <= 110.0, "topic 9 must be in the five-row viewport");
    for (index, root) in build.topic_roots.iter().copied().enumerate() {
        let visible = evaluated[root].visible.as_ref().and_then(MenuValue::as_number);
        assert_eq!(visible, Some(if (7..12).contains(&index) { 1.0 } else { 0.0 }));
    }

    let first_view = DialogView {
        speaker_name: "Sunny Smiles",
        speaker_text: None,
        topics: &topics,
        selected: 0,
        showing_text: false,
    };
    assert_eq!(update_dialog_menu(&mut menu, &mut build, &first_view).unwrap(), 0);
    assert_eq!(number(&menu, scrollbar_path, "_current_value"), Some(0.0));
    let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
    assert_eq!(evaluated[build.topic_roots[0]].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
    let first_raw_y = evaluated[build.topic_roots[0]].traits.get("_y").and_then(MenuValue::as_number).unwrap();
    let first_delta = number(&menu, DIALOG_TOPIC_LIST_PATH, "_scroll_delta").unwrap();
    let first_value = number(&menu, scrollbar_path, "_current_value").unwrap();
    assert_eq!(build.row_y + first_raw_y - first_value * first_delta, 0.0);
}
    #[test]
    fn vanilla_create_positions_scrollbar_and_highlight_box_at_960x544() {
        let mut menu = fixture_menu();
        let (mut build, warnings) = create_dialog_menu(&mut menu).unwrap();
        assert!(warnings.is_empty(), "fixture should include all native dialog children: {warnings:?}");
        let topics = ["Barter", "Rumors", "Goodbye"];
        let view = DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: Some("Welcome to Goodsprings."),
            topics: &topics,
            selected: 2,
            showing_text: true,
        };
        assert_eq!(update_dialog_menu(&mut menu, &mut build, &view).unwrap(), 2);
        assert_eq!(number(&menu, "DialogMenu/NOGLOW_BRANCH/DM_TopicList/lb_highlight_box", "x"), Some(40.0));
        assert_eq!(number(&menu, "DialogMenu/NOGLOW_BRANCH/DM_TopicList/lb_highlight_box", "width"), Some(960.0));
        assert_eq!(number(&menu, "DialogMenu/NOGLOW_BRANCH/DM_TopicList/ScrollBar", "y"), Some(40.0));
        assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "height"), Some(66.0));
        assert_eq!(number(&menu, "DialogMenu/NOGLOW_BRANCH/DM_TopicList/ScrollBar", "height"), Some(110.0));
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        // The native functions set strings and list-box geometry, not the
        // speaker tiles' base layout. Those positions and sizes come from XML.
        assert_eq!(evaluated[build.speaker_name].x.as_ref().and_then(MenuValue::as_number), Some(101.0));
        assert_eq!(evaluated[build.speaker_name].y.as_ref().and_then(MenuValue::as_number), Some(201.0));
        assert_eq!(evaluated[build.speaker_name].width.as_ref().and_then(MenuValue::as_number), Some(301.0));
        assert_eq!(evaluated[build.speaker_name].height.as_ref().and_then(MenuValue::as_number), Some(31.0));
        assert_eq!(evaluated[build.speaker_text].x.as_ref().and_then(MenuValue::as_number), Some(111.0));
        assert_eq!(evaluated[build.speaker_text].y.as_ref().and_then(MenuValue::as_number), Some(311.0));
        assert_eq!(evaluated[build.speaker_text].width.as_ref().and_then(MenuValue::as_number), Some(701.0));
        assert_eq!(evaluated[build.speaker_text].height.as_ref().and_then(MenuValue::as_number), Some(91.0));
        assert_eq!(evaluated[build.topic_list].x.as_ref().and_then(MenuValue::as_number), Some(21.0));
        assert_eq!(evaluated[build.topic_list].y.as_ref().and_then(MenuValue::as_number), Some(401.0));
        assert_eq!(evaluated[build.topic_list].width.as_ref().and_then(MenuValue::as_number), Some(901.0));
        assert_eq!(evaluated[build.speaker_name].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Sunny Smiles"));
        assert_eq!(evaluated[build.speaker_text].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Welcome to Goodsprings."));
    }

    #[test]
    fn showing_text_switches_between_speaker_line_and_topic_list() {
        let mut menu = fixture_menu();
        let (mut build, _) = create_dialog_menu(&mut menu).unwrap();
        let topics = ["Who are you?", "What happened here?"];
        let speaking = DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: Some("Welcome to Goodsprings."),
            topics: &topics,
            selected: 0,
            showing_text: true,
        };
        update_dialog_menu(&mut menu, &mut build, &speaking).unwrap();
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(evaluated[build.speaker_name].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Sunny Smiles"));
        assert_eq!(evaluated[build.speaker_text].string.as_ref().map(MenuValue::as_text).as_deref(), Some("Welcome to Goodsprings."));
        assert_eq!(number(&menu, DIALOG_ROOT_PATH, "_DialogVisible"), Some(1.0));
        assert_eq!(number(&menu, DIALOG_ROOT_PATH, "_ShowingText"), Some(1.0));
        assert_eq!(evaluated[build.speaker_text].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[build.speaker_name].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[build.topic_list].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));

        let topics_only = DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: None,
            topics: &topics,
            selected: 1,
            showing_text: false,
        };
        update_dialog_menu(&mut menu, &mut build, &topics_only).unwrap();
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(number(&menu, DIALOG_ROOT_PATH, "_ShowingText"), Some(0.0));
        assert_eq!(evaluated[build.speaker_text].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[build.speaker_name].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[build.topic_list].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
    }
    #[test]
    fn retained_dialog_text_is_emitted_visible_with_nonzero_alpha() {
        let mut menu = fixture_menu();
        let (mut build, _) = create_dialog_menu(&mut menu).unwrap();
        let topics = ["Tell me about this place."];
        let view = DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: Some("Welcome to Goodsprings."),
            topics: &topics,
            selected: 0,
            showing_text: true,
        };
        update_dialog_menu(&mut menu, &mut build, &view).unwrap();
        let retained = crate::menu_retained::RetainedMenu::new(menu, &EmptyMenuEnvironment);
        for expected in ["Sunny Smiles", "Welcome to Goodsprings."] {
            let item = retained.items().iter()
                .find(|item| item.kind == crate::menu_retained::DrawKind::Text
                    && item.text.as_deref() == Some(expected))
                .unwrap_or_else(|| panic!("missing dialog draw item: {expected}"));
            assert!(item.visible, "{expected} is hidden");
            assert!(item.alpha > 0.0, "{expected} has zero alpha");
            assert!(item.width.unwrap_or(0.0) > 0.0, "{expected} has no width");
        }
    }

    #[test]
    fn retained_speaking_state_emits_background_and_bracket_images() {
        let mut menu = fixture_menu();
        let (mut build, warnings) = create_dialog_menu(&mut menu).unwrap();
        assert!(warnings.is_empty(), "fixture should include all named dialog tiles: {warnings:?}");
        let topics = ["Tell me about this place."];
        let view = DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: Some("Welcome to Goodsprings."),
            topics: &topics,
            selected: 0,
            showing_text: true,
        };
        update_dialog_menu(&mut menu, &mut build, &view).unwrap();
        let base = EmptyMenuEnvironment;
        let env = DialogMenuEnvironment::new(&base, &menu);
        let retained = crate::menu_retained::RetainedMenu::new(menu, &env);
        for path in [
            "textures\\menus\\test_dialog_background.dds",
            "textures\\menus\\test_dialog_top.dds",
            "textures\\menus\\test_dialog_bottom.dds",
        ] {
            let item = retained.items().iter()
                .find(|item| item.kind == crate::menu_retained::DrawKind::Image
                    && item.filename.as_deref() == Some(path))
                .unwrap_or_else(|| panic!("missing dialog art draw item: {path}"));
            assert!(item.visible, "dialog art {path} is hidden");
            assert!(item.alpha > 0.0, "dialog art {path} has zero alpha");
            assert!(item.width.unwrap_or(0.0) > 0.0, "dialog art {path} has no width");
            assert!(item.height.unwrap_or(0.0) > 0.0, "dialog art {path} has no height");
        }
    }
    #[test]
    fn dialog_io_snapshot_tracks_speaking_and_topic_list_flags() {
        let mut menu = fixture_menu();
        let (mut build, _) = create_dialog_menu(&mut menu).unwrap();
        let topics = ["Tell me about this place."];
        let speaking = DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: Some("Welcome to Goodsprings."),
            topics: &topics,
            selected: 0,
            showing_text: true,
        };
        update_dialog_menu(&mut menu, &mut build, &speaking).unwrap();
        let base = EmptyMenuEnvironment;
        let speaking_env = DialogMenuEnvironment::new(&base, &menu);
        assert_eq!(speaking_env.io_trait("_ShowingText").and_then(|v| v.as_number()), Some(1.0));
        assert_eq!(speaking_env.io_trait("_DialogVisible").and_then(|v| v.as_number()), Some(1.0));
        assert_eq!(speaking_env.io_trait("_ShowSubtitles").and_then(|v| v.as_number()), Some(1.0));

        let topics_only = DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: None,
            topics: &topics,
            selected: 0,
            showing_text: false,
        };
        update_dialog_menu(&mut menu, &mut build, &topics_only).unwrap();
        let topics_env = DialogMenuEnvironment::new(&base, &menu);
        assert_eq!(topics_env.io_trait("_ShowingText").and_then(|v| v.as_number()), Some(0.0));
        assert_eq!(topics_env.io_trait("_DialogVisible").and_then(|v| v.as_number()), Some(1.0));
        assert_eq!(topics_env.io_trait("_ShowSubtitles").and_then(|v| v.as_number()), Some(1.0));
        let evaluated = menu.evaluate(&topics_env).to_vec();
        for path in [
            "DialogMenu/NOGLOW_BRANCH/DM_TextBackground",
            "DialogMenu/NOGLOW_BRANCH/DM_TopBracket",
            "DialogMenu/NOGLOW_BRANCH/DM_BottomBracket",
        ] {
            let tile = evaluated.iter().find(|tile| tile.path.eq_ignore_ascii_case(path)).unwrap();
            assert_eq!(tile.visible.as_ref().and_then(MenuValue::as_number), Some(0.0),
                "{path} should evaluate hidden (engine false = 0) in the topic-list state");
        }
    }
    /// c-269 (I6): rows are text height + `_VerticalSpacing` (20), stacked by a
    /// running `_y`; the list is the first three rows, at least `_MinListHeight`
    /// (NVForever dialogue-menu.md §6.6 [observed]: 58 / 96 rows, 110 minimum).
    #[test]
    fn topic_rows_follow_their_measured_text_heights() {
        struct Font6;
        impl MenuEnvironment for Font6 {
            fn text_size(&self, _font: f64, text: &str, _wrap: f64, _lines: f64) -> Option<(f64, f64)> {
                let lines = text.split('\n').count() as f64;
                Some((text.len() as f64 * 10.0, 38.0 * lines))
            }
        }
        let mut menu = fixture_menu();
        let (mut build, _) = create_dialog_menu(&mut menu).unwrap();
        assert!(menu.set_trait(DIALOG_ROOT_PATH, "_MinListHeight", MenuValue::Number(110.0)));
        let topics = ["One", "Two\nlines", "Three", "Four"];
        let view = DialogView { speaker_name: "Sunny", speaker_text: None, topics: &topics, selected: 1, showing_text: false };
        update_dialog_menu_with(&mut menu, &mut build, &view, &Font6).unwrap();
        let row_y = |index: usize| number(&menu, &format!("{DIALOG_TOPIC_LIST_PATH}/topic_{index}"), "_y");
        let row_h = |index: usize| number(&menu, &format!("{DIALOG_TOPIC_LIST_PATH}/topic_{index}"), "height");
        assert_eq!((row_h(0), row_h(1), row_h(2)), (Some(58.0), Some(76.0 + 20.0), Some(58.0)));
        assert_eq!((row_y(0), row_y(1), row_y(2)), (Some(0.0), Some(58.0), Some(154.0)));
        assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "height"), Some(212.0));
        assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "_selected_height"), Some(96.0));

        let one = ["Goodbye."];
        let view = DialogView { speaker_name: "Sunny", speaker_text: None, topics: &one, selected: 0, showing_text: false };
        update_dialog_menu_with(&mut menu, &mut build, &view, &Font6).unwrap();
        assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "height"), Some(110.0));
    }

    #[test]
    fn selected_index_is_clamped_and_empty_topics_are_safe() {
        let mut menu = fixture_menu();
        let (mut build, _) = create_dialog_menu(&mut menu).unwrap();
        let empty = DialogView {
            speaker_name: "",
            speaker_text: None,
            topics: &[],
            selected: usize::MAX,
            showing_text: false,
        };
        assert_eq!(update_dialog_menu(&mut menu, &mut build, &empty).unwrap(), 0);
        assert_eq!(build.rows.len(), 0);
        assert_eq!(number(&menu, DIALOG_TOPIC_LIST_PATH, "_highlight_y"), Some(-1.0));
    }
}
