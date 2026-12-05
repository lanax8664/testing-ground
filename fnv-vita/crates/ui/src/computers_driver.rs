//! Renderer-free `ComputersMenu` driver for `menus\\computers_menu.xml`.
//!
//! The menu XML remains authoritative for geometry, fonts, art, and wrapping.
//! This module supplies the text and list state written by the native
//! `ComputersMenu` implementation.
//!
//! The nv-rs translation identifies the native menu's `Setting` objects by
//! executable address, but explicitly says their GameSetting names are not
//! confirmed. The EDIDs used here are semantic matches to the GECK list:
//! `sComputersWelcome`, `sComputersLogon`, `sComputersHeader1`, and
//! `sComputersHeader2`. Treat the address-to-EDID mapping as unverified until
//! checked against FalloutNV.exe or a live terminal.
//!
//! Native `rate_of` is `1000 / setting` milliseconds per character. The menu
//! text rate and note rate have GECK defaults of 150 characters/second. The
//! native intro also alternates a slower rate; 20 characters/second matches
//! GECK's `iHackingInputRate`, but the Setting-pointer-to-GMST mapping is not
//! confirmed by nv-rs. `MenuEnvironment` exposes string GameSettings only, not
//! numeric ones; INI or mod overrides to these rates cannot be read here.
//!
//! The terminal-specific server line comes from a 10-entry executable table
//! selected by a byte on the live terminal object. This API has no terminal
//! type/index input, so `computers_server` is deliberately left at its XML
//! value rather than inventing a server label. Likewise, the native password
//! prompt and star count depend on terminal/hacking state not supplied here.

use std::collections::VecDeque;

use crate::inventory_driver::{
    create_list_rows, update_list_rows, ListRowData, ListRows,
};
use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

const MENU_ROOT: &str = "ComputersMenu";
const LIST_PATH: &str = "ComputersMenu/computers_depth_rect/computers_file_directory";
const ROW_TEMPLATE: &str = "computers_file_template";
const PROMPT: &str = "> ";
// Native `rate_of` computes `1000 / setting` integer milliseconds per
// character. GECK lists both computer display settings at 150 by default;
// integer division therefore gives 6 ms/character (about 166.67 characters
// per second), rather than a continuous 150 characters/second. The native
// Setting-pointer-to-GMST mapping is not confirmed in nv-rs. The numeric
// settings are not exposed by MenuEnvironment, so INI/mod overrides cannot
// be reflected by this renderer-free driver.
const DEFAULT_COMPUTER_CHARACTER_DELAY_MS: u32 = 1000 / 150;
const MENU_CHARACTERS_PER_SECOND: f64 =
    1000.0 / (DEFAULT_COMPUTER_CHARACTER_DELAY_MS as f64);
const NOTE_CHARACTERS_PER_SECOND: f64 =
    1000.0 / (DEFAULT_COMPUTER_CHARACTER_DELAY_MS as f64);
const INTRO_SLOW_CHARACTERS_PER_SECOND: f64 = 20.0;
const INTRO_NEXT_LINE_DELAY_SECONDS: f32 = 0.5;
const INTRO_FINISH_DELAY_SECONDS: f32 = 2.5;

#[derive(Debug, Clone)]
struct TypingLine {
    tile: usize,
    text: String,
    characters_per_second: f64,
    pause_after: f32,
}

#[derive(Debug, Default, Clone)]
struct TypingState {
    pending: VecDeque<TypingLine>,
    active: Option<TypingLine>,
    shown_characters: usize,
    character_credit: f64,
    wait_seconds: f32,
}

/// Runtime bindings retained between menu creation, selection, and text ticks.
#[derive(Debug, Clone)]
pub struct ComputersBindings {
    rows: ListRows,
    items: Vec<String>,
    selected_row: Option<usize>,
    row_height: f64,
    result_prompt: Option<usize>,
    result_text: Option<usize>,
    display_zone: Option<usize>,
    display_zone_text: Option<usize>,
    cursor: Option<usize>,
    welcome: Option<usize>,
    typing: TypingState,
}

fn gmst(environment: &dyn MenuEnvironment, name: &str) -> Option<String> {
    environment.resolve_game_string(&format!("-{name}"))
}

fn tile(menu: &MenuInstance, name: &str) -> Option<usize> {
    menu.tile_index(&format!("{MENU_ROOT}/computers_depth_rect/{name}"))
}

