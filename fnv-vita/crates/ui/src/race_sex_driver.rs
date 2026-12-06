//! Renderer-free part 1 of the Fallout: New Vegas RaceSexMenu driver.
//!
//! This mirrors the first three native option lists in
//! `menus\\chargen\\race_sex_menu.xml`:
//! * list 0: sex options (native option IDs 0x15 / 0x16),
//! * list 1: race options (native option ID 0x17),
//! * list 2: preset-head slider (native option ID 0x18, range 1..=20).
//!
//! The native `RaceSexMenu::CreateContents` trace in nv-rs confirms the
//! template names, list ordering, option IDs, preset-head range, and
//! `_selected` semantics. The native preset-head array is built from the
//! player's race and sex, and controls slider 0x18's range. The caller's
//! `presets` names are display labels only; they do not provide the native
//! preset-head data/identity needed to apply a head.
//!
//! Its `SETTING_*` values are opaque executable addresses rather than
//! GameSetting EDIDs. The EDID names below (`sRSMSex`, `sRSMRace`,
//! `sRSMPreset`, `sMale`, `sFemale`, `sBack`, `sNext`, `sDone`) are semantic
//! matches against GECK's published New Vegas GameSettings list; the
//! address-to-EDID mapping is not independently verified here.
//!
//! Face sliders and the rendered 3D head belong to part 2. The caller supplies
//! race and preset names; this module does not invent forms or game data.

use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

const MENU_ROOT: &str = "RaceSexMenu";
// c-355: rows live under RSM_Background, the tile that carries _top_bound/_bot_bound (the XML rows read parent() bounds).
const LIST_PARENT: &str = "RaceSexMenu/NOGLOW_BRANCH/RSM_Background";
const PANEL: &str = "RaceSexMenu/NOGLOW_BRANCH/RSM_Background";
const LIST_TEMPLATE: &str = "RSM_list_item_template";
const PRESET_TEMPLATE: &str = "RSM_slider_option_template";

// Native RaceSexMenu::MenuOption IDs live in the option wrapper, not the
// XML tile attributes. Export them for the input/renderer bridge.
pub const OPTION_ID_SEX_MALE: u32 = 0x15;
pub const OPTION_ID_SEX_FEMALE: u32 = 0x16;
pub const OPTION_ID_RACE: u32 = 0x17;
pub const OPTION_ID_PRESET: u32 = 0x18;

// Native SetActiveList writes the active list number to menu trait 0x1004.
// In the menu evaluator, 0x1004+n is user<n>.
const LIST_SEX: usize = 0;
const LIST_RACE: usize = 1;
const LIST_PRESET: usize = 2;

// The engine's unselected marker is exactly 1.0 and its HIGHLIGHT_VALUE
// global is documented by the nv-rs translation as 2.0.
const SELECTED_VALUE: f64 = 2.0;
const UNSELECTED_VALUE: f64 = 1.0;

/// The current choices and the concrete XML tiles that display them.
///
/// `female` is false for native sex id 0x15 and true for id 0x16. `preset` is
/// zero-based for the caller; the native slider's `user1` value is one-based.
#[derive(Debug, Clone)]
pub struct RaceSexBindings {
    root: usize,
    back_button: Option<usize>,
    done_button: Option<usize>,
    sex_rows: [usize; 2],
    race_rows: Vec<usize>,
    preset_slider: usize,
    preset_value: Option<usize>,
    race_names: Vec<String>,
    preset_names: Vec<String>,
    back_text: String,
    next_text: String,
    done_text: String,
    race: usize,
    female: bool,
    preset: usize,
    active_list: usize,
    last_list: usize,
    done_enabled: bool,
}

fn gmst(environment: &dyn MenuEnvironment, name: &str) -> String {
    environment
        .resolve_game_string(&format!("-{name}"))
        .unwrap_or_default()
}

fn write_number(menu: &mut MenuInstance, tile: usize, name: &str, value: f64) {
    let _ = menu.set_trait_index(tile, name, MenuValue::Number(value));
}

