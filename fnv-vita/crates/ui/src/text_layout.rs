//! Engine text layout for menu text tiles (`Font::PrepText`, nv-rs
//! engine-bs bsmenu/font.rs): the measured size becomes the text tile's
//! `width`/`height` traits (`TileText::MakeNode`), which other tiles copy.
//!
//! Rules kept from the original:
//! * each character advances by `trunc(glyph width + spacing)`;
//! * a tab advances to the next multiple of 75;
//! * a space marks a break; a line wider than the wrap width breaks at the
//!   last space (the space is dropped), or without one is hyphenated before
//!   the current character;
//! * `'\n'` starts a new line; at `wrap_lines` lines the text is cut;
//! * empty text is laid out as a single space;
//! * width = widest line; height = tallest glyph + pitch × (lines − 1), where
//!   pitch = the font's base line (file number 0) + `FontManager::GetLinePadding`
//!   (4 for fonts 2 and 6, 6 for font 3, 2 for font 7, else 0). Two sources
//!   agree: nv-rs font.rs (exe) and NVForever docs/spec-notes/fonts.md §3.1
//!   ([observed] heights/pitches of fonts 1-8 read back from the original).

/// Per-font glyph metrics supplied by whichever renderer owns the fonts
/// (VFN1 on the Vita and in `fnv-bake menu-shot`). Fonts are 1-based like
/// the XML `font` trait.
pub trait TextMeasure {
    /// `glyph width + spacing` for a Latin-1 code (not yet truncated).
    fn advance(&self, font: u8, code: u8) -> Option<f32>;
    /// The tallest glyph picture (a one-line text's height).
    fn tallest_glyph(&self, font: u8) -> Option<f32>;
    /// The font file's base line (its number 0).
    fn base_line(&self, font: u8) -> Option<f32>;
}

/// c-274 knob: font size factor for the Vita (measure + draw; boxes follow). Owner:
/// keep the original 1:1 proportion → 1.0.
pub const UI_TEXT_DPI: f32 = 1.0;

/// `FontManager::GetLinePadding`.
pub fn line_padding(font: u8) -> f32 {
    match font { 2 | 6 => 4.0, 3 => 6.0, 7 => 2.0, _ => 0.0 }
}

/// Distance between two lines of `font`.
pub fn line_pitch(font: u8, base_line: f32) -> f32 { base_line + line_padding(font) }

fn glyph_advance(measure: &dyn TextMeasure, font: u8, code: u8) -> f64 {
    measure.advance(font, code).map_or(0.0, |value| (value as f64).trunc())
}

/// Break `text` into lines as `Font::PrepText` does: returns each line's text
/// (a hyphen appended where a word was split) and its width. `limit` 0 = none.
pub fn break_lines(
    measure: &dyn TextMeasure,
    font: u8,
    text: &str,
    limit: f64,
    max_lines: usize,
) -> Vec<(String, f64)> {
    let limit = if limit.is_finite() && limit > 0.0 { limit.trunc() } else { 999_999.0 };
    let max_lines = max_lines.max(1);
    let hyphen = glyph_advance(measure, font, b'-');
    let mut out: Vec<(String, f64)> = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut width = 0.0f64;
        // (byte index of the last space in `line`, width before it)
        let mut last_space: Option<(usize, f64)> = None;
        let mut after_space = 0.0f64;
        for ch in paragraph.chars() {
            let code = if (ch as u32) <= 0xff { ch as u32 as u8 } else { b'?' };
            let advance = if code == b'\t' {
                let remainder = width.rem_euclid(75.0);
                if remainder == 0.0 { 75.0 } else { 75.0 - remainder }
            } else {
                glyph_advance(measure, font, code)
            };
            if code == b' ' {
                last_space = Some((line.len(), width));
                after_space = 0.0;
                line.push(ch);
                width += advance;
                continue;
            }
            if width + advance > limit && width > 0.0 {
                match last_space.take() {
                    Some((at, before)) => {
                        let rest = line[at + 1..].to_owned();
                        line.truncate(at);
                        out.push((std::mem::replace(&mut line, rest), before));
                        width = after_space;
                    }
                    None => {
                        line.push('-');
                        out.push((std::mem::take(&mut line), width + hyphen));
                        width = 0.0;
                    }
                }
                after_space = 0.0;
                if out.len() >= max_lines { return out; }
            }
            line.push(ch);
            width += advance;
            after_space += advance;
        }
        out.push((line, width));
        if out.len() >= max_lines { break; }
    }
    out
}

/// The text as the engine lays it out, wrapped at `wrap_width` (line breaks
/// inserted). `None` when nothing changes (no wrap width, unknown font, or it fits).
pub fn wrap_text(measure: &dyn TextMeasure, font: u8, text: &str, wrap_width: f32) -> Option<String> {
    if !(wrap_width.is_finite() && wrap_width > 0.0) { return None; }
    measure.base_line(font)?;
    let lines = break_lines(measure, font, text, wrap_width as f64, usize::MAX);
    if lines.len() <= text.split('\n').count() { return None; }
    Some(lines.into_iter().map(|(line, _)| line).collect::<Vec<_>>().join("\n"))
}

