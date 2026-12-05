//! Bake an evaluated Gamebryo menu into a compact, texture-complete VUI1 file.
//!
//! VUI1 is deliberately a data format, not a renderer. Dynamic or unexposed
//! traits remain unresolved and are identified by `known_mask`; the tile path
//! lets the Vita runtime bind those values later. The current menu evaluator
//! exposes x/y/width/height/depth/alpha/visible/filename/string. A separate
//! XML pass recovers literal font/zoom and RGB traits (and the documented font-1
//! default); expressions that need runtime evaluation remain unresolved.
//!
//! Layout (little-endian): 44-byte header, 72-byte tile rows, 24-byte texture
//! rows, UTF-8 string pool, then tightly packed RGBA8 mip-0 pixel payloads.
//! All offsets are absolute from the beginning of the file. The header stores
//! version/header-size, screen width/height, tile/texture counts, table offsets,
//! string/data offsets, and total length. Tile rows store parent index, kind,
//! flags, eight f32 slots (x/y/w/h/depth/alpha/visible/zoom), RGBA color word,
//! known-value mask, texture index, path/text offset+length pairs, font index,
//! and a reserved u16. Texture rows store width/height, pixel offset/length, and
//! source-path offset/length. Parent/texture index `u32::MAX` means absent.

use crate::bake::ArchiveSet;
use crate::dxt::decode_mip0_rgba;
use ui::menu_eval::{self, MenuEvaluation, MenuValue};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const MAGIC: &[u8; 4] = b"VUI1";
const VERSION: u16 = 1;
const HEADER_SIZE: usize = 44;
const TILE_SIZE: usize = 72;
const TEXTURE_SIZE: usize = 24;
const NO_INDEX: u32 = u32::MAX;
const NO_FONT: u16 = u16::MAX;

const K_X: u32 = 1 << 0;
const K_Y: u32 = 1 << 1;
const K_WIDTH: u32 = 1 << 2;
const K_HEIGHT: u32 = 1 << 3;
const K_DEPTH: u32 = 1 << 4;
const K_ALPHA: u32 = 1 << 5;
const K_VISIBLE: u32 = 1 << 6;
const K_COLOR: u32 = 1 << 7;
const K_ZOOM: u32 = 1 << 8;
const K_FONT: u32 = 1 << 9;

const TF_HAS_TEXT: u8 = 1 << 0;
const TF_HAS_TEXTURE: u8 = 1 << 1;

// Tile kind ids: 1=image, 2=text, 3=rect/container, 4=nif, 0=unknown.
// `known_mask` uses K_* bits; an unset bit means the value is unresolved.
// The font slot is u16::MAX when no literal font index was recoverable.

#[derive(Debug, Clone)]
struct BakedTile {
    parent: u32,
    kind: u8,
    flags: u8,
    values: [f32; 8], // x, y, width, height, depth, alpha, visible, zoom
    color: u32,       // 0xRRGGBBAA; populated from literal red/green/blue XML traits
    known: u32,
    texture: u32,
    path: String,
    text: String,
    font: u16,
}

#[derive(Debug, Clone)]
struct BakedTexture {
    path: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}
#[derive(Debug, Clone)]
struct TaiSubTexture {
    atlas_path: String,
    u: f64,
    v: f64,
    width: f64,
    height: f64,
}
#[derive(Debug, Clone, Copy, Default)]
struct ExtraTileTraits {
    font: Option<u16>,
    zoom: Option<f32>,
    color: Option<u32>,
}

#[derive(Debug, Default)]
struct BuildStats {
    resolved_values: usize,
    unresolved_values: usize,
    texture_failures: usize,
    /// Includes evaluated tile paths, preventing a second attempt when the
    /// XML-wide pass also discovers the same filename in a template.
    texture_paths_seen: BTreeSet<String>,
}

fn numeric(value: &Option<MenuValue>) -> Option<f32> {
    let number = value.as_ref()?.as_number()?;
    if number.is_finite() && number >= f32::MIN as f64 && number <= f32::MAX as f64 {
        Some(number as f32)
    } else {
        None
    }
}

fn kind_id(kind: &str) -> u8 {
    match kind.to_ascii_lowercase().as_str() {
        "image" => 1,
        "text" => 2,
        "rect" | "menu" | "hotrect" | "window" | "radial" => 3,
        "nif" => 4,
        _ => 0,
    }
}

