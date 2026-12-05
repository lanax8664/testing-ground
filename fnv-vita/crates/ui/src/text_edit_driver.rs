//! Renderer-free writes for the original TextEditMenu (`menus\\dialog\\texteditmenu.xml`).
//!
//! Native TextEditMenu attaches XML ids 0, 1 and 2 at object offsets
//! +0x28, +0x2c and +0x30 respectively. `run_007e6320.rs` writes the prompt
//! and initial text to the corresponding `string` traits, derives the editor
//! character limit from the text tile's `wrapwidth`, and refreshes the OK
//! tile's `target` trait through the text-check callback. The XML remains the
//! source of layout and visibility.
//!
//! Source semantics: nv-rs `run_007e6320.rs` and `menumanager.rs`
//! (FalloutNV.exe 1.4.0.525). The native display/cursor and editor-copy helper
//! bodies are not included in the inspected translation; see the notes below.

use crate::menu_eval::{EvaluatedTile, MenuEnvironment, MenuInstance, MenuValue};

pub const TEXT_EDIT_MENU_FILE: &str = "menus\\dialog\\texteditmenu.xml";
const ROOT_PATH: &str = "TextEditMenu";
const ID_TEXT: i32 = 0;
const ID_OK: i32 = 1;
const ID_PROMPT: i32 = 2;
const TRAIT_STRING: &str = "string";
const TRAIT_WRAP_WIDTH: &str = "wrapwidth";
const TRAIT_TARGET: &str = "target";

/// The XML tile indices used by TextEditMenu's native +0x28/+0x2c/+0x30 slots.
#[derive(Debug, Clone, Copy)]
pub struct TextEditBindings {
    text_tile: usize,
    ok_tile: usize,
    prompt_tile: usize,
    /// `None` means the XML width is absent/invalid or native's negative-limit
    /// fallback (`0x00715d40`) is required; that helper's body was not found.
    max_chars: Option<usize>,
}

impl TextEditBindings {
    /// The prompt tile (native +0x30 slot, XML id 2).
    pub fn prompt_tile(&self) -> usize { self.prompt_tile }
}

fn tile_by_id(tiles: &[EvaluatedTile], id: i32) -> Option<usize> {
    tiles.iter().position(|tile| {
        tile.traits
            .get("id")
            .and_then(MenuValue::as_number)
            == Some(f64::from(id))
    })
}

/// Native `fn_007e6320`: convert `wrapwidth` with `_ftol2_sse`, then
/// `fn_00716aa0` stores that integer minus five in the editor. If that value
/// is negative, native calls `0x00715d40`; preserve that case as unknown
/// instead of inventing the helper's fallback value.
fn native_max_chars(wrap_width: Option<f64>) -> Option<usize> {
    let width = wrap_width?;
    if !width.is_finite() {
        return None;
    }
    let integer_width = width.trunc();
    if integer_width < 5.0 || integer_width > f64::from(i32::MAX) {
        return None;
    }
    Some((integer_width as usize) - 5)
}

fn bounded_text(text: &str, max_chars: Option<usize>) -> String {
    match max_chars {
        Some(limit) => text.chars().take(limit).collect(),
        None => text.to_owned(),
    }
}

/// Bind the three native tiles and write the opening prompt and text.
/// The XML owns all geometry, visibility, and the OK label. The native label
/// is read from the GameSetting object at `0x011d38b8`, but its setting/editor
/// ID is not identified in the inspected sources, so this driver leaves the
/// XML's button string untouched.
pub fn create_text_edit_menu(
    menu: &mut MenuInstance,
    env: &dyn MenuEnvironment,
    prompt: &str,
    initial: &str,
) -> Result<TextEditBindings, String> {
    menu.tile_index(ROOT_PATH)
        .ok_or_else(|| format!("TextEditMenu root not found: {ROOT_PATH}"))?;

    let tiles = menu.evaluate(env).to_vec();
    let text_tile = tile_by_id(&tiles, ID_TEXT)
        .ok_or_else(|| "TextEditMenu text tile (id 0) not found".to_owned())?;
    let ok_tile = tile_by_id(&tiles, ID_OK)
        .ok_or_else(|| "TextEditMenu OK tile (id 1) not found".to_owned())?;
    let prompt_tile = tile_by_id(&tiles, ID_PROMPT)
        .ok_or_else(|| "TextEditMenu prompt tile (id 2) not found".to_owned())?;

    let max_chars = native_max_chars(
        tiles[text_tile]
            .traits
            .get(TRAIT_WRAP_WIDTH)
            .and_then(MenuValue::as_number),
    );
    let bindings = TextEditBindings {
        text_tile,
        ok_tile,
        prompt_tile,
        max_chars,
    };

    let _ = menu.set_trait_text_index(prompt_tile, TRAIT_STRING, prompt);
    set_text(menu, &bindings, initial);
    Ok(bindings)
}