fn write_text(menu: &mut MenuInstance, tile: usize, name: &str, value: &str) {
    let _ = menu.set_trait_text_index(tile, name, value);
}

fn tile_by_id(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    id: i32,
) -> Option<usize> {
    menu.evaluate(environment).iter().position(|tile| {
        tile.traits.get("id").and_then(MenuValue::as_number) == Some(f64::from(id))
    })
}

fn add_list_header(
    menu: &mut MenuInstance,
    list_number: usize,
    name: &str,
    caption: &str,
) -> Result<usize, String> {
    let tile = menu.add_template_instance(LIST_PARENT, LIST_TEMPLATE, Some(name))?;
    write_number(menu, tile, "user0", list_number as f64);
    write_text(menu, tile, "string", caption);
    write_number(menu, tile, "_is_header", 1.0);
    write_number(menu, tile, "_selected", UNSELECTED_VALUE);
    Ok(tile)
}

fn add_list_option(
    menu: &mut MenuInstance,
    list_number: usize,
    position: usize,
    name: &str,
    label: &str,
    selected: bool,
) -> Result<usize, String> {
    let tile = menu.add_template_instance(LIST_PARENT, LIST_TEMPLATE, Some(name))?;
    write_number(menu, tile, "user0", list_number as f64);
    let _ = position;
    write_number(menu, tile, "_is_header", 0.0);
    write_number(menu, tile, "_selected", if selected { SELECTED_VALUE } else { UNSELECTED_VALUE });
    write_text(menu, tile, "string", label);
    Ok(tile)
}

fn stack_rows(menu: &mut MenuInstance, environment: &dyn MenuEnvironment, lists: &[Vec<usize>]) {
    let tiles = menu.evaluate(environment).to_vec();
    let number = |i: usize, k: &str| tiles.get(i).and_then(|t| t.traits.get(k)).and_then(MenuValue::as_number);
    for rows in lists {
        let Some(&first) = rows.first() else { continue; };
        let top = tiles.get(first).and_then(|t| t.parent_index).and_then(|p| number(p, "_top_bound")).unwrap_or(0.0);
        let mut y = top;
        for &row in rows {
            write_number(menu, row, "y", y);
            y += number(row, "height").unwrap_or(0.0);
        }
    }
}

/// c-355 CHOICE (undecodable: the original draws this menu into FORenderedMenuRaceSex's render texture beside the
/// 3D face, not at its raw XML x/y): place the panel at the right edge, vertically centred, fully on screen.
pub fn fit_panel(menu: &mut MenuInstance, environment: &dyn MenuEnvironment, virtual_w: f64, virtual_h: f64) {
    let Some(panel) = menu.tile_index(PANEL) else { return; };
    let tiles = menu.evaluate(environment).to_vec();
    let w = tiles.get(panel).and_then(|t| t.traits.get("width")).and_then(MenuValue::as_number).unwrap_or(340.0);
    let h = tiles.get(panel).and_then(|t| t.traits.get("height")).and_then(MenuValue::as_number).unwrap_or(500.0);
    write_number(menu, panel, "x", (virtual_w - w - 40.0).max(0.0));
    write_number(menu, panel, "y", ((virtual_h - h) / 2.0).max(0.0));
}

fn direct_child_named(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    parent: usize,
    name: &str,
) -> Option<usize> {
    menu.evaluate(environment)
        .iter()
        .position(|tile| tile.parent_index == Some(parent)
            && tile.name.as_deref().is_some_and(|tile_name| tile_name.eq_ignore_ascii_case(name)))
}

