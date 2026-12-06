//! nvv-loading: the game's loading screens for the Vita, from the player's install: the
//! loading pictures (`textures\interface\loading\loading_desktopNN.dds`), the symbol that
//! turns while the game loads (`glow_loading_VDSGSymbol.dds`, the loading menu's image, as
//! `menus\loading_menu.xml` names it) and the loading screens' texts (LSCR `DESC`).
//!
//! Usage: nvv-loading <Data dir> <cooked dir> [--menu <schema dir>] <plugin>...
//! Writes <cooked dir>/ui/loading/: `screenNN.dds`, `icon.dds`, `tips.txt` (a text a line).
//!
//! With `--menu`, also the main menu's own art in <cooked dir>/ui/menu/, as the original's
//! start menu has it (`menus\options\start_menu.xml`): `slideNN.dds`, the pictures of the
//! loading screens flagged Displays In Main Menu (`fnv_world::loadscreen::main_menu_pictures`,
//! NVForever loading-screens.md §5), `title.dds` (`textures\interface\main\main_title.dds`,
//! its `main_title` image) and `theme.mp3`, the track `Fallout_default.ini` names
//! (`SMainMenuMusicTrack=special\maintitle.mp3`, under `Data\Music`).

use fnv_esm::{LoadOrder, Plugin};