fn set_text(menu: &mut MenuInstance, index: Option<usize>, text: &str) {
    if let Some(index) = index {
        let _ = menu.set_trait_text_index(index, "string", text);
    }
}

fn set_number(menu: &mut MenuInstance, index: Option<usize>, trait_name: &str, value: f64) {
    if let Some(index) = index {
        let _ = menu.set_trait_index(index, trait_name, MenuValue::Number(value));
    }
}

fn enqueue_text(
    menu: &mut MenuInstance,
    typing: &mut TypingState,
    tile: Option<usize>,
    text: String,
    characters_per_second: f64,
    pause_after: f32,
) {
    if let Some(tile) = tile {
        let _ = menu.set_trait_text_index(tile, "string", "");
        typing.pending.push_back(TypingLine { tile, text, characters_per_second, pause_after });
    }
}

fn row_entry_index(menu: &MenuInstance, root: usize, row_height: f64) -> Option<usize> {
    let y = menu.trait_value_index(root, "_y")?.as_number()?;
    if !y.is_finite() || !row_height.is_finite() || row_height <= 0.0 {
        return None;
    }
    Some((y / row_height).round().max(0.0) as usize)
}

fn row_is_visible(menu: &MenuInstance, root: usize) -> bool {
    menu.trait_value_index(root, "visible")
        .and_then(|value| value.as_number())
        .map_or(false, |value| value != 0.0)
}

fn refresh_row_highlights(menu: &mut MenuInstance, bindings: &ComputersBindings) {
    for root in bindings.rows.row_roots.iter().copied() {
        let entry = row_entry_index(menu, root, bindings.row_height);
        let highlighted = bindings.selected_row == entry && row_is_visible(menu, root);
        let _ = menu.set_trait_index(
            root,
            "_highlighted",
            MenuValue::Number(if highlighted { 1.0 } else { 0.0 }),
        );
    }
}

fn refresh_row_prompt_text(menu: &mut MenuInstance, bindings: &ComputersBindings) {
    for root in bindings.rows.row_roots.iter().copied() {
        if !row_is_visible(menu, root) {
            continue;
        }
        let Some(index) = row_entry_index(menu, root, bindings.row_height) else { continue };
        let Some(name) = bindings.items.get(index) else { continue };
        let value = format!("{PROMPT}{name}");
        let _ = menu.set_trait_text_index(root, "string", &value);
    }
}

