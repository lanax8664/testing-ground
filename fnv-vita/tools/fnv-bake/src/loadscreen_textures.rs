//! Bake distinct LSCR ICON DDS files into `ui/loadscreen_textures.bin` (LST1).
//!
//! LST1 v1 layout (little-endian): 20-byte header (`LST1`, version u32,
//! count u32, table offset u32, pixel-data offset u32), followed by 24-byte
//! rows (absolute path offset/length, width, height, absolute RGBA offset,
//! RGBA length; all u32). UTF-8 normalized paths follow the table; mip-0
//! RGBA8 payloads follow at a four-byte-aligned offset. A missing or
//! unsupported texture keeps its path row and has zero dimensions/offset/len.
//!
//! ICON paths are normalized using the pinned VUI baker's texture-key rules.
//! Pixel decode deliberately reuses `dxt::decode_mip0_rgba`; no new decoder,
//! resize, MICO handling, loading-menu selection, or Vita display is done here.

use crate::bake::ArchiveSet;
use crate::dxt::decode_mip0_rgba;
use crate::loadscreens::decode_lsc1;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

const MAGIC: &[u8; 4] = b"LST1";
const VERSION: u32 = 1;
const HEADER_SIZE: usize = 20;
const ENTRY_SIZE: usize = 24;
// Vanilla LoadingMenu's Tile3D roulette-wheel texture dependencies.
const LOADING_WHEEL_TEXTURE_PATHS: [&str; 3] = [
    "Interface\\Loading\\load_roulette_wheel.dds",
    "Interface\\Loading\\load_roulette_ball.dds",
    "Interface\\Loading\\load_roulette_bars.dds",
];
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadScreenTexture {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadScreenTextureTable {
    pub textures: Vec<LoadScreenTexture>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BakeReport {
    decoded: usize,
    missing: usize,
    rgba_bytes: usize,
    warnings: Vec<String>,
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let value = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn as_u32(value: usize, field: &str) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| format!("LST1 {field} exceeds 4 GiB"))
}

fn expected_rgba_len(width: u32, height: u32, field: &str) -> Result<usize, String> {
    usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| format!("LST1 {field} RGBA size overflow"))
}

/// Same path normalization as `uibake::texture_path`, except unsupported
/// extensions are retained so the LST1 file can expose them as missing rows.
fn normalize_icon_path(filename: &str) -> Option<String> {
    let raw = filename.trim().trim_matches('"').replace('/', "\\");
    let mut components = Vec::new();
    for component in raw.split('\\') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            value => components.push(value.to_ascii_lowercase()),
        }
    }
    let mut path = components.join("\\");
    loop {
        if let Some(rest) = path.strip_prefix("data\\textures\\") {
            path = rest.to_owned();
        } else if let Some(rest) = path.strip_prefix("textures\\") {
            path = rest.to_owned();
        } else if let Some(rest) = path.strip_prefix("data\\") {
            path = rest.to_owned();
        } else {
            break;
        }
    }
    if path.is_empty() {
        None
    } else {
        Some(format!("textures\\{path}"))
    }
}
fn main_menu_texture_paths_from_ini(ini_texts: &[&str]) -> Vec<String> {
    let mut names = [String::new(), String::new(), String::new(), String::new(), String::new()];
    for text in ini_texts {
        let mut in_loading = false;
        for raw_line in text.lines() {
            let line = raw_line.split(';').next().unwrap_or("");
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_loading = line[1..line.len() - 1].trim().eq_ignore_ascii_case("Loading");
                continue;
            }
            if !in_loading {
                continue;
            }
            let Some((key, raw_value)) = line.split_once('=') else { continue };
            let key = key.trim();
            let value = raw_value.trim().trim_matches('"').trim();
            let lower_key = key.to_ascii_lowercase();
            let index = if lower_key == "smainmenubackground" {
                Some(4)
            } else {
                lower_key.strip_prefix("swelcomescreen")
                    .and_then(|number| number.parse::<usize>().ok())
                    .filter(|number| (1..=4).contains(number))
                    .map(|number| number - 1)
            };
            if let Some(index) = index {
                names[index] = value.to_owned();
            }
        }
    }
    if names[4].is_empty() {
        names[4] = "main_background".to_owned();
    }
    names.into_iter().enumerate().filter_map(|(index, name)| {
        if name.is_empty() {
            None
        } else if index == 4 {
            Some(format!("Interface\\Main\\{name}.dds"))
        } else {
            Some(format!("Interface\\Loading\\{name}.dds"))
        }
    }).collect()
}