/// The items' pictures the container and barter menus show for the chosen row (NVForever
/// barter-menu.md §2: a 256 × 256 picture, the item's `ICON`): every item record's `ICON`
/// (the last definition winning), each picture written once as `<dir>/<n>.dds`, and
/// `<dir>/index.txt`, a line `<FormID hex> <n>` an item. Also the Pip-Boy STATS lists'
/// pictures and words (NVForever pipboy.md §5.1: AVIF and PERK `FULL`, `ICON`, `DESC`)
/// into `<dir>/stats.txt`, a line `<AVIF|PERK>\t<name>\t<n or ->\t<description>` a record
/// (its line breaks written `\n`).
fn cook_icons(vfs: &fnv_vfs::Vfs, lo: &LoadOrder, dir: &std::path::Path) {
    const ITEMS: [&[u8; 4]; 12] = [b"ALCH", b"AMMO", b"ARMO", b"BOOK", b"CCRD", b"CHIP", b"CMNY", b"IMOD", b"KEYM", b"MISC", b"NOTE", b"WEAP"];
    std::fs::create_dir_all(dir).expect("ui/icons");
    let text_of = |d: &[u8]| nvv_cooked::text::decode_z(d).trim().to_string();
    let mut icon_of: std::collections::BTreeMap<u32, Option<String>> = Default::default();
    let mut named: std::collections::BTreeMap<u32, (&'static str, String, Option<String>, String)> = Default::default();
    for (pi, p) in lo.plugins.iter().enumerate() {
        fnv_esm::raw::visit_records(&p.nodes[1..], &mut |r: &fnv_esm::Record, _stack: &[&fnv_esm::GroupHeader]| {
            let stat = match &r.header.sig {
                b"AVIF" => Some("AVIF"),
                b"PERK" => Some("PERK"),
                b"REPU" => Some("REPU"),
                _ => None,
            };
            if stat.is_none() && !ITEMS.iter().any(|s| **s == r.header.sig) {
                return;
            }
            let Some(id) = lo.to_global(pi, r.header.form_id) else { return };
            let Ok(subs) = r.subrecords() else { return };
            let icon = subs.iter().find(|s| &s.sig == b"ICON").map(|s| text_of(&s.data).to_ascii_lowercase().replace('/', "\\")).filter(|i| !i.is_empty());
            match stat {
                Some(kind) => {
                    let full = subs.iter().find(|s| &s.sig == b"FULL").map(|s| text_of(&s.data)).unwrap_or_default();
                    let desc = subs.iter().find(|s| &s.sig == b"DESC").map(|s| text_of(&s.data)).unwrap_or_default();
                    named.insert(id, (kind, full, icon, desc));
                }
                None => {
                    icon_of.insert(id, icon);
                }
            }
        });
    }
    let mut written: std::collections::HashMap<String, Option<usize>> = Default::default();
    let (mut pictures, mut bytes_total) = (0usize, 0usize);
    let mut picture = |icon: &str| -> Option<usize> {
        if let Some(n) = written.get(icon) {
            return *n;
        }
        let path = format!("textures\\{}", icon.trim_start_matches("textures\\"));
        let n = match vfs.read(&path) {
            Some(Ok(b)) => {
                std::fs::write(dir.join(format!("{pictures}.dds")), &b).expect("icon");
                bytes_total += b.len();
                pictures += 1;
                Some(pictures - 1)
            }
            _ => None,
        };
        written.insert(icon.to_string(), n);
        n
    };
    let mut index = String::new();
    let mut missing = 0;
    for (id, icon) in &icon_of {
        let Some(icon) = icon else { continue };
        match picture(icon) {
            Some(n) => index.push_str(&format!("{id:08X} {n}\n")),
            None => missing += 1,
        }
    }
    std::fs::write(dir.join("index.txt"), &index).expect("icons index");
    let mut stats = String::new();
    let mut stat_pictures = 0;
    for (kind, full, icon, desc) in named.values() {
        if full.is_empty() {
            continue;
        }
        let n = icon.as_deref().and_then(&mut picture);
        stat_pictures += usize::from(n.is_some());
        let desc = desc.replace("\r\n", "\n").replace('\n', "\\n").replace('\t', " ");
        stats.push_str(&format!("{kind}\t{}\t{}\t{desc}\n", full.replace('\t', " "), n.map_or("-".to_string(), |n| n.to_string())));
    }
    // The karma's five pictures [NVForever pipboy.md, General: `karma_evil`, `_bad`,
    // `_neutral`, `_good`, `_saintly`; engine stats::karma_picture's folder].
    for k in ["karma_evil", "karma_bad", "karma_neutral", "karma_good", "karma_saintly"] {
        let n = picture(&format!("interface\\icons\\pipboyimages\\karma icons\\{k}.dds"));
        stat_pictures += usize::from(n.is_some());
        stats.push_str(&format!("KARMA\t{k}\t{}\t\n", n.map_or("-".to_string(), |n| n.to_string())));
    }
    std::fs::write(dir.join("stats.txt"), &stats).expect("stats words");
    println!("item pictures: {} items, {pictures} pictures ({:.1} MiB), {missing} items' pictures missing", index.lines().count(), bytes_total as f64 / 1048576.0);
    println!("STATS pictures and words: {} AVIF and PERK records, {stat_pictures} with a picture", stats.lines().count());
}

/// Cuts pictures out of the shared atlas (`textures\interface\interfaceshared.tai`: a line
/// a picture, its file name, then the atlas's file, a number, a type, the left and top, a
/// depth and the width and height as parts of the atlas [documented: the file's heading;
/// NVForever interface.rs `atlas_index`]) into `<dir>/<out>.rgba`. How many were written.
fn cut_atlas_pieces(vfs: &fnv_vfs::Vfs, dir: &std::path::Path, pieces: &[(&str, &str)]) -> usize {
    cut_atlas_from(vfs, dir, pieces, None, 1)
}

/// As [`cut_atlas_pieces`], the atlas's picture read from `given` instead when there is one
/// (a mod's copy of it, of any size: the `.tai` gives parts of it), each piece `shrink`
/// times smaller (box-averaged).
fn cut_atlas_from(vfs: &fnv_vfs::Vfs, dir: &std::path::Path, pieces: &[(&str, &str)], given: Option<&[u8]>, shrink: u32) -> usize {
    let Some(Ok(tai)) = vfs.read("textures\\interface\\interfaceshared.tai") else {
        println!("  missing: textures\\interface\\interfaceshared.tai");
        return 0;
    };
    let tai = String::from_utf8_lossy(&tai);
    let mut written = 0;
    for (name, out) in pieces {
        let Some(line) = tai.lines().map(str::trim).find(|l| l.split(['\\', '/', '\t', ' ']).any(|p| p.eq_ignore_ascii_case(name))) else {
            println!("  not in the atlas: {name}");
            continue;
        };
        let Some((_, rest)) = line.split_once(char::is_whitespace) else { continue };
        let f: Vec<&str> = rest.split(',').map(str::trim).collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok());
        let (Some(atlas), Some(x), Some(y), Some(w), Some(h)) = (f.first(), num(3), num(4), num(6), num(7)) else { continue };
        let bytes = match given {
            Some(b) => b.to_vec(),
            None => match vfs.read(&format!("textures\\interface\\{}", atlas.to_ascii_lowercase())) {
                Some(Ok(b)) => b,
                _ => {
                    println!("  missing atlas: {atlas}");
                    continue;
                }
            },
        };
        let Ok(hd) = fnv_dds::DdsHeader::parse(&bytes) else { continue };
        let Ok(format) = hd.format() else { continue };
        let (aw, ah) = hd.level_dims(0);
        let Some(src) = bytes.get(hd.data_offset()..hd.data_offset() + format.level_size(aw, ah)) else { continue };
        let rgba = match format.block_bytes() {
            Some(_) => fnv_dds::decode_blocks(format, aw, ah, src),
            None => fnv_dds::to_rgba8(format, src),
        };
        let Some(rgba) = rgba else { continue };
        let (px, py) = ((x * aw as f32).round() as u32, (y * ah as f32).round() as u32);
        let (pw, ph) = ((w * aw as f32).round() as u32, (h * ah as f32).round() as u32);
        let (pw, ph) = (pw.min(aw.saturating_sub(px)), ph.min(ah.saturating_sub(py)));
        let k = shrink.max(1);
        let (ow, oh) = (pw / k, ph / k);
        let mut out_bytes = Vec::with_capacity(8 + (ow * oh * 4) as usize);
        out_bytes.extend_from_slice(&ow.to_le_bytes());
        out_bytes.extend_from_slice(&oh.to_le_bytes());
        for oy in 0..oh {
            for ox in 0..ow {
                let mut sum = [0u32; 4];
                for dy in 0..k {
                    for dx in 0..k {
                        let s = (((py + oy * k + dy) * aw + px + ox * k + dx) * 4) as usize;
                        for (c, v) in sum.iter_mut().enumerate() {
                            *v += u32::from(rgba[s + c]);
                        }
                    }
                }
                out_bytes.extend(sum.iter().map(|v| (v / (k * k)) as u8));
            }
        }
        let (pw, ph) = (ow, oh);
        std::fs::write(dir.join(format!("{out}.rgba")), &out_bytes).expect("atlas piece");
        println!("  {name}: {pw} x {ph} from {atlas}");
        written += 1;
    }
    written
}

/// RGBA texels `k` times smaller, box-averaged: (width, height, texels).
fn shrink_rgba(px: &[u8], w: usize, h: usize, k: usize) -> (usize, usize, Vec<u8>) {
    let k = k.max(1);
    let (ow, oh) = (w / k, h / k);
    let mut out = Vec::with_capacity(ow * oh * 4);
    for oy in 0..oh {
        for ox in 0..ow {
            let mut sum = [0u32; 4];
            for dy in 0..k {
                for dx in 0..k {
                    let s = ((oy * k + dy) * w + ox * k + dx) * 4;
                    for (c, v) in sum.iter_mut().enumerate() {
                        *v += u32::from(px[s + c]);
                    }
                }
            }
            out.extend(sum.iter().map(|v| (*v / (k * k) as u32) as u8));
        }
    }
    (ow, oh, out)
}