fn value_text(value: &Option<MenuValue>) -> String {
    value.as_ref().map(MenuValue::as_text).unwrap_or_default()
}
fn texture_path(filename: &str) -> Option<String> {
    ui::texture_key(filename)
}
/// A TAI file and its backing DDS live under textures\interface; unlike a
/// bare image filename, a bare atlas name is rooted at interface, not shared.
fn interface_asset_path(filename: &str, extension: &str) -> Option<String> {
    let raw = filename.trim().trim_matches('"').replace('/', "\\");
    let mut components = Vec::new();
    for component in raw.split('\\') {
        match component {
            "" | "." => {}
            ".." => { components.pop(); }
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
    if path.is_empty() || !path.ends_with(extension) { return None; }
    if !path.starts_with("interface\\") {
        path = format!("interface\\{path}");
    }
    Some(format!("textures\\{path}"))
}
fn texture_file_key(path: &str) -> String {
    path.replace('/', "\\").rsplit('\\').next().unwrap_or(path).to_ascii_lowercase()
}
/// TAI rows are filename, atlas DDS, index, type, U, V, depth, width, height.
/// The first two columns may be tab-separated or share the pre-comma field.
fn parse_tai(bytes: &[u8]) -> BTreeMap<String, TaiSubTexture> {
    let Ok(text) = std::str::from_utf8(bytes) else { return BTreeMap::new() };
    let mut entries = BTreeMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') { continue; }
        let fields: Vec<String> = if line.contains(',') {
            let comma_fields: Vec<&str> = line.split(',').collect();
            let mut fields: Vec<String> = comma_fields.first().into_iter()
                .flat_map(|head| head.split_whitespace().map(str::to_owned)).collect();
            fields.extend(comma_fields.into_iter().skip(1).map(|field| field.trim().to_owned()));
            fields
        } else {
            line.split_whitespace().map(str::to_owned).collect()
        };
        if fields.len() < 9 || !fields[3].eq_ignore_ascii_case("2d") { continue; }
        let Some(atlas_path) = interface_asset_path(&fields[1], ".dds") else { continue };
        let (Ok(u), Ok(v), Ok(width), Ok(height)) = (
            fields[4].parse::<f64>(),
            fields[5].parse::<f64>(),
            fields[7].parse::<f64>(),
            fields[8].parse::<f64>(),
        ) else { continue };
        if !u.is_finite() || !v.is_finite() || !width.is_finite() || !height.is_finite()
            || u < 0.0 || v < 0.0 || width <= 0.0 || height <= 0.0
            || u + width > 1.0001 || v + height > 1.0001
        {
            continue;
        }
        let key = texture_file_key(&fields[0]);
        if key.is_empty() { continue; }
        entries.entry(key).or_insert(TaiSubTexture { atlas_path, u, v, width, height });
    }
    entries
}
fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn parse_items_icon_paths(bytes: &[u8]) -> Result<Vec<String>, String> {
    const HEADER: usize = 16;
    const ENTRY: usize = 32;
    const MAX_ITEMS: usize = 32_768;
    if bytes.len() < HEADER || bytes.get(..4) != Some(&b"IT1\0"[..]) {
        return Err("items.it1: invalid or truncated header".to_owned());
    }
    let version = read_u32(bytes, 4).ok_or("items.it1: missing version")?;
    if version != 1 {
        return Err(format!("items.it1: unsupported version {version}"));
    }
    let count = read_u32(bytes, 8).ok_or("items.it1: missing item count")? as usize;
    let pool_len = read_u32(bytes, 12).ok_or("items.it1: missing string-pool length")? as usize;
    if count > MAX_ITEMS {
        return Err(format!("items.it1: item count {count} exceeds {MAX_ITEMS}"));
    }
    let entries_len = count.checked_mul(ENTRY)
        .ok_or("items.it1: entry array size overflow")?;
    let pool_start = HEADER.checked_add(entries_len)
        .ok_or("items.it1: string-pool offset overflow")?;
    let expected_len = pool_start.checked_add(pool_len)
        .ok_or("items.it1: total size overflow")?;
    if expected_len != bytes.len() {
        return Err(format!("items.it1: length mismatch (expected {expected_len}, got {})", bytes.len()));
    }

    let pool = &bytes[pool_start..];
    let mut paths = BTreeSet::new();
    for index in 0..count {
        let row = HEADER + index * ENTRY;
        let icon_offset = read_u32(bytes, row + 24)
            .ok_or_else(|| format!("items.it1: entry {index} has no icon offset"))? as usize;
        let icon_len = read_u32(bytes, row + 28)
            .ok_or_else(|| format!("items.it1: entry {index} has no icon length"))? as usize;
        if icon_len == 0 { continue; }
        let icon_end = icon_offset.checked_add(icon_len)
            .ok_or_else(|| format!("items.it1: entry {index} icon range overflow"))?;
        let icon_bytes = pool.get(icon_offset..icon_end)
            .ok_or_else(|| format!("items.it1: entry {index} icon range exceeds string pool"))?;
        let icon = std::str::from_utf8(icon_bytes)
            .map_err(|_| format!("items.it1: entry {index} icon path is not UTF-8"))?;
        if let Some(path) = texture_path(icon) {
            paths.insert(path);
        }
    }
    Ok(paths.into_iter().collect())
}
fn load_items_icon_paths(data_dir: &Path, out_dir: &Path) -> Result<Option<(String, Vec<String>)>, String> {
    for path in [out_dir.join("items.it1"), data_dir.join("items.it1")] {
        match fs::read(&path) {
            Ok(bytes) => return parse_items_icon_paths(&bytes)
                .map(|icons| Some((path.display().to_string(), icons))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
    Ok(None)
}
fn decode_dds(path: &str, bytes: &[u8]) -> Result<BakedTexture, String> {
    if bytes.len() < 128 || bytes.get(0..4) != Some(&b"DDS "[..]) {
        return Err(format!("{path}: missing or truncated DDS header"));
    }
    let height = read_u32(bytes, 12).ok_or_else(|| format!("{path}: truncated height"))?;
    let width = read_u32(bytes, 16).ok_or_else(|| format!("{path}: truncated width"))?;
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err(format!("{path}: invalid DDS dimensions {width}x{height}"));
    }
    let fourcc = std::str::from_utf8(bytes.get(84..88).unwrap_or_default())
        .unwrap_or("????").trim_end_matches('\0');
    let rgba = decode_mip0_rgba(fourcc, width, height, &bytes[128..])
        .ok_or_else(|| format!("{path}: unsupported or truncated DDS pixel format {fourcc:?}"))?;
    let expected = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4))
        .ok_or_else(|| format!("{path}: RGBA size overflow"))?;
    if rgba.len() != expected {
        return Err(format!("{path}: decoder returned {} bytes, expected {expected}", rgba.len()));
    }
    Ok(BakedTexture { path: path.to_owned(), width, height, rgba })
}
fn crop_tai_subtexture(path: &str, atlas: &BakedTexture, entry: &TaiSubTexture) -> Option<BakedTexture> {
    let expected = (atlas.width as usize).checked_mul(atlas.height as usize)?.checked_mul(4)?;
    if atlas.width == 0 || atlas.height == 0 || atlas.rgba.len() != expected { return None; }
    // TAI stores normalized UV bounds with half-texel insets. Floor the lower
    // bound and ceil the upper bound so the crop retains the complete source
    // texel rectangle represented by those bounds.
    let left = (entry.u * atlas.width as f64).floor() as u32;
    let top = (entry.v * atlas.height as f64).floor() as u32;
    let right = ((entry.u + entry.width) * atlas.width as f64).ceil() as u32;
    let bottom = ((entry.v + entry.height) * atlas.height as f64).ceil() as u32;
    let right = right.min(atlas.width);
    let bottom = bottom.min(atlas.height);
    if left >= right || top >= bottom || left >= atlas.width || top >= atlas.height { return None; }
    let width = right - left;
    let height = bottom - top;
    let row_bytes = (width as usize).checked_mul(4)?;
    let source_stride = (atlas.width as usize).checked_mul(4)?;
    let mut rgba = Vec::with_capacity(row_bytes.checked_mul(height as usize)?);
    for y in top..bottom {
        let start = (y as usize).checked_mul(source_stride)?
            .checked_add((left as usize).checked_mul(4)?)?;
        let end = start.checked_add(row_bytes)?;
        rgba.extend_from_slice(atlas.rgba.get(start..end)?);
    }
    Some(BakedTexture { path: path.to_owned(), width, height, rgba })
}
/// Wrap an extracted crop in the raw-RGBA DDS variant already supported by
/// decode_dds, allowing atlas crops to use the normal VUI1 texture path.
fn encode_rgba_dds(image: &BakedTexture) -> Option<Vec<u8>> {
    let payload_len = (image.width as usize).checked_mul(image.height as usize)?.checked_mul(4)?;
    if image.width == 0 || image.height == 0 || image.rgba.len() != payload_len { return None; }
    let mut bytes = vec![0u8; 128usize.checked_add(payload_len)?];
    bytes[0..4].copy_from_slice(b"DDS ");
    bytes[4..8].copy_from_slice(&124u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&image.height.to_le_bytes());
    bytes[16..20].copy_from_slice(&image.width.to_le_bytes());
    bytes[84..88].copy_from_slice(b"RGBA");
    bytes[128..].copy_from_slice(&image.rgba);
    Some(bytes)
}
fn read_tai_texture<F>(
    path: &str,
    tai_path: &str,
    read_file: &mut F,
    tai_cache: &mut BTreeMap<String, BTreeMap<String, TaiSubTexture>>,
    atlas_cache: &mut BTreeMap<String, BakedTexture>,
) -> Option<Vec<u8>>
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    if !tai_cache.contains_key(tai_path) {
        let entries = read_file(tai_path).as_deref().map(parse_tai).unwrap_or_default();
        tai_cache.insert(tai_path.to_owned(), entries);
    }
    let key = texture_file_key(path);
    let entry = tai_cache.get(tai_path)?.get(&key)?.clone();
    if !atlas_cache.contains_key(&entry.atlas_path) {
        let bytes = read_file(&entry.atlas_path)?;
        let atlas = decode_dds(&entry.atlas_path, &bytes).ok()?;
        atlas_cache.insert(entry.atlas_path.clone(), atlas);
    }
    let atlas = atlas_cache.get(&entry.atlas_path)?;
    let crop = crop_tai_subtexture(path, atlas, &entry)?;
    encode_rgba_dds(&crop)
}
fn pack_icon_rgba4444(image: &BakedTexture) -> Result<Vec<u8>, String> {
    let expected = (image.width as usize).checked_mul(image.height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| format!("{}: icon source dimensions overflow", image.path))?;
    if image.width == 0 || image.height == 0 || image.rgba.len() != expected {
        return Err(format!("{}: invalid decoded icon buffer", image.path));
    }
    let mut packed = vec![0u8; ui::icons::ICON_PACKED_BYTES];
    for y in 0..ui::icons::ICON_HEIGHT {
        let source_y = (y * image.height as usize / ui::icons::ICON_HEIGHT)
            .min(image.height as usize - 1);
        for x in 0..ui::icons::ICON_WIDTH {
            let source_x = (x * image.width as usize / ui::icons::ICON_WIDTH)
                .min(image.width as usize - 1);
            let source = (source_y * image.width as usize + source_x) * 4;
            let channel = |value: u8| -> u16 {
                ((value as u16 * 15 + 127) / 255).min(15)
            };
            let red = channel(image.rgba[source]);
            let green = channel(image.rgba[source + 1]);
            let blue = channel(image.rgba[source + 2]);
            let alpha = channel(image.rgba[source + 3]);
            let value = (red << 12) | (green << 8) | (blue << 4) | alpha;
            let destination = (y * ui::icons::ICON_WIDTH + x) * 2;
            packed[destination..destination + 2].copy_from_slice(&value.to_le_bytes());
        }
    }
    Ok(packed)
}

/// Build the indexed IIC1 icon file. Failed DDS paths keep their index and use
/// a transparent 64x64 RGBA4444 payload so IT1 path-to-index mapping is stable.
fn encode_item_icon_file<F>(
    icon_paths: &[String],
    mut read_texture: F,
) -> Result<(Vec<u8>, usize, Vec<String>), String>
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    let count = icon_paths.len();
    let table_bytes = count.checked_mul(ui::icons::ICON_ENTRY_SIZE)
        .ok_or_else(|| "IIC1 entry table size overflow".to_owned())?;
    let strings_offset = ui::icons::ICON_HEADER_SIZE.checked_add(table_bytes)
        .ok_or_else(|| "IIC1 string offset overflow".to_owned())?;
    let mut strings = Vec::new();
    let mut pixels = Vec::with_capacity(count.saturating_mul(ui::icons::ICON_PACKED_BYTES));
    let mut rows = Vec::with_capacity(count);
    let mut decoded = 0usize;
    let mut warnings = Vec::new();

    for path in icon_paths {
        let path_offset = strings_offset.checked_add(strings.len())
            .ok_or_else(|| "IIC1 path offset overflow".to_owned())?;
        let path_offset = u32::try_from(path_offset)
            .map_err(|_| "IIC1 path offset exceeds 4 GiB".to_owned())?;
        let path_len = u32::try_from(path.len())
            .map_err(|_| "IIC1 path length exceeds 4 GiB".to_owned())?;
        strings.extend_from_slice(path.as_bytes());

        let packed = match read_texture(path) {
            Some(dds) => match decode_dds(path, &dds).and_then(|image| pack_icon_rgba4444(&image)) {
                Ok(pixels) => { decoded += 1; pixels }
                Err(error) => {
                    warnings.push(error);
                    vec![0u8; ui::icons::ICON_PACKED_BYTES]
                }
            },
            None => {
                warnings.push(format!("missing item icon texture: {path}"));
                vec![0u8; ui::icons::ICON_PACKED_BYTES]
            }
        };
        rows.push((path_offset, path_len));
        pixels.extend_from_slice(&packed);
    }

    let pixels_offset = strings_offset.checked_add(strings.len())
        .ok_or_else(|| "IIC1 pixel offset overflow".to_owned())?;
    let total_len = pixels_offset.checked_add(pixels.len())
        .ok_or_else(|| "IIC1 total length overflow".to_owned())?;
    u32::try_from(total_len).map_err(|_| "IIC1 file exceeds 4 GiB".to_owned())?;

    let mut output = Vec::with_capacity(total_len);
    output.extend_from_slice(b"IIC1");
    output.extend_from_slice(&ui::icons::ICON_FILE_VERSION.to_le_bytes());
    output.extend_from_slice(&(ui::icons::ICON_WIDTH as u16).to_le_bytes());
    output.extend_from_slice(&(ui::icons::ICON_HEIGHT as u16).to_le_bytes());
    output.extend_from_slice(&ui::icons::ICON_PIXEL_FORMAT_RGBA4444.to_le_bytes());
    push_u32(&mut output, u32::try_from(count).map_err(|_| "IIC1 icon count exceeds u32".to_owned())?);
    push_u32(&mut output, ui::icons::ICON_ENTRY_SIZE as u32);
    push_u32(&mut output, ui::icons::ICON_HEADER_SIZE as u32);
    push_u32(&mut output, u32::try_from(strings_offset).map_err(|_| "IIC1 string offset exceeds u32".to_owned())?);
    push_u32(&mut output, u32::try_from(pixels_offset).map_err(|_| "IIC1 pixel offset exceeds u32".to_owned())?);
    for (index, (path_offset, path_len)) in rows.into_iter().enumerate() {
        push_u32(&mut output, path_offset);
        push_u32(&mut output, path_len);
        let pixel_offset = pixels_offset.checked_add(index.checked_mul(ui::icons::ICON_PACKED_BYTES)
            .ok_or_else(|| "IIC1 pixel row offset overflow".to_owned())?)
            .ok_or_else(|| "IIC1 pixel row offset overflow".to_owned())?;
        push_u32(&mut output, u32::try_from(pixel_offset).map_err(|_| "IIC1 pixel offset exceeds u32".to_owned())?);
        push_u32(&mut output, ui::icons::ICON_PACKED_BYTES as u32);
    }
    output.extend_from_slice(&strings);
    output.extend_from_slice(&pixels);
    if output.len() != total_len {
        return Err(format!("IIC1 size mismatch: encoded {} expected {total_len}", output.len()));
    }
    Ok((output, decoded, warnings))
}