fn main_menu_texture_paths(data_dir: &Path) -> Vec<String> {
    let game_root = data_dir.parent().unwrap_or(data_dir);
    let defaults = fs::read_to_string(game_root.join("Fallout_default.ini")).unwrap_or_default();
    let user = fs::read_to_string(data_dir.join("Fallout.ini"))
        .or_else(|_| fs::read_to_string(data_dir.join("fallout.ini")))
        .or_else(|_| fs::read_to_string(game_root.join("Fallout.ini")))
        .or_else(|_| fs::read_to_string(game_root.join("fallout.ini")))
        .unwrap_or_default();
    main_menu_texture_paths_from_ini(&[&defaults, &user])
}

fn decode_dds(path: &str, bytes: &[u8]) -> Result<LoadScreenTexture, String> {
    if bytes.len() < 128 || bytes.get(0..4) != Some(&b"DDS "[..]) {
        return Err(format!("{path}: missing or truncated DDS header"));
    }
    let height = u32_at(bytes, 12).ok_or_else(|| format!("{path}: truncated height"))?;
    let width = u32_at(bytes, 16).ok_or_else(|| format!("{path}: truncated width"))?;
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err(format!("{path}: invalid DDS dimensions {width}x{height}"));
    }
    let fourcc = std::str::from_utf8(bytes.get(84..88).unwrap_or_default())
        .unwrap_or("????")
        .trim_end_matches('\0');
    let rgba = decode_mip0_rgba(fourcc, width, height, &bytes[128..])
        .ok_or_else(|| format!("{path}: unsupported or truncated DDS pixel format {fourcc:?}"))?;
    let expected = expected_rgba_len(width, height, path)?;
    if rgba.len() != expected {
        return Err(format!("{path}: decoder returned {} bytes, expected {expected}", rgba.len()));
    }
    Ok(LoadScreenTexture { path: path.to_owned(), width, height, rgba })
}

fn bake_textures(data_dir: &Path, icon_paths: &[String]) -> Result<(LoadScreenTextureTable, BakeReport), String> {
    let archives = ArchiveSet::open(data_dir, &[
        "Update.bsa",
        "Fallout - Misc.bsa",
        "Fallout - Textures.bsa",
        "Fallout - Textures2.bsa",
    ])?;
    let mut paths = BTreeSet::new();
    let mut report = BakeReport::default();
    for raw in icon_paths {
        if let Some(path) = normalize_icon_path(raw) {
            paths.insert(path);
        } else if !raw.trim().is_empty() {
            report.warnings.push(format!("cannot normalize ICON path {raw:?}"));
        }
    }

    let mut textures = Vec::with_capacity(paths.len());
    for path in paths {
        match archives.read(&path) {
            Some((bytes, _archive)) => match decode_dds(&path, &bytes) {
                Ok(texture) => {
                    report.decoded += 1;
                    report.rgba_bytes = report.rgba_bytes.saturating_add(texture.rgba.len());
                    textures.push(texture);
                }
                Err(error) => {
                    report.missing += 1;
                    report.warnings.push(error);
                    textures.push(LoadScreenTexture { path, width: 0, height: 0, rgba: Vec::new() });
                }
            },
            None => {
                report.missing += 1;
                report.warnings.push(format!("missing ICON texture: {path}"));
                textures.push(LoadScreenTexture { path, width: 0, height: 0, rgba: Vec::new() });
            }
        }
    }
    Ok((LoadScreenTextureTable { textures }, report))
}

/// Run after `loadscreens::run`: bake LSCR ICONs and INI-selected LoadingMenu images.
pub fn run(data_dir: &Path, out_dir: &Path) -> Result<(), String> {
    let lsc_path = out_dir.join("ui").join("loadscreens.bin");
    let lsc_bytes = fs::read(&lsc_path)
        .map_err(|error| format!("reading {}: {error}", lsc_path.display()))?;
    let screens = decode_lsc1(&lsc_bytes)
        .map_err(|error| format!("decoding {}: {error}", lsc_path.display()))?;
    let mut icon_paths: Vec<String> = screens.rows.iter().map(|row| row.texture_path.clone()).collect();
    icon_paths.extend(main_menu_texture_paths(data_dir));
    icon_paths.extend(LOADING_WHEEL_TEXTURE_PATHS.iter().map(|path| (*path).to_owned()));
    let (table, report) = bake_textures(data_dir, &icon_paths)?;
    let bytes = encode_lst1(&table)?;
    let path = out_dir.join("ui").join("loadscreen_textures.bin");
    fs::write(&path, &bytes)
        .map_err(|error| format!("writing {}: {error}", path.display()))?;
    println!(
        "{}: textures={} decoded={} missing={} rgba_bytes={} bytes={}",
        path.display(), table.textures.len(), report.decoded, report.missing,
        report.rgba_bytes, bytes.len()
    );
    for warning in &report.warnings {
        println!("  texture warning: {warning}");
    }
    Ok(())
}

