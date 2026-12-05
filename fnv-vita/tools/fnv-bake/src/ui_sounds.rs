//! Bake pickup/drop and Pip-Boy UI sounds into the compact `UIS1` table.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use esm::{flags, sig, FormId, FourCC, Plugin, Record};
#[cfg(test)]
use esm::{RecordHeader, Subrecord};

use crate::bake::ArchiveSet;
use crate::sfx::{self, SounData};

const SIG_SOUN: FourCC = FourCC::new(b"SOUN");
const SIG_NPC: FourCC = FourCC::new(b"NPC_");
const SIG_REFR: FourCC = FourCC::new(b"REFR");
const SIG_CNTO: FourCC = FourCC::new(b"CNTO");
const SIG_YNAM: FourCC = FourCC::new(b"YNAM");
const SIG_ZNAM: FourCC = FourCC::new(b"ZNAM");
const SIG_ETYP: FourCC = FourCC::new(b"ETYP");
const NO_CLIP: u16 = u16::MAX;
const HEADER_BYTES: usize = 40;
const ROW_V1_BYTES: usize = 8;
const ROW_V2_BYTES: usize = 12;
/// c-279: menu navigation sounds (menu XML clicksound/mouseoversound names).
const MENU_SOUND_EDIDS: [&str; 6] = ["UIMenuFocus", "UIMenuOK", "UIMenuCancel", "UIMenuPrevNext", "UIMenuMode", "UIPipBoyTab"];
const UI_SOUND_EDIDS: [&str; 11] = [
    "UIItemGenericUp",
    "UIItemGenericDown",
    "UIItemGunsBigUp",
    "UIItemGunsBigDown",
    "UIItemGunsSmallUp",
    "UIItemGunsSmallDown",
    "UIItemMeleeUp",
    "UIItemMeleeDown",
    "UIPipBoyAccessUp",
    "UIPipBoyAccessDown",
    "UIPipBoyHumLP",
];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClipRange {
    first: u16,
    count: u16,
}
impl ClipRange {
    fn none() -> Self {
        Self { first: NO_CLIP, count: 0 }
    }
    fn single(clip: u16) -> Self {
        if clip == NO_CLIP {
            Self::none()
        } else {
            Self { first: clip, count: 1 }
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ItemSoundPair {
    up: Option<u32>,
    down: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct UiSoundRow {
    base_form_id: u32,
    up_clip: ClipRange,
    down_clip: ClipRange,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct UiSoundIndex {
    clip_count: u32,
    named_clips: [u16; 11],
    rows: Vec<UiSoundRow>,
}

fn read_u32(data: &[u8]) -> Option<u32> {
    let bytes: [u8; 4] = data.get(..4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn sound_form_id(record: &Record, tag: FourCC) -> Option<u32> {
    read_u32(&record.get(tag)?.data).filter(|&form_id| form_id != 0)
}

/// Resolve one item exactly as `Actor::GetPickUpSoundName` selects its SOUNs:
/// the item's own YNAM/ZNAM first, then its WEAP equip-type pair, else generic.
fn resolve_item_sound(
    kind: FourCC,
    record: &Record,
    named_sound_ids: &[Option<u32>; 11],
) -> ItemSoundPair {
    let (default_up, default_down) = if kind == FourCC::new(b"WEAP") {
        match record.get(SIG_ETYP).and_then(|sub| read_u32(&sub.data)) {
            Some(0) => (2, 3),
            Some(2) => (4, 5),
            Some(3) => (6, 7),
            _ => (0, 1),
        }
    } else {
        (0, 1)
    };

    ItemSoundPair {
        up: sound_form_id(record, SIG_YNAM).or(named_sound_ids[default_up]),
        down: sound_form_id(record, SIG_ZNAM).or(named_sound_ids[default_down]),
    }
}

/// The pickup-capable base types mirror `items.rs::kind_to_code`.
fn is_item_kind(kind: FourCC) -> bool {
    kind == FourCC::new(b"MISC")
        || kind == FourCC::new(b"WEAP")
        || kind == FourCC::new(b"AMMO")
        || kind == FourCC::new(b"ALCH")
        || kind == FourCC::new(b"BOOK")
        || kind == FourCC::new(b"NOTE")
        || kind == FourCC::new(b"KEYM")
        || kind == FourCC::new(b"ARMO")
        || kind == FourCC::new(b"CONT")
}

/// Collect unique item base forms from placed REFRs in the requested runtime
/// cells, then add the CNTO inventory entries of NPC_ 00000007 (the player).
fn collect_item_form_ids(plugin: &Plugin, cells_csv: &str) -> Result<BTreeSet<u32>, String> {
    let requested: Vec<String> = cells_csv
        .split(',')
        .map(str::trim)
        .filter(|cell| !cell.is_empty())
        .map(str::to_owned)
        .collect();
    if requested.is_empty() {
        return Err("ui-sounds requires a comma-separated list of runtime cell keys".into());
    }

    let runtime_cells = sfx::collect_runtime_cell_names(plugin);
    let mut selected_cells = BTreeSet::<u32>::new();
    for requested_cell in &requested {
        let found = runtime_cells.iter().find_map(|(&form_id, runtime_name)| {
            runtime_name
                .eq_ignore_ascii_case(requested_cell)
                .then_some(form_id)
        });
        let Some(form_id) = found else {
            return Err(format!("runtime CELL key not found: {requested_cell}"));
        };
        selected_cells.insert(form_id);
    }

    let mut item_ids = BTreeSet::<u32>::new();
    for entry in plugin.records() {
        if entry.header.kind != SIG_REFR {
            continue;
        }
        if entry.header.flags & (flags::DELETED | flags::INITIALLY_DISABLED) != 0 {
            continue;
        }
        let Some(cell_id) = entry.cell.map(|form_id| form_id.0) else {
            continue;
        };
        if !selected_cells.contains(&cell_id) {
            continue;
        }

        let reference = plugin
            .record(entry)
            .map_err(|error| format!("REFR {:08X}: {error}", entry.header.form_id.0))?;
        let Some(base_form_id) = reference.get(sig::NAME).and_then(|sub| read_u32(&sub.data))
        else {
            continue;
        };
        if base_form_id == 0 {
            continue;
        }
        if let Some(base_entry) = plugin.get(FormId(base_form_id)) {
            if is_item_kind(base_entry.header.kind) {
                item_ids.insert(base_form_id);
            }
        }
    }

    let player_entry = plugin
        .get(FormId(0x0000_0007))
        .ok_or_else(|| "NPC_ 00000007 was not found in FalloutNV.esm".to_owned())?;
    if player_entry.header.kind != SIG_NPC {
        return Err(format!(
            "FormID 00000007 is {}, expected NPC_",
            player_entry.header.kind
        ));
    }
    let player = plugin
        .record(player_entry)
        .map_err(|error| format!("NPC_ 00000007: {error}"))?;
    for subrecord in player.get_all(SIG_CNTO) {
        // CNTO rows are FormID (u32) + count (i32), as in items.rs.
        if subrecord.data.len() < 8 {
            continue;
        }
        let Some(base_form_id) = read_u32(&subrecord.data) else {
            continue;
        };
        if base_form_id == 0 {
            continue;
        }
        if let Some(base_entry) = plugin.get(FormId(base_form_id)) {
            if is_item_kind(base_entry.header.kind) {
                item_ids.insert(base_form_id);
            }
        }
    }

    Ok(item_ids)
}

fn load_soun_records(
    plugin: &Plugin,
) -> Result<(BTreeMap<u32, SounData>, BTreeMap<String, u32>), String> {
    let mut sounds_by_id = BTreeMap::<u32, SounData>::new();
    let mut sounds_by_edid = BTreeMap::<String, u32>::new();
    for entry in plugin.records_of_type(SIG_SOUN) {
        let record = plugin
            .record(entry)
            .map_err(|error| format!("SOUN {:08X}: {error}", entry.header.form_id.0))?;
        let form_id = entry.header.form_id.0;
        if let Some(editor_id) = record.editor_id().filter(|name| !name.is_empty()) {
            sounds_by_edid
                .entry(editor_id.to_ascii_lowercase())
                .or_insert(form_id);
        }
        if let Some(sound) = SounData::from_record(&record) {
            sounds_by_id.insert(form_id, sound);
        }
    }
    Ok((sounds_by_id, sounds_by_edid))
}

/// Find, decode and encode one SOUN's file. The cache is keyed by the actual
/// archive/loose-file path so two SOUN records pointing at one file decode once.
fn clip_for_sound(
    sound_form_id: u32,
    sounds_by_id: &BTreeMap<u32, SounData>,
    archives: &ArchiveSet,
    file_clip_cache: &mut BTreeMap<String, Result<u16, &'static str>>,
    clips: &mut Vec<Vec<u8>>,
) -> Result<u16, &'static str> {
    let sound = sounds_by_id
        .get(&sound_form_id)
        .ok_or("soun_form_not_found")?;
    if sound.is_folder {
        return Err("soun_filename_is_folder");
    }

    let path = sfx::soun_path(&sound.filename);
    for candidate in sfx::sound_candidates(&path) {
        let Some((raw_bytes, _archive_name)) = archives.read(&candidate) else {
            continue;
        };
        let cache_key = candidate.to_ascii_lowercase();
        if let Some(cached) = file_clip_cache.get(&cache_key) {
            return *cached;
        }
        if clips.len() >= usize::from(NO_CLIP) {
            return Err("too_many_ui_sound_clips");
        }
        let result = sfx::decode_audio_bytes(&candidate, &raw_bytes)
            .and_then(|decoded| sfx::encode_vpc(&decoded));
        let clip_index = match result {
            Ok(encoded) => {
                let index = clips.len() as u16;
                clips.push(encoded);
                Ok(index)
            }
            Err(reason) => Err(reason),
        };
        file_clip_cache.insert(cache_key, clip_index);
        return clip_index;
    }
    Err("archive_file_not_found")
}
/// Folder path normalization deliberately mirrors `sfx::list_under`, but adds
/// a trailing separator so `ui\pickup` cannot also match `ui\pickup_old`.
fn folder_prefix(path: &str) -> String {
    let path = path.trim_end_matches(['\\', '/']).replace('/', "\\");
    format!("{}\\", path.to_ascii_lowercase())
}

/// Enumerate folder descendants from the same ArchiveSet archive list used by
/// the SFX baker. `ArchiveSet::read` below applies the archive/loose overlay
/// priority when each selected path is actually decoded.
fn archive_folder_paths(archives: &ArchiveSet, folder: &str) -> Vec<String> {
    let prefix = folder_prefix(folder);
    let mut paths = Vec::new();
    for (_name, archive) in &archives.archives {
        for file in archive.files() {
            let path = file.path.to_ascii_lowercase().replace('/', "\\");
            if path.starts_with(&prefix) {
                paths.push(path);
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

/// Decode all decodable files found below one folder into a contiguous clip
/// range. The reader closure keeps this helper testable with hand-built WAVs.
fn bake_folder_paths<F>(
    folder: &str,
    paths: impl IntoIterator<Item = String>,
    mut read: F,
    clips: &mut Vec<Vec<u8>>,
    failures: &mut BTreeMap<&'static str, usize>,
) -> Result<ClipRange, &'static str>
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    let prefix = folder_prefix(folder);
    let mut members: Vec<String> = paths
        .into_iter()
        .map(|path| path.to_ascii_lowercase().replace('/', "\\"))
        .filter(|path| path.starts_with(&prefix))
        .collect();
    members.sort();
    members.dedup();
    if members.is_empty() {
        return Err("archive_file_not_found");
    }

    let first = clips.len();
    for path in members {
        let Some(raw_bytes) = read(&path) else {
            *failures.entry("archive_read_none").or_insert(0) += 1;
            continue;
        };
        if clips.len() >= usize::from(NO_CLIP) {
            return Err("too_many_ui_sound_clips");
        }
        match sfx::decode_audio_bytes(&path, &raw_bytes).and_then(|decoded| sfx::encode_vpc(&decoded)) {
            Ok(encoded) => clips.push(encoded),
            Err(reason) => *failures.entry(reason).or_insert(0) += 1,
        }
    }
    let count = clips.len().saturating_sub(first);
    if count == 0 {
        return Err("folder_no_decodable_files");
    }
    let first = u16::try_from(first).map_err(|_| "too_many_ui_sound_clips")?;
    let count = u16::try_from(count).map_err(|_| "too_many_ui_sound_clips")?;
    Ok(ClipRange { first, count })
}

fn clip_range_for_sound(
    sound_form_id: u32,
    sounds_by_id: &BTreeMap<u32, SounData>,
    archives: &ArchiveSet,
    file_clip_cache: &mut BTreeMap<String, Result<u16, &'static str>>,
    folder_clip_cache: &mut BTreeMap<String, Result<ClipRange, &'static str>>,
    clips: &mut Vec<Vec<u8>>,
    failures: &mut BTreeMap<&'static str, usize>,
) -> Result<ClipRange, &'static str> {
    let sound = sounds_by_id.get(&sound_form_id).ok_or("soun_form_not_found")?;
    if !sound.is_folder {
        return clip_for_sound(sound_form_id, sounds_by_id, archives, file_clip_cache, clips)
            .map(ClipRange::single);
    }
    let folder = folder_prefix(&sfx::soun_path(&sound.filename));
    if let Some(cached) = folder_clip_cache.get(&folder) {
        return *cached;
    }
    let paths = archive_folder_paths(archives, &folder);
    let result = bake_folder_paths(
        &folder,
        paths,
        |path| archives.read(path).map(|(bytes, _archive_name)| bytes),
        clips,
        failures,
    );
    folder_clip_cache.insert(folder, result);
    result
}

fn clip_range_or_none(
    sound_form_id: Option<u32>,
    sounds_by_id: &BTreeMap<u32, SounData>,
    archives: &ArchiveSet,
    file_clip_cache: &mut BTreeMap<String, Result<u16, &'static str>>,
    folder_clip_cache: &mut BTreeMap<String, Result<ClipRange, &'static str>>,
    clips: &mut Vec<Vec<u8>>,
    failures: &mut BTreeMap<&'static str, usize>,
) -> ClipRange {
    let Some(sound_form_id) = sound_form_id else {
        return ClipRange::none();
    };
    match clip_range_for_sound(
        sound_form_id,
        sounds_by_id,
        archives,
        file_clip_cache,
        folder_clip_cache,
        clips,
        failures,
    ) {
        Ok(range) => range,
        Err(reason) => {
            *failures.entry(reason).or_insert(0) += 1;
            ClipRange::none()
        }
    }
}

fn clip_index_or_none(
    sound_form_id: Option<u32>,
    sounds_by_id: &BTreeMap<u32, SounData>,
    archives: &ArchiveSet,
    file_clip_cache: &mut BTreeMap<String, Result<u16, &'static str>>,
    clips: &mut Vec<Vec<u8>>,
    failures: &mut BTreeMap<&'static str, usize>,
) -> u16 {
    let Some(sound_form_id) = sound_form_id else {
        return NO_CLIP;
    };
    match clip_for_sound(sound_form_id, sounds_by_id, archives, file_clip_cache, clips) {
        Ok(index) => index,
        Err(reason) => {
            *failures.entry(reason).or_insert(0) += 1;
            NO_CLIP
        }
    }
}
fn valid_clip_range(range: ClipRange, clip_count: u32) -> bool {
    if range.count == 0 {
        return range.first == NO_CLIP;
    }
    if range.first == NO_CLIP {
        return false;
    }
    u32::from(range.first)
        .checked_add(u32::from(range.count))
        .map_or(false, |end| end <= clip_count && end <= u32::from(NO_CLIP))
}

fn encode_index(index: &UiSoundIndex) -> Result<Vec<u8>, String> {
    let item_count = u32::try_from(index.rows.len())
        .map_err(|_| "ui_sounds item count exceeds u32".to_owned())?;
    for clip in index.named_clips {
        if clip != NO_CLIP && u32::from(clip) >= index.clip_count {
            return Err(format!("named clip index {clip} exceeds clip_count"));
        }
    }
    let mut out = Vec::with_capacity(
        HEADER_BYTES
            .checked_add(index.rows.len().saturating_mul(ROW_V2_BYTES))
            .ok_or_else(|| "ui_sounds index size overflow".to_owned())?,
    );
    out.extend_from_slice(b"UIS1");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&item_count.to_le_bytes());
    out.extend_from_slice(&index.clip_count.to_le_bytes());
    for clip in index.named_clips {
        out.extend_from_slice(&clip.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    for row in &index.rows {
        if !valid_clip_range(row.up_clip, index.clip_count)
            || !valid_clip_range(row.down_clip, index.clip_count)
        {
            return Err(format!("item clip range for {:08X} exceeds clip_count", row.base_form_id));
        }
        out.extend_from_slice(&row.base_form_id.to_le_bytes());
        out.extend_from_slice(&row.up_clip.first.to_le_bytes());
        out.extend_from_slice(&row.up_clip.count.to_le_bytes());
        out.extend_from_slice(&row.down_clip.first.to_le_bytes());
        out.extend_from_slice(&row.down_clip.count.to_le_bytes());
    }
    Ok(out)
}
fn parse_index(data: &[u8]) -> Result<UiSoundIndex, String> {
    if data.len() < HEADER_BYTES || &data[..4] != b"UIS1" {
        return Err("bad UIS1 header".into());
    }
    let version = read_u32_at(data, 4).ok_or("missing UIS1 version")?;
    if version != 1 && version != 2 {
        return Err("unsupported UIS1 version".into());
    }
    let item_count = read_u32_at(data, 8).ok_or("missing UIS1 item_count")? as usize;
    let clip_count = read_u32_at(data, 12).ok_or("missing UIS1 clip_count")?;
    let row_bytes = if version == 1 { ROW_V1_BYTES } else { ROW_V2_BYTES };
    let expected_len = HEADER_BYTES
        .checked_add(
            item_count
                .checked_mul(row_bytes)
                .ok_or_else(|| "UIS1 item table size overflow".to_owned())?,
        )
        .ok_or_else(|| "UIS1 total size overflow".to_owned())?;
    if data.len() != expected_len {
        return Err(format!(
            "UIS1 length mismatch: got {}, expected {expected_len}",
            data.len()
        ));
    }
    if read_u16_at(data, 38) != Some(0) {
        return Err("UIS1 reserved pad is not zero".into());
    }

    let mut named_clips = [NO_CLIP; 11];
    for (index, named) in named_clips.iter_mut().enumerate() {
        *named = read_u16_at(data, 16 + index * 2)
            .ok_or_else(|| format!("missing UIS1 named clip {index}"))?;
        if *named != NO_CLIP && u32::from(*named) >= clip_count {
            return Err(format!("UIS1 named clip {index} is out of range"));
        }
    }

    let mut rows = Vec::with_capacity(item_count);
    let mut offset = HEADER_BYTES;
    for _ in 0..item_count {
        let base_form_id = read_u32_at(data, offset).ok_or("truncated UIS1 row")?;
        let (up_clip, down_clip) = if version == 1 {
            let up = read_u16_at(data, offset + 4).ok_or("truncated UIS1 up clip")?;
            let down = read_u16_at(data, offset + 6).ok_or("truncated UIS1 down clip")?;
            (ClipRange::single(up), ClipRange::single(down))
        } else {
            (
                ClipRange {
                    first: read_u16_at(data, offset + 4).ok_or("truncated UIS1 pickup range start")?,
                    count: read_u16_at(data, offset + 6).ok_or("truncated UIS1 pickup range count")?,
                },
                ClipRange {
                    first: read_u16_at(data, offset + 8).ok_or("truncated UIS1 putdown range start")?,
                    count: read_u16_at(data, offset + 10).ok_or("truncated UIS1 putdown range count")?,
                },
            )
        };
        if !valid_clip_range(up_clip, clip_count) || !valid_clip_range(down_clip, clip_count) {
            return Err("UIS1 item clip range is out of range".into());
        }
        rows.push(UiSoundRow { base_form_id, up_clip, down_clip });
        offset += row_bytes;
    }
    if rows.windows(2).any(|pair| pair[0].base_form_id >= pair[1].base_form_id) {
        return Err("UIS1 item rows are not strictly sorted by base_form_id".into());
    }
    Ok(UiSoundIndex {
        clip_count,
        named_clips,
        rows,
    })
}

pub fn run(
    plugin: &Plugin,
    archives: &ArchiveSet,
    out_dir: &Path,
    cells_csv: &str,
) -> Result<(), String> {
    let item_ids = collect_item_form_ids(plugin, cells_csv)?;
    let (sounds_by_id, sounds_by_edid) = load_soun_records(plugin)?;
    let named_sound_ids: [Option<u32>; 11] = std::array::from_fn(|index| {
        sounds_by_edid
            .get(&UI_SOUND_EDIDS[index].to_ascii_lowercase())
            .copied()
    });
    let mut clips = Vec::<Vec<u8>>::new();
    let mut file_clip_cache = BTreeMap::<String, Result<u16, &'static str>>::new();
    let mut folder_clip_cache = BTreeMap::<String, Result<ClipRange, &'static str>>::new();
    let mut failures = BTreeMap::<&'static str, usize>::new();
    let mut named_clips = [NO_CLIP; 11];
    for index in 0..named_clips.len() {
        named_clips[index] = clip_index_or_none(
            named_sound_ids[index],
            &sounds_by_id,
            archives,
            &mut file_clip_cache,
            &mut clips,
            &mut failures,
        );
    }

    let mut rows = Vec::<UiSoundRow>::with_capacity(item_ids.len());
    for base_form_id in item_ids {
        let entry = plugin
            .get(FormId(base_form_id))
            .ok_or_else(|| format!("item base {base_form_id:08X} disappeared during bake"))?;
        let record = plugin
            .record(entry)
            .map_err(|error| format!("item base {base_form_id:08X}: {error}"))?;
        let pair = resolve_item_sound(entry.header.kind, &record, &named_sound_ids);
        let up_clip = clip_range_or_none(
            pair.up,
            &sounds_by_id,
            archives,
            &mut file_clip_cache,
            &mut folder_clip_cache,
            &mut clips,
            &mut failures,
        );
        let down_clip = clip_range_or_none(
            pair.down,
            &sounds_by_id,
            archives,
            &mut file_clip_cache,
            &mut folder_clip_cache,
            &mut clips,
            &mut failures,
        );
        rows.push(UiSoundRow {
            base_form_id,
            up_clip,
            down_clip,
        });
    }

    // c-279: menu sounds named by the menu XML (clicksound / mouseoversound) → menu.txt
    let mut menu_lines = String::new();
    for edid in MENU_SOUND_EDIDS {
        let id = sounds_by_edid.get(&edid.to_ascii_lowercase()).copied();
        let clip = clip_index_or_none(id, &sounds_by_id, archives, &mut file_clip_cache, &mut clips, &mut failures);
        if clip != NO_CLIP { menu_lines.push_str(&format!("{edid} {clip}\n")); }
    }
    let clip_count = u32::try_from(clips.len())
        .map_err(|_| "ui_sounds clip count exceeds u32".to_owned())?;
    let index = UiSoundIndex {
        clip_count,
        named_clips,
        rows,
    };
    let index_bytes = encode_index(&index)?;

    let ui_dir = out_dir.join("ui_sounds");
    fs::create_dir_all(&ui_dir)
        .map_err(|error| format!("mkdir {} failed: {error}", ui_dir.display()))?;
    let mut total_bytes = index_bytes.len();
    for (clip_index, bytes) in clips.iter().enumerate() {
        let path = ui_dir.join(format!("{clip_index}.pcm"));
        fs::write(&path, bytes)
            .map_err(|error| format!("write {} failed: {error}", path.display()))?;
        total_bytes += bytes.len();
    }
    fs::write(ui_dir.join("menu.txt"), &menu_lines).map_err(|error| format!("write menu.txt failed: {error}"))?;
    let index_path = ui_dir.join("index.bin");
    fs::write(&index_path, &index_bytes)
        .map_err(|error| format!("write {} failed: {error}", index_path.display()))?;

    println!(
        "ui-sounds: items={} clips={} named_clips={} bytes={}",
        index.rows.len(),
        clips.len(),
        named_clips.iter().filter(|&&clip| clip != NO_CLIP).count(),
        total_bytes
    );
    for (reason, count) in failures {
        println!("  {reason}: {count}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named_ids() -> [Option<u32>; 11] {
        [
            Some(100),
            Some(101),
            Some(102),
            Some(103),
            Some(104),
            Some(105),
            Some(106),
            Some(107),
            Some(108),
            Some(109),
            Some(110),
        ]
    }

    fn hand_built_record(kind: &[u8; 4], fields: &[(&[u8; 4], u32)]) -> Record {
        let subrecords = fields
            .iter()
            .map(|(tag, value)| Subrecord {
                kind: FourCC::new(*tag),
                data: value.to_le_bytes().to_vec(),
            })
            .collect::<Vec<_>>();
        Record {
            header: RecordHeader {
                kind: FourCC::new(kind),
                data_size: 0,
                flags: 0,
                form_id: FormId(1),
                revision: 0,
                version: 0,
                unknown: 0,
            },
            subrecords,
        }
    }

    #[test]
    fn resolver_prefers_ynam_and_znam_over_equip_type() {
        let record = hand_built_record(
            b"WEAP",
            &[(b"YNAM", 900), (b"ZNAM", 901), (b"ETYP", 0)],
        );
        assert_eq!(
            resolve_item_sound(FourCC::new(b"WEAP"), &record, &named_ids()),
            ItemSoundPair {
                up: Some(900),
                down: Some(901),
            }
        );

        // An unset direction still uses its equip-type default independently.
        let record = hand_built_record(b"WEAP", &[(b"YNAM", 902), (b"ETYP", 0)]);
        assert_eq!(
            resolve_item_sound(FourCC::new(b"WEAP"), &record, &named_ids()),
            ItemSoundPair {
                up: Some(902),
                down: Some(103),
            }
        );
    }

    #[test]
    fn resolver_maps_weapon_equip_types_and_generic_fallback() {
        let cases = [
            (0, Some(102), Some(103)),
            (2, Some(104), Some(105)),
            (3, Some(106), Some(107)),
            (1, Some(100), Some(101)),
            (4, Some(100), Some(101)),
        ];
        for (equip_type, up, down) in cases {
            let record = hand_built_record(b"WEAP", &[(b"ETYP", equip_type)]);
            assert_eq!(
                resolve_item_sound(FourCC::new(b"WEAP"), &record, &named_ids()),
                ItemSoundPair { up, down },
                "WEAP ETYP {equip_type}"
            );
        }

        let non_weapon = hand_built_record(b"ARMO", &[(b"ETYP", 0)]);
        assert_eq!(
            resolve_item_sound(FourCC::new(b"ARMO"), &non_weapon, &named_ids()),
            ItemSoundPair {
                up: Some(100),
                down: Some(101),
            }
        );
    }

    #[test]
    fn uis1_index_encode_parse_round_trip() {
        let original = UiSoundIndex {
            clip_count: 7,
            named_clips: [0, 1, 2, 3, 4, 5, 6, NO_CLIP, NO_CLIP, NO_CLIP, NO_CLIP],
            rows: vec![
                UiSoundRow {
                    base_form_id: 0x0000_1000,
                    up_clip: ClipRange { first: 0, count: 1 },
                    down_clip: ClipRange::none(),
                },
                UiSoundRow {
                    base_form_id: 0x0000_2000,
                    up_clip: ClipRange { first: 4, count: 2 },
                    down_clip: ClipRange { first: 6, count: 1 },
                },
            ],
        };
        let bytes = encode_index(&original).expect("encode UIS1");
        assert_eq!(bytes.len(), HEADER_BYTES + 2 * ROW_V2_BYTES);
        assert_eq!(&bytes[..4], b"UIS1");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 2);
        assert_eq!(parse_index(&bytes).expect("parse UIS1"), original);
    }

    fn tiny_pcm_wav(sample: i16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&38u32.to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&8000u32.to_le_bytes());
        out.extend_from_slice(&16000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&sample.to_le_bytes());
        out
    }

    #[test]
    fn folder_with_three_archive_files_bakes_three_contiguous_clips() {
        let folder = "sound\\ui\\pickup";
        let members = vec![
            "sound\\ui\\pickup\\c.wav".to_owned(),
            "sound\\ui\\pickup\\a.wav".to_owned(),
            "sound\\ui\\pickup\\b.wav".to_owned(),
            "sound\\ui\\pickup_old\\not-a-member.wav".to_owned(),
        ];
        let mut clips = Vec::<Vec<u8>>::new();
        let mut failures = BTreeMap::<&'static str, usize>::new();
        let range = bake_folder_paths(
            folder,
            members,
            |path| match path.rsplit('\\').next() {
                Some("a.wav") => Some(tiny_pcm_wav(100)),
                Some("b.wav") => Some(tiny_pcm_wav(200)),
                Some("c.wav") => Some(tiny_pcm_wav(300)),
                _ => None,
            },
            &mut clips,
            &mut failures,
        )
        .expect("folder clips");
        assert_eq!(range, ClipRange { first: 0, count: 3 });
        assert_eq!(clips.len(), 3);
        assert!(clips.iter().all(|clip| &clip[..4] == b"VPC1"));
        assert_eq!(failures.get("archive_read_none"), None);
    }
}