/// Build the text header and item list for an already-loaded ComputersMenu.
/// The caller supplies the terminal description and the currently visible
/// item captions; native conditions, scripts, notes, and terminal objects are
/// outside this renderer-free input contract.
pub fn create_computers_menu(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    header: &str,
    items: &[&str],
) -> Result<ComputersBindings, String> {
    menu.tile_index(MENU_ROOT).ok_or("ComputersMenu root not found")?;
    if menu.tile_index(LIST_PATH).is_none() {
        return Err(format!("ComputersMenu item list not found: {LIST_PATH}"));
    }

    let intro_welcome = tile(menu, "computers_intro_welcome");
    let intro_logon = tile(menu, "computers_intro_logon");
    let header1 = tile(menu, "computers_header1");
    let header2 = tile(menu, "computers_header2");
    let welcome = tile(menu, "computers_welcome");
    let result_prompt = tile(menu, "computers_result_prompt");
    let result_text = tile(menu, "computers_result_text");
    let display_zone = tile(menu, "computers_display_zone");
    let display_zone_text = menu.tile_index(
        "ComputersMenu/computers_depth_rect/computers_display_zone/computers_display_zone_text",
    );
    let cursor = tile(menu, "computers_cursor");

    // DisplayIntro: the two public-string matches correspond to the first
    // welcome line and the `> LOGON ...` line. The later password prompt and
    // stars depend on live terminal state and are not synthesized here.
    let mut typing = TypingState::default();
    if let Some(text) = gmst(environment, "sComputersWelcome") {
        enqueue_text(
            menu,
            &mut typing,
            intro_welcome,
            text,
            MENU_CHARACTERS_PER_SECOND,
            INTRO_NEXT_LINE_DELAY_SECONDS,
        );
    }
    if let Some(text) = gmst(environment, "sComputersLogon") {
        enqueue_text(
            menu,
            &mut typing,
            intro_logon,
            format!("{PROMPT}{text}"),
            INTRO_SLOW_CHARACTERS_PER_SECOND,
            INTRO_FINISH_DELAY_SECONDS,
        );
    }

    // FinishIntro's two centred welcome/header strings.
    if let Some(text) = gmst(environment, "sComputersHeader1") {
        enqueue_text(menu, &mut typing, header1, text, MENU_CHARACTERS_PER_SECOND, 0.0);
    }
    if let Some(text) = gmst(environment, "sComputersHeader2") {
        enqueue_text(menu, &mut typing, header2, text, MENU_CHARACTERS_PER_SECOND, 0.0);
    }
    if !header.is_empty() {
        enqueue_text(menu, &mut typing, welcome, header.to_owned(), MENU_CHARACTERS_PER_SECOND, 0.0);
    }

    set_text(menu, result_prompt, PROMPT);
    set_number(menu, result_prompt, "visible", 0.0);
    set_number(menu, result_text, "visible", 0.0);
    set_number(menu, display_zone, "visible", 0.0);
    set_number(menu, display_zone_text, "visible", 0.0);
    set_number(menu, cursor, "visible", 0.0);

    let visible_rows = menu
        .trait_value(LIST_PATH, "_number_of_visible_items")
        .and_then(|value| value.as_number())
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| value.ceil() as usize)
        .unwrap_or(items.len());
    let capacity = if items.is_empty() { 0 } else { visible_rows.max(1).min(items.len()) };
    let (rows, _warnings) = create_list_rows(
        menu,
        LIST_PATH,
        ROW_TEMPLATE,
        capacity,
        environment,
    )?;
    let entries: Vec<ListRowData<'_>> = items
        .iter()
        .map(|name| ListRowData { name, count: 1 })
        .collect();
    update_list_rows(menu, &rows, &entries, None);

    let row_height = rows
        .row_roots
        .first()
        .and_then(|index| menu.tile_path(*index))
        .and_then(|path| menu.trait_value(path, "height"))
        .and_then(|value| value.as_number())
        .filter(|height| height.is_finite() && *height > 1.0)
        .unwrap_or(24.0);

    let mut bindings = ComputersBindings {
        rows,
        items: items.iter().map(|item| (*item).to_owned()).collect(),
        selected_row: None,
        row_height,
        result_prompt,
        result_text,
        display_zone,
        display_zone_text,
        cursor,
        welcome,
        typing,
    };
    refresh_row_highlights(menu, &bindings);

    // Native redisplay prefixes each terminal item with `> ` and sends it to
    // the menu's animated-text manager. Animate the currently materialized row
    // pool in that same order; scrolling later reuses the rows immediately.
    for root in bindings.rows.row_roots.iter().copied() {
        if !row_is_visible(menu, root) {
            continue;
        }
        let Some(index) = row_entry_index(menu, root, bindings.row_height) else { continue };
        let Some(name) = bindings.items.get(index) else { continue };
        enqueue_text(
            menu,
            &mut bindings.typing,
            Some(root),
            format!("{PROMPT}{name}"),
            MENU_CHARACTERS_PER_SECOND,
            0.0,
        );
    }
    Ok(bindings)
}

/// Highlight a zero-based terminal item and let the shared ListBox helper
/// scroll the reusable row pool so that the highlighted item is visible.
/// Returns false when `row` is outside the caller-supplied item slice.
pub fn set_highlight(menu: &mut MenuInstance, bindings: &mut ComputersBindings, row: usize) -> bool {
    if row >= bindings.items.len() {
        return false;
    }
    bindings.selected_row = Some(row);
    let entries: Vec<ListRowData<'_>> = bindings
        .items
        .iter()
        .map(|name| ListRowData { name, count: 1 })
        .collect();
    update_list_rows(menu, &bindings.rows, &entries, Some(row));
    refresh_row_prompt_text(menu, bindings);
    refresh_row_highlights(menu, bindings);
    true
}

/// Reset a previous typewriter sequence before a new result or note is shown.
fn reset_typing(typing: &mut TypingState) {
    typing.pending.clear();
    typing.active = None;
    typing.shown_characters = 0;
    typing.character_credit = 0.0;
    typing.wait_seconds = 0.0;
}