/// A bumper's button (a frame with a letter and a digit in it, "L1") as the letter alone,
/// centred in the frame: the frame's inside found on the middle row (where the frame's sides
/// stop), the marks inside it split into runs of columns (the letter, then the digit), all
/// cleared and the letter's run put back in the middle. False when it is not that shape.
fn only_first_letter(px: &mut [u8], w: usize, h: usize) -> bool {
    let a = |px: &[u8], x: usize, y: usize| px[(y * w + x) * 4 + 3];
    let solid = 128;
    let mid = h / 2;
    // The frame's sides on the middle row: the first solid run from each end.
    let Some(l0) = (0..w).find(|&x| a(px, x, mid) >= solid) else { return false };
    let Some(l1) = (l0..w).find(|&x| a(px, x, mid) < solid) else { return false };
    let Some(r0) = (0..w).rev().find(|&x| a(px, x, mid) >= solid) else { return false };
    let Some(r1) = (0..=r0).rev().find(|&x| a(px, x, mid) < solid) else { return false };
    // Its top and bottom in the middle column.
    let cx = (l1 + r1) / 2;
    let Some(t0) = (0..h).find(|&y| a(px, cx, y) >= solid) else { return false };
    let Some(t1) = (t0..h).find(|&y| a(px, cx, y) < solid) else { return false };
    let Some(b0) = (0..h).rev().find(|&y| a(px, cx, y) >= solid) else { return false };
    let Some(b1) = (0..=b0).rev().find(|&y| a(px, cx, y) < solid) else { return false };
    // The inside, kept clear of the frame's own glow.
    let pad = 6;
    let (x0, x1, y0, y1) = (l1 + pad, r1.saturating_sub(pad), t1 + pad, b1.saturating_sub(pad));
    if x0 >= x1 || y0 >= y1 {
        return false;
    }
    let marked = |px: &[u8], x: usize| (y0..=y1).any(|y| a(px, x, y) > 40);
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut x = x0;
    while x <= x1 {
        if marked(px, x) {
            let s = x;
            while x <= x1 && marked(px, x) {
                x += 1;
            }
            runs.push((s, x - 1));
        }
        x += 1;
    }
    // The frame's glow reaching in at either side is no mark.
    runs.retain(|&(s, e)| s > x0 && e < x1 && e - s >= 3);
    if runs.len() < 2 {
        return false;
    }
    let (s, e) = runs[0];
    let glyph: Vec<u8> = (y0..=y1).flat_map(|y| px[(y * w + s) * 4..(y * w + e + 1) * 4].to_vec()).collect();
    let gw = e + 1 - s;
    for y in y0..=y1 {
        for x in x0..=x1 {
            px[(y * w + x) * 4 + 3] = 0;
        }
    }
    let nx = (x0 + x1 + 1) / 2 - gw / 2;
    for (row, y) in (y0..=y1).enumerate() {
        let d = (y * w + nx) * 4;
        px[d..d + gw * 4].copy_from_slice(&glyph[row * gw * 4..(row + 1) * gw * 4]);
    }
    true
}

/// Writes a picture as `<name>.rgba`: width and height as little-endian u32s, the texels.
fn write_rgba(path: &std::path::Path, w: usize, h: usize, px: &[u8]) {
    let mut out = Vec::with_capacity(8 + px.len());
    out.extend((w as u32).to_le_bytes());
    out.extend((h as u32).to_le_bytes());
    out.extend_from_slice(px);
    std::fs::write(path, out).expect("pad button");
}

fn read_rgba(path: &std::path::Path) -> Option<(usize, usize, Vec<u8>)> {
    let b = std::fs::read(path).ok()?;
    let (w, h) = (u32::from_le_bytes(b.get(0..4)?.try_into().ok()?) as usize, u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize);
    Some((w, h, b.get(8..8 + w * h * 4)?.to_vec()))
}

/// How much of a button picture's height a button without the face buttons' `)` fills.
const SIGN_TALL: f32 = 0.74;

/// The picture with clear rows above and below, its drawing then `frac` of its height.
fn pad_tall(w: usize, h: usize, px: &[u8], frac: f32) -> (usize, usize, Vec<u8>) {
    let oh = ((h as f32 / frac).round() as usize).max(h);
    let top = (oh - h) / 2;
    let mut out = vec![0u8; w * oh * 4];
    out[top * w * 4..(top + h) * w * 4].copy_from_slice(px);
    (w, oh, out)
}

/// The lines a little thicker: each texel's cover at least most of its neighbours'.
fn bolden(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = px.to_vec();
    for y in 0..h {
        for x in 0..w {
            let mut a = px[(y * w + x) * 4 + 3] as f32;
            for (dx, dy, k) in [(-1i32, 0i32, 0.85f32), (1, 0, 0.85), (0, -1, 0.85), (0, 1, 0.85), (-1, -1, 0.55), (1, -1, 0.55), (-1, 1, 0.55), (1, 1, 0.55)] {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                    a = a.max(px[(ny as usize * w + nx as usize) * 4 + 3] as f32 * k);
                }
            }
            let o = (y * w + x) * 4;
            out[o..o + 3].copy_from_slice(&[255, 255, 255]);
            out[o + 3] = a as u8;
        }
    }
    out
}