fn refresh_navigation(menu: &mut MenuInstance, bindings: &mut RaceSexBindings) {
    let choices_ready = !bindings.race_names.is_empty() && !bindings.preset_names.is_empty();
    let is_last = bindings.active_list == bindings.last_list;
    bindings.done_enabled = choices_ready && is_last;
    if let Some(button) = bindings.back_button {
        let visible = bindings.active_list > LIST_SEX;
        write_number(menu, button, "visible", if visible { 1.0 } else { 0.0 });
        write_text(menu, button, "string", &bindings.back_text);
    }
    if let Some(button) = bindings.done_button {
        write_number(menu, button, "visible", if choices_ready { 1.0 } else { 0.0 });
        write_text(menu, button, "string", if is_last { &bindings.done_text } else { &bindings.next_text });
    }
}

fn refresh_sex_selection(menu: &mut MenuInstance, bindings: &RaceSexBindings) {
    for (index, row) in bindings.sex_rows.iter().copied().enumerate() {
        write_number(menu, row, "_selected", if (index == 1) == bindings.female { SELECTED_VALUE } else { UNSELECTED_VALUE });
    }
}

fn refresh_race_selection(menu: &mut MenuInstance, bindings: &RaceSexBindings) {
    for (index, row) in bindings.race_rows.iter().copied().enumerate() {
        write_number(menu, row, "_selected", if index == bindings.race { SELECTED_VALUE } else { UNSELECTED_VALUE });
    }
}

fn refresh_preset_selection(menu: &mut MenuInstance, bindings: &RaceSexBindings) {
    if !bindings.preset_names.is_empty() {
        write_number(menu, bindings.preset_slider, "user1", (bindings.preset + 1) as f64);
        write_number(menu, bindings.preset_slider, "user2", 1.0);
        write_number(menu, bindings.preset_slider, "user3", bindings.preset_names.len() as f64);
        if let Some(value) = bindings.preset_value {
            write_text(menu, value, "string", &bindings.preset_names[bindings.preset]);
        }
    }
}

