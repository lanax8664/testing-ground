//! nvv-cjkfont: draws the Chinese characters a translated cook's text uses into
//! `ui/fonts/cjk.bin` (nvv_cooked::cjk), from a font of this PC: the game's interface fonts
//! have 256 glyphs and none of them is a Chinese character, so without it a translation's
//! text is drawn blank on the Vita. Only when the cook's code page is 936 (GBK, simplified
//! Chinese; `NVF_CODE_PAGE`, set by nvv-cooker); for any other it leaves no file.
//!
//! Usage: nvv-cjkfont <Data folder> <cooked folder> <plugins...>
//!
//! The characters: every text of the plugins (a subrecord that reads as one string in the
//! code page) past ASCII, and the game's credits; the font: `NVV_CJK_FONT`, else Microsoft
//! YaHei, SimHei or SimSun from Windows' fonts (NVForever's fonts.md §2.3 names the same),
//! else the Noto Sans CJK or WenQuanYi of a Linux PC. The picture is made from that font for
//! the player's own cook, like the rest of it, and is not shared.

use fnv_esm::Plugin;
use fnv_util::text::CodePage;
use nvv_cooked::cjk::{Atlas, Mask};
use std::collections::BTreeSet;
use std::path::PathBuf;
use swash::scale::{Render, ScaleContext, Source};
use swash::FontRef;

/// The picture's width; its height grows to [`MAX_HEIGHT`] (the Vita's largest texture).
const WIDTH: u32 = 2048;
const MAX_HEIGHT: u32 = 2048;
/// The line heights tried, the largest first, until every character fits.
const LINES: [f32; 5] = [36.0, 32.0, 28.0, 24.0, 20.0];
/// Marks Chinese text uses that a translation may leave out of the sample: drawn always.
const ALWAYS: &str = "，。、！？：；“”‘’（）《》〈〉【】「」『』…—·～￥％＋－＝０１２３４５６７８９";

fn main() {
    let page = nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: nvv-cjkfont <Data folder> <cooked folder> <plugins...>");
        std::process::exit(2);
    }
    let (data, out) = (PathBuf::from(&args[0]), PathBuf::from(&args[1]));
    let file = out.join(nvv_cooked::cjk::FILE);
    if page != CodePage::Windows936 {
        let _ = std::fs::remove_file(&file);
        println!("CJK glyphs: not needed (the text is {page})");
        return;
    }
    let mut chars: BTreeSet<char> = ALWAYS.chars().collect();
    for name in &args[2..] {
        let Ok(p) = Plugin::open(data.join(name)) else {
            println!("{name}: not read");
            continue;
        };
        let before = chars.len();
        fnv_esm::raw::visit_records(p.nodes.get(1..).unwrap_or_default(), &mut |r, _| {
            // The landscape and navmeshes hold no text and most of the bytes.
            if matches!(&r.header.sig, b"LAND" | b"NAVM" | b"NAVI") {
                return;
            }
            let _ = r.visit_subrecords(|_, d| text_chars(d, &mut chars));
        });
        println!("{name}: {} characters", chars.len() - before);
    }
    if let Ok(b) = std::fs::read(data.join("Credits.txt")) {
        chars.extend(fnv_util::text::decode(&b).chars().filter(|&c| needs_glyph(c)));
    }
    let Some((path, bytes)) = font_file() else {
        eprintln!("no Chinese font found on this PC (Microsoft YaHei, SimHei or SimSun); NVV_CJK_FONT names one");
        std::process::exit(1);
    };
    let Some(font) = FontRef::from_index(&bytes, 0) else {
        eprintln!("{}: not a font this reads", path.display());
        std::process::exit(1);
    };
    println!("font {} for {} characters", path.display(), chars.len());
    let mut context = ScaleContext::new();
    for line in LINES {
        let masks: Vec<Mask> = chars.iter().filter_map(|&c| draw(font, &mut context, c, line)).collect();
        let missing = chars.len() - masks.len();
        if let Some(atlas) = Atlas::pack(line, masks, WIDTH, MAX_HEIGHT) {
            std::fs::create_dir_all(file.parent().expect("ui/fonts")).expect("ui/fonts");
            let mut w = std::io::BufWriter::new(std::fs::File::create(&file).expect("cjk.bin"));
            atlas.write(&mut w).expect("cjk.bin");
            println!("CJK glyphs: {} at {line} px a line in {}x{} ({missing} the font lacks)", atlas.glyphs.len(), atlas.width, atlas.height);
            return;
        }
        println!("  {line} px a line: too many for one picture; smaller");
    }
    eprintln!("the characters do not fit one picture even at {} px", LINES[LINES.len() - 1]);
    std::process::exit(1);
}