/// Show a command/result-script response in the native result panel.
pub fn show_result(menu: &mut MenuInstance, bindings: &mut ComputersBindings, text: &str) {
    reset_typing(&mut bindings.typing);
    set_text(menu, bindings.result_prompt, PROMPT);
    set_number(menu, bindings.result_prompt, "visible", 1.0);
    set_number(menu, bindings.result_text, "visible", 1.0);
    set_number(menu, bindings.display_zone, "visible", 0.0);
    set_number(menu, bindings.display_zone_text, "visible", 0.0);
    enqueue_text(
        menu,
        &mut bindings.typing,
        bindings.result_text,
        text.to_owned(),
        MENU_CHARACTERS_PER_SECOND,
        0.0,
    );
}

/// Show one caller-supplied page of a terminal note in the display-zone text tile.
/// The caller owns note lookup and page slicing; this is only the native text target.
pub fn show_note(menu: &mut MenuInstance, bindings: &mut ComputersBindings, page_text: &str) {
    reset_typing(&mut bindings.typing);
    set_number(menu, bindings.result_prompt, "visible", 0.0);
    set_number(menu, bindings.result_text, "visible", 0.0);
    set_number(menu, bindings.display_zone, "visible", 1.0);
    set_number(menu, bindings.display_zone_text, "visible", 1.0);
    enqueue_text(
        menu,
        &mut bindings.typing,
        bindings.display_zone_text,
        page_text.to_owned(),
        NOTE_CHARACTERS_PER_SECOND,
        0.0,
    );
}

fn text_prefix(text: &str, characters: usize) -> &str {
    if characters == 0 {
        return "";
    }
    text.char_indices()
        .nth(characters)
        .map_or(text, |(byte, _)| &text[..byte])
}

/// Advance the native-style character reveal. `dt` is seconds; returns true
/// while a line or the native intro's 500 ms inter-line pause remains.
pub fn advance(menu: &mut MenuInstance, bindings: &mut ComputersBindings, dt: f32) -> bool {
    let mut remaining = if dt.is_finite() && dt > 0.0 { f64::from(dt) } else { 0.0 };
    loop {
        if bindings.typing.wait_seconds > 0.0 {
            let wait = f64::from(bindings.typing.wait_seconds);
            let used = remaining.min(wait);
            bindings.typing.wait_seconds = (wait - used) as f32;
            remaining -= used;
            if bindings.typing.wait_seconds > 0.0 || remaining <= 0.0 {
                return true;
            }
        }

        if bindings.typing.active.is_none() {
            let Some(line) = bindings.typing.pending.pop_front() else {
                return false;
            };
            bindings.typing.active = Some(line);
            bindings.typing.shown_characters = 0;
            bindings.typing.character_credit = 0.0;
        }

        let line = bindings.typing.active.as_ref().expect("active typing line");
        let total_characters = line.text.chars().count();
        if total_characters == 0 {
            let completed = bindings.typing.active.take().expect("active typing line");
            if completed.tile == bindings.welcome.unwrap_or(usize::MAX) {
                set_number(menu, bindings.cursor, "visible", 1.0);
            }
            bindings.typing.wait_seconds = completed.pause_after;
            continue;
        }

        if remaining <= 0.0 {
            return true;
        }

        let characters_per_second = line.characters_per_second.max(1.0);
        let shown = bindings.typing.shown_characters;
        let credit = bindings.typing.character_credit;
        let needed = (total_characters.saturating_sub(shown)) as f64 - credit;
        let seconds_to_finish = needed.max(0.0) / characters_per_second;
        if remaining >= seconds_to_finish {
            bindings.typing.character_credit += seconds_to_finish * characters_per_second;
            remaining -= seconds_to_finish;
            let line = bindings.typing.active.take().expect("active typing line");
            let _ = menu.set_trait_text_index(line.tile, "string", &line.text);
            if line.tile == bindings.welcome.unwrap_or(usize::MAX) {
                set_number(menu, bindings.cursor, "visible", 1.0);
            }
            bindings.typing.shown_characters = 0;
            bindings.typing.character_credit = 0.0;
            bindings.typing.wait_seconds = line.pause_after;
            if remaining <= 0.0 && bindings.typing.pending.is_empty() && bindings.typing.wait_seconds <= 0.0 {
                return false;
            }
        } else {
            bindings.typing.character_credit += remaining * characters_per_second;
            #[allow(unused_assignments)] { remaining = 0.0; }
            let target = (bindings.typing.character_credit.floor() as usize).min(total_characters);
            if target > bindings.typing.shown_characters {
                let line = bindings.typing.active.as_ref().expect("active typing line");
                let _ = menu.set_trait_text_index(
                    line.tile,
                    "string",
                    text_prefix(&line.text, target),
                );
                bindings.typing.shown_characters = target;
            }
            return true;
        }
    }
}