/// The picture cut to what is drawn in it (a texel's cover over 16), one clear texel around.
fn trim_rgba(px: &[u8], w: usize, h: usize) -> (usize, usize, Vec<u8>) {
    let on = |x: usize, y: usize| px[(y * w + x) * 4 + 3] > 16;
    let (Some(y0), Some(y1)) = ((0..h).find(|&y| (0..w).any(|x| on(x, y))), (0..h).rev().find(|&y| (0..w).any(|x| on(x, y)))) else {
        return (w, h, px.to_vec());
    };
    let x0 = (0..w).find(|&x| (y0..=y1).any(|y| on(x, y))).unwrap_or(0);
    let x1 = (0..w).rev().find(|&x| (y0..=y1).any(|y| on(x, y))).unwrap_or(w - 1);
    let (x0, y0, x1, y1) = (x0.saturating_sub(1), y0.saturating_sub(1), (x1 + 1).min(w - 1), (y1 + 1).min(h - 1));
    let (tw, th) = (x1 + 1 - x0, y1 + 1 - y0);
    let mut out = Vec::with_capacity(tw * th * 4);
    for y in y0..=y1 {
        out.extend_from_slice(&px[(y * w + x0) * 4..(y * w + x1 + 1) * 4]);
    }
    (tw, th, out)
}

/// A white picture `w` x `h` whose cover is how much of each texel `inside` holds (4 x 4
/// samples a texel; coordinates in texels, the texel's middle at +0.5).
fn draw_shape(w: usize, h: usize, inside: impl Fn(f32, f32) -> bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let mut n = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    if inside(x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0) {
                        n += 1;
                    }
                }
            }
            out.extend_from_slice(&[255, 255, 255, (n * 255 / 16) as u8]);
        }
    }
    out
}

/// Whether (x, y) is in a rectangle centred on (cx, cy), `hw` x `hh` to each side, its
/// corners rounded by `r`.
fn in_round_rect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> bool {
    let (dx, dy) = ((x - cx).abs() - (hw - r), (y - cy).abs() - (hh - r));
    if dx <= 0.0 || dy <= 0.0 {
        return dx <= r && dy <= r;
    }
    dx * dx + dy * dy <= r * r
}

/// The pad's buttons the PlayStation Prompts atlas has no picture of, drawn in its manner
/// (white lines about a ninth of the height thick, tinted by the line's colour when drawn),
/// as tall as its trimmed face buttons. Our own drawings, not the console maker's.
fn own_buttons(dir: &std::path::Path) -> usize {
    let h = 36usize;
    let (hf, s) = (h as f32, 4.0f32);
    let c = hf * 0.5;
    let mut made = 0;
    // The d-pad: a cross's outline, the arms the hint names filled.
    let arm = 6.5f32;
    let plus = |x: f32, y: f32, a: f32, l: f32| ((x - c).abs() <= a && (y - c).abs() <= l) || ((y - c).abs() <= a && (x - c).abs() <= l);
    let outline = move |x: f32, y: f32| plus(x, y, arm, c - 0.5) && !plus(x, y, arm - s, c - 0.5 - s);
    for (name, lit) in [("dpad", 0u8), ("dpad_lr", 1), ("dpad_ud", 2)] {
        let px = draw_shape(h, h, |x, y| {
            outline(x, y) || (lit == 1 && (y - c).abs() <= arm && (x - c).abs() >= arm) || (lit == 2 && (x - c).abs() <= arm && (y - c).abs() >= arm)
        });
        let (pw, ph, px) = pad_tall(h, h, &px, SIGN_TALL);
        write_rgba(&dir.join(format!("{name}.rgba")), pw, ph, &px);
        made += 1;
    }
    // A stick: a ring and its cap.
    let px = draw_shape(h, h, |x, y| {
        let d = ((x - c).powi(2) + (y - c).powi(2)).sqrt();
        (d <= c - 0.5 && d >= c - 0.5 - s) || d <= c * 0.42
    });
    let (pw, ph, px) = pad_tall(h, h, &px, SIGN_TALL);
    write_rgba(&dir.join("stick.rgba"), pw, ph, &px);
    made += 1;
    // SELECT: the Vita's small oval button, filled, half as tall as the others.
    let w = (hf * 1.5) as usize;
    let px = draw_shape(w, h, |x, y| in_round_rect(x, y, w as f32 * 0.5, c, w as f32 * 0.5 - 0.5, hf * 0.27, hf * 0.27));
    let (pw, ph, px) = pad_tall(w, h, &px, SIGN_TALL);
    write_rgba(&dir.join("select.rgba"), pw, ph, &px);
    made += 1;
    // The rear touch pad: the console seen from the back (a wide body with round ends),
    // its pad filled in the middle.
    let w = (hf * 2.0) as usize;
    let (cx, bw, bh) = (w as f32 * 0.5, w as f32 * 0.5 - 0.5, c - 3.5);
    let px = draw_shape(w, h, |x, y| {
        let body = in_round_rect(x, y, cx, c, bw, bh, bh * 0.85) && !in_round_rect(x, y, cx, c, bw - s * 0.8, bh - s * 0.8, bh * 0.85 - s * 0.8);
        body || in_round_rect(x, y, cx, c, bw * 0.48, bh * 0.52, 3.0)
    });
    let (pw, ph, px) = pad_tall(w, h, &px, SIGN_TALL);
    write_rgba(&dir.join("reartouch.rgba"), pw, ph, &px);
    made += 1;
    // L/R: the two bumpers' pictures side by side.
    if let (Some((lw, lh, l)), Some((rw, rh, r))) = (read_rgba(&dir.join("l.rgba")), read_rgba(&dir.join("r.rgba"))) {
        let (gap, oh) = (3usize, lh.max(rh));
        let ow = lw + gap + rw;
        let mut out = vec![0u8; ow * oh * 4];
        for (pw, ph, px, at) in [(lw, lh, &l, 0usize), (rw, rh, &r, lw + gap)] {
            let top = (oh - ph) / 2;
            for y in 0..ph {
                out[((top + y) * ow + at) * 4..((top + y) * ow + at + pw) * 4].copy_from_slice(&px[y * pw * 4..(y + 1) * pw * 4]);
            }
        }
        write_rgba(&dir.join("lr.rgba"), ow, oh, &out);
        made += 1;
    }
    made
}