fn push_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
fn push_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
fn push_f32(out: &mut Vec<u8>, value: f32) { out.extend_from_slice(&value.to_bits().to_le_bytes()); }
fn as_u32(value: usize, what: &str) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| format!("VUI1 {what} exceeds 4 GiB"))
}

fn append_string(pool: &mut Vec<u8>, base: usize, value: &str) -> Result<(u32, u32), String> {
    if value.is_empty() { return Ok((0, 0)); }
    let offset = base.checked_add(pool.len()).ok_or("VUI1 string offset overflow")?;
    let offset = as_u32(offset, "string offset")?;
    let len = as_u32(value.len(), "string length")?;
    pool.extend_from_slice(value.as_bytes());
    Ok((offset, len))
}

fn attr_ci<'a>(node: &'a ui::menus::XmlNode, name: &str) -> Option<&'a str> {
    node.attributes.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
}

fn normalize_menu_path(path: &str) -> String {
    let mut parts = Vec::new();
    for component in path.replace('/', "\\").split('\\') {
        match component {
            "" | "." => {}
            ".." => { parts.pop(); }
            value => parts.push(value.to_ascii_lowercase()),
        }
    }
    let joined = parts.join("\\");
    joined.strip_prefix("data\\").unwrap_or(&joined).to_owned()
}
#[derive(Debug, Default)]
struct MenuXmlSources {
    /// Every distinct XML path passed to either menu reader, including misses.
    requested: BTreeSet<String>,
    /// Bytes for paths that the archive/loose-file reader successfully opened.
    files: BTreeMap<String, Vec<u8>>,
}

fn record_menu_xml_read(sources: &mut MenuXmlSources, path: &str, bytes: Option<&[u8]>) {
    let normalized = normalize_menu_path(path);
    if !normalized.starts_with("menus\\") || !normalized.ends_with(".xml") {
        return;
    }
    sources.requested.insert(normalized.clone());
    if let Some(bytes) = bytes {
        sources.files.entry(normalized).or_insert_with(|| bytes.to_vec());
    }
}

fn menu_xml_relative_path(path: &str) -> Option<String> {
    let normalized = normalize_menu_path(path);
    let relative = normalized.strip_prefix("menus\\")?;
    if relative.is_empty() || !relative.ends_with(".xml") {
        return None;
    }
    Some(relative.to_owned())
}

fn write_menu_xml_sources(out_dir: &Path, sources: &MenuXmlSources) -> Result<usize, String> {
    let root = out_dir.join("ui").join("menus");
    let mut written = 0usize;
    for (source_path, bytes) in &sources.files {
        let Some(relative) = menu_xml_relative_path(source_path) else { continue };
        let output = root.join(relative.replace('\\', "/"));
        let parent = output.parent().ok_or_else(|| {
            format!("menu XML output has no parent directory: {}", output.display())
        })?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("creating {}: {error}", parent.display()))?;
        fs::write(&output, bytes)
            .map_err(|error| format!("writing {}: {error}", output.display()))?;
        written += 1;
    }
    Ok(written)
}

fn include_paths(current: &str, include: &str) -> Vec<String> {
    let raw = include.replace('/', "\\");
    let normalized = normalize_menu_path(&raw);
    if normalized.starts_with("menus\\") { return vec![normalized]; }
    let parent = current.rsplit_once('\\').map(|(p, _)| p).unwrap_or("menus");
    let mut out = Vec::new();
    for value in [format!("{parent}\\{raw}"), format!("menus\\{raw}"), format!("menus\\prefabs\\{raw}")] {
        let value = normalize_menu_path(&value);
        if !out.contains(&value) { out.push(value); }
    }
    out
}

/// Match menu_eval's narrowly scoped repair for vanilla `<name</name>` tags.
/// The separate trait scan must parse the same HUD source, including the
/// known malformed `<systemcolor</systemcolor>` in the shipped HUD XML.
fn repair_unclosed_start_tags(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 8);
    let mut index = 0;
    let mut last = 0;
    while index < bytes.len() {
        if bytes[index] == b'<' {
            let start = index + 1;
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'.') { end += 1; }
            let name = &text[start..end];
            if end > start && text[end..].starts_with("</") && text[end + 2..].starts_with(name) {
                out.push_str(&text[last..end]);
                out.push('>');
                last = end;
            }
            index = end.max(index + 1);
        } else {
            index += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}
// Menu includes are parsed as separate XML documents. The parser can resolve
// declarations local to a document, but an included prefab cannot see entities
// declared by its parent HUD XML. Carry those declarations down the include
// tree and resolve only references the parser actually left unresolved.
const MAX_MENU_ENTITY_DEPTH: usize = 16;

fn collect_menu_entity_declarations(source: &str, entities: &mut BTreeMap<String, String>) {
    // Reuse the UI crate's scanner: unlike a raw substring search, it ignores
    // comments and CDATA and handles quoted internal declarations.
    for (name, value) in ui::menus_fix::collect_entities(&[source]) {
        // The parent declaration wins as includes are walked depth-first.
        entities.entry(name).or_insert(value);
    }
}

fn expand_menu_entity_references(
    value: &str,
    entities: &BTreeMap<String, String>,
    unresolved: Option<&BTreeSet<String>>,
    depth: usize,
) -> String {
    if depth >= MAX_MENU_ENTITY_DEPTH { return value.to_owned(); }
    let mut output = String::with_capacity(value.len());
    let mut cursor = 0usize;
    loop {
        let Some(relative_amp) = value[cursor..].find('&') else {
            output.push_str(&value[cursor..]);
            break;
        };
        let amp = cursor + relative_amp;
        output.push_str(&value[cursor..amp]);
        let Some(relative_end) = value[amp + 1..].find(';') else {
            output.push_str(&value[amp..]);
            break;
        };
        let end = amp + 1 + relative_end;
        let name = &value[amp + 1..end];
        let may_expand = unresolved.map_or(true, |names| names.contains(name));
        if may_expand {
            if let Some(replacement) = entities.get(name) {
                // Replacement text may itself reference another declared
                // entity; nested expansion is allowed only after the first
                // unresolved reference has been established by the parser.
                output.push_str(&expand_menu_entity_references(replacement, entities, None, depth + 1));
                cursor = end + 1;
                continue;
            }
        }
        output.push_str(&value[amp..=end]);
        cursor = end + 1;
    }
    output
}

fn resolve_menu_entity_references(
    node: &mut ui::menus::XmlNode,
    entities: &BTreeMap<String, String>,
    unresolved: &BTreeSet<String>,
) {
    node.text = expand_menu_entity_references(&node.text, entities, Some(unresolved), 0);
    for (_, value) in &mut node.attributes {
        *value = expand_menu_entity_references(value, entities, Some(unresolved), 0);
    }
    for child in &mut node.children {
        resolve_menu_entity_references(child, entities, unresolved);
    }
}

fn load_menu_xml_for_traits<F>(
    path: &str,
    read_file: &mut F,
    stack: &mut Vec<String>,
    warnings: &mut Vec<String>,
    depth: usize,
    inherited_entities: &BTreeMap<String, String>,
) -> Option<ui::menus::XmlNode>
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    if depth >= 64 {
        warnings.push(format!("trait scan: include depth limit reached at {path}"));
        return None;
    }
    if stack.iter().any(|entry| entry == path) {
        warnings.push(format!("trait scan: include cycle ignored at {path}"));
        return None;
    }
    let Some(bytes) = read_file(path) else { return None };
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) => { warnings.push(format!("trait scan: {path} is not UTF-8: {error}")); return None; }
    };
    let mut entities = inherited_entities.clone();
    collect_menu_entity_declarations(text, &mut entities);
    let repaired = repair_unclosed_start_tags(text);
    let document = match ui::menus::parse_document(&repaired) {
        Ok(document) => document,
        Err(error) => { warnings.push(format!("trait scan: could not parse {path}: {error}")); return None; }
    };
    let unresolved_entities = document.unresolved_entities;
    let mut root = document.root;
    resolve_menu_entity_references(&mut root, &entities, &unresolved_entities);
    stack.push(path.to_owned());
    expand_menu_includes_for_traits(&mut root, path, read_file, stack, warnings, depth, &entities);
    stack.pop();
    Some(root)
}

fn expand_menu_includes_for_traits<F>(
    node: &mut ui::menus::XmlNode,
    current_path: &str,
    read_file: &mut F,
    stack: &mut Vec<String>,
    warnings: &mut Vec<String>,
    depth: usize,
    inherited_entities: &BTreeMap<String, String>,
)
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    let mut expanded = Vec::new();
    for mut child in std::mem::take(&mut node.children) {
        if child.name.eq_ignore_ascii_case("include") {
            let Some(src) = attr_ci(&child, "src") else {
                warnings.push(format!("trait scan: {current_path}: include without src"));
                continue;
            };
            let mut found = None;
            for candidate in include_paths(current_path, src) {
                if let Some(included) = load_menu_xml_for_traits(&candidate, read_file, stack, warnings, depth + 1, inherited_entities) {
                    found = Some(included);
                    break;
                }
            }
            if let Some(included) = found { expanded.extend(included.children); }
            else { warnings.push(format!("trait scan: {current_path}: unresolved include '{src}'")); }
        } else {
            expand_menu_includes_for_traits(&mut child, current_path, read_file, stack, warnings, depth, inherited_entities);
            expanded.push(child);
        }
    }
    node.children = expanded;
}