/// Build the first three native RaceSexMenu option lists in an already-loaded
/// `MenuInstance`. The XML owns layout; this function supplies live labels,
/// options, initial selection and the Done-button state.
pub fn create_race_sex_menu(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    races: &[String],
    presets: &[String],
) -> Result<RaceSexBindings, String> {
    if presets.len() > 20 {
        return Err(format!("RaceSexMenu supports at most 20 preset-head choices, got {}", presets.len()));
    }
    let root = menu.tile_index(MENU_ROOT).ok_or("RaceSexMenu root not found")?;
    if menu.tile_index(LIST_PARENT).is_none() {
        return Err("RaceSexMenu/NOGLOW_BRANCH container not found".to_owned());
    }
    // XML `<id>` is a tile trait, distinct from the native MenuOption IDs
    // (0x15..0x18) stored in the option wrapper.
    let back_button = tile_by_id(menu, environment, 4);
    let done_button = tile_by_id(menu, environment, 5);

    // Native SetActiveList stores list 0 in the menu's 0x1004 (user0) trait.
    write_number(menu, root, "user0", LIST_SEX as f64);

    // The retail constructor formats its first four list captions with
    // "1. %s" through "4. %s" in normal character-creation mode.
    let sex_caption = format!("1. {}", gmst(environment, "sRSMSex"));
    let race_caption = format!("2. {}", gmst(environment, "sRSMRace"));
    let preset_caption = format!("3. {}", gmst(environment, "sRSMPreset"));
    let preset_label_text = gmst(environment, "sRSMPreset");
    let _sex_header = add_list_header(menu, LIST_SEX, "rsm_sex_header", &sex_caption)?;
    let _race_header = add_list_header(menu, LIST_RACE, "rsm_race_header", &race_caption)?;
    let _preset_header = add_list_header(menu, LIST_PRESET, "rsm_preset_header", &preset_caption)?;

    let male = add_list_option(
        menu, LIST_SEX, 0, "rsm_sex_male", &gmst(environment, "sMale"), true,
    )?;
    let female = add_list_option(
        menu, LIST_SEX, 1, "rsm_sex_female", &gmst(environment, "sFemale"), false,
    )?;

    let mut race_rows = Vec::with_capacity(races.len());
    for (index, race_name) in races.iter().enumerate() {
        race_rows.push(add_list_option(
            menu,
            LIST_RACE,
            index,
            &format!("rsm_race_{index}"),
            race_name,
            index == 0,
        )?);
    }

    // The native preset-head choice is one slider (option id 0x18), not one
    // menu option per face. Its range follows the caller's preset-head count;
    // names are shown here, while applying the selected preset is part 2.
    let preset_slider = menu.add_template_instance(LIST_PARENT, PRESET_TEMPLATE, Some("rsm_preset_slider"))?;
    write_number(menu, preset_slider, "user0", LIST_PRESET as f64);
    write_number(menu, preset_slider, "user1", 1.0);
    write_number(menu, preset_slider, "user2", 1.0);
    write_number(menu, preset_slider, "user3", presets.len().max(1) as f64);
    write_number(menu, preset_slider, "_enabled", if presets.is_empty() { 0.0 } else { 1.0 });
    let _ = menu.evaluate(environment);
    let preset_label = direct_child_named(menu, environment, preset_slider, "RSM_slider_label");
    let preset_value = direct_child_named(menu, environment, preset_slider, "RSM_slider_value");
    if let Some(label) = preset_label {
        write_text(menu, label, "string", &preset_label_text);
    }

    let mut bindings = RaceSexBindings {
        root,
        back_button,
        done_button,
        sex_rows: [male, female],
        race_rows,
        preset_slider,
        preset_value,
        race_names: races.to_vec(),
        preset_names: presets.to_vec(),
        back_text: gmst(environment, "sBack"),
        next_text: gmst(environment, "sNext"),
        done_text: gmst(environment, "sDone"),
        race: 0,
        female: false,
        preset: 0,
        active_list: LIST_SEX,
        last_list: 3, // RaceSexMenu's normal mode; mode-specific overrides use set_last_list.
        done_enabled: false,
    };
    refresh_sex_selection(menu, &bindings);
    refresh_race_selection(menu, &bindings);
    refresh_preset_selection(menu, &bindings);
    // c-355: exe MenuOptionList::AddMenuOption (racesexmenu.cpp ~6010): y = previous row y + height,
    // the first row at the parent's _top_bound; per list in creation order (header first).
    let mut lists: Vec<Vec<usize>> = vec![Vec::new(); 3];
    lists[LIST_SEX].extend([_sex_header, male, female]);
    lists[LIST_RACE].push(_race_header);
    lists[LIST_RACE].extend(bindings.race_rows.iter().copied());
    lists[LIST_PRESET].extend([_preset_header, preset_slider]);
    stack_rows(menu, environment, &lists);
    refresh_navigation(menu, &mut bindings);
    let _ = menu.evaluate(environment);
    Ok(bindings)
}

/// Select a caller-supplied race entry. Returns false for an out-of-range index.
pub fn select_race(menu: &mut MenuInstance, bindings: &mut RaceSexBindings, index: usize) -> bool {
    if index >= bindings.race_rows.len() {
        return false;
    }
    bindings.race = index;
    refresh_race_selection(menu, bindings);
    refresh_navigation(menu, bindings);
    true
}

/// Toggle between native sex option IDs 0x15 (male) and 0x16 (female).
pub fn toggle_sex(menu: &mut MenuInstance, bindings: &mut RaceSexBindings) -> bool {
    bindings.female = !bindings.female;
    refresh_sex_selection(menu, bindings);
    true
}

/// Select a zero-based caller-supplied preset face. Returns false when empty
/// or when the index is outside the supplied list.
pub fn select_preset(menu: &mut MenuInstance, bindings: &mut RaceSexBindings, index: usize) -> bool {
    if index >= bindings.preset_names.len() {
        return false;
    }
    bindings.preset = index;
    refresh_preset_selection(menu, bindings);
    refresh_navigation(menu, bindings);
    true
}

