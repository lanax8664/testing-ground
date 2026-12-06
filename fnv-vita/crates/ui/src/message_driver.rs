//! Renderer-free writes for the vanilla MessageMenu (`Data\\Menus\\message_menu.xml`).
//!
//! The native `MessageMenu::LoadNextMessage` writes the message string, title
//! visibility/string, icon visibility, and a ListBox of `MM_ButtonTemplate`
//! rows. Each row is assigned tile id 7; ListBox synchronization writes its
//! `_y`, `_list_index`, and height, while MessageMenu writes the button-list
//! height and width. Empty button slots are not rendered, but their indices
//! are retained for `GetButtonPressed`.
//!
//! Native traces (FalloutNV.exe 1.4.0.525, nv-rs):
//! * `MessageMenu::Create` 0x007A8BA0
//! * `MessageMenu::LoadNextMessage` 0x007A92E0
//! * `MessageMenu::DoClick` 0x007AA070
//! * `MessageMenu::Close` 0x007A8DF0
//! * `MessageMenu::ClearMessageQueueHead` 0x007AA530
//! * `ListBox::AddItem` 0x0071A320, `InitTilePosition` 0x007269D0,
//!   `Synchronize` 0x0071A670
//!
//! `MenuInstance` does not model MessageMenu's embedded `ListBox<int>` object.
//! Consequently `set_highlight` records the selected result slot but cannot
//! move the native `pHighlightedItem` pointer or its highlight-box/focus state.
//! The host input/list layer must provide that focus integration separately.

use crate::menu_eval::{EvaluatedTile, MenuEnvironment, MenuInstance, MenuValue};

/// The asset is loaded as `Data\\Menus\\message_menu.xml` by the game.
pub const MESSAGE_MENU_FILE: &str = r"menus\message_menu.xml";

const ROOT_PATH: &str = "MessageMenu";
pub const BUTTON_LIST_PATH: &str = "MessageMenu/NOGLOW_BRANCH/MM_MainRect/MM_ButtonList";
const BUTTON_TEMPLATE: &str = "MM_ButtonTemplate";
const TITLE_PATH: &str = "MessageMenu/NOGLOW_BRANCH/MM_MainRect/MM_Title";
const MESSAGE_PATH: &str = "MessageMenu/NOGLOW_BRANCH/MM_MainRect/MM_MessageText";
const ICON_PATH: &str = "MessageMenu/NOGLOW_BRANCH/MM_MainRect/MM_MessageIcon";
const SELECTED_BUTTON_ID: f64 = 7.0;
const BUTTON_WIDTH_PADDING: f64 = 80.0;

#[derive(Debug, Clone)]
struct ButtonBinding {
    /// Original MESG button slot; this is not the compact visible-row index.
    slot: usize,
    tile: usize,
    label: String,
}

/// Concrete MessageMenu tiles and the source button slots they represent.
#[derive(Debug, Clone)]
pub struct MessageBindings {
    root: usize,
    buttons: Vec<ButtonBinding>,
    highlighted: Option<i32>,
}

fn write_number(
    menu: &mut MenuInstance,
    tile: usize,
    trait_name: &str,
    value: f64,
) -> Result<(), String> {
    if menu.set_trait_index(tile, trait_name, MenuValue::Number(value)) {
        Ok(())
    } else {
        Err(format!("MessageMenu could not write {trait_name} on tile {tile}"))
    }
}

fn write_text(
    menu: &mut MenuInstance,
    tile: usize,
    trait_name: &str,
    value: &str,
) -> Result<(), String> {
    if menu.set_trait_text_index(tile, trait_name, value) {
        Ok(())
    } else {
        Err(format!("MessageMenu could not write {trait_name} on tile {tile}"))
    }
}

fn trait_number(tile: &EvaluatedTile, name: &str) -> Option<f64> {
    // c-359: evaluated trait keys are lower-case (`_VerticalSpacing` was never found → rows 20 px short).
    tile.traits.get(name).or_else(|| tile.traits.get(&name.to_ascii_lowercase())).and_then(MenuValue::as_number)
}

fn direct_child_named(tiles: &[EvaluatedTile], parent: usize, name: &str) -> Option<usize> {
    tiles.iter().position(|tile| {
        tile.parent_index == Some(parent)
            && tile.name.as_deref().map_or(false, |candidate| {
                candidate.eq_ignore_ascii_case(name)
            })
    })
}