fn literal_number(node: &ui::menus::XmlNode) -> Option<f64> {
    let source = if node.children.is_empty() {
        node.text.trim()
    } else if node.children.len() == 1 {
        let child = &node.children[0];
        if child.name.eq_ignore_ascii_case("copy")
            && child.attributes.is_empty()
            && child.children.is_empty()
        {
            child.text.trim()
        } else {
            return None;
        }
    } else {
        return None;
    };
    let value = source.parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn integer_font(node: &ui::menus::XmlNode) -> Option<u16> {
    let value = literal_number(node)?;
    if value.fract() == 0.0 && value >= 0.0 && value < u16::MAX as f64 {
        Some(value as u16)
    } else {
        None
    }
}

fn color_channel(node: &ui::menus::XmlNode) -> Option<u8> {
    let value = literal_number(node)?;
    if value.fract() == 0.0 && (0.0..=255.0).contains(&value) {
        Some(value as u8)
    } else {
        None
    }
}

fn collect_extra_tiles(
    node: &ui::menus::XmlNode,
    parent_path: Option<&str>,
    index: &mut usize,
    output: &mut BTreeMap<String, ExtraTileTraits>,
) {
    const TILE_TAGS: &[&str] = &["menu", "rect", "image", "text", "nif", "hotrect", "window", "radial"];
    let kind = node.name.to_ascii_lowercase();
    // menu_eval flattens the document root unconditionally, including the
    // synthetic #fragment wrapper used for multiple top-level elements.
    if kind != "#fragment" && !TILE_TAGS.contains(&kind.as_str()) { return; }
    let name = attr_ci(node, "name").map(str::to_owned);
    let my_index = *index;
    *index += 1;
    let segment = match (parent_path, name) {
        (Some(_), Some(name)) => name,
        (Some(_), None) => format!("{kind}[{my_index}]"),
        (None, Some(name)) => name,
        (None, None) => kind.clone(),
    };
    let path = parent_path.map_or(segment.clone(), |parent| format!("{parent}/{segment}"));

    let child_trait = |trait_name: &str| node.children.iter()
        .find(|child| child.name.eq_ignore_ascii_case(trait_name));
    let mut extra = ExtraTileTraits::default();
    if kind == "text" {
        // GECK's Font trait uses the INI font index; absent or invalid values
        // default to font 1. Expressions that need menu evaluation stay unknown.
        extra.font = match child_trait("font") {
            None => Some(1),
            Some(font) => integer_font(font).or_else(|| if font.children.is_empty() { Some(1) } else { None }),
        };
    }
    extra.zoom = match child_trait("zoom") {
        Some(source) => literal_number(source).and_then(|zoom| {
            if zoom >= f32::MIN as f64 && zoom <= f32::MAX as f64 { Some(zoom as f32) } else { None }
        }),
        // GECK documents 100 as the default zoom for image/hotrect tiles.
        None if kind == "image" || kind == "hotrect" => Some(100.0),
        None => None,
    };
    let red = child_trait("red").and_then(color_channel);
    let green = child_trait("green").and_then(color_channel);
    let blue = child_trait("blue").and_then(color_channel);
    if let (Some(r), Some(g), Some(b)) = (red, green, blue) {
        extra.color = Some(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0xff);
    }
    output.insert(path.clone(), extra);

    for child in &node.children {
        if TILE_TAGS.contains(&child.name.to_ascii_lowercase().as_str()) {
            collect_extra_tiles(child, Some(&path), index, output);
        }
    }
}
/// Collect literal DDS values from the expanded XML. A filename can be
/// supplied by a `<copy>`/operator reading a literal custom trait, not only
/// by text nested under `<filename>`. Atlas association remains scoped to
/// filename subtrees. Includes have already been expanded by `load_menu_xml_for_traits`.
fn collect_literal_texture_paths(
    node: &ui::menus::XmlNode,
    inside_image: bool,
    inside_filename: bool,
    inherited_atlas: Option<&str>,
    output: &mut BTreeSet<String>,
    atlas_paths: &mut BTreeMap<String, String>,
) {
    let inside_image = inside_image || node.name.eq_ignore_ascii_case("image");
    let inside_filename = inside_image
        && (inside_filename || node.name.eq_ignore_ascii_case("filename"));
    let current_atlas = if node.name.eq_ignore_ascii_case("image") {
        node.children.iter().find(|child| child.name.eq_ignore_ascii_case("texatlas"))
            .and_then(|child| interface_asset_path(child.text.trim(), ".tai"))
            .or_else(|| inherited_atlas.map(str::to_owned))
    } else {
        inherited_atlas.map(str::to_owned)
    };
    if let Some(path) = texture_path(node.text.trim()) {
        output.insert(path.clone());
        if inside_filename {
            if let Some(atlas) = current_atlas.as_ref() {
                atlas_paths.insert(path, atlas.clone());
            }
        }
    }
    for child in &node.children {
        collect_literal_texture_paths(child, inside_image, inside_filename, current_atlas.as_deref(), output, atlas_paths);
    }
}
fn collect_menu_extras<F>(menu_path: &str, mut read_file: F) -> (BTreeMap<String, ExtraTileTraits>, BTreeSet<String>, BTreeMap<String, String>, Vec<String>)
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    let path = normalize_menu_path(menu_path);
    let mut warnings = Vec::new();
    let mut stack = Vec::new();
    let no_inherited_entities = BTreeMap::new();
    let Some(root) = load_menu_xml_for_traits(&path, &mut read_file, &mut stack, &mut warnings, 0, &no_inherited_entities) else {
        warnings.push("trait scan: literal font/zoom/color values remain unresolved".to_owned());
        return (BTreeMap::new(), BTreeSet::new(), BTreeMap::new(), warnings);
    };
    let mut extras = BTreeMap::new();
    let mut index = 0;
    collect_extra_tiles(&root, None, &mut index, &mut extras);
    let mut texture_paths = BTreeSet::new();
    let mut atlas_paths = BTreeMap::new();
    collect_literal_texture_paths(&root, false, false, None, &mut texture_paths, &mut atlas_paths);
    // MenuInstance::load also loads globals.xml and collects its template
    // definitions, so its image filenames belong in the same shared VUI1
    // texture table. Do not scan it twice when it is the requested menu.
    if path != "menus\\globals.xml" {
        let mut globals_stack = Vec::new();
        if let Some(globals) = load_menu_xml_for_traits(
            "menus\\globals.xml", &mut read_file, &mut globals_stack, &mut warnings, 0, &no_inherited_entities,
        ) {
            collect_literal_texture_paths(&globals, false, false, None, &mut texture_paths, &mut atlas_paths);
        }
    }
    (extras, texture_paths, atlas_paths, warnings)
}
/// Collect evaluated filenames from every image tile, including tiles hidden
/// by their own or an ancestor's visibility. A hidden tile can become visible
/// later, and a `<copy>` formula may not exist as one literal DDS XML value.
fn collect_evaluated_image_paths(
    evaluation: &MenuEvaluation,
) -> (BTreeSet<String>, Vec<(String, String)>) {
    let mut texture_paths = BTreeSet::new();
    let mut filenames = Vec::new();
    for tile in &evaluation.tiles {
        if !tile.kind.eq_ignore_ascii_case("image") {
            continue;
        }
        let Some(filename) = tile.filename.as_ref().map(MenuValue::as_text) else { continue; };
        filenames.push((tile.path.clone(), filename.clone()));
        if let Some(path) = texture_path(&filename) {
            texture_paths.insert(path);
        }
    }
    (texture_paths, filenames)
}
fn build_tiles<F>(evaluation: &MenuEvaluation, extras: &BTreeMap<String, ExtraTileTraits>, mut read_texture: F) -> (Vec<BakedTile>, Vec<BakedTexture>, BuildStats, Vec<String>)
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    let mut path_to_index = BTreeMap::<String, u32>::new();
    let mut tiles = Vec::with_capacity(evaluation.tiles.len());
    let mut textures = Vec::<BakedTexture>::new();
    let mut texture_ids = BTreeMap::<String, u32>::new();
    let mut stats = BuildStats::default();
    let mut warnings = Vec::new();

    for tile in &evaluation.tiles {
        let parent = tile.path.rsplit_once('/')
            .and_then(|(parent, _)| path_to_index.get(parent).copied())
            .unwrap_or(NO_INDEX);
        let mut values = [0.0f32; 8];
        let mut known = 0u32;
        let properties = [
            (&tile.x, K_X, 0usize), (&tile.y, K_Y, 1),
            (&tile.width, K_WIDTH, 2), (&tile.height, K_HEIGHT, 3),
            (&tile.depth, K_DEPTH, 4), (&tile.alpha, K_ALPHA, 5),
            (&tile.visible, K_VISIBLE, 6),
        ];
        for (value, bit, index) in properties {
            if let Some(number) = numeric(value) {
                values[index] = number;
                known |= bit;
                stats.resolved_values += 1;
            } else {
                stats.unresolved_values += 1;
            }
        }
        // These traits are not part of EvaluatedTile, so only safe XML literals
        // are copied from the original tree; computed traits remain unresolved.
        let extra = extras.get(&tile.path).copied().unwrap_or_default();
        let font = if tile.kind.eq_ignore_ascii_case("text") {
            match extra.font {
                Some(value) => { known |= K_FONT; stats.resolved_values += 1; value }
                None => { stats.unresolved_values += 1; NO_FONT }
            }
        } else { NO_FONT };
        if let Some(zoom) = extra.zoom { values[7] = zoom; known |= K_ZOOM; stats.resolved_values += 1; }
        else { stats.unresolved_values += 1; }
        let color = if let Some(color) = extra.color { known |= K_COLOR; stats.resolved_values += 1; color }
            else { stats.unresolved_values += 1; 0 };

        let text = if tile.kind.eq_ignore_ascii_case("text") { value_text(&tile.string) } else { String::new() };
        let mut flags = if text.is_empty() { 0 } else { TF_HAS_TEXT };
        let mut texture = NO_INDEX;
        if tile.kind.eq_ignore_ascii_case("image") {
            if let Some(path) = tile.filename.as_ref().map(MenuValue::as_text).and_then(|v| texture_path(&v)) {
                stats.texture_paths_seen.insert(path.clone());
                if let Some(existing) = texture_ids.get(&path) {
                    texture = *existing;
                } else if let Some(bytes) = read_texture(&path) {
                    match decode_dds(&path, &bytes) {
                        Ok(image) => {
                            texture = textures.len() as u32;
                            texture_ids.insert(path, texture);
                            textures.push(image);
                            flags |= TF_HAS_TEXTURE;
                        }
                        Err(error) => { stats.texture_failures += 1; warnings.push(error); }
                    }
                } else {
                    stats.texture_failures += 1;
                    warnings.push(format!("missing texture: {path}"));
                }
            }
        }
        if texture != NO_INDEX { flags |= TF_HAS_TEXTURE; }
        let index = tiles.len() as u32;
        path_to_index.insert(tile.path.clone(), index);
        tiles.push(BakedTile {
            parent,
            kind: kind_id(&tile.kind),
            flags,
            values,
            color,
            known,
            texture,
            path: tile.path.clone(),
            text,
            font,
        });
    }
    (tiles, textures, stats, warnings)
}
fn encode_vui<F>(evaluation: &MenuEvaluation, extras: &BTreeMap<String, ExtraTileTraits>, read_texture: F) -> Result<(Vec<u8>, usize, usize, usize, Vec<String>), String>
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    encode_vui_with_extra_textures(evaluation, extras, &BTreeSet::new(), read_texture)
}
fn encode_vui_with_extra_textures<F>(
    evaluation: &MenuEvaluation,
    extras: &BTreeMap<String, ExtraTileTraits>,
    extra_texture_paths: &BTreeSet<String>,
    mut read_texture: F,
) -> Result<(Vec<u8>, usize, usize, usize, Vec<String>), String>
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    let (tiles, mut textures, mut stats, mut warnings) = build_tiles(evaluation, extras, &mut read_texture);
    // The VUI1 table is also the runtime's texture cache. Pack XML literals
    // from uninstantiated templates here, even though no static tile row refers
    // to them yet; the Vita HUD driver may instantiate those templates later.
    for path in extra_texture_paths {
        if !stats.texture_paths_seen.insert(path.clone()) { continue; }
        match read_texture(path) {
            Some(bytes) => match decode_dds(path, &bytes) {
                Ok(image) => textures.push(image),
                Err(error) => { stats.texture_failures += 1; warnings.push(error); }
            },
            None => {
                stats.texture_failures += 1;
                warnings.push(format!("missing texture: {path}"));
            }
        }
    }
    let tile_offset = HEADER_SIZE;
    let texture_offset = tile_offset.checked_add(tiles.len().checked_mul(TILE_SIZE).ok_or("VUI1 tile table overflow")?)
        .ok_or("VUI1 tile offset overflow")?;
    let strings_offset = texture_offset.checked_add(textures.len().checked_mul(TEXTURE_SIZE).ok_or("VUI1 texture table overflow")?)
        .ok_or("VUI1 strings offset overflow")?;

    let mut strings = Vec::new();
    let mut tile_string_refs = Vec::with_capacity(tiles.len());
    for tile in &tiles {
        let path = append_string(&mut strings, strings_offset, &tile.path)?;
        let text = append_string(&mut strings, strings_offset, &tile.text)?;
        tile_string_refs.push((path, text));
    }
    let mut texture_string_refs = Vec::with_capacity(textures.len());
    for texture in &textures {
        texture_string_refs.push(append_string(&mut strings, strings_offset, &texture.path)?);
    }
    let data_offset_unaligned = strings_offset.checked_add(strings.len()).ok_or("VUI1 data offset overflow")?;
    let data_offset = data_offset_unaligned.checked_add(3).ok_or("VUI1 data alignment overflow")? & !3;
    let mut data_offsets = Vec::with_capacity(textures.len());
    let mut pixel_data = Vec::new();
    for texture in &textures {
        let offset = data_offset.checked_add(pixel_data.len()).ok_or("VUI1 pixel offset overflow")?;
        data_offsets.push((as_u32(offset, "pixel offset")?, as_u32(texture.rgba.len(), "pixel length")?));
        pixel_data.extend_from_slice(&texture.rgba);
    }
    let total_len = data_offset.checked_add(pixel_data.len()).ok_or("VUI1 total length overflow")?;
    let total_len_u32 = as_u32(total_len, "file size")?;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(MAGIC);
    push_u16(&mut out, VERSION);
    push_u16(&mut out, HEADER_SIZE as u16);
    push_u32(&mut out, evaluation.screen_width.round().clamp(0.0, u32::MAX as f64) as u32);
    push_u32(&mut out, evaluation.screen_height.round().clamp(0.0, u32::MAX as f64) as u32);
    push_u32(&mut out, as_u32(tiles.len(), "tile count")?);
    push_u32(&mut out, as_u32(textures.len(), "texture count")?);
    push_u32(&mut out, as_u32(tile_offset, "tile table offset")?);
    push_u32(&mut out, as_u32(texture_offset, "texture table offset")?);
    push_u32(&mut out, as_u32(strings_offset, "string table offset")?);
    push_u32(&mut out, as_u32(data_offset, "pixel data offset")?);
    push_u32(&mut out, total_len_u32);

    for (tile, (path_ref, text_ref)) in tiles.iter().zip(tile_string_refs) {
        push_u32(&mut out, tile.parent);
        out.push(tile.kind);
        out.push(tile.flags);
        push_u16(&mut out, 0);
        for value in tile.values { push_f32(&mut out, value); }
        push_u32(&mut out, tile.color);
        push_u32(&mut out, tile.known);
        push_u32(&mut out, tile.texture);
        push_u32(&mut out, path_ref.0);
        push_u32(&mut out, path_ref.1);
        push_u32(&mut out, text_ref.0);
        push_u32(&mut out, text_ref.1);
        push_u16(&mut out, tile.font);
        push_u16(&mut out, 0);
    }
    for ((texture, path_ref), (data_ref, data_len)) in textures.iter().zip(texture_string_refs).zip(data_offsets) {
        push_u32(&mut out, texture.width);
        push_u32(&mut out, texture.height);
        push_u32(&mut out, data_ref);
        push_u32(&mut out, data_len);
        push_u32(&mut out, path_ref.0);
        push_u32(&mut out, path_ref.1);
    }
    out.extend_from_slice(&strings);
    out.resize(data_offset, 0);
    out.extend_from_slice(&pixel_data);
    if out.len() != total_len { return Err(format!("VUI1 size mismatch: encoded {} expected {total_len}", out.len())); }
    Ok((out, stats.resolved_values, stats.unresolved_values, stats.texture_failures, warnings))
}