/// Set the active option-list number, mirroring native SetActiveList's
/// write to the menu tile's `user0` trait. Part 1 models list numbers 0..=3.
pub fn set_active_list(menu: &mut MenuInstance, bindings: &mut RaceSexBindings, list: usize) -> bool {
    if list > 3 || list > bindings.last_list {
        return false;
    }
    bindings.active_list = list;
    write_number(menu, bindings.root, "user0", list as f64);
    refresh_navigation(menu, bindings);
    true
}

/// Override the last list for RaceSexMenu modes that end before the normal
/// list 3 (the native plastic-surgeon mode ends at list 2).
pub fn set_last_list(menu: &mut MenuInstance, bindings: &mut RaceSexBindings, list: usize) -> bool {
    if list > 3 {
        return false;
    }
    bindings.last_list = list;
    if bindings.active_list > list {
        bindings.active_list = list;
        write_number(menu, bindings.root, "user0", list as f64);
    }
    refresh_navigation(menu, bindings);
    true
}

/// Return `(race_index, female, preset_index)`, all choices zero-based except
/// the sex flag.
pub fn selection(bindings: &RaceSexBindings) -> (usize, bool, usize) {
    (bindings.race, bindings.female, bindings.preset)
}

/// Whether the choices are valid and the active list is the configured last list.
pub fn done_enabled(bindings: &RaceSexBindings) -> bool {
    bindings.done_enabled
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::EmptyMenuEnvironment;

    const FIXTURE: &str = r#"
    <menu name="RaceSexMenu">
      <id>0</id><user0>0</user0><user1>0</user1><user2>0</user2>
      <rect name="NOGLOW_BRANCH" id="0">
        <id>0</id><width>900</width><height>500</height>
        <image name="RSM_Background"><id>0</id><filename>Interface\CharGen\background.dds</filename><zoom>100</zoom><depth>0</depth><x>0</x><y>0</y><width>900</width><height>500</height><_top_bound>0</_top_bound><_bot_bound>500</_bot_bound></image>
        <hotrect name="RSM_scroll_up_target" id="2"><id>2</id><target>0</target><visible>1</visible><alpha>255</alpha><x>0</x><y>0</y><width>20</width><height>20</height></hotrect>
        <hotrect name="RSM_scroll_down_target" id="3"><id>3</id><target>0</target><visible>1</visible><alpha>255</alpha><x>0</x><y>480</y><width>20</width><height>20</height></hotrect>
        <hotrect name="RSM_back_button" id="4"><id>4</id><font>1</font><alpha>255</alpha><clicksound>0</clicksound><_x>0</_x><_y>0</_y><_box_visible>1</_box_visible><_inheritbrightness>1</_inheritbrightness><_horbuf>0</_horbuf><_verbuf>0</_verbuf><_text_y_adjust>0</_text_y_adjust><_indent>0</_indent><visible>1</visible></hotrect>
        <hotrect name="RSM_next_button" id="5"><id>5</id><justify>2</justify><font>1</font><alpha>255</alpha><clicksound>0</clicksound><_x>0</_x><_y>0</_y><_box_visible>1</_box_visible><_inheritbrightness>1</_inheritbrightness><_horbuf>0</_horbuf><_verbuf>0</_verbuf><_text_y_adjust>0</_text_y_adjust><visible>1</visible></hotrect>
        <hotrect name="RSM_Face_Grab" id="1"><id>1</id><target>0</target><x>0</x><y>0</y><width>10</width><height>10</height><depth>0</depth></hotrect>
      </rect>
      <template name="RSM_list_item_template" id="generic">
        <hotrect name="RSM_list_item" id="generic">
          <id>0</id><filename></filename><alpha>255</alpha><target>0</target><x>0</x><y>0</y><width>300</width><height>20</height><visible>1</visible><clicksound>0</clicksound>
          <user0>0</user0><_is_header>0</_is_header><_selected>1</_selected><_position>0</_position>
          <image name="RSM_selection_indicator"><filename></filename><width>16</width><height>16</height><x>0</x><y>0</y><visible>1</visible></image>
          <text name="RSM_list_item_text"><depth>0</depth><font>1</font><string><copy src="parent()" trait="string"/></string><x>0</x><y>0</y></text>
        </hotrect>
      </template>
      <template name="RSM_slider_option_template" id="generic">
        <hotrect name="RSM_slider_option" id="generic">
          <id>0</id><filename></filename><alpha>255</alpha><target>0</target><x>0</x><width>300</width><height>20</height><visible>1</visible><clicksound>0</clicksound>
          <user0>0</user0><user1>0</user1><user2>1</user2><user3>20</user3><user4>0</user4><user5>0</user5><user6>0</user6>
          <_vertical_expanse>0</_vertical_expanse><_enabled>1</_enabled><_position>0</_position>
          <text name="RSM_slider_label"><depth>0</depth><font>1</font><string></string><alpha>255</alpha><x>0</x><y>0</y></text>
          <text name="RSM_slider_value"><depth>0</depth><font>1</font><string></string><alpha>255</alpha><justify>2</justify><x>0</x><y>0</y></text>
          <hotrect name="RSM_slider_arrow_left" id="100"><id>100</id><target>0</target><depth>0</depth><x>0</x><y>0</y><clicksound>0</clicksound><width>10</width><height>10</height><_alpha>255</_alpha><text name="RSM_SAL_text"><string>&lt;</string><justify>2</justify><x>0</x><alpha>255</alpha></text></hotrect>
          <image name="RSM_slider_bar" id="101"><id>101</id><alpha>255</alpha><depth>0</depth><x>0</x><y>0</y><_length>100</_length></image>
          <hotrect name="RSM_slider_bar_left" id="102"><id>102</id><alpha>255</alpha><target>0</target><depth>0</depth><x>0</x><y>0</y><width>10</width><height>10</height><clicksound>0</clicksound></hotrect>
          <hotrect name="RSM_slider_bar_right" id="103"><id>103</id><alpha>255</alpha><target>0</target><depth>0</depth><x>0</x><y>0</y><width>10</width><height>10</height><clicksound>0</clicksound></hotrect>
          <hotrect name="RSM_slider_arrow_right" id="104"><id>104</id><target>0</target><depth>0</depth><x>0</x><y>0</y><clicksound>0</clicksound><width>10</width><height>10</height><_alpha>255</_alpha><text name="RSM_SAR_text" id="105"><string>&gt;</string><alpha>255</alpha></text></hotrect>
          <hotrect name="RSM_slider_marker" id="105"><id>105</id><target>0</target><depth>0</depth><x>0</x><y>0</y><width>10</width><height>10</height><clicksound>0</clicksound><_alpha>255</_alpha><text name="RSM_SM_text"><string>|</string><alpha>255</alpha><x>0</x><y>0</y></text></hotrect>
        </hotrect>
      </template>
    </menu>
    "#;

    fn fixture() -> MenuInstance {
        MenuInstance::load(
            "menus\\chargen\\race_sex_menu.xml",
            960.0,
            544.0,
            |path| {
                if path.ends_with("race_sex_menu.xml") {
                    Some((FIXTURE.as_bytes().to_vec(), "hand-built fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap()
    }

    #[derive(Default)]
    struct Labels;
    impl MenuEnvironment for Labels {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            Some(match entity {
                "-sRSMSex" => "Sex",
                "-sRSMRace" => "Race",
                "-sRSMPreset" => "Preset:",
                "-sMale" => "Male",
                "-sFemale" => "Female",
                "-sBack" => "Back",
                "-sNext" => "Next",
                "-sDone" => "Done",
                _ => return None,
            }.to_owned())
        }
    }

    #[test]
    fn creates_native_sex_race_and_preset_controls_from_hand_built_xml() {
        let env = Labels;
        let mut menu = fixture();
        let races = vec!["Human".to_owned(), "Ghoul".to_owned()];
        let presets = vec!["Preset A".to_owned(), "Preset B".to_owned(), "Preset C".to_owned()];
        let bindings = create_race_sex_menu(&mut menu, &env, &races, &presets).unwrap();
        assert_eq!(selection(&bindings), (0, false, 0));
        assert!(!done_enabled(&bindings));
        let sex_header = menu.tile_index("RaceSexMenu/NOGLOW_BRANCH/RSM_Background/rsm_sex_header").unwrap();
        let tiles = menu.evaluate(&env);
        assert_eq!(tiles[bindings.sex_rows[0]].traits.get("string").unwrap().as_text(), "Male");
        assert_eq!(tiles[bindings.race_rows[1]].traits.get("string").unwrap().as_text(), "Ghoul");
        assert_eq!(tiles[sex_header].traits.get("string").unwrap().as_text(), "1. Sex");
        assert_eq!(tiles[bindings.preset_slider].traits.get("user1").and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(tiles[bindings.preset_value.unwrap()].traits.get("string").unwrap().as_text(), "Preset A");
        assert_eq!(tiles[bindings.done_button.unwrap()].traits.get("string").unwrap().as_text(), "Next");
    }

    #[test]
    fn selection_actions_update_traits_and_keep_indices_zero_based() {
        let env = Labels;
        let mut menu = fixture();
        let races = vec!["Human".to_owned(), "Ghoul".to_owned()];
        let presets = vec!["A".to_owned(), "B".to_owned()];
        let mut bindings = create_race_sex_menu(&mut menu, &env, &races, &presets).unwrap();
        assert!(select_race(&mut menu, &mut bindings, 1));
        assert!(toggle_sex(&mut menu, &mut bindings));
        assert!(select_preset(&mut menu, &mut bindings, 1));
        assert!(set_active_list(&mut menu, &mut bindings, 3));
        assert!(done_enabled(&bindings));
        assert_eq!(selection(&bindings), (1, true, 1));
        assert!(!select_race(&mut menu, &mut bindings, 2));
        assert!(!select_preset(&mut menu, &mut bindings, 2));
        let tiles = menu.evaluate(&env);
        assert_eq!(tiles[bindings.race_rows[1]].traits.get("_selected").and_then(MenuValue::as_number), Some(SELECTED_VALUE));
        assert_eq!(tiles[bindings.sex_rows[1]].traits.get("_selected").and_then(MenuValue::as_number), Some(SELECTED_VALUE));
        assert_eq!(tiles[bindings.preset_slider].traits.get("user1").and_then(MenuValue::as_number), Some(2.0));
        assert_eq!(tiles[bindings.preset_value.unwrap()].traits.get("string").unwrap().as_text(), "B");
    }

    #[test]
    fn last_list_can_match_the_native_surgery_mode() {
        let env = Labels;
        let mut menu = fixture();
        let races = vec!["Human".to_owned()];
        let presets = vec!["Default".to_owned()];
        let mut bindings = create_race_sex_menu(&mut menu, &env, &races, &presets).unwrap();
        assert!(set_last_list(&mut menu, &mut bindings, 2));
        assert!(set_active_list(&mut menu, &mut bindings, 2));
        assert!(done_enabled(&bindings));
        let tiles = menu.evaluate(&env);
        assert_eq!(tiles[bindings.done_button.unwrap()].traits.get("string").unwrap().as_text(), "Done");
    }

    #[test]
    fn empty_race_or_preset_tables_disable_done_without_fabricating_choices() {
        let env = Labels;
        let mut menu = fixture();
        let bindings = create_race_sex_menu(&mut menu, &env, &[], &[]).unwrap();
        assert!(!done_enabled(&bindings));
        assert_eq!(selection(&bindings), (0, false, 0));
        let tiles = menu.evaluate(&env);
        assert_eq!(tiles[bindings.done_button.unwrap()].traits.get("visible").and_then(MenuValue::as_number), Some(0.0));
        assert!(bindings.race_rows.is_empty());
        assert_eq!(tiles[bindings.preset_slider].traits.get("_enabled").and_then(MenuValue::as_number), Some(0.0));
    }
}