/// c-359: MessageMenu::LoadNextMessage (decomp messagemenu.cpp ~1236-1275), no-icon / uiWidth 0 path:
/// text wrapwidth = _MaxMenuWidth - 2*_horbuf (-120 with a title); text justify 1 if it wraps, else 2;
/// MM_MainRect width = clamp(max(2*_horbuf + text width (+120 with a title), 2*_horbuf + button-list width),
/// _MinMenuWidth, _MaxMenuWidth) — MinMenuWidth wins last, as in the exe.
fn layout_main_rect(
    menu: &mut MenuInstance,
    env: &dyn MenuEnvironment,
    root: usize,
    message_tile: usize,
    button_list: usize,
    body: &str,
    has_title: bool,
) -> Result<(), String> {
    let tiles = menu.evaluate(env).to_vec();
    let root_tile = tiles.get(root).ok_or("MessageMenu root missing")?;
    let horbuf = trait_number(root_tile, "_horbuf").unwrap_or(0.0);
    let max_w = trait_number(root_tile, "_MaxMenuWidth").unwrap_or(f64::MAX);
    let min_w = trait_number(root_tile, "_MinMenuWidth").unwrap_or(0.0);
    let buttons_w = tiles.get(button_list).and_then(|t| trait_number(t, "width")).unwrap_or(0.0) + horbuf * 2.0;
    let title_extra = if has_title { 120.0 } else { 0.0 };
    let wrap = max_w - horbuf * 2.0 - title_extra;
    write_number(menu, message_tile, "wrapwidth", wrap)?;
    let font = tiles.get(message_tile).and_then(|t| trait_number(t, "font")).unwrap_or(2.0);
    let (text_w, text_h) = env.text_size(font, body, wrap, 0.0).unwrap_or((0.0, 0.0));
    let line_h = env.text_size(font, "A", 0.0, 0.0).map_or(0.0, |(_, h)| h);
    let wraps = line_h > 0.0 && text_h > line_h * 1.5;
    write_number(menu, message_tile, "justify", if wraps { 1.0 } else { 2.0 })?;
    let text_total = horbuf * 2.0 + text_w + title_extra;
    let width = text_total.max(buttons_w).min(max_w).max(min_w);
    let main = tiles.iter().position(|t| t.path.ends_with("MM_MainRect")).ok_or("MM_MainRect missing")?;
    write_number(menu, main, "width", width)?;
    Ok(())
}

/// Mirror ListBox::InitTilePosition and MessageMenu's button-list sizing for
/// the metrics available to this renderer-free environment. The Vita's font
/// environment supplies the same `text_size` hook used by menu evaluation.
fn layout_button_rows(
    menu: &mut MenuInstance,
    env: &dyn MenuEnvironment,
    button_list: usize,
    buttons: &[ButtonBinding],
) -> Result<(), String> {
    let tiles = menu.evaluate(env).to_vec();
    let mut total_height = 0.0_f32;
    let mut widest = 0_i32;

    for (list_index, button) in buttons.iter().enumerate() {
        let row = tiles
            .get(button.tile)
            .ok_or_else(|| format!("MessageMenu button tile {} is missing", button.tile))?;
        let text_tile_index = direct_child_named(&tiles, button.tile, "ListItemText");
        let text_tile = text_tile_index.and_then(|index| tiles.get(index));
        let metrics = text_tile.and_then(|text| {
            let font = trait_number(text, "font").unwrap_or(1.0);
            let wrap_width = trait_number(text, "wrapwidth").unwrap_or(0.0);
            let wrap_lines = trait_number(text, "wraplines").unwrap_or(0.0);
            env.text_size(font, &button.label, wrap_width, wrap_lines)
        });

        let row_height = trait_number(row, "height").unwrap_or(0.0);
        let vertical_spacing = trait_number(row, "_VerticalSpacing").unwrap_or(0.0);
        let measured_text_height = metrics
            .map(|(_, height)| height)
            .or_else(|| text_tile.and_then(|text| trait_number(text, "height")))
            .unwrap_or(0.0);
        let height = if row_height > 0.0 {
            row_height
        } else {
            measured_text_height + vertical_spacing
        };

        // ListBox::InitTilePosition writes the cumulative y to the row and
        // derives its height from ListItemText only when the row height is 0.
        write_number(menu, button.tile, "_y", f64::from(total_height))?;
        write_number(menu, button.tile, "_list_index", list_index as f64)?;
        if row_height <= 0.0 && height > 0.0 {
            write_number(menu, button.tile, "height", height)?;
        }
        if height.is_finite() {
            total_height = (f64::from(total_height) + height) as f32;
        }

        // LoadNextMessage truncates the widest measured label width, then adds
        // 80 pixels for the button-list's horizontal padding.
        if let Some((width, _)) = metrics {
            if width.is_finite() && width >= 0.0 && width <= f64::from(i32::MAX) {
                widest = widest.max(width.trunc() as i32);
            }
        }
    }

    write_number(menu, button_list, "height", f64::from(total_height))?;
    write_number(
        menu,
        button_list,
        "width",
        f64::from(widest) + BUTTON_WIDTH_PADDING,
    )?;
    Ok(())
}