fn cook_credits(data: &std::path::Path, out: &std::path::Path, vfs: &fnv_vfs::Vfs) -> std::io::Result<()> {
    let text = fnv_util::text::decode(&std::fs::read(data.join("Credits.txt"))?);
    std::fs::create_dir_all(out)?;
    std::fs::write(out.join("credits.txt"), text)?;
    let mut pictures = 0;
    for name in ["falloutlogo.dds", "thirdpartylogos.dds"] {
        if let Some(Ok(bytes)) = vfs.read(&format!("textures\\interface\\credits\\{name}")) {
            std::fs::write(out.join(name), bytes)?;
            pictures += 1;
        }
    }
    println!("Credits: {pictures} pictures and credits.txt in {}", out.display());
    Ok(())
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: nvv-loading <Data dir> <cooked dir> [--menu <schema dir> | --credits-only] <plugin>...");
        std::process::exit(2);
    }
    let data = std::path::PathBuf::from(&args[0]);
    let out = std::path::PathBuf::from(&args[1]).join("ui").join("loading");
    let credits_only = args[2] == "--credits-only";
    let (menu_schema, rest) = match args.get(2).map(|s| s.as_str()) {
        Some("--menu") => (args.get(3).cloned(), &args[4..]),
        Some("--credits-only") => (None, &args[3..]),
        _ => (None, &args[2..]),
    };
    let names: Vec<&str> = rest.iter().map(|s| s.as_str()).collect();
    let order = fnv_vfs::Vfs::archive_order(&data, &fnv_vfs::DEFAULT_ARCHIVE_LIST, &names);
    let vfs = fnv_vfs::Vfs::open(&data, &order).expect("archives");
    let credits = out.with_file_name("credits");
    if credits_only {
        cook_credits(&data, &credits, &vfs).expect("prepare credits");
        return;
    }
    if data.join("Credits.txt").is_file() {
        cook_credits(&data, &credits, &vfs).expect("prepare credits");
    }
    std::fs::create_dir_all(&out).expect("ui/loading");
    let mut screens = 0;
    for i in 1..=30 {
        let path = format!("textures\\interface\\loading\\loading_desktop{i:02}.dds");
        if let Some(Ok(bytes)) = vfs.read(&path) {
            screens += 1;
            std::fs::write(out.join(format!("screen{screens:02}.dds")), &bytes).expect("screen");
        }
    }
    let icon = match vfs.read("textures\\interface\\loading\\glow_loading_vdsgsymbol.dds") {
        Some(Ok(bytes)) => {
            std::fs::write(out.join("icon.dds"), &bytes).expect("icon");
            true
        }
        _ => false,
    };
    // The roulette that turns while the game loads: the loading menu's `loading_pinwheel`
    // (`meshes\interface\circular loading\loading01.nif`) draws these three on its wheel,
    // its ball and the bars at its sides.
    let mut roulette = 0;
    for part in ["wheel", "ball", "bars"] {
        if let Some(Ok(bytes)) = vfs.read(&format!("textures\\interface\\loading\\load_roulette_{part}.dds")) {
            std::fs::write(out.join(format!("roulette_{part}.dds")), &bytes).expect("roulette");
            roulette += 1;
        }
    }
    println!("loading roulette: {roulette} of 3 pictures");
    // The HUD's pictures (NVForever hud.md §2-§4: the brackets, a bar's tick, the compass
    // strip, the condition's arrows, the crosshair), the pause screen (NVForever
    // pause.rs: `pausescreen01.dds`) and the Sleep / Wait menu's slider (wait-menu.md §2:
    // `wait_meter.dds`), into <cooked>/ui/hud/.
    let hud = std::path::PathBuf::from(&args[1]).join("ui").join("hud");
    std::fs::create_dir_all(&hud).expect("ui/hud");
    let mut pictures = 0;
    for (src, name) in [
        ("textures\\interface\\hud\\glow_hud_left_seperatorglow.dds", "left_bracket.dds"),
        ("textures\\interface\\hud\\glow_hud_right_seperatorglow.dds", "right_bracket.dds"),
        ("textures\\interface\\hud\\hud_tick_mark.dds", "tick.dds"),
        ("textures\\interface\\hud\\glow_hud_comp_direction_strip.dds", "compass.dds"),
        ("textures\\interface\\shared\\arrow\\repair_meter_pips.dds", "cnd_arrows.dds"),
        ("textures\\interface\\hud\\glow_crosshair.dds", "crosshair.dds"),
        ("textures\\interface\\pause\\pausescreen01.dds", "pause.dds"),
        ("textures\\interface\\wait\\wait_meter.dds", "wait_meter.dds"),
        // The container, barter and quantity menus' pictures (NVForever barter-menu.md §1,
        // §7): the headings' and the meter's arrows, the caps flow's two arrows, the item
        // arrow between the container menu's halves.
        ("textures\\interface\\main\\main_arrow_left.dds", "arrow_left.dds"),
        ("textures\\interface\\main\\main_arrow_right.dds", "arrow_right.dds"),
        ("textures\\interface\\barter\\barter_arrow_buy.dds", "caps_buy.dds"),
        ("textures\\interface\\barter\\barter_arrow_sell.dds", "caps_sell.dds"),
        ("textures\\interface\\shared\\arrow\\left.dds", "item_left.dds"),
        ("textures\\interface\\shared\\arrow\\right.dds", "item_right.dds"),
        // The compass's marks and the enemy's health bracket (NVForever hud.md §8, §11): an
        // actor's tick, a place not yet found and one found, the quest target, the player's
        // own marker, the bracket under the enemy's ticks.
        ("textures\\interface\\hud\\glow_hud_tick_mark.dds", "compass_tick.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_landmark.dds", "compass_landmark.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_landmark_discovered.dds", "compass_found.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_objective_marker.dds", "compass_quest.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_pc_marker.dds", "compass_player.dds"),
        ("textures\\interface\\hud\\glow_enemy_health_seperator.dds", "enemy_bracket.dds"),
        // V.A.T.S.'s pictures (menus\vats_menu.xml): a body part's bracket by its side
        // (right, left, chest, head) and its shadow, the queue's divider.
        ("textures\\interface\\vats\\vats_right_divider.dds", "vats_right.dds"),
        ("textures\\interface\\vats\\vats_left_divider.dds", "vats_left.dds"),
        ("textures\\interface\\vats\\vats_chest_divider.dds", "vats_chest.dds"),
        ("textures\\interface\\vats\\vats_head_divider.dds", "vats_head.dds"),
        ("textures\\interface\\vats\\vats_right_divider_shadow.dds", "vats_right_shadow.dds"),
        ("textures\\interface\\vats\\vats_left_divider_shadow.dds", "vats_left_shadow.dds"),
        ("textures\\interface\\vats\\vats_chest_divider_shadow.dds", "vats_chest_shadow.dds"),
        ("textures\\interface\\vats\\vats_head_divider_shadow.dds", "vats_head_shadow.dds"),
        ("textures\\interface\\vats\\glow_vats_queue_divider.dds", "vats_queue.dds"),
        ("textures\\interface\\barter\\barter_arrow_sell_on.dds", "caps_sell_on.dds"),
        ("textures\\interface\\barter\\barter_arrow_buy_on.dds", "caps_buy_on.dds"),
        // The radiation meter (NVForever radiation.md §6): its bracket and pointer.
        ("textures\\interface\\hud\\glow_messages_radiation_seperator_right.dds", "rad_bracket.dds"),
        ("textures\\interface\\hud\\glow_messages_radiation_seperator_arrow.dds", "rad_pointer.dds"),
    ] {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(hud.join(name), &bytes).expect("hud picture");
                pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("HUD, pause, wait, item menu, compass V.A.T.S. and radiation pictures: {pictures} of 33");
    // The Pip-Boy map's pictures (NVForever pipboy.md §5.3): a marker type's icon and its
    // inverted form (under the highlight box), the undiscovered one, the player's arrow and
    // the highlight box's dot, into <cooked>/ui/map/ as `icon_<type>.dds`,
    // `icon_<type>_inv.dds` (type 1 City … 14 Vault, 0 undiscovered), `cursor.dds`,
    // `node.dds`.
    let map = std::path::PathBuf::from(&args[1]).join("ui").join("map");
    std::fs::create_dir_all(&map).expect("ui/map");
    let kinds = ["undiscovered", "city", "settlement", "encampment", "natural_landmark", "cave", "factory", "monument", "military", "office", "ruins_town", "ruins_urban", "ruins_sewer", "metro", "vault"];
    let mut map_pictures = 0;
    let mut wanted = Vec::new();
    for (k, kind) in kinds.iter().enumerate() {
        wanted.push((format!("textures\\interface\\icons\\world map\\icon_map_{kind}.dds"), format!("icon_{k}.dds")));
        wanted.push((format!("textures\\interface\\icons\\world map\\inverted\\icon_map_{kind}_inverted.dds"), format!("icon_{k}_inv.dds")));
    }
    wanted.push(("textures\\interface\\icons\\misc\\glow_cursor.dds".into(), "cursor.dds".into()));
    wanted.push(("textures\\interface\\worldmap\\waypoint_node.dds".into(), "node.dds".into()));
    for (src, name) in &wanted {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(map.join(name), &bytes).expect("map picture");
                map_pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("map pictures: {map_pictures} of {}", wanted.len());
    // The companion wheel's pictures (NVForever companion-wheel.md §1, §2: the matte, the
    // pie, the eight slices, the commands' icons off and on), into <cooked>/ui/wheel/.
    let wheel = std::path::PathBuf::from(&args[1]).join("ui").join("wheel");
    std::fs::create_dir_all(&wheel).expect("ui/wheel");
    let mut wheel_names: Vec<String> = vec!["hud_comp_bkg".into(), "hud_comp_pie".into()];
    wheel_names.extend((1..=8).map(|k| format!("hud_comp_slice{k}")));
    for icon in ["peaceful", "aggressive", "stimpack", "follow", "stay", "talk", "stepback", "stayclose", "stayfar", "inven", "melee", "ranged"] {
        wheel_names.push(format!("comp_{icon}_off"));
        wheel_names.push(format!("comp_{icon}_on"));
    }
    let mut wheel_pictures = 0;
    for n in &wheel_names {
        match vfs.read(&format!("textures\\interface\\companion_wheel\\{n}.dds")) {
            Some(Ok(bytes)) => {
                std::fs::write(wheel.join(format!("{n}.dds")), &bytes).expect("wheel picture");
                wheel_pictures += 1;
            }
            _ => println!("  missing: companion_wheel/{n}.dds"),
        }
    }
    println!("companion wheel pictures: {wheel_pictures} of {}", wheel_names.len());
    // The hotkeys menu's pictures (nvv_game::hotkeys; documented: `menus\prefabs\hotkeys.xml`,
    // `hotkey.xml`): the compass rose, a key's frame and selection, the type icons, into
    // <cooked>/ui/hotkeys/ (about 0.1 MiB). Without them the menu draws its own frames and
    // the icons' letters.
    let hotkeys = std::path::PathBuf::from(&args[1]).join("ui").join("hotkeys");
    std::fs::create_dir_all(&hotkeys).expect("ui/hotkeys");
    let mut hotkey_wanted: Vec<(String, String)> = ["hot_keys_rose", "hot_keys_box", "hot_keys_selection"]
        .iter()
        .map(|n| (format!(r"textures\interface\hotkeys\{n}.dds"), format!("{n}.dds")))
        .collect();
    for icon in nvv_game::hotkeys::Icon::ALL {
        if let Some(f) = icon.file() {
            hotkey_wanted.push((format!(r"textures\interface\icons\typeicons\hot_keys_icon_{f}.dds"), format!("hot_keys_icon_{f}.dds")));
        }
    }
    let mut hotkey_pictures = 0;
    for (src, name) in &hotkey_wanted {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(hotkeys.join(name), &bytes).expect("hotkeys picture");
                hotkey_pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("hotkeys menu pictures: {hotkey_pictures} of {}", hotkey_wanted.len());
    // The corner messages' bracket and default icon, pieces of the interface's shared atlas
    // (NVForever corner-messages.md §2.1, §2.2, §5), cut out as `<name>.rgba` (width and
    // height, little-endian u32s, then the RGBA texels).
    let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_messages_seperator_left.dds", "message_bracket"), ("glow_message_vaultboy_neutral.dds", "message_icon")]);
    println!("corner message pictures: {cut} of 2");
    // The crosshair over something to use: the same arrows in a box open at the top and
    // bottom, `[> <]` (NVForever reticle.md §2-§3), a piece of the same atlas.
    let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_crosshair_filled.dds", "crosshair_filled")]);
    println!("filled crosshair: {cut} of 1");
    // The pad's buttons for the key hints, from the PlayStation Prompts mod's copy of the
    // shared atlas (Nexus Mods 86805, the player's own download: `NVV_PROMPTS_ATLAS`, its
    // `textures\interface\interfaceshared0.dds`): the pieces the original draws its pad's
    // hints with, `glow_general_button_*`, there as the PlayStation's, each with its `)`.
    // Without it the hints stay words. When the variable is not set, the copy is looked for
    // beside the cooked folder: `<cooked>/../newvitas-mods/playstation-prompts/interfaceshared0.dds`.
    let buttons = std::path::PathBuf::from(&args[1]).join("ui").join("buttons");
    let beside = std::path::Path::new(&args[1]).parent().map(|p| p.join("newvitas-mods").join("playstation-prompts").join("interfaceshared0.dds")).filter(|p| p.exists());
    let prompts = std::env::var_os("NVV_PROMPTS_ATLAS").map(std::path::PathBuf::from).or(beside);
    match prompts.map(std::fs::read) {
        Some(Ok(atlas)) => {
            std::fs::create_dir_all(&buttons).expect("ui/buttons");
            let pieces = [
                ("glow_general_button_a.dds", "cross"),
                ("glow_general_button_b.dds", "circle"),
                ("glow_general_button_x.dds", "square"),
                ("glow_general_button_y.dds", "triangle"),
                ("glow_general_button_lb.dds", "l"),
                ("glow_general_button_rb.dds", "r"),
                ("glow_general_button_start.dds", "start"),
            ];
            // The original atlas is 1024 wide: a bigger copy is shrunk back to that.
            let shrink = fnv_dds::DdsHeader::parse(&atlas).map_or(1, |h| (h.level_dims(0).0 / 1024).max(1));
            // Cut whole, the Vita's L and R made from L1 and R1 (the 1 taken out, the letter
            // centred in its frame), then shrunk.
            let cut = cut_atlas_from(&vfs, &buttons, &pieces, Some(&atlas), 1);
            for (_, name) in pieces {
                let file = buttons.join(format!("{name}.rgba"));
                let Ok(bytes) = std::fs::read(&file) else { continue };
                let (w, h) = (u32::from_le_bytes(bytes[0..4].try_into().unwrap()), u32::from_le_bytes(bytes[4..8].try_into().unwrap()));
                let mut px = bytes[8..].to_vec();
                if name == "l" || name == "r" {
                    let moved = only_first_letter(&mut px, w as usize, h as usize);
                    println!("  {name}: the 1 taken out, the letter centred: {moved}");
                }
                let (sw, sh, small) = shrink_rgba(&px, w as usize, h as usize, shrink as usize);
                // Thicker lines and the empty margin cut off: drawn as tall as a capital
                // letter their thin lines and the padding around them left a speck.
                let bold = bolden(&small, sw, sh);
                let (tw, th, trimmed) = trim_rgba(&bold, sw, sh);
                // The face buttons' `)` stands taller than their sign: the others are given
                // room above and below so that each sign comes out about as tall.
                let (tw, th, trimmed) = if matches!(name, "l" | "r" | "start") { pad_tall(tw, th, &trimmed, SIGN_TALL) } else { (tw, th, trimmed) };
                write_rgba(&file, tw, th, &trimmed);
            }
            println!("pad buttons (PlayStation Prompts): {cut} of {}", pieces.len());
            // The buttons the mod has no picture for, drawn here: the Vita's rear touch pad,
            // the d-pad (its left and right or up and down lit), a stick, SELECT, and L and R
            // side by side.
            let own = own_buttons(&buttons);
            println!("pad buttons of our own: {own}");
        }
        Some(Err(e)) => println!("pad buttons: NVV_PROMPTS_ATLAS unreadable: {e}"),
        None => println!("pad buttons: no NVV_PROMPTS_ATLAS, the hints stay words"),
    }
    // A place not yet found: not loose in the archives, a piece of the shared atlas.
    if !hud.join("compass_landmark.dds").exists() {
        let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_hud_compass_landmark.dds", "compass_landmark")]);
        println!("compass landmark from the atlas: {cut} of 1");
    }
    // The terminals' hacking game takes its words from the game's own list.
    match vfs.read("menus\\falloutdict.txt") {
        Some(Ok(bytes)) => {
            std::fs::write(out.parent().expect("ui").join("falloutdict.txt"), &bytes).expect("falloutdict");
            println!("hacking words: {} bytes", bytes.len());
        }
        _ => println!("hacking words: menus\\falloutdict.txt not found"),
    }
    // The loading screens' texts (LSCR DESC), the last definition of each winning.
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let mut tips: std::collections::BTreeMap<u32, String> = Default::default();
    for (pi, p) in lo.plugins.iter().enumerate() {
        fnv_esm::raw::visit_records(&p.nodes[1..], &mut |r: &fnv_esm::Record, _stack: &[&fnv_esm::GroupHeader]| {
            if &r.header.sig != b"LSCR" {
                return;
            }
            let Some(id) = lo.to_global(pi, r.header.form_id) else { return };
            let Ok(subs) = r.subrecords() else { return };
            let text = subs.iter().find(|s| &s.sig == b"DESC").map(|s| nvv_cooked::text::decode_z(&s.data).split_whitespace().collect::<Vec<_>>().join(" "));
            match text.filter(|t| !t.is_empty()) {
                Some(t) => {
                    tips.insert(id, t);
                }
                None => {
                    tips.remove(&id);
                }
            }
        });
    }
    let text: String = tips.values().map(|t| format!("{t}\n")).collect();
    std::fs::write(out.join("tips.txt"), &text).expect("tips.txt");
    cook_icons(&vfs, &lo, &out.parent().expect("ui").join("icons"));
    // Fallout 3 has no loading_desktopNN: each loading screen record (LSCR ICON) names its own
    // picture. The app shows up to 30 screenNN.dds: the distinct pictures, spread evenly over
    // the list when there are more (CHOICE: which 30).
    if screens == 0 {
        if let Some(schema_dir) = menu_schema.as_ref() {
            let schema = fnv_esm::Schema::load_dir(std::path::Path::new(schema_dir)).expect("schema");
            let mut seen = std::collections::BTreeSet::new();
            let mut found: Vec<Vec<u8>> = Vec::new();
            for s in fnv_world::loadscreen::load_screens(&lo, &schema) {
                let Some(p) = s.texture else { continue };
                let p = p.to_ascii_lowercase().replace('/', "\\");
                let path = format!("textures\\{}", p.trim_start_matches("textures\\"));
                if !seen.insert(path.clone()) {
                    continue;
                }
                if let Some(Ok(b)) = vfs.read(&path) {
                    found.push(b);
                }
            }
            let n = found.len();
            let take = n.min(30);
            for k in 0..take {
                screens += 1;
                std::fs::write(out.join(format!("screen{screens:02}.dds")), &found[k * n / take]).expect("screen");
            }
            println!("loading screens from LSCR pictures: {take} of {n} distinct");
        }
    }
    println!("loading screens: {screens} pictures, icon {icon}, {} texts", tips.len());
    if let Some(schema_dir) = menu_schema {
        let schema = fnv_esm::Schema::load_dir(std::path::Path::new(&schema_dir)).expect("schema");
        let menu = out.parent().expect("ui").join("menu");
        std::fs::create_dir_all(&menu).expect("ui/menu");
        let all = fnv_world::loadscreen::load_screens(&lo, &schema);
        let pictures = fnv_world::loadscreen::main_menu_pictures(&all);
        println!("main menu: {} loading screens flagged Displays In Main Menu of {}", all.iter().filter(|s| s.main_menu).count(), all.len());
        let mut slides = 0;
        for p in &pictures {
            let p = p.to_ascii_lowercase().replace('/', "\\");
            let path = format!("textures\\{}", p.trim_start_matches("textures\\"));
            match vfs.read(&path) {
                Some(Ok(bytes)) => {
                    slides += 1;
                    std::fs::write(menu.join(format!("slide{slides:02}.dds")), &bytes).expect("slide");
                    println!("  slide{slides:02}: {path} ({} bytes)", bytes.len());
                }
                _ => println!("  missing: {path}"),
            }
        }
        let title = match vfs.read("textures\\interface\\main\\main_title.dds") {
            Some(Ok(b)) => std::fs::write(menu.join("title.dds"), b).is_ok(),
            _ => false,
        };
        let theme = match vfs.read("music\\special\\maintitle.mp3") {
            Some(Ok(b)) => Some(b),
            _ => std::fs::read(data.join("Music").join("Special").join("MainTitle.mp3")).ok(),
        };
        let theme = theme.is_some_and(|b| std::fs::write(menu.join("theme.mp3"), b).is_ok());
        println!("main menu: {slides} pictures, title {title}, theme {theme}");
    }
}