/// Bake `<menu path>` to `<out>/ui/<menu-file-stem>.vui`.
pub fn run_ui_bake(data_dir: &Path, out_dir: &Path, menu_path: &str) -> Result<String, String> {
    if menu_path.trim().is_empty() { return Err("ui-bake requires a menu XML path, e.g. menus\\main\\hud_main_menu.xml".to_owned()); }
    let canonical_menu_path = if menu_path.replace('/', "\\").eq_ignore_ascii_case("menus\\inventory_menu.xml") {
        ui::inventory_driver::INVENTORY_MENU_FILE.to_owned()
    } else {
        menu_path.replace('/', "\\")
    };
    let menu_path = canonical_menu_path.as_str();
    let archives = ArchiveSet::open(data_dir, &[
        "Update.bsa", "Fallout - Misc.bsa", "Fallout - Textures.bsa", "Fallout - Textures2.bsa", // c-152: interface DDS live in Textures2
    ])?;
    let mut menu_xml_sources = MenuXmlSources::default();
    let is_inventory_menu = menu_path.eq_ignore_ascii_case(ui::inventory_driver::INVENTORY_MENU_FILE);
    let mut menu_instance = menu_eval::MenuInstance::load(
        menu_path,
        960.0,
        544.0,
        |path| {
            let result = archives.read(path);
            record_menu_xml_read(
                &mut menu_xml_sources,
                path,
                result.as_ref().map(|(bytes, _)| bytes.as_slice()),
            );
            result
        },
        &menu_eval::EmptyMenuEnvironment,
    )?;
    let mut inventory_warnings = Vec::new();
    let mut inventory_probe = false;
    let mut inventory_probe_roots = Vec::new();
    if is_inventory_menu {
        let (layout, mut warnings) = ui::inventory_driver::create_inventory_menu(&mut menu_instance, &menu_eval::EmptyMenuEnvironment)?;
        inventory_warnings.append(&mut warnings);
        inventory_probe = std::env::var("FNV_INV").map_or(false, |value| value == "1");
        if inventory_probe {
            inventory_probe_roots.extend(layout.row_roots.iter().take(3).copied());
            let samples = vec![
                ui::inventory_driver::InventoryEntry {
                    name: "10mm Pistol".to_owned(), count: 1, weight: 2.5, value: 50,
                    icon_path: String::new(), category: ui::inventory_driver::InventoryTab::Weapons, stats: Default::default(),
                },
                ui::inventory_driver::InventoryEntry {
                    name: "Service Rifle".to_owned(), count: 1, weight: 6.0, value: 120,
                    icon_path: String::new(), category: ui::inventory_driver::InventoryTab::Weapons, stats: Default::default(),
                },
                ui::inventory_driver::InventoryEntry {
                    name: "9mm Pistol".to_owned(), count: 1, weight: 2.0, value: 40,
                    icon_path: String::new(), category: ui::inventory_driver::InventoryTab::Weapons, stats: Default::default(),
                },
            ];
            ui::inventory_driver::update_inventory_menu(
                &mut menu_instance, &samples, &layout, 0,
                ui::inventory_driver::InventoryTab::Weapons,
            );
        } else {
            ui::inventory_driver::update_inventory_menu(
                &mut menu_instance, &[], &layout, 0,
                ui::inventory_driver::InventoryTab::Weapons,
            );
        }
    }
    let _ = menu_instance.evaluate(&menu_eval::EmptyMenuEnvironment);
    let evaluation = menu_instance.into_evaluation();
    let (evaluated_texture_paths, evaluated_image_filenames) = collect_evaluated_image_paths(&evaluation);
    let mut item_icon_file: Option<(Vec<u8>, usize, usize, String)> = None;
    if is_inventory_menu {
        match load_items_icon_paths(data_dir, out_dir) {
            Ok(Some((source, icons))) => {
                let (icon_bytes, decoded, mut icon_warnings) = encode_item_icon_file(
                    &icons,
                    |path| archives.read(path).map(|value| value.0),
                )?;
                inventory_warnings.append(&mut icon_warnings);
                item_icon_file = Some((icon_bytes, icons.len(), decoded, source));
            }
            Ok(None) => inventory_warnings.push("items.it1 was not found; item_icons.iic was not written".to_owned()),
            Err(error) => inventory_warnings.push(format!("could not read item icon paths: {error}")),
        }
    }
    if inventory_probe {
        for (name, root) in ["10mm Pistol", "Service Rifle", "9mm Pistol"]
            .into_iter().zip(inventory_probe_roots.iter().copied())
        {
            if let Some(tile) = evaluation.tiles.get(root) {
                let (x, y) = ui::inventory_driver::inventory_tile_position(&evaluation.tiles, root);
                let visible = tile.visible.as_ref().and_then(MenuValue::as_number).unwrap_or(0.0);
                eprintln!("FNV_INV item={name:?} tile={root} path={} position=({x:.1},{y:.1}) visible={visible:.0}", tile.path);
            }
        }
    }
    let (extra_traits, literal_texture_paths, extra_texture_atlases, extra_warnings) = collect_menu_extras(menu_path, |path| {
        let result = archives.read(path);
        record_menu_xml_read(
            &mut menu_xml_sources,
            path,
            result.as_ref().map(|(bytes, _)| bytes.as_slice()),
        );
        result.map(|(bytes, _)| bytes)
    });
    let mut extra_texture_paths = literal_texture_paths.clone();
    extra_texture_paths.extend(evaluated_texture_paths.iter().cloned());
    if menu_path.to_ascii_lowercase().ends_with("stats_menu.xml") {
        // c-289: icons StatsMenu sets from code (face, limbs, broken limbs).
        extra_texture_paths.extend(ui::stats_driver::code_set_texture_paths().iter().map(|p| format!("textures\\{}", p.to_ascii_lowercase())));
    }
    let menu_xml_written = write_menu_xml_sources(out_dir, &menu_xml_sources)?;
    let mut tai_cache = BTreeMap::new();
    let mut atlas_cache = BTreeMap::new();
    let mut read_archive_file = |path: &str| archives.read(path).map(|value| value.0);
    let (bytes, resolved, unresolved, texture_failures, mut warnings) = encode_vui_with_extra_textures(&evaluation, &extra_traits, &extra_texture_paths, |path| {
        // A filename paired with texatlas is an atlas key, not a standalone DDS.
        // Resolve that key first, matching the game's atlas lookup behaviour.
        if let Some(tai_path) = extra_texture_atlases.get(path) {
            if let Some(bytes) = read_tai_texture(path, tai_path, &mut read_archive_file, &mut tai_cache, &mut atlas_cache) {
                return Some(bytes);
            }
        }
        read_archive_file(path)
    })?;
    warnings.extend(extra_warnings);
    warnings.extend(inventory_warnings);
    let normalized_menu = menu_path.replace('\\', "/");
    let stem = Path::new(&normalized_menu)
        .file_stem().and_then(|s| s.to_str()).ok_or("menu path has no file name")?;
    let output_dir = out_dir.join("ui");
    fs::create_dir_all(&output_dir).map_err(|e| format!("creating {}: {e}", output_dir.display()))?;
    let output = output_dir.join(format!("{stem}.vui"));
    eprintln!("  menu XML: requested={} available={} written={menu_xml_written}", menu_xml_sources.requested.len(), menu_xml_sources.files.len());
    fs::write(&output, &bytes).map_err(|e| format!("writing {}: {e}", output.display()))?;
    let item_icon_file_bytes = if let Some((icon_bytes, icon_count, decoded, source)) = item_icon_file {
        let icon_output = output_dir.join("item_icons.iic");
        fs::write(&icon_output, &icon_bytes)
            .map_err(|error| format!("writing {}: {error}", icon_output.display()))?;
        let missing = icon_count.saturating_sub(decoded);
        eprintln!(
            "IIC1 {}: source={} icons={icon_count} decoded={decoded} placeholder={missing} bytes={}",
            icon_output.display(), source, icon_bytes.len()
        );
        icon_bytes.len()
    } else { 0 };
    let tile_count = evaluation.tiles.len();
    let texture_count = read_u32(&bytes, 20).unwrap_or(0);
    eprintln!("VUI1 {}: tiles={tile_count} resolved_values={resolved} unresolved_values={unresolved} textures={texture_count} xml_image_texture_paths={} evaluated_image_texture_paths={} queued_texture_paths={} texture_failures={texture_failures} bytes={}", output.display(), literal_texture_paths.len(), evaluated_texture_paths.len(), extra_texture_paths.len(), bytes.len());
    if std::env::var("FNV_HUD").ok().as_deref() == Some("1") {
        eprintln!("FNV_HUD: menu={menu_path}");
        eprintln!("FNV_HUD: {} unique literal DDS path(s) found across expanded menu XML and templates", literal_texture_paths.len());
        for path in &literal_texture_paths {
            eprintln!("FNV_HUD_LITERAL_TEXTURE {path}");
        }
        eprintln!("FNV_HUD: {} image <filename> value(s) after evaluation; {} unique DDS key(s)", evaluated_image_filenames.len(), evaluated_texture_paths.len());
        for (tile_path, filename) in &evaluated_image_filenames {
            let key = texture_path(filename).unwrap_or_else(|| "<not-a-dds>".to_owned());
            eprintln!("FNV_HUD_EVALUATED_FILENAME tile={tile_path} value={filename:?} key={key}");
        }
        for path in &evaluated_texture_paths {
            eprintln!("FNV_HUD_EVALUATED_TEXTURE {path}");
        }
        eprintln!("FNV_HUD: {} unique texture key(s) queued for VUI", extra_texture_paths.len());
        for path in &extra_texture_paths {
            eprintln!("FNV_HUD_TEXTURE {path}");
        }
    }
    for warning in warnings { eprintln!("  warning: {warning}"); }
    for warning in &evaluation.warnings { eprintln!("  menu-eval: {warning}"); }
    Ok(format!("Wrote {}: tiles={tile_count} resolved_values={resolved} unresolved_values={unresolved} textures={texture_count} texture_failures={texture_failures} bytes={} item_icon_file_bytes={item_icon_file_bytes}", output.display(), bytes.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    #[test]
    fn texture_paths_resolve_bare_interface_and_prefixed_names() {
        assert_eq!(
            texture_path("solid.dds").as_deref(),
            Some("textures\\interface\\shared\\solid.dds"),
        );
        assert_eq!(
            texture_path(r"Interface\HUD\icon.dds").as_deref(),
            Some("textures\\interface\\hud\\icon.dds"),
        );
        assert_eq!(
            texture_path(r"textures\interface\hud\icon.dds").as_deref(),
            Some("textures\\interface\\hud\\icon.dds"),
        );
    }
    #[test]
    fn items_it1_icon_paths_are_extracted_and_normalized_for_the_vui_cache() {
        let name = b"Test Item";
        let icon = b"Interface\\Icons\\TestItem.dds";
        let mut pool = Vec::new();
        pool.extend_from_slice(name);
        let icon_offset = pool.len() as u32;
        pool.extend_from_slice(icon);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"IT1\0");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(pool.len() as u32).to_le_bytes());
        let mut entry = [0u8; 32];
        entry[0..4].copy_from_slice(&0x0100_0001u32.to_le_bytes());
        entry[4] = 11; // WEAP
        entry[8..12].copy_from_slice(&25i32.to_le_bytes());
        entry[12..16].copy_from_slice(&2.5f32.to_le_bytes());
        entry[16..20].copy_from_slice(&0u32.to_le_bytes());
        entry[20..24].copy_from_slice(&(name.len() as u32).to_le_bytes());
        entry[24..28].copy_from_slice(&icon_offset.to_le_bytes());
        entry[28..32].copy_from_slice(&(icon.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&entry);
        bytes.extend_from_slice(&pool);
        assert_eq!(
            parse_items_icon_paths(&bytes).unwrap(),
            vec!["textures\\interface\\icons\\testitem.dds".to_owned()],
        );
    }
    fn test_dds_rgba_4x4() -> Vec<u8> {
        let mut bytes = vec![0u8; 128 + 4 * 4 * 4];
        bytes[0..4].copy_from_slice(b"DDS ");
        bytes[4..8].copy_from_slice(&124u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&4u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&4u32.to_le_bytes());
        bytes[84..88].copy_from_slice(b"RGBA");
        for px in bytes[128..].chunks_exact_mut(4) { px.copy_from_slice(&[10, 20, 30, 255]); }
        bytes
    }
    #[test]
    fn item_icon_file_is_indexed_compact_and_decodable_without_game_data() {
        let paths = vec!["textures\\interface\\icons\\test.dds".to_owned()];
        let dds = test_dds_rgba_4x4();
        let (bytes, decoded, warnings) = encode_item_icon_file(&paths, |_| Some(dds.clone())).unwrap();
        assert_eq!(decoded, 1);
        assert!(warnings.is_empty());
        let file = ui::icons::IconFile::parse(&bytes).unwrap();
        assert_eq!(file.path(0), Some("textures\\interface\\icons\\test.dds"));
        let mut rgba = vec![0u8; ui::icons::ICON_RGBA_BYTES];
        file.decode_rgba(0, &mut rgba).unwrap();
        assert_eq!(&rgba[..4], &[17, 17, 34, 255]);
        assert_eq!(bytes.len(), ui::icons::ICON_HEADER_SIZE + ui::icons::ICON_ENTRY_SIZE
            + paths[0].len() + ui::icons::ICON_PACKED_BYTES);
    }

    #[test]
    fn missing_item_icon_keeps_its_index_with_transparent_pixels() {
        let paths = vec!["textures\\missing.dds".to_owned()];
        let (bytes, decoded, warnings) = encode_item_icon_file(&paths, |_| None).unwrap();
        assert_eq!(decoded, 0);
        assert_eq!(warnings.len(), 1);
        let file = ui::icons::IconFile::parse(&bytes).unwrap();
        assert_eq!(file.path(0), Some("textures\\missing.dds"));
        let mut rgba = vec![1u8; ui::icons::ICON_RGBA_BYTES];
        file.decode_rgba(0, &mut rgba).unwrap();
        assert_eq!(&rgba[..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn synthetic_menu_round_trips_tiles_parent_text_and_deduplicated_rgba_texture() {
        let xml = r#"<menu name="Root"><rect name="Panel"><image name="Icon"><filename>Interface\\HUD\\icon.dds</filename><x>12</x><zoom>60</zoom><red>255</red><green>0</green><blue>0</blue></image><text name="Label"><font>2</font><string>&-sStatsXP;</string><y>23</y></text><image name="Icon2"><filename>textures\\interface\\hud\\icon.dds</filename></image></rect><template name="meter"><image name="MeterImage"><filename><copy>Interface\\HUD\\meter.dds</copy></filename></image></template></menu>"#;
        let mut files = BTreeMap::new();
        files.insert("menus\\test.xml".to_owned(), (xml.as_bytes().to_vec(), "test".to_owned()));
        let evaluation = menu_eval::evaluate_menu_960x544(
            "menus\\test.xml",
            |path| files.get(path).cloned(),
            &menu_eval::EmptyMenuEnvironment,
        ).unwrap();
        assert_eq!(evaluation.tiles.len(), 5);
        files.insert("menus\\globals.xml".to_owned(), (
            br#"<globals><template name="global_meter"><image><filename><copy>Interface\\HUD\\global.dds</copy></filename></image></template></globals>"#.to_vec(),
            "test globals".to_owned(),
        ));
        let dds = test_dds_rgba_4x4();
        let (extras, xml_texture_paths, _atlas_paths, extra_warnings) = collect_menu_extras("menus\\test.xml", |path| files.get(path).map(|entry| entry.0.clone()));
        assert!(extra_warnings.is_empty(), "{extra_warnings:?}");
        assert!(xml_texture_paths.contains("textures\\interface\\hud\\meter.dds"));
        assert!(xml_texture_paths.contains("textures\\interface\\hud\\global.dds"));
        let (bytes, resolved, unresolved, texture_failures, warnings) = encode_vui_with_extra_textures(&evaluation, &extras, &xml_texture_paths, |path| {
            if path == "textures\\interface\\hud\\icon.dds" || path == "textures\\interface\\hud\\meter.dds" || path == "textures\\interface\\hud\\global.dds" { Some(dds.clone()) } else { None }
        }).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(texture_failures, 0);
        assert!(resolved >= 2);
        assert!(unresolved >= 2); // unspecified/dynamic traits stay explicitly unresolved
        assert_eq!(&bytes[0..4], MAGIC);
        assert_eq!(read_u32(&bytes, 16), Some(5)); // five tile records
        assert_eq!(read_u32(&bytes, 20), Some(3)); // evaluated, local-template and globals-template textures
        assert!(bytes.windows(b"textures\\interface\\hud\\meter.dds".len()).any(|w| w == b"textures\\interface\\hud\\meter.dds"));
        assert!(bytes.windows(b"textures\\interface\\hud\\global.dds".len()).any(|w| w == b"textures\\interface\\hud\\global.dds"));
        let tile_offset = read_u32(&bytes, 24).unwrap() as usize;
        assert_eq!(read_u32(&bytes, tile_offset), Some(NO_INDEX)); // root parent
        let panel_offset = tile_offset + TILE_SIZE;
        assert_eq!(read_u32(&bytes, panel_offset), Some(0)); // Panel -> Root
        let icon_index = evaluation.tiles.iter().position(|t| t.name.as_deref() == Some("Icon")).unwrap();
        let icon_at = tile_offset + icon_index * TILE_SIZE;
        assert_eq!(u32::from_le_bytes(bytes[icon_at + 40..icon_at + 44].try_into().unwrap()), 0xFF00_00FF);
        assert_eq!(f32::from_bits(read_u32(&bytes, icon_at + 36).unwrap()), 60.0);
        let icon_known = read_u32(&bytes, icon_at + 44).unwrap();
        assert_ne!(icon_known & K_COLOR, 0);
        assert_ne!(icon_known & K_ZOOM, 0);
        let icon2_index = evaluation.tiles.iter().position(|t| t.name.as_deref() == Some("Icon2")).unwrap();
        let icon2_at = tile_offset + icon2_index * TILE_SIZE;
        assert_eq!(f32::from_bits(read_u32(&bytes, icon2_at + 36).unwrap()), 100.0);
        let label_index = evaluation.tiles.iter().position(|t| t.name.as_deref() == Some("Label")).unwrap();
        let label_at = tile_offset + label_index * TILE_SIZE;
        assert_eq!(u16::from_le_bytes([bytes[label_at + 68], bytes[label_at + 69]]), 2);
        assert_eq!(bytes[label_at + 70], 0); // reserved field remains independent
        let text_off = read_u32(&bytes, label_at + 60).unwrap() as usize;
        let text_len = read_u32(&bytes, label_at + 64).unwrap() as usize;
        assert_eq!(&bytes[text_off..text_off + text_len], b"&-sStatsXP;");
        assert!(bytes.len() > read_u32(&bytes, 36).unwrap() as usize);
    }
    #[test]
    fn menu_xml_reads_are_recorded_and_mirrored_beneath_ui_menus() {
        let mut sources = MenuXmlSources::default();
        record_menu_xml_read(&mut sources, "menus\\main\\hud.xml", Some(b"<menu/>"));
        record_menu_xml_read(&mut sources, "menus\\globals.xml", Some(b"<globals/>"));
        record_menu_xml_read(&mut sources, "menus\\prefabs\\missing.xml", None);
        record_menu_xml_read(&mut sources, "textures\\ui.dds", Some(b"not XML"));

        assert_eq!(sources.requested.len(), 3);
        assert_eq!(sources.files.len(), 2);
        assert_eq!(menu_xml_relative_path("menus\\main\\hud.xml").as_deref(), Some("main\\hud.xml"));
        assert_eq!(menu_xml_relative_path("textures\\ui.dds"), None);

        let out = std::env::temp_dir().join(format!("fnv-ui-menu-source-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        assert_eq!(write_menu_xml_sources(&out, &sources).unwrap(), 2);
        assert_eq!(fs::read(out.join("ui/menus/main/hud.xml")).unwrap(), b"<menu/>");
        assert_eq!(fs::read(out.join("ui/menus/globals.xml")).unwrap(), b"<globals/>");
        fs::remove_dir_all(out).unwrap();
    }
    #[test]
    fn literal_extra_traits_follow_includes_and_keep_dynamic_values_unresolved() {
        let mut files = BTreeMap::new();
        files.insert("menus\\main\\hud.xml".to_owned(), br#"<menu name="Root"><systemcolor</systemcolor><include src="shared.xml"/><text name="Local"><font>3</font><zoom>75</zoom><red>255</red><green>0</green><blue>0</blue></text><text name="DefaultFont"/><text name="Dynamic"><font><copy src="parent()" trait="font"/></font></text></menu>"#.to_vec());
        files.insert("menus\\main\\shared.xml".to_owned(), br#"<prefab><text name="Included"><font><copy>4</copy></font><zoom><copy>80</copy></zoom></text><template name="included"><image><filename><copy>Interface\\HUD\\included.dds</copy></filename></image><filename_source><copy>Interface\\VATS\\vats_bar.dds</copy></filename_source><image><filename><copy src="parent()" trait="filename_source"/></filename></image></template></prefab>"#.to_vec());
        let (extras, texture_paths, atlas_paths, warnings) = collect_menu_extras("menus\\main\\hud.xml", |path| files.get(path).cloned());
        assert!(texture_paths.contains("textures\\interface\\hud\\included.dds"));
        assert!(texture_paths.contains("textures\\interface\\vats\\vats_bar.dds"));
        assert!(atlas_paths.is_empty());
        assert_eq!(extras.get("Root/Local").and_then(|v| v.font), Some(3));
        assert_eq!(extras.get("Root/Local").and_then(|v| v.zoom), Some(75.0));
        assert_eq!(extras.get("Root/Local").and_then(|v| v.color), Some(0xFF00_00FF));
        assert_eq!(extras.get("Root/Included").and_then(|v| v.font), Some(4));
        assert_eq!(extras.get("Root/Included").and_then(|v| v.zoom), Some(80.0));
        assert_eq!(extras.get("Root/DefaultFont").and_then(|v| v.font), Some(1));
        assert_eq!(extras.get("Root/Dynamic").and_then(|v| v.font), None);
        assert!(warnings.is_empty(), "{warnings:?}");
    }
    #[test]
    fn parent_dtd_entity_in_included_prefab_copy_adds_vats_texture() {
        let mut files = BTreeMap::new();
        files.insert("menus\\main\\hud.xml".to_owned(), br#"<!DOCTYPE menu [
            <!-- <!ENTITY fake_path "Interface\\VATS\\fake.dds"> -->
            <!ENTITY vats_path "Interface\\VATS\\vats_bar.dds">
            <!ENTITY vats_bar "&vats_path;">
        ]>
        <menu name="Root"><include src="vats_prefab.xml"/></menu>"#.to_vec());
        files.insert("menus\\main\\vats_prefab.xml".to_owned(), br#"<prefab>
            <image name="VATSBar"><filename><copy>&vats_bar;</copy></filename></image>
            <image name="FakeBar"><filename><copy>&fake_path;</copy></filename></image>
        </prefab>"#.to_vec());
        let (_extras, texture_paths, _atlases, warnings) = collect_menu_extras(
            "menus\\main\\hud.xml",
            |path| files.get(path).cloned(),
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(texture_paths.contains("textures\\interface\\vats\\vats_bar.dds"));
        assert!(!texture_paths.contains("textures\\interface\\vats\\fake.dds"));
    }
    #[test]
    fn evaluated_image_filenames_include_hidden_tiles_and_copy_operands_build_the_path() {
        let mut files = BTreeMap::new();
        files.insert("menus\\test.xml".to_owned(), br#"<menu name="Root">
            <rect name="HiddenParent"><visible>0</visible>
                <image name="HiddenVATSBar"><filename>
                    <copy src="globals" trait="_vats_prefix"/>
                    <copy src="globals" trait="_vats_name"/>
                </filename></image>
                <image name="HiddenVATSBarDuplicate"><filename>
                    <copy src="globals" trait="_vats_prefix"/>
                    <copy src="globals" trait="_vats_name"/>
                </filename></image>
            </rect>
        </menu>"#.to_vec());
        files.insert("menus\\globals.xml".to_owned(), br#"<globals>
            <_vats_prefix>Interface\\VATS\\</_vats_prefix>
            <_vats_name>vats_bar.dds</_vats_name>
        </globals>"#.to_vec());

        let (extras, literal_paths, _atlases, warnings) =
            collect_menu_extras("menus\\test.xml", |path| files.get(path).cloned());
        assert!(warnings.is_empty(), "{warnings:?}");
        let vats_key = "textures\\interface\\vats\\vats_bar.dds";
        // The literal pass sees only the bare final operand, which canonicalizes
        // under Interface\Shared; it cannot infer the evaluated VATS directory.
        assert!(!literal_paths.contains(vats_key));
        assert!(literal_paths.contains("textures\\interface\\shared\\vats_bar.dds"));

        let mut menu = menu_eval::MenuInstance::load(
            "menus\\test.xml",
            960.0,
            544.0,
            |path| files.get(path).cloned().map(|bytes| (bytes, "synthetic".to_owned())),
            &menu_eval::EmptyMenuEnvironment,
        ).unwrap();
        let _ = menu.evaluate(&menu_eval::EmptyMenuEnvironment);
        let evaluation = menu.into_evaluation();
        let hidden_image_index = evaluation.tiles.iter()
            .position(|tile| tile.kind.eq_ignore_ascii_case("image"))
            .expect("synthetic VATS image tile");
        let mut draw_items = Vec::new();
        ui::menu_retained::build_draw_items(&evaluation.tiles, &mut draw_items);
        assert!(!draw_items[hidden_image_index].visible, "fixture image must be hidden by its parent");

        let (evaluated_paths, filenames) = collect_evaluated_image_paths(&evaluation);
        assert_eq!(filenames.len(), 2, "both hidden images must still be collected: {filenames:?}");
        assert!(filenames.iter().all(|(_, value)| value.as_str() == r"Interface\\VATS\\vats_bar.dds"));
        assert_eq!(evaluated_paths.len(), 1, "duplicate filenames must share one canonical key");
        assert!(evaluated_paths.contains(vats_key));
        let mut queued_paths = literal_paths;
        queued_paths.extend(evaluated_paths.iter().cloned());
        assert!(queued_paths.contains(vats_key));
        // Exercise the same archive-backed extra-texture path used by the baker,
        // proving the hidden tile's evaluated key reaches the VUI texture table.
        let dds = test_dds_rgba_4x4();
        let mut archive_reads = Vec::new();
        let (vui, _, _, failures, encode_warnings) = encode_vui_with_extra_textures(
            &MenuEvaluation::default(),
            &extras,
            &evaluated_paths,
            |path| {
                archive_reads.push(path.to_owned());
                if path == vats_key { Some(dds.clone()) } else { None }
            },
        ).unwrap();
        assert_eq!(failures, 0, "{encode_warnings:?}");
        assert!(encode_warnings.is_empty(), "{encode_warnings:?}");
        assert_eq!(archive_reads, vec![vats_key.to_owned()]);
        assert_eq!(read_u32(&vui, 20), Some(1));
        assert!(vui.windows(vats_key.len()).any(|window| window == vats_key.as_bytes()));
    }
    #[test]
    fn escaped_parent_entity_reference_is_not_reexpanded_in_an_include() {
        let mut files = BTreeMap::new();
        files.insert("menus\\main\\hud.xml".to_owned(), br#"<!DOCTYPE menu [
            <!ENTITY vats_bar "Interface\\VATS\\vats_bar.dds">
        ]>
        <menu name="Root"><include src="escaped_prefab.xml"/></menu>"#.to_vec());
        files.insert("menus\\main\\escaped_prefab.xml".to_owned(), br#"<prefab>
            <image name="Literal"><filename>&amp;vats_bar;</filename></image>
        </prefab>"#.to_vec());
        let (_extras, texture_paths, _atlases, warnings) = collect_menu_extras(
            "menus\\main\\hud.xml",
            |path| files.get(path).cloned(),
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!texture_paths.contains("textures\\interface\\vats\\vats_bar.dds"));
    }
    #[test]
    fn unnamed_root_and_fragment_paths_match_menu_eval() {
        let mut files = BTreeMap::new();
        files.insert("menus\\test.xml".to_owned(), b"<menu><text><font>5</font></text></menu>".to_vec());
        let (extras, texture_paths, _atlas_paths, warnings) = collect_menu_extras("menus\\test.xml", |path| files.get(path).cloned());
        assert!(texture_paths.is_empty());
        assert_eq!(extras.get("menu/text[1]").and_then(|v| v.font), Some(5));
        assert!(warnings.is_empty(), "{warnings:?}");
        files.insert("menus\\fragment.xml".to_owned(), b"<menu><text><font>6</font></text></menu><menu><text><font>7</font></text></menu>".to_vec());
        let (extras, texture_paths, _atlas_paths, warnings) = collect_menu_extras("menus\\fragment.xml", |path| files.get(path).cloned());
        assert!(texture_paths.is_empty());
        assert_eq!(extras.get("#fragment/menu[1]/text[2]").and_then(|v| v.font), Some(6));
        assert_eq!(extras.get("#fragment/menu[3]/text[4]").and_then(|v| v.font), Some(7));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn missing_or_non_dds_textures_remain_unbound_and_reported() {
        let xml = r#"<menu name="Root"><image name="Missing"><filename>Interface\\HUD\\missing.dds</filename></image></menu>"#;
        let mut files = BTreeMap::new();
        files.insert("menus\\test.xml".to_owned(), (xml.as_bytes().to_vec(), "test".to_owned()));
        let evaluation = menu_eval::evaluate_menu_960x544("menus\\test.xml", |p| files.get(p).cloned(), &menu_eval::EmptyMenuEnvironment).unwrap();
        let (_bytes, _resolved, _unresolved, texture_failures, warnings) = encode_vui(&evaluation, &BTreeMap::new(), |_| None).unwrap();
        assert_eq!(texture_failures, 1);
        assert!(warnings.iter().any(|w| w.contains("missing texture")));
    }
    #[test]
    fn texatlas_paths_are_preserved_for_all_four_missing_shared_textures() {
        let xml = br#"<menu name="Root">
            <image name="Square"><filename>square.dds</filename><texatlas>Interface\InterfaceShared.tai</texatlas></image>
            <image name="SquareFilled"><filename>square_filled.dds</filename><texatlas>Interface\InterfaceShared.tai</texatlas></image>
            <image name="FadeTop"><filename>Interface\Shared\Line\fade_to_top.dds</filename><texatlas>Interface\InterfaceShared.tai</texatlas></image>
            <image name="FadeBottom"><filename>fade_to_bottom.dds</filename><texatlas>Interface\InterfaceShared.tai</texatlas></image>
        </menu>"#;
        let mut files = BTreeMap::new();
        files.insert("menus\\test.xml".to_owned(), xml.to_vec());
        let (_extras, paths, atlases, warnings) = collect_menu_extras("menus\\test.xml", |path| files.get(path).cloned());
        assert!(warnings.is_empty(), "{warnings:?}");
        let tai = "textures\\interface\\interfaceshared.tai";
        for path in [
            "textures\\interface\\shared\\square.dds",
            "textures\\interface\\shared\\square_filled.dds",
            "textures\\interface\\shared\\line\\fade_to_top.dds",
            "textures\\interface\\shared\\fade_to_bottom.dds",
        ] {
            assert!(paths.contains(path), "missing collected path {path}");
            assert_eq!(atlases.get(path).map(String::as_str), Some(tai), "wrong atlas for {path}");
        }
    }
    fn test_atlas_rgba_dds() -> Vec<u8> {
        let mut bytes = vec![0u8; 128 + 4 * 4 * 4];
        bytes[0..4].copy_from_slice(b"DDS ");
        bytes[4..8].copy_from_slice(&124u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&4u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&4u32.to_le_bytes());
        bytes[84..88].copy_from_slice(b"RGBA");
        for y in 0..4usize {
            for x in 0..4usize {
                let at = 128 + (y * 4 + x) * 4;
                bytes[at..at + 4].copy_from_slice(&[x as u8, y as u8, (y * 4 + x) as u8, 255]);
            }
        }
        bytes
    }
    #[test]
    fn tai_subtextures_are_cropped_from_the_shared_dds_atlas() {
        let tai = b"square.dds\tInterfaceShared0.dds, 0, 2D, 0.125, 0.125, 0.0, 0.25, 0.25\n\
square_filled.dds\tInterfaceShared0.dds, 0, 2D, 0.625, 0.125, 0.0, 0.25, 0.25\n\
fade_to_top.dds\tInterfaceShared0.dds, 0, 2D, 0.125, 0.625, 0.0, 0.25, 0.25\n\
fade_to_bottom.dds\tInterfaceShared0.dds, 0, 2D, 0.625, 0.625, 0.0, 0.25, 0.25\n";
        let tai_path = "textures\\interface\\interfaceshared.tai";
        let atlas_path = "textures\\interface\\interfaceshared0.dds";
        let mut files = BTreeMap::new();
        files.insert(tai_path.to_owned(), tai.to_vec());
        files.insert(atlas_path.to_owned(), test_atlas_rgba_dds());
        let mut read_file = |path: &str| files.get(path).cloned();
        let mut tai_cache = BTreeMap::new();
        let mut atlas_cache = BTreeMap::new();
        for (logical_name, x, y) in [
            ("square.dds", 0u8, 0u8),
            ("square_filled.dds", 2u8, 0u8),
            ("Interface\\Shared\\Line\\fade_to_top.dds", 0u8, 2u8),
            ("fade_to_bottom.dds", 2u8, 2u8),
        ] {
            let path = texture_path(logical_name).unwrap();
            let bytes = read_tai_texture(&path, tai_path, &mut read_file, &mut tai_cache, &mut atlas_cache).unwrap();
            let image = decode_dds(&path, &bytes).unwrap();
            assert_eq!((image.width, image.height), (2, 2));
            assert_eq!(&image.rgba[..4], &[x, y, y * 4 + x, 255]);
        }
        assert_eq!(tai_cache.len(), 1);
        assert_eq!(atlas_cache.len(), 1);
    }
}