/// Bind an already-loaded vanilla MessageMenu and populate its message and
/// button tiles. `buttons` is in original MESG slot order; an empty string is
/// a hidden slot and therefore does not compact the later result indices.
///
/// An empty slice means that the MESG has no explicit buttons; in that case
/// the vanilla default label is resolved from the `sOk` GameSetting.
pub fn create_message_menu(
    menu: &mut MenuInstance,
    env: &dyn MenuEnvironment,
    title: &str,
    body: &str,
    buttons: &[&str],
) -> Result<MessageBindings, String> {
    let root = menu
        .tile_index(ROOT_PATH)
        .ok_or_else(|| "MessageMenu root not found".to_owned())?;
    let title_tile = menu
        .tile_index(TITLE_PATH)
        .ok_or_else(|| format!("MessageMenu title tile not found: {TITLE_PATH}"))?;
    let message_tile = menu
        .tile_index(MESSAGE_PATH)
        .ok_or_else(|| format!("MessageMenu text tile not found: {MESSAGE_PATH}"))?;
    let icon_tile = menu
        .tile_index(ICON_PATH)
        .ok_or_else(|| format!("MessageMenu icon tile not found: {ICON_PATH}"))?;
    let button_list = menu
        .tile_index(BUTTON_LIST_PATH)
        .ok_or_else(|| format!("MessageMenu button list not found: {BUTTON_LIST_PATH}"))?;

    if !menu
        .template_names()
        .any(|name| name.eq_ignore_ascii_case(BUTTON_TEMPLATE))
    {
        return Err(format!("MessageMenu template not found: {BUTTON_TEMPLATE}"));
    }

    write_text(menu, message_tile, "string", body)?;
    if title.is_empty() {
        // The native null-title branch hides the tile without replacing its text.
        write_number(menu, title_tile, "visible", 0.0)?;
    } else {
        write_text(menu, title_tile, "string", title)?;
        write_number(menu, title_tile, "visible", 1.0)?;
    }
    // This API has no icon argument. Native LoadNextMessage hides the icon
    // tile when the entry's icon filename is empty.
    write_number(menu, icon_tile, "visible", 0.0)?;

    let labels: Vec<String> = if buttons.is_empty() {
        vec![env
            .resolve_game_string("-sOk")
            .ok_or_else(|| "MessageMenu needs the -sOk GameSetting for its default button".to_owned())?]
    } else {
        buttons.iter().map(|label| (*label).to_owned()).collect()
    };

    let mut button_rows = Vec::with_capacity(labels.len());
    for (slot, label) in labels.into_iter().enumerate() {
        if label.is_empty() {
            continue;
        }
        let tile_name = format!("MM_Button_{slot}");
        let tile = menu.add_template_instance(
            BUTTON_LIST_PATH,
            BUTTON_TEMPLATE,
            Some(&tile_name),
        )?;
        // ListBox::AddItem writes the row string; MessageMenu then sets the
        // row's id trait to 7 so MessageMenu::DoClick dispatches list clicks.
        write_text(menu, tile, "string", &label)?;
        write_number(menu, tile, "id", SELECTED_BUTTON_ID)?;
        button_rows.push(ButtonBinding { slot, tile, label });
    }

    layout_button_rows(menu, env, button_list, &button_rows)?;
    layout_main_rect(menu, env, root, message_tile, button_list, body, !title.is_empty())?;
    // LoadNextMessage makes the message menu visible and clears its fade.
    write_number(menu, root, "fade", 0.0)?;
    write_number(menu, root, "visible", 1.0)?;

    Ok(MessageBindings {
        root,
        buttons: button_rows,
        highlighted: None,
    })
}