/// Lay out `text` and return (widest line, height). `None` for a font the
/// measure does not know.
pub fn layout_size(
    measure: &dyn TextMeasure,
    font: f64,
    text: &str,
    wrap_width: f64,
    wrap_lines: f64,
) -> Option<(f64, f64)> {
    let font = if font.is_finite() && font >= 1.0 { font.trunc().min(255.0) as u8 } else { 1 };
    let tallest = measure.tallest_glyph(font)? as f64;
    let pitch = line_pitch(font, measure.base_line(font)?) as f64;
    let max_lines = if wrap_lines.is_finite() && wrap_lines >= 1.0 { wrap_lines.trunc() as usize } else { usize::MAX };
    let text = if text.is_empty() { " " } else { text };
    let lines = break_lines(measure, font, text, wrap_width, max_lines);
    let widest = lines.iter().map(|(_, width)| *width).fold(0.0f64, f64::max);
    Some((widest, (tallest + pitch * lines.len().saturating_sub(1) as f64).round()))
}

/// Wrap any menu environment and add engine text sizes from `measure`.
pub struct MeasuredEnvironment<'a> {
    pub base: &'a dyn crate::menu_eval::MenuEnvironment,
    pub measure: &'a dyn TextMeasure,
}

impl crate::menu_eval::MenuEnvironment for MeasuredEnvironment<'_> {
    fn resolve_game_string(&self, entity: &str) -> Option<String> { self.base.resolve_game_string(entity) }
    fn io_trait(&self, trait_name: &str) -> Option<crate::menu_eval::MenuValue> { self.base.io_trait(trait_name) }
    fn screen_trait(&self, trait_name: &str) -> Option<crate::menu_eval::MenuValue> { self.base.screen_trait(trait_name) }
    fn named_menu_trait(&self, menu_name: &str, trait_name: &str) -> Option<crate::menu_eval::MenuValue> {
        self.base.named_menu_trait(menu_name, trait_name)
    }
    fn random_integer(&self, upper_exclusive: u32) -> Option<u32> { self.base.random_integer(upper_exclusive) }
    fn template_instances(&self, menu_path: &str) -> Vec<crate::menu_eval::TemplateInstance> {
        self.base.template_instances(menu_path)
    }
    fn text_size(&self, font: f64, text: &str, wrap_width: f64, wrap_lines: f64) -> Option<(f64, f64)> {
        layout_size(self.measure, font, text, wrap_width, wrap_lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every glyph 10.6 wide (advance 10), '-' 4, line height 20.
    struct Fixed;
    impl TextMeasure for Fixed {
        fn advance(&self, font: u8, code: u8) -> Option<f32> {
            (font == 1).then_some(if code == b'-' { 4.0 } else { 10.6 })
        }
        fn tallest_glyph(&self, font: u8) -> Option<f32> { (font == 1).then_some(20.0) }
        fn base_line(&self, font: u8) -> Option<f32> { (font == 1).then_some(20.0) }
    }

    #[test]
    fn single_line_uses_truncated_advances() {
        assert_eq!(layout_size(&Fixed, 1.0, "ITEMS", 0.0, 0.0), Some((50.0, 20.0)));
    }

    #[test]
    fn empty_text_measures_as_one_space_and_unknown_font_is_none() {
        assert_eq!(layout_size(&Fixed, 1.0, "", 0.0, 0.0), Some((10.0, 20.0)));
        assert_eq!(layout_size(&Fixed, 3.0, "A", 0.0, 0.0), None);
    }

    #[test]
    fn wraps_at_the_last_space_and_counts_lines() {
        // "AAA BBB" = 70 wide; wrap at 50 → "AAA" (30) / "BBB" (30).
        assert_eq!(layout_size(&Fixed, 1.0, "AAA BBB", 50.0, 0.0), Some((30.0, 40.0)));
        // newline + cut at one line
        assert_eq!(layout_size(&Fixed, 1.0, "AB\nABCD", 0.0, 0.0), Some((40.0, 40.0)));
        assert_eq!(layout_size(&Fixed, 1.0, "AB\nABCD", 0.0, 1.0), Some((20.0, 20.0)));
    }

    /// NVForever fonts.md §3.1 [observed]: two-line heights 76 (font 6: tallest 38,
    /// base 34 + padding 4) and 80 (font 7: tallest 42, base 36 + padding 2).
    #[test]
    fn line_pitch_adds_the_engine_padding() {
        struct Vanilla;
        impl TextMeasure for Vanilla {
            fn advance(&self, _font: u8, _code: u8) -> Option<f32> { Some(10.0) }
            fn tallest_glyph(&self, font: u8) -> Option<f32> { Some(if font == 6 { 38.0 } else { 42.0 }) }
            fn base_line(&self, font: u8) -> Option<f32> { Some(if font == 6 { 34.0 } else { 36.0 }) }
        }
        assert_eq!(layout_size(&Vanilla, 6.0, "A\nB", 0.0, 0.0).map(|s| s.1), Some(76.0));
        assert_eq!(layout_size(&Vanilla, 7.0, "A\nB", 0.0, 0.0).map(|s| s.1), Some(80.0));
        assert_eq!(layout_size(&Vanilla, 7.0, "A\nB\nC", 0.0, 0.0).map(|s| s.1), Some(118.0));
    }

    #[test]
    fn wrap_text_inserts_the_same_breaks_the_size_counts() {
        assert_eq!(wrap_text(&Fixed, 1, "AAA BBB", 50.0).as_deref(), Some("AAA\nBBB"));
        assert_eq!(wrap_text(&Fixed, 1, "AAAAAA", 35.0).as_deref(), Some("AAA-\nAAA"));
        assert_eq!(wrap_text(&Fixed, 1, "AB", 50.0), None);
        assert_eq!(wrap_text(&Fixed, 1, "AAA BBB", 0.0), None);
    }

    #[test]
    fn hyphenates_a_word_without_spaces() {
        // 6 chars at wrap 35: "AAA-" / "AAA"
        assert_eq!(layout_size(&Fixed, 1.0, "AAAAAA", 35.0, 0.0), Some((34.0, 40.0)));
    }
}
