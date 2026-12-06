//! The code page of the game's text (NVForever's `fnv_util::text`): Windows-1252 for an
//! English copy, 1251 for a Russian one, 936 (GBK) for a simplified Chinese translation.
//! `nvv-cooker` chooses it once for a cook, gives it to its tools in `NVF_CODE_PAGE` and
//! writes it in the cooked folder ([`FILE`]), where the Vita reads it at the start: the
//! cooked text is UTF-8, and a character is drawn with the glyph at its code in that page
//! (or, for a Chinese character, from the cooked CJK glyphs, [`crate::cjk`]).

use fnv_util::text::CodePage;
use std::path::Path;

/// The cooked folder's file naming the code page (its number).
pub const FILE: &str = "codepage.txt";

/// Sets this process's code page from `NVF_CODE_PAGE` (a cook tool: the cooker sets it);
/// the page set, Windows-1252 when none is given.
pub fn from_env() -> CodePage {
    let page = fnv_util::text::configured(None).ok().flatten().unwrap_or_default();
    fnv_util::text::set_code_page(page);
    page
}

/// Sets this process's code page from a cooked folder's [`FILE`]; Windows-1252 when there
/// is none (a cook made before the file, an English copy).
pub fn from_cooked(dir: &Path) -> CodePage {
    let page = std::fs::read_to_string(dir.join(FILE)).ok().and_then(|t| CodePage::from_name(t.trim())).unwrap_or_default();
    fnv_util::text::set_code_page(page);
    page
}

/// Writes the code page into a cooked folder.
pub fn write(dir: &Path, page: CodePage) -> std::io::Result<()> {
    std::fs::write(dir.join(FILE), format!("{}\n", page.number()))
}

/// The single-byte code (the interface fonts' glyph) of a character in this process's code
/// page; None for one it lacks (every character past ASCII in 936: a Chinese character is
/// drawn from [`crate::cjk`]).
pub fn single_byte(c: char) -> Option<u8> {
    fnv_util::text::code_page().code_of(c)
}

/// Whether a line may break before or after `c` with no space: a Chinese, Japanese or Korean
/// character (their text has no spaces between words).
pub fn breaks_alone(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F)
}

/// What may not start a line: closing marks and the stops and commas of CJK text.
fn closes(c: char) -> bool {
    matches!(c, '，' | '。' | '、' | '！' | '？' | '：' | '；' | '）' | '》' | '」' | '』' | '】' | '”' | '’' | '…' | '·' | ',' | '.' | '!' | '?' | ':' | ';' | ')')
}

/// `text` cut where a line may break: its words, and each CJK character alone (the marks
/// that close a phrase kept with what they close); each with whether a space stood before it.
pub fn pieces(text: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    let mut word = String::new();
    let mut space = false;
    let flush = |out: &mut Vec<(bool, String)>, word: &mut String, space: &mut bool| {
        if !word.is_empty() {
            out.push((*space, std::mem::take(word)));
            *space = false;
        }
    };
    for c in text.chars() {
        if c.is_whitespace() {
            flush(&mut out, &mut word, &mut space);
            space = true;
        } else if breaks_alone(c) {
            flush(&mut out, &mut word, &mut space);
            match out.last_mut() {
                Some(last) if closes(c) && !space => last.1.push(c),
                _ => {
                    out.push((space, c.to_string()));
                    space = false;
                }
            }
        } else if closes(c) && word.is_empty() && !space && out.last().is_some_and(|l| l.1.chars().last().is_some_and(breaks_alone)) {
            out.last_mut().expect("a piece").1.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut out, &mut word, &mut space);
    out
}

/// Lines of `pieces` no wider than `width` by `measure` (a piece wider than it alone on a
/// line).
pub fn wrap(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for (space, p) in pieces(text) {
        let next = if cur.is_empty() {
            p.clone()
        } else if space {
            format!("{cur} {p}")
        } else {
            format!("{cur}{p}")
        };
        if !cur.is_empty() && measure(&next) > width {
            lines.push(std::mem::replace(&mut cur, p));
        } else {
            cur = next;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// A plugin's zero-terminated text in this process's code page.
pub fn decode_z(bytes: &[u8]) -> String {
    fnv_util::text::decode_z(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_page_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("nvv-codepage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(from_cooked(&dir), CodePage::Windows1252);
        write(&dir, CodePage::Windows936).unwrap();
        assert_eq!(from_cooked(&dir), CodePage::Windows936);
        // GBK: 中文 is D6 D0 CE C4.
        assert_eq!(decode_z(&[0xD6, 0xD0, 0xCE, 0xC4, 0, 0x41]), "中文");
        assert_eq!(single_byte('A'), Some(b'A'));
        assert_eq!(single_byte('中'), None);
        write(&dir, CodePage::Windows1251).unwrap();
        assert_eq!(from_cooked(&dir), CodePage::Windows1251);
        assert_eq!(decode_z(&[0xCF, 0xF0, 0xE8]), "При");
        assert_eq!(single_byte('П'), Some(0xCF));
        fnv_util::text::set_code_page(CodePage::Windows1252);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lines_break_between_chinese_characters() {
        let p = pieces("你好，世界。 New Vegas!");
        let words: Vec<&str> = p.iter().map(|(_, w)| w.as_str()).collect();
        assert_eq!(words, ["你", "好，", "世", "界。", "New", "Vegas!"]);
        assert!(p[4].0 && p[5].0 && !p[1].0);
        // A character a unit wide: five to a line, the comma kept with its character.
        let lines = wrap("你好，世界和平 ok", 5.0, |s| s.chars().filter(|&c| c != '，').count() as f32);
        assert_eq!(lines, ["你好，世界和", "平 ok"]);
        // Plain words as before.
        assert_eq!(wrap("a bb ccc", 4.0, |s| s.len() as f32), ["a bb", "ccc"]);
    }
}