/// Record the original MESG button slot selected by the input layer.
///
/// The embedded native ListBox owns the visual highlight/focus pointer. This
/// method deliberately does not synthesize `_selected` traits: nv-rs shows
/// that the highlight box follows `ListBox::pHighlightedItem`, not such a
/// per-row trait. Returns false for a hidden or out-of-range button slot.
pub fn set_highlight(
    menu: &mut MenuInstance,
    bindings: &mut MessageBindings,
    index: usize,
) -> bool {
    let Some(button) = bindings.buttons.iter().find(|button| button.slot == index) else {
        return false;
    };
    if menu.tile_path(button.tile).is_none() || index > i32::MAX as usize {
        return false;
    }
    bindings.highlighted = Some(index as i32);
    true
}

/// c-359: (original MESG slot, button tile index) of the shown buttons, in list order (for the list-box highlight).
pub fn button_tiles(bindings: &MessageBindings) -> Vec<(usize, usize)> {
    bindings.buttons.iter().map(|b| (b.slot, b.tile)).collect()
}

/// The value that the app should queue for the script's next GetButtonPressed.
/// No choice has been made yet (or the selected slot is not present): -1.
pub fn choose(bindings: &MessageBindings) -> i32 {
    bindings.highlighted.unwrap_or(-1)
}