/// Whether a character needs a drawn glyph: past ASCII, with no single-byte code in 936.
fn needs_glyph(c: char) -> bool {
    !c.is_control() && nvv_cooked::text::single_byte(c).is_none()
}

/// The characters of a subrecord that is one string (text, then its zero) in the code page.
fn text_chars(d: &[u8], chars: &mut BTreeSet<char>) {
    let Some((&0, text)) = d.split_last() else { return };
    if text.is_empty() || text.contains(&0) || text.is_ascii() {
        return;
    }
    let Some(s) = CodePage::Windows936.decode_strict(text) else { return };
    if s.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return;
    }
    chars.extend(s.chars().filter(|&c| needs_glyph(c)));
}

/// The font: `NVV_CJK_FONT`, else the first of the usual Chinese fonts that reads.
fn font_file() -> Option<(PathBuf, Vec<u8>)> {
    let mut paths: Vec<PathBuf> = std::env::var_os("NVV_CJK_FONT").map(PathBuf::from).into_iter().collect();
    let windows = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    paths.extend(["msyh.ttc", "msyh.ttf", "simhei.ttf", "simsun.ttc"].iter().map(|f| windows.join("Fonts").join(f)));
    paths.extend(
        [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        ]
        .iter()
        .map(PathBuf::from),
    );
    paths.into_iter().find_map(|p| std::fs::read(&p).ok().filter(|b| FontRef::from_index(b, 0).is_some()).map(|b| (p, b)))
}

/// One character drawn for a line `line` pixels high: the face's ascender and descender fit
/// in the line (as NVForever's fallback sets them on the game's line).
fn draw(font: FontRef<'_>, context: &mut ScaleContext, c: char, line: f32) -> Option<Mask> {
    let id = font.charmap().map(c);
    if id == 0 {
        return None;
    }
    let m = font.metrics(&[]);
    let span = m.ascent.abs() + m.descent.abs();
    if span == 0.0 || m.units_per_em == 0 {
        return None;
    }
    let ppem = line * f32::from(m.units_per_em) / span;
    let advance = font.glyph_metrics(&[]).scale(ppem).advance_width(id);
    let mut scaler = context.builder(font).size(ppem).hint(true).build();
    let Some(image) = Render::new(&[Source::Outline]).render(&mut scaler, id) else {
        // A fullwidth space: an advance and no ink.
        return c.is_whitespace().then(|| Mask { ch: c, w: 0, h: 0, left: 0, top: 0, advance, alpha: Vec::new() });
    };
    let p = image.placement;
    if p.width > 255 || p.height > 255 || image.data.len() < (p.width * p.height) as usize {
        return None;
    }
    Some(Mask { ch: c, w: p.width as u16, h: p.height as u16, left: p.left as i16, top: p.top as i16, advance, alpha: image.data[..(p.width * p.height) as usize].to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_strings_count() {
        let mut chars = BTreeSet::new();
        // 中文 in GBK, then its zero.
        text_chars(&[0xD6, 0xD0, 0xCE, 0xC4, 0], &mut chars);
        // Not a string: no zero at the end, or bytes after the first zero.
        text_chars(&[0xB0, 0xA1], &mut chars);
        text_chars(&[0xB0, 0xA1, 0, 0xB0, 0xA2, 0], &mut chars);
        // ASCII needs none.
        text_chars(b"Doc Mitchell\0", &mut chars);
        assert_eq!(chars.into_iter().collect::<String>(), "中文");
    }

    /// A font of this PC drawn into a picture (Windows with its Chinese fonts).
    #[test]
    #[ignore]
    fn draws_from_a_windows_font() {
        let (_, bytes) = font_file().expect("a Chinese font");
        let font = FontRef::from_index(&bytes, 0).unwrap();
        let mut context = ScaleContext::new();
        let masks: Vec<Mask> = "中文，汉字".chars().filter_map(|c| draw(font, &mut context, c, 32.0)).collect();
        assert_eq!(masks.len(), 5);
        assert!(masks.iter().all(|m| m.advance > 10.0 && m.h > 0));
        let atlas = Atlas::pack(32.0, masks, 256, 256).unwrap();
        assert!(atlas.glyph('汉').is_some());
    }
}