/// Refresh the text tile and the native OK-button target.
/// Text is bounded by `trunc(wrapwidth) - 5` when that native limit is
/// non-negative. No caret marker is synthesized: nv-rs calls the separate
/// `EDITOR_DISPLAY_TEXT` helper (`0x007170a0`) for the native display string,
/// but its body is unavailable in the inspected source.
pub fn set_text(menu: &mut MenuInstance, bindings: &TextEditBindings, text: &str) {
    let bounded = bounded_text(text, bindings.max_chars);
    let _ = menu.set_trait_text_index(bindings.text_tile, TRAIT_STRING, &bounded);
    let _ = menu.set_trait_index(
        bindings.ok_tile,
        TRAIT_TARGET,
        MenuValue::Number(if confirm_allowed(&bounded) { 1.0 } else { 0.0 }),
    );
}

/// Native text-check semantics: accept any string with at least one character.
/// Whitespace is not trimmed; the translated callback tests the string's
/// character-buffer pointer for null, not whether it contains non-whitespace.
pub fn confirm_allowed(text: &str) -> bool {
    !text.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::EmptyMenuEnvironment;

    fn fixture_menu(env: &dyn MenuEnvironment) -> MenuInstance {
        let xml = br#"
            <menu name="TextEditMenu">
              <rect name="TEM_MainRect">
                <text name="textedit_text">
                  <id>0</id><wrapwidth>12.75</wrapwidth>
                  <visible>1</visible><string>xml-text</string>
                </text>
                <hotrect name="textedit_button_ok">
                  <id>1</id><visible>1</visible><string>xml-button</string>
                </hotrect>
                <text name="textedit_prompt">
                  <id>2</id><visible>1</visible><string>xml-prompt</string>
                </text>
              </rect>
            </menu>
        "#;
        MenuInstance::load(
            TEXT_EDIT_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(TEXT_EDIT_MENU_FILE) {
                    Some((xml.to_vec(), "hand-built TextEditMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            env,
        )
        .expect("hand-built TextEditMenu XML should load")
    }

    fn trait_text(
        menu: &mut MenuInstance,
        env: &dyn MenuEnvironment,
        index: usize,
        name: &str,
    ) -> String {
        menu.evaluate(env)[index]
            .traits
            .get(name)
            .map(MenuValue::as_text)
            .unwrap_or_default()
    }

    fn trait_number(
        menu: &mut MenuInstance,
        env: &dyn MenuEnvironment,
        index: usize,
        name: &str,
    ) -> Option<f64> {
        menu.evaluate(env)[index]
            .traits
            .get(name)
            .and_then(MenuValue::as_number)
    }

    #[test]
    fn creates_native_id_bindings_and_updates_prompt_text_and_ok_target() {
        let env = EmptyMenuEnvironment;
        let mut menu = fixture_menu(&env);
        let bindings = create_text_edit_menu(&mut menu, &env, "Enter your name", "Courier")
            .expect("TextEditMenu should bind ids 0, 1 and 2");

        assert_eq!(trait_text(&mut menu, &env, bindings.prompt_tile, TRAIT_STRING), "Enter your name");
        assert_eq!(trait_text(&mut menu, &env, bindings.text_tile, TRAIT_STRING), "Courier");
        assert_eq!(trait_text(&mut menu, &env, bindings.ok_tile, TRAIT_STRING), "xml-button");
        assert_eq!(trait_number(&mut menu, &env, bindings.ok_tile, "visible"), Some(1.0));
        assert_eq!(trait_number(&mut menu, &env, bindings.text_tile, "visible"), Some(1.0));
        assert_eq!(trait_number(&mut menu, &env, bindings.prompt_tile, "visible"), Some(1.0));
        assert_eq!(trait_number(&mut menu, &env, bindings.ok_tile, TRAIT_TARGET), Some(1.0));

        // 12.75 is truncated to 12, then the native editor stores 12 - 5 = 7.
        set_text(&mut menu, &bindings, "abcdefghijk");
        assert_eq!(trait_text(&mut menu, &env, bindings.text_tile, TRAIT_STRING), "abcdefg");
        assert_eq!(trait_number(&mut menu, &env, bindings.ok_tile, TRAIT_TARGET), Some(1.0));

        set_text(&mut menu, &bindings, "");
        assert_eq!(trait_text(&mut menu, &env, bindings.text_tile, TRAIT_STRING), "");
        assert_eq!(trait_number(&mut menu, &env, bindings.ok_tile, TRAIT_TARGET), Some(0.0));
        assert_eq!(trait_number(&mut menu, &env, bindings.ok_tile, "visible"), Some(1.0));
    }

    #[test]
    fn native_empty_check_does_not_trim_whitespace() {
        assert!(!confirm_allowed(""));
        assert!(confirm_allowed(" "));
        assert!(confirm_allowed("Courier"));
    }

    #[test]
    fn negative_native_limit_is_left_to_the_unresolved_engine_fallback() {
        assert_eq!(native_max_chars(Some(4.99)), None);
        assert_eq!(native_max_chars(Some(5.0)), Some(0));
        assert_eq!(native_max_chars(Some(12.75)), Some(7));
    }
}