/// Mirror the tile-level part of native `MessageMenu::Close`.
///
/// Call only after the message queue has no further entries. Native
/// `ClearMessageQueueHead` displays the next queued message instead of closing
/// when one remains; the menu manager performs the fade and dialog-pause work.
pub fn close(menu: &mut MenuInstance, bindings: &MessageBindings) {
    let _ = menu.set_trait_index(bindings.root, "fade", MenuValue::Number(1.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct FixtureEnvironment;

    impl MenuEnvironment for FixtureEnvironment {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            if entity == "-sOk" {
                Some("OK".to_owned())
            } else {
                None
            }
        }

        fn text_size(
            &self,
            _font: f64,
            text: &str,
            wrap_width: f64,
            _wrap_lines: f64,
        ) -> Option<(f64, f64)> {
            let unwrapped = text.chars().count() as f64 * 8.0;
            let width = if wrap_width > 0.0 {
                unwrapped.min(wrap_width)
            } else {
                unwrapped
            };
            let lines = if wrap_width > 0.0 {
                (unwrapped / wrap_width).ceil().max(1.0)
            } else {
                1.0
            };
            Some((width, lines * 16.0))
        }
    }

    const FIXTURE: &str = r#"
        <menu name="MessageMenu">
          <class>1</class><stackingtype>0</stackingtype>
          <_minmenuwidth>0</_minmenuwidth><_maxmenuwidth>0</_maxmenuwidth>
          <_horbuf>10</_horbuf><_verbuf>10</_verbuf>
          <rect name="NOGLOW_BRANCH">
            <id>0</id><systemcolor>0</systemcolor>
            <image name="MM_Background">
              <id>0</id><filename>Interface\Shared\background.dds</filename>
              <x>0</x><y>0</y><width>500</width><height>300</height>
              <zoom>100</zoom><alpha>255</alpha>
            </image>
            <rect name="MM_MainRect">
              <id>0</id><depth>0</depth><locus>0</locus>
              <x>0</x><y>0</y><width>400</width><height>250</height>
              <image name="MM_headline_v1"><height>8</height></image>
              <image name="MM_headline_h1"><_length>0</_length><visible>1</visible></image>
              <text name="MM_Title">
                <id>0</id><font>2</font><string>XML title</string>
                <x>0</x><y>0</y><justify>2</justify>
              </text>
              <image name="MM_headline_h2"><_length>0</_length><x>0</x></image>
              <image name="MM_headline_v2"><height>8</height><x>0</x></image>
              <image name="MM_MessageIcon">
                <id>0</id><x>0</x><y>0</y><width>32</width><height>32</height>
                <zoom>100</zoom><visible>1</visible>
              </image>
              <text name="MM_MessageText">
                <id>0</id><font>2</font><wrapwidth>280</wrapwidth>
                <x>0</x><y>0</y><justify>0</justify><string>XML body</string>
              </text>
              <hotrect name="MM_ButtonList">
                <id>0</id><x>0</x><y>0</y><height>200</height><width>300</width>
              </hotrect>
            </rect>
            <rect name="MM_BottomBracket"><width>400</width><y>250</y></rect>
          </rect>
          <template name="MM_ButtonTemplate" id="generic">
            <hotrect name="MM_Button" id="generic">
              <text name="ListItemText">
                <font>2</font><string>template text</string><justify>2</justify>
                <wrapwidth>100</wrapwidth><x>0</x><y>0</y>
              </text>
            </hotrect>
          </template>
        </menu>
    "#;

    fn fixture_menu(env: &dyn MenuEnvironment) -> MenuInstance {
        MenuInstance::load(
            MESSAGE_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(MESSAGE_MENU_FILE) {
                    Some((FIXTURE.as_bytes().to_vec(), "hand-built MessageMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            env,
        )
        .expect("hand-built MessageMenu XML should load")
    }

    fn number(menu: &mut MenuInstance, env: &dyn MenuEnvironment, tile: usize, name: &str) -> f64 {
        menu.evaluate(env)[tile]
            .traits
            .get(name)
            .and_then(MenuValue::as_number)
            .unwrap_or(f64::NAN)
    }

    fn text(menu: &mut MenuInstance, env: &dyn MenuEnvironment, tile: usize, name: &str) -> String {
        menu.evaluate(env)[tile]
            .traits
            .get(name)
            .map(MenuValue::as_text)
            .unwrap_or_default()
    }

    #[test]
    fn creates_message_tiles_and_preserves_hidden_button_slots() {
        let env = FixtureEnvironment;
        let mut menu = fixture_menu(&env);
        let mut bindings = create_message_menu(
            &mut menu,
            &env,
            "A title",
            "A message body",
            &["First", "", "Third button wraps"],
        )
        .expect("MessageMenu should bind and populate its tiles");

        let title = menu.tile_index(TITLE_PATH).unwrap();
        let message = menu.tile_index(MESSAGE_PATH).unwrap();
        let icon = menu.tile_index(ICON_PATH).unwrap();
        let list = menu.tile_index(BUTTON_LIST_PATH).unwrap();
        assert_eq!(text(&mut menu, &env, title, "string"), "A title");
        assert_eq!(number(&mut menu, &env, title, "visible"), 1.0);
        assert_eq!(text(&mut menu, &env, message, "string"), "A message body");
        assert_eq!(number(&mut menu, &env, icon, "visible"), 0.0);
        assert_eq!(number(&mut menu, &env, bindings.root, "fade"), 0.0);
        assert_eq!(number(&mut menu, &env, bindings.root, "visible"), 1.0);

        assert_eq!(bindings.buttons.len(), 2);
        assert_eq!(bindings.buttons[0].slot, 0);
        assert_eq!(bindings.buttons[1].slot, 2);
        for row in bindings.buttons.iter() {
            assert_eq!(number(&mut menu, &env, row.tile, "id"), 7.0);
            assert_eq!(text(&mut menu, &env, row.tile, "string"), row.label);
        }
        assert_eq!(number(&mut menu, &env, bindings.buttons[0].tile, "_y"), 0.0);
        assert_eq!(number(&mut menu, &env, bindings.buttons[1].tile, "_y"), 16.0);
        assert_eq!(number(&mut menu, &env, bindings.buttons[0].tile, "_list_index"), 0.0);
        assert_eq!(number(&mut menu, &env, bindings.buttons[1].tile, "_list_index"), 1.0);
        assert_eq!(number(&mut menu, &env, list, "height"), 48.0);
        assert_eq!(number(&mut menu, &env, list, "width"), 180.0);

        assert_eq!(choose(&bindings), -1);
        assert!(set_highlight(&mut menu, &mut bindings, 2));
        assert_eq!(choose(&bindings), 2);
        assert!(!set_highlight(&mut menu, &mut bindings, 1));
        assert_eq!(choose(&bindings), 2);
        close(&mut menu, &bindings);
        assert_eq!(number(&mut menu, &env, bindings.root, "fade"), 1.0);
    }

    #[test]
    fn empty_button_slice_uses_the_sok_gamsetting_default() {
        let env = FixtureEnvironment;
        let mut menu = fixture_menu(&env);
        let bindings = create_message_menu(&mut menu, &env, "", "Continue?", &[])
            .expect("the default OK GameSetting should resolve");
        assert_eq!(bindings.buttons.len(), 1);
        assert_eq!(bindings.buttons[0].slot, 0);
        assert_eq!(bindings.buttons[0].label, "OK");
        assert_eq!(choose(&bindings), -1);
        let title = menu.tile_index(TITLE_PATH).unwrap();
        assert_eq!(number(&mut menu, &env, title, "visible"), 0.0);
    }
}