/// Current zero-based selected row, if one has been set by the caller.
pub fn highlighted_row(bindings: &ComputersBindings) -> Option<usize> {
    bindings.selected_row
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::EmptyMenuEnvironment;

    struct TestEnvironment;
    impl MenuEnvironment for TestEnvironment {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            match entity {
                "-sComputersWelcome" => Some("Welcome to SERVER1".to_owned()),
                "-sComputersLogon" => Some("LOGON ADMIN".to_owned()),
                "-sComputersHeader1" => Some("ROBCO INDUSTRIES".to_owned()),
                "-sComputersHeader2" => Some("COPYRIGHT 2075-2077".to_owned()),
                _ => None,
            }
        }
    }

    const FIXTURE: &str = r#"
    <menu name="ComputersMenu">
      <rect name="computers_depth_rect">
        <width>800</width><height>500</height>
        <image name="computers_background"><id>0</id><filename>Interface\Computers\background.dds</filename><width>800</width><height>500</height><x>0</x><zoom>100</zoom><depth>0</depth><alpha>255</alpha></image>
        <text name="computers_intro_welcome"><id>1</id><x>10</x><y>10</y><font>1</font><string>old intro</string></text>
        <text name="computers_intro_logon"><id>2</id><x>10</x><y>30</y><font>1</font><string>old logon</string></text>
        <text name="computers_intro_enterpw"><id>3</id><x>10</x><y>50</y><font>1</font></text>
        <text name="computers_intro_pwdisplay"><id>4</id><x>10</x><y>70</y><font>1</font></text>
        <text name="computers_header1"><id>5</id><y>90</y><font>1</font></text>
        <text name="computers_header2"><id>6</id><y>110</y><font>1</font></text>
        <text name="computers_server"><id>7</id><y>130</y><font>1</font></text>
        <text name="computers_welcome"><id>8</id><visible>1</visible><wrapwidth>600</wrapwidth><x>10</x><y>150</y><font>1</font></text>
        <image name="computers_separator"><id>9</id><visible>1</visible><x>0</x><y>180</y><_length>600</_length></image>
        <hotrect name="computers_file_directory"><id>10</id><x>10</x><y>200</y><width>500</width><height>40</height><_number_of_visible_items>2</_number_of_visible_items><_line_alpha>255</_line_alpha><_fill_alpha>100</_fill_alpha><_scrollbar_vis>1</_scrollbar_vis><_scroll_delta>20</_scroll_delta></hotrect>
        <text name="computers_result_prompt"><id>11</id><visible>0</visible><font>1</font><x>10</x><y>250</y></text>
        <text name="computers_result_text"><id>12</id><visible>0</visible><font>1</font><x>10</x><y>270</y></text>
        <hotrect name="computers_cursor"><id>13</id><visible>0</visible><filename>cursor.dds</filename><texatlas>0</texatlas><alpha>255</alpha><height>10</height><width>10</width><_blink_interval>500</_blink_interval></hotrect>
        <hotrect name="computers_display_zone"><id>14</id><locus>1</locus><target>0</target><visible>0</visible><zoom>100</zoom><x>0</x><y>0</y><width>600</width><height>300</height>
          <text name="computers_display_zone_text"><id>15</id><font>1</font><y>0</y><visible>0</visible><wrapwidth>580</wrapwidth><wraplines>12</wraplines></text>
        </hotrect>
      </rect>
      <template name="computers_file_template">
        <hotrect name="computers_file_template_item"><id>20</id><width>500</width><height>20</height><visible>1</visible><_highlighted>0</_highlighted><_text_width>480</_text_width><_text_y>0</_text_y>
          <text name="computers_file_template_text"><depth>0</depth><string><copy src="parent()" trait="string"/></string><font>1</font><y>0</y><systemcolor>1</systemcolor><red>255</red><green>255</green><blue>255</blue></text>
        </hotrect>
      </template>
    </menu>
    "#;

    fn fixture(environment: &dyn MenuEnvironment) -> MenuInstance {
        MenuInstance::load(
            "menus\\computers_menu.xml",
            960.0,
            544.0,
            |path| {
                if path == "menus\\computers_menu.xml" {
                    Some((FIXTURE.as_bytes().to_vec(), "test fixture".to_owned()))
                } else {
                    None
                }
            },
            environment,
        )
        .unwrap()
    }

    fn text(menu: &MenuInstance, path: &str) -> String {
        menu.trait_value(path, "string").map_or_else(String::new, |value| value.as_text())
    }

    #[test]
    fn creates_header_and_reusable_list_rows_from_named_xml_template() {
        let env = TestEnvironment;
        let mut menu = fixture(&env);
        let mut bindings = create_computers_menu(&mut menu, &env, "Vault terminal", &["Open door", "Read log", "Power grid"]).unwrap();
        assert_eq!(bindings.rows.row_roots.len(), 2);
        assert_eq!(highlighted_row(&bindings), None);
        for _ in 0..20 {
            if !advance(&mut menu, &mut bindings, 0.25) {
                break;
            }
        }
        assert!(!advance(&mut menu, &mut bindings, 0.0));
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_intro_welcome"), "Welcome to SERVER1");
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_intro_logon"), "> LOGON ADMIN");
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_header1"), "ROBCO INDUSTRIES");
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_header2"), "COPYRIGHT 2075-2077");
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_welcome"), "Vault terminal");
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_file_directory/computers_file_template_item"), "> Open door");
    }

    #[test]
    fn highlight_scrolls_reused_rows_and_sets_the_xml_highlight_trait() {
        let env = EmptyMenuEnvironment;
        let mut menu = fixture(&env);
        let items = ["One", "Two", "Three", "Four", "Five"];
        let mut bindings = create_computers_menu(&mut menu, &env, "", &items).unwrap();
        assert!(set_highlight(&mut menu, &mut bindings, 4));
        assert_eq!(highlighted_row(&bindings), Some(4));
        let highlighted = bindings.rows.row_roots.iter().filter(|root| {
            menu.trait_value_index(**root, "_highlighted")
                .and_then(|value| value.as_number()) == Some(1.0)
        }).count();
        assert_eq!(highlighted, 1);
        assert!(!set_highlight(&mut menu, &mut bindings, 5));
    }

    #[test]
    fn result_text_reveals_at_the_game_setting_default_rate() {
        let env = EmptyMenuEnvironment;
        let mut menu = fixture(&env);
        let mut bindings = create_computers_menu(&mut menu, &env, "", &[]).unwrap();
        show_result(&mut menu, &mut bindings, "ACCESS GRANTED");
        assert!(advance(&mut menu, &mut bindings, 0.021));
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_result_text"), "ACC");
        assert!(advance(&mut menu, &mut bindings, 0.021));
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_result_text"), "ACCESS");
        assert!(!advance(&mut menu, &mut bindings, 0.2));
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_result_text"), "ACCESS GRANTED");
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_display_zone/computers_display_zone_text"), "");
    }

    #[test]
    fn note_page_uses_the_display_zone_without_showing_the_result_panel() {
        let env = EmptyMenuEnvironment;
        let mut menu = fixture(&env);
        let mut bindings = create_computers_menu(&mut menu, &env, "", &[]).unwrap();
        show_note(&mut menu, &mut bindings, "ARCHIVE ENTRY");
        assert!(advance(&mut menu, &mut bindings, 0.06));
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_display_zone/computers_display_zone_text"), "ARCHIVE E");
        assert_eq!(menu.trait_value("ComputersMenu/computers_depth_rect/computers_result_text", "visible").and_then(|v| v.as_number()), Some(0.0));
        assert!(!advance(&mut menu, &mut bindings, 0.2));
        assert_eq!(text(&menu, "ComputersMenu/computers_depth_rect/computers_display_zone/computers_display_zone_text"), "ARCHIVE ENTRY");
    }

    #[test]
    fn empty_item_list_is_a_valid_zero_capacity_list_box() {
        let env = EmptyMenuEnvironment;
        let mut menu = fixture(&env);
        let mut bindings = create_computers_menu(&mut menu, &env, "", &[]).unwrap();
        assert!(bindings.rows.row_roots.is_empty());
        assert!(!advance(&mut menu, &mut bindings, 1.0));
    }
}