/// Encode LST1 with absolute offsets so the Vita can index paths/pixels
/// without reparsing interleaved variable-length rows.
pub fn encode_lst1(table: &LoadScreenTextureTable) -> Result<Vec<u8>, String> {
    let count = as_u32(table.textures.len(), "texture count")?;
    let entries_len = table.textures.len().checked_mul(ENTRY_SIZE)
        .ok_or_else(|| "LST1 entry table size overflow".to_owned())?;
    let strings_offset = HEADER_SIZE.checked_add(entries_len)
        .ok_or_else(|| "LST1 string offset overflow".to_owned())?;
    let mut strings = Vec::new();
    let mut path_refs = Vec::with_capacity(table.textures.len());
    for (index, texture) in table.textures.iter().enumerate() {
        let path_offset = strings_offset.checked_add(strings.len())
            .ok_or_else(|| format!("LST1 row #{index} path offset overflow"))?;
        path_refs.push((
            as_u32(path_offset, &format!("row #{index} path offset"))?,
            as_u32(texture.path.len(), &format!("row #{index} path length"))?,
        ));
        strings.extend_from_slice(texture.path.as_bytes());
    }
    let strings_end = strings_offset.checked_add(strings.len())
        .ok_or_else(|| "LST1 string pool end overflow".to_owned())?;
    let data_offset = strings_end.checked_add(3)
        .ok_or_else(|| "LST1 pixel alignment overflow".to_owned())? & !3;
    let mut pixel_data = Vec::new();
    let mut rows = Vec::with_capacity(table.textures.len());
    for (index, (texture, (path_offset, path_len))) in table.textures.iter()
        .zip(path_refs.into_iter()).enumerate()
    {
        if texture.rgba.is_empty() {
            if texture.width != 0 || texture.height != 0 {
                return Err(format!("LST1 row #{index} empty pixels require zero dimensions"));
            }
            rows.push((path_offset, path_len, 0u32, 0u32, 0u32, 0u32));
            continue;
        }
        if texture.width == 0 || texture.height == 0 {
            return Err(format!("LST1 row #{index} nonempty pixels require nonzero dimensions"));
        }
        let expected = expected_rgba_len(texture.width, texture.height, &format!("row #{index}"))?;
        if texture.rgba.len() != expected {
            return Err(format!("LST1 row #{index} has {} RGBA bytes, expected {expected}", texture.rgba.len()));
        }
        let pixel_offset = data_offset.checked_add(pixel_data.len())
            .ok_or_else(|| format!("LST1 row #{index} pixel offset overflow"))?;
        rows.push((
            path_offset,
            path_len,
            texture.width,
            texture.height,
            as_u32(pixel_offset, &format!("row #{index} pixel offset"))?,
            as_u32(texture.rgba.len(), &format!("row #{index} pixel length"))?,
        ));
        pixel_data.extend_from_slice(&texture.rgba);
    }
    let total_len = data_offset.checked_add(pixel_data.len())
        .ok_or_else(|| "LST1 total length overflow".to_owned())?;
    as_u32(total_len, "file size")?;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
    out.extend_from_slice(&as_u32(data_offset, "pixel-data offset")?.to_le_bytes());
    for row in rows {
        for value in [row.0, row.1, row.2, row.3, row.4, row.5] {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    out.extend_from_slice(&strings);
    out.resize(data_offset, 0);
    out.extend_from_slice(&pixel_data);
    if out.len() != total_len {
        return Err(format!("LST1 size mismatch: encoded {} expected {total_len}", out.len()));
    }
    Ok(out)
}

/// Strict decoder for tests and the later Vita loading-screen texture reader.
pub fn decode_lst1(bytes: &[u8]) -> Result<LoadScreenTextureTable, String> {
    if bytes.len() < HEADER_SIZE || bytes.get(0..4) != Some(&MAGIC[..]) {
        return Err("LST1 missing or truncated header".into());
    }
    let version = u32_at(bytes, 4).ok_or_else(|| "LST1 missing version".to_owned())?;
    if version != VERSION {
        return Err(format!("LST1 unsupported version {version}"));
    }
    let count = usize::try_from(u32_at(bytes, 8).ok_or_else(|| "LST1 missing count".to_owned())?)
        .map_err(|_| "LST1 count does not fit usize".to_owned())?;
    let table_offset = usize::try_from(u32_at(bytes, 12).ok_or_else(|| "LST1 missing table offset".to_owned())?)
        .map_err(|_| "LST1 table offset does not fit usize".to_owned())?;
    let data_offset = usize::try_from(u32_at(bytes, 16).ok_or_else(|| "LST1 missing data offset".to_owned())?)
        .map_err(|_| "LST1 data offset does not fit usize".to_owned())?;
    if table_offset != HEADER_SIZE {
        return Err(format!("LST1 table offset {table_offset} is not {HEADER_SIZE}"));
    }
    let table_end = table_offset.checked_add(count.checked_mul(ENTRY_SIZE)
        .ok_or_else(|| "LST1 table size overflow".to_owned())?)
        .ok_or_else(|| "LST1 table end overflow".to_owned())?;
    if table_end > data_offset || data_offset > bytes.len() || data_offset & 3 != 0 {
        return Err("LST1 invalid table/data offsets".into());
    }
    let mut textures = Vec::with_capacity(count);
    let mut payload_end = data_offset;
    for index in 0..count {
        let row = table_offset + index * ENTRY_SIZE;
        let field = |offset: usize, name: &str| {
            u32_at(bytes, row + offset).ok_or_else(|| format!("LST1 row #{index} missing {name}"))
        };
        let path_offset = usize::try_from(field(0, "path offset")?)
            .map_err(|_| format!("LST1 row #{index} path offset overflow"))?;
        let path_len = usize::try_from(field(4, "path length")?)
            .map_err(|_| format!("LST1 row #{index} path length overflow"))?;
        let width = field(8, "width")?;
        let height = field(12, "height")?;
        let pixel_offset_raw = field(16, "pixel offset")?;
        let pixel_len_raw = field(20, "pixel length")?;
        let path_end = path_offset.checked_add(path_len)
            .ok_or_else(|| format!("LST1 row #{index} path range overflow"))?;
        if path_offset < table_end || path_end > data_offset {
            return Err(format!("LST1 row #{index} path range outside string pool"));
        }
        let path = std::str::from_utf8(&bytes[path_offset..path_end])
            .map_err(|error| format!("LST1 row #{index} path is not UTF-8: {error}"))?
            .to_owned();
        let rgba = if pixel_len_raw == 0 {
            if width != 0 || height != 0 || pixel_offset_raw != 0 {
                return Err(format!("LST1 row #{index} malformed missing-texture placeholder"));
            }
            Vec::new()
        } else {
            if width == 0 || height == 0 {
                return Err(format!("LST1 row #{index} nonempty pixels have zero dimensions"));
            }
            let expected = expected_rgba_len(width, height, &format!("row #{index}"))?;
            let pixel_len = usize::try_from(pixel_len_raw)
                .map_err(|_| format!("LST1 row #{index} pixel length overflow"))?;
            if pixel_len != expected {
                return Err(format!("LST1 row #{index} pixel length {pixel_len} does not match {expected}"));
            }
            let pixel_offset = usize::try_from(pixel_offset_raw)
                .map_err(|_| format!("LST1 row #{index} pixel offset overflow"))?;
            let pixel_end = pixel_offset.checked_add(pixel_len)
                .ok_or_else(|| format!("LST1 row #{index} pixel range overflow"))?;
            if pixel_offset < data_offset || pixel_end > bytes.len() {
                return Err(format!("LST1 row #{index} pixel range outside payload"));
            }
            payload_end = payload_end.max(pixel_end);
            bytes[pixel_offset..pixel_end].to_vec()
        };
        textures.push(LoadScreenTexture { path, width, height, rgba });
    }
    if payload_end != bytes.len() {
        return Err(format!("LST1 has {} trailing or unreferenced bytes", bytes.len() - payload_end));
    }
    Ok(LoadScreenTextureTable { textures })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths_like_the_vui_texture_cache() {
        assert_eq!(
            normalize_icon_path("Data\\Textures\\Interface\\LoadScreens\\Test.DDS"),
            Some("textures\\interface\\loadscreens\\test.dds".into())
        );
        assert_eq!(
            normalize_icon_path("textures\\interface\\loadscreens\\..\\tips\\one.dds"),
            Some("textures\\interface\\tips\\one.dds".into())
        );
        assert_eq!(normalize_icon_path("  "), None);
    }
    #[test]
    fn collects_all_five_native_loading_menu_images_and_user_overrides() {
        let defaults = "[Loading]\nsWelcomeScreen1=legal\nsWelcomeScreen2=bethsoft\nsWelcomeScreen3=bgs\nsWelcomeScreen4=welcome4\nsMainMenuBackground=main_background\n";
        let user = "[Display]\nsWelcomeScreen1=ignored\n[Loading]\nsWelcomeScreen1=custom_legal\n";
        assert_eq!(main_menu_texture_paths_from_ini(&[defaults, user]), vec![
            "Interface\\Loading\\custom_legal.dds",
            "Interface\\Loading\\bethsoft.dds",
            "Interface\\Loading\\bgs.dds",
            "Interface\\Loading\\welcome4.dds",
            "Interface\\Main\\main_background.dds",
        ]);
    }
    #[test]
    fn includes_vanilla_main_menu_background_when_loading_ini_omits_it() {
        assert_eq!(
            main_menu_texture_paths_from_ini(&["[Display]\nsMainMenuBackground=ignored\n[Loading]\niMaxScreens=4"]),
            vec!["Interface\\Main\\main_background.dds"]
        );
    }
    #[test]
    fn includes_all_three_vanilla_loading_wheel_texture_paths() {
        let paths: Vec<String> = LOADING_WHEEL_TEXTURE_PATHS
            .iter()
            .map(|path| normalize_icon_path(path).unwrap())
            .collect();
        assert_eq!(paths, vec![
            "textures\\interface\\loading\\load_roulette_wheel.dds",
            "textures\\interface\\loading\\load_roulette_ball.dds",
            "textures\\interface\\loading\\load_roulette_bars.dds",
        ]);
    }
    #[test]
    fn decodes_a_hand_built_rgba_dds_header() {
        let pixels = vec![
            255, 0, 0, 255, 0, 255, 0, 255,
            0, 0, 255, 255, 255, 255, 255, 128,
        ];
        let mut dds = vec![0u8; 128];
        dds.extend_from_slice(&pixels);
        dds[0..4].copy_from_slice(b"DDS ");
        dds[12..16].copy_from_slice(&2u32.to_le_bytes());
        dds[16..20].copy_from_slice(&2u32.to_le_bytes());
        dds[84..88].copy_from_slice(b"RGBA");
        let texture = decode_dds("textures\\test.dds", &dds).unwrap();
        assert_eq!((texture.width, texture.height), (2, 2));
        assert_eq!(texture.rgba, pixels);
    }

    #[test]
    fn lst1_round_trip_keeps_optional_missing_rows_and_full_pixels() {
        let table = LoadScreenTextureTable {
            textures: vec![
                LoadScreenTexture {
                    path: "textures\\interface\\loadscreens\\one.dds".into(),
                    width: 2,
                    height: 2,
                    rgba: vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128],
                },
                LoadScreenTexture {
                    path: "textures\\interface\\loadscreens\\missing.dds".into(),
                    width: 0,
                    height: 0,
                    rgba: Vec::new(),
                },
            ],
        };
        let bytes = encode_lst1(&table).unwrap();
        assert_eq!(&bytes[..4], b"LST1");
        assert_eq!(u32_at(&bytes, 4), Some(1));
        assert_eq!(u32_at(&bytes, 8), Some(2));
        assert_eq!(decode_lst1(&bytes).unwrap(), table);
    }

    #[test]
    fn rejects_bad_rgba_lengths_and_out_of_range_path_offsets() {
        let invalid = LoadScreenTextureTable {
            textures: vec![LoadScreenTexture {
                path: "textures\\bad.dds".into(), width: 2, height: 2, rgba: vec![0; 4],
            }],
        };
        assert!(encode_lst1(&invalid).unwrap_err().contains("expected 16"));

        let valid = LoadScreenTextureTable {
            textures: vec![LoadScreenTexture {
                path: "textures\\ok.dds".into(), width: 1, height: 1, rgba: vec![1, 2, 3, 4],
            }],
        };
        let mut bytes = encode_lst1(&valid).unwrap();
        bytes[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_lst1(&bytes).unwrap_err().contains("path range"));
    }
}
