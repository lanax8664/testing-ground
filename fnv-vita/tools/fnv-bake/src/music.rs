//! PC-only music baker.
//!
//! Output:
//!   music/index.bin       MUS1 cell/track index
//!   music/<n>.pcm         VPC1/VPC2, 24 kHz, decoded from original MP3
//!
//! The Vita runtime does not depend on Symphonia. It reads MUS1 and plays the
//! numbered VPC clips through apps/vita-house/src/audio.rs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
pub(crate) mod marker_ext;
use marker_ext::MusicMarkerEntry;
use esm::plugin::Plugin;
use esm::record::{Record, Subrecord};
use esm::RecordEntry;
use esm::types::{sig, FourCC};
use crate::sfx::{encode_vpc, DecodedAudio};

const MAGIC: &[u8; 4] = b"MUS1";
const VERSION: u32 = 2;
const VERSION_V1: u32 = 1;
const HEADER_BYTES: usize = 20;
const CELL_BYTES: usize = 44;
const TRACK_BYTES: usize = 24;
const TARGET_RATE: u32 = 24_000;

const SRC_NONE: u32 = 0;
const SRC_MUSC: u32 = 1;
const SRC_MSET: u32 = 2;
const TRACK_LOOPING: u32 = 1;

const SIG_XCMO: FourCC = FourCC::new(b"XCMO");
const SIG_XCLR: FourCC = FourCC::new(b"XCLR");
const SIG_ZNAM: FourCC = FourCC::new(b"ZNAM");
const SIG_CNAM: FourCC = FourCC::new(b"CNAM");
const SIG_LNAM: FourCC = FourCC::new(b"LNAM");
const SIG_HNAM: FourCC = FourCC::new(b"HNAM");
const SIG_NAM1: FourCC = FourCC::new(b"NAM1");
const SIG_RDAT: FourCC = FourCC::new(b"RDAT");
const SIG_RDMO: FourCC = FourCC::new(b"RDMO");
const SIG_FNAM: FourCC = FourCC::new(b"FNAM");
const SIG_ANAM: FourCC = FourCC::new(b"ANAM");
const SIG_PNAM: FourCC = FourCC::new(b"PNAM");
const SIG_NAM2: FourCC = FourCC::new(b"NAM2");
const SIG_NAM3: FourCC = FourCC::new(b"NAM3");
const SIG_NAM4: FourCC = FourCC::new(b"NAM4");
const SIG_NAM5: FourCC = FourCC::new(b"NAM5");
const SIG_NAM6: FourCC = FourCC::new(b"NAM6");
const SIG_NAM7: FourCC = FourCC::new(b"NAM7");
const SIG_NAM8: FourCC = FourCC::new(b"NAM8");
const SIG_NAM9: FourCC = FourCC::new(b"NAM9");
const SIG_NAM0: FourCC = FourCC::new(b"NAM0");
const SIG_BNAM: FourCC = FourCC::new(b"BNAM");
const SIG_CNAM_MSET: FourCC = FourCC::new(b"CNAM");
const SIG_MMRK: FourCC = FourCC::new(b"MMRK");
const SIG_DATA: FourCC = FourCC::new(b"DATA");
const SIG_MNAM: FourCC = FourCC::new(b"MNAM");
const SIG_NNAM: FourCC = FourCC::new(b"NNAM");
const SIG_XSRF: FourCC = FourCC::new(b"XSRF");
const SIG_XSRD: FourCC = FourCC::new(b"XSRD");
const SIG_XRDS: FourCC = FourCC::new(b"XRDS");
const SIG_XCLC: FourCC = FourCC::new(b"XCLC");
#[derive(Debug, Clone, PartialEq)]
pub struct MusicTrackEntry {
    pub pcm_index: u32,
    pub source_path: String,
    pub volume_db: f32,
    /// MSET layer: 0=day outer, 1=day middle, 2=day inner,
    /// 3=night outer, 4=night middle, 5=night inner; 0 for MUSC.
    pub layer: u32,
    pub looping: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MusicCellEntry {
    pub cell_form_id: u32,
    /// MUSC FormID for legacy Music Types, or MSET FormID for an ALOC marker.
    pub music_form_id: u32,
    /// ALOC FormID when the source came from a New Vegas audio marker.
    pub controller_form_id: u32,
    pub cell_editor_id: String,
    pub music_editor_id: String,
    pub volume_db: f32,
    /// 0=none, 1=MUSC, 2=ALOC/MSET.
    pub source_kind: u32,
    pub tracks: Vec<MusicTrackEntry>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MusicIndex {
    pub cells: Vec<MusicCellEntry>,
    markers: Vec<MusicMarkerEntry>, // child module marker_ext can still read it
    pub(super) cell_worldspaces: Vec<(u32, u32)>,
}
#[derive(Debug, Clone)]
struct TrackSpec {
    path: String,
    volume_db: f32,
    layer: u32,
    looping: bool,
}

#[derive(Debug, Clone)]
struct MusicSource {
    music_form_id: u32,
    controller_form_id: u32,
    editor_id: String,
    source_kind: u32,
    volume_db: f32,
    tracks: Vec<TrackSpec>,
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

fn f32_at(bytes: &[u8], offset: usize) -> Option<f32> {
    u32_at(bytes, offset).map(f32::from_bits)
}

fn form_id(record: &Record, kind: FourCC) -> Option<u32> {
    let sub = record.subrecords.iter().find(|sub| sub.kind == kind)?;
    let id = u32_at(&sub.data, 0)?;
    (id != 0).then_some(id)
}

fn string_sub(record: &Record, kind: FourCC) -> Option<String> {
    let sub = record.subrecords.iter().find(|sub| sub.kind == kind)?;
    let value = sub.zstring();
    (!value.trim().is_empty()).then_some(value)
}

fn float_sub(record: &Record, kind: FourCC) -> Option<f32> {
    let sub = record.subrecords.iter().find(|sub| sub.kind == kind)?;
    f32_at(&sub.data, 0)
}

fn find_record<'a>(plugin: &'a Plugin, id: u32, kind: FourCC) -> Option<&'a RecordEntry> {
    plugin.records().iter().find(|entry| {
        entry.header.form_id.0 == id && entry.header.kind == kind
    })
}

fn record_editor_id(record: &Record) -> String {
    record.editor_id().unwrap_or_default()
}

/// Resolve an audio-marker REFR in this cell to its location MSET.
/// New Vegas uses ALOC/MSET markers for actual location music; XCMO may be
/// NoMusic even though a marker in the cell supplies audible music.
fn audio_marker_source(plugin: &Plugin, cell_entry: &RecordEntry) -> Option<MusicSource> {
    for reference_entry in plugin.records().iter().filter(|entry| {
        entry.header.kind == sig::REFR && entry.cell == Some(cell_entry.header.form_id)
    }) {
        let reference = match plugin.record(reference_entry) {
            Ok(record) => record,
            Err(_) => continue,
        };
        let Some(aloc_id) = form_id(&reference, SIG_CNAM) else { continue; };
        let Some(aloc_entry) = find_record(plugin, aloc_id, FourCC::new(b"ALOC")) else {
            continue;
        };
        let aloc = match plugin.record(aloc_entry) {
            Ok(record) => record,
            Err(_) => continue,
        };
        // LNAM is the no-faction Location Media Set. HNAM is the neutral
        // faction set and is the best available fallback when LNAM is absent.
        let Some(mset_id) = form_id(&aloc, SIG_LNAM).or_else(|| form_id(&aloc, SIG_HNAM)) else {
            continue;
        };
        let Some(mset_entry) = find_record(plugin, mset_id, FourCC::new(b"MSET")) else {
            continue;
        };
        let mset = match plugin.record(mset_entry) {
            Ok(record) => record,
            Err(_) => continue,
        };
        let tracks = media_set_tracks(&mset);
        if !tracks.is_empty() {
            return Some(MusicSource {
                music_form_id: mset_id,
                controller_form_id: aloc_id,
                editor_id: record_editor_id(&mset),
                source_kind: SRC_MSET,
                volume_db: 0.0,
                tracks,
            });
        }
    }
    None
}

fn media_set_tracks(record: &Record) -> Vec<TrackSpec> {
    // fopdoc MSET NAM1: 0=Battle, 1=Location, 2=Dungeon, 3=Incidental.
    let set_type = record.subrecords.iter()
        .find(|sub| sub.kind == SIG_NAM1)
        .and_then(|sub| u32_at(&sub.data, 0))
        .unwrap_or(1);
    let enabled = record.subrecords.iter()
        .find(|sub| sub.kind == SIG_PNAM)
        .and_then(|sub| sub.data.first().copied());

    let mut tracks = Vec::new();
    let mut add = |path_sig: FourCC, db_sig: FourCC, layer: u32, flag: u8| {
        if enabled.map_or(false, |flags| flags & flag == 0) {
            return;
        }
        if let Some(path) = string_sub(record, path_sig) {
            let db = float_sub(record, db_sig).unwrap_or(0.0);
            tracks.push(TrackSpec { path, volume_db: db, layer, looping: false });
        }
    };

    match set_type {
        1 => {
            add(SIG_NAM2, SIG_NAM8, 0, 0x01);
            add(SIG_NAM3, SIG_NAM9, 1, 0x02);
            add(SIG_NAM4, SIG_NAM0, 2, 0x04);
            add(SIG_NAM5, SIG_ANAM, 3, 0x08);
            add(SIG_NAM6, SIG_BNAM, 4, 0x10);
            add(SIG_NAM7, SIG_CNAM_MSET, 5, 0x20);
        }
        2 => {
            // Dungeon exploration music is NAM3. Battle and suspense are
            // state-dependent and are intentionally not selected in this slice.
            add(SIG_NAM3, SIG_NAM9, 1, 0x02);
        }
        _ => {}
    }
    tracks
}

fn musc_source(plugin: &Plugin, music_id: u32) -> Option<MusicSource> {
    let entry = find_record(plugin, music_id, FourCC::new(b"MUSC"))?;
    let record = plugin.record(entry).ok()?;
    let path = string_sub(&record, SIG_FNAM)?;
    let anam = float_sub(&record, SIG_ANAM).unwrap_or(0.0);
    // fopdoc documents ANAM as dB and states that positive values loop.
    // Preserve the field unchanged; its sign carries the documented loop behavior.
    let volume_db = anam;
    Some(MusicSource {
        music_form_id: music_id,
        controller_form_id: 0,
        editor_id: record_editor_id(&record),
        source_kind: SRC_MUSC,
        volume_db,
        tracks: vec![TrackSpec {
            path,
            volume_db,
            layer: 0,
            looping: anam > 0.0,
        }],
    })
}

fn region_music_id(plugin: &Plugin, region_id: u32) -> Option<u32> {
    let entry = find_record(plugin, region_id, FourCC::new(b"REGN"))?;
    let record = plugin.record(entry).ok()?;
    let mut rdat_type = None;
    let mut sound_music = None;
    let mut owner_compat_music = None;
    for sub in &record.subrecords {
        if sub.kind == SIG_RDAT {
            rdat_type = u32_at(&sub.data, 0);
        } else if sub.kind == SIG_RDMO {
            let id = u32_at(&sub.data, 0).filter(|id| *id != 0);
            match rdat_type {
                Some(7) => sound_music = id,
                Some(6) => owner_compat_music = id,
                _ => {}
            }
        }
    }
    sound_music.or(owner_compat_music)
}

fn resolve_cell_source(
    plugin: &Plugin,
    cell_entry: &RecordEntry,
    cell_record: &Record,
) -> Option<MusicSource> {
    // New Vegas uses placed ALOC audio markers as the active location-music
    // controller. This takes precedence over the legacy CELL.XCMO field.
    if let Some(source) = audio_marker_source(plugin, cell_entry) {
        return Some(source);
    }

    // Legacy Music Type fallback chain: CELL.XCMO -> CELL.XCLR region RDMO ->
    // parent WRLD.ZNAM.
    if let Some(id) = form_id(cell_record, SIG_XCMO) {
        if let Some(source) = musc_source(plugin, id) { return Some(source); }
    }
    for sub in cell_record.subrecords.iter().filter(|sub| sub.kind == SIG_XCLR) {
        for chunk in sub.data.chunks_exact(4) {
            let Some(region_id) = u32_at(chunk, 0).filter(|id| *id != 0) else { continue; };
            if let Some(music_id) = region_music_id(plugin, region_id) {
                if let Some(source) = musc_source(plugin, music_id) { return Some(source); }
            }
        }
    }
    let world_id = cell_entry.world.map(|id| id.0)?;
    let world_entry = find_record(plugin, world_id, sig::WRLD)?;
    let world_record = plugin.record(world_entry).ok()?;
    let music_id = form_id(&world_record, SIG_ZNAM)?;
    musc_source(plugin, music_id)
}
// ---------------------------------------------------------------------------
// Exterior audio-marker probe (64-E3)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct AudioMarkerProbe {
    form_id: u32,
    position: [f32; 3],
    controller_form_id: u32,
    base_form_id: u32,
    use_controller: bool,
    xrds_radius: Option<f32>,
    // Preserve raw marker chunks while decoding BNAM and XRDS semantics.
    bnam: Vec<u8>,
    mnam: Option<f32>,
    nnam: Option<f32>,
    xsrf: Vec<u8>,
    xsrd: Vec<u8>,
}
impl AudioMarkerProbe {
    fn radius_candidate(&self) -> Option<f32> {
        self.xrds_radius.filter(|value| value.is_finite())
    }
}

fn subrecord_bytes<'a>(subrecords: &'a [Subrecord], kind: FourCC) -> Option<&'a [u8]> {
    subrecords
        .iter()
        .find(|sub| sub.kind == kind)
        .map(|sub| sub.data.as_slice())
}

fn subrecord_form_id(subrecords: &[Subrecord], kind: FourCC) -> Option<u32> {
    let id = u32_at(subrecord_bytes(subrecords, kind)?, 0)?;
    (id != 0).then_some(id)
}

fn parse_audio_marker_record(reference: &Record) -> Option<AudioMarkerProbe> {
    if reference.header.kind != sig::REFR {
        return None;
    }
    let subrecords = &reference.subrecords;
    // AudioMarkerData::Load requires this exact consecutive chunk sequence.
    let marker_at = subrecords.iter().position(|sub| sub.kind == SIG_MMRK)?;
    let marker_chunks = [
        SIG_MMRK,
        FourCC::new(b"FULL"),
        SIG_CNAM,
        SIG_BNAM,
        SIG_MNAM,
        SIG_NNAM,
    ];
    for (offset, expected) in marker_chunks.iter().enumerate() {
        if subrecords.get(marker_at + offset).map(|sub| sub.kind) != Some(*expected) {
            return None;
        }
    }
    // REFR DATA contains position XYZ followed by rotation XYZ.
    let data = subrecord_bytes(subrecords, SIG_DATA)?;
    let position = [f32_at(data, 0)?, f32_at(data, 4)?, f32_at(data, 8)?];
    if position.iter().any(|value| !value.is_finite()) {
        return None;
    }
    Some(AudioMarkerProbe {
        form_id: reference.header.form_id.0,
        position,
        controller_form_id: subrecord_form_id(subrecords, SIG_CNAM).unwrap_or(0),
        base_form_id: subrecord_form_id(subrecords, sig::NAME).unwrap_or(0),
        use_controller: subrecord_bytes(subrecords, SIG_BNAM)
            .and_then(|bytes| u32_at(bytes, 0)) == Some(1),
        xrds_radius: subrecord_bytes(subrecords, SIG_XRDS).and_then(|bytes| f32_at(bytes, 0)),
        bnam: subrecord_bytes(subrecords, SIG_BNAM).unwrap_or_default().to_vec(),
        mnam: subrecord_bytes(subrecords, SIG_MNAM).and_then(|bytes| f32_at(bytes, 0)),
        nnam: subrecord_bytes(subrecords, SIG_NNAM).and_then(|bytes| f32_at(bytes, 0)),
        xsrf: subrecord_bytes(subrecords, SIG_XSRF).unwrap_or_default().to_vec(),
        xsrd: subrecord_bytes(subrecords, SIG_XSRD).unwrap_or_default().to_vec(),
    })
}

fn marker_distance_xy(marker: &AudioMarkerProbe, x: f32, y: f32) -> f32 {
    let dx = marker.position[0] - x;
    let dy = marker.position[1] - y;
    (dx * dx + dy * dy).sqrt()
}

/// Diagnostic candidate ranking only; runtime selection is implemented in
/// part 2 using the native three-dimensional squared-distance rule.
fn closest_marker_within_radius(
    markers: &[AudioMarkerProbe],
    x: f32,
    y: f32,
) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (index, marker) in markers.iter().enumerate() {
        let Some(radius) = marker.radius_candidate() else {
            continue;
        };
        let distance = marker_distance_xy(marker, x, y);
        if distance > radius {
            continue;
        }
        if best.map_or(true, |(_, best_distance)| distance < best_distance) {
            best = Some((index, distance));
        }
    }
    best.map(|(index, _)| index)
}

fn aloc_location_mset_id(aloc: &Record) -> Option<u32> {
    form_id(aloc, SIG_LNAM).or_else(|| form_id(aloc, SIG_HNAM))
}

fn marker_mset_summary(plugin: &Plugin, aloc_id: u32) -> Option<(u32, String, Vec<TrackSpec>)> {
    let aloc_entry = find_record(plugin, aloc_id, FourCC::new(b"ALOC"))?;
    let aloc = plugin.record(aloc_entry).ok()?;
    let mset_id = aloc_location_mset_id(&aloc)?;
    let mset_entry = find_record(plugin, mset_id, FourCC::new(b"MSET"))?;
    let mset = plugin.record(mset_entry).ok()?;
    Some((mset_id, record_editor_id(&mset), media_set_tracks(&mset)))
}

fn legacy_cell_music_source(
    plugin: &Plugin,
    cell_entry: &RecordEntry,
    cell_record: &Record,
) -> Option<MusicSource> {
    // The executable caches CELL Music Type in pLastKnownMusicType. This
    // diagnostic prints the same legacy chain already used by the baker.
    if let Some(id) = form_id(cell_record, SIG_XCMO) {
        if let Some(source) = musc_source(plugin, id) {
            return Some(source);
        }
    }
    for sub in cell_record.subrecords.iter().filter(|sub| sub.kind == SIG_XCLR) {
        for chunk in sub.data.chunks_exact(4) {
            let Some(region_id) = u32_at(chunk, 0).filter(|id| *id != 0) else {
                continue;
            };
            if let Some(music_id) = region_music_id(plugin, region_id) {
                if let Some(source) = musc_source(plugin, music_id) {
                    return Some(source);
                }
            }
        }
    }
    let world_id = cell_entry.world.map(|id| id.0)?;
    let world_entry = find_record(plugin, world_id, sig::WRLD)?;
    let world_record = plugin.record(world_entry).ok()?;
    musc_source(plugin, form_id(&world_record, SIG_ZNAM)?)
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join("")
}

/// Inspect every audio-marker REFR indexed under a worldspace at an XY point.
/// The XRDS radius and resolved MSET layer paths are printed for real-ESM inspection.
pub fn run_marker_probe(
    plugin: &Plugin,
    worldspace_edid: &str,
    x: f32,
    y: f32,
) -> Result<(), String> {
    if !x.is_finite() || !y.is_finite() {
        return Err("music-markers coordinates must be finite numbers".into());
    }
    let mut world_id = None;
    for entry in plugin
        .records()
        .iter()
        .filter(|entry| entry.header.kind == sig::WRLD)
    {
        let Ok(record) = plugin.record(entry) else {
            continue;
        };
        if record_editor_id(&record) == worldspace_edid {
            world_id = Some(entry.header.form_id);
            break;
        }
    }
    let world_id = world_id.ok_or_else(|| format!("worldspace {worldspace_edid:?} not found"))?;

    let mut markers = Vec::new();
    for entry in plugin.records().iter() {
        if entry.header.kind != sig::REFR || entry.world != Some(world_id) {
            continue;
        }
        let Ok(reference) = plugin.record(entry) else {
            continue;
        };
        if let Some(marker) = parse_audio_marker_record(&reference) {
            markers.push(marker);
        }
    }
    markers.sort_by(|left, right| {
        marker_distance_xy(left, x, y)
            .partial_cmp(&marker_distance_xy(right, x, y))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let grid_x = (x / 4096.0).floor() as i32;
    let grid_y = (y / 4096.0).floor() as i32;
    println!(
        "worldspace={worldspace_edid} form={:08X} point=({x:.1},{y:.1}) grid=({grid_x},{grid_y}) markers={}",
        world_id.0,
        markers.len()
    );
    println!("note: BNAM is the use-controller flag; XRDS is the placed radius. Probe distance is XY-only; runtime selection uses 3D squared distance.");
    for marker in &markers {
        let distance = marker_distance_xy(marker, x, y);
        let radius = marker.radius_candidate();
        let range = radius
            .map(|value| if distance <= value { "in*" } else { "out*" })
            .unwrap_or("unknown");
        let media_text = if marker.controller_form_id != 0 {
            match marker_mset_summary(plugin, marker.controller_form_id) {
                Some((id, edid, tracks)) => {
                    let track_text = tracks
                        .iter()
                        .map(|track| {
                            format!(
                                "L{}:{} {:.1}dB{}",
                                track.layer,
                                track.path,
                                track.volume_db,
                                if track.looping { " loop" } else { "" }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("; ");
                    format!("MSET={id:08X}:{edid} tracks=[{track_text}]")
                }
                None => "MSET=unresolved".into(),
            }
        } else {
            "MSET=no-controller".into()
        };
        println!(
            "REFR={:08X} pos=({:.1},{:.1},{:.1}) dXY={:.1} BNAM_radius?={} BNAM={} MNAM={:?} NNAM={:?} XSRF={} XSRD={} CNAM={:08X} {}",
            marker.form_id,
            marker.position[0],
            marker.position[1],
            marker.position[2],
            distance,
            range,
            hex_bytes(&marker.bnam),
            marker.mnam,
            marker.nnam,
            hex_bytes(&marker.xsrf),
            hex_bytes(&marker.xsrd),
            marker.controller_form_id,
            media_text
        );
    }

    let candidate = closest_marker_within_radius(&markers, x, y);
    if let Some(index) = candidate {
        let marker = &markers[index];
        println!(
            "closest XRDS-radius candidate: REFR={:08X} CNAM={:08X} (diagnostic XY ranking)",
            marker.form_id, marker.controller_form_id
        );
    } else {
        println!("closest XRDS-radius candidate: none");
    }

    // `pLastKnownMusicType` is updated from CELL Music Type on cell changes.
    // Only show this fallback when the diagnostic radius hypothesis found no
    // candidate; that condition is not asserted to reproduce native fallback.
    if candidate.is_none() {
        let mut found_cell = false;
        for entry in plugin.records().iter().filter(|entry| {
            entry.header.kind == sig::CELL && entry.world == Some(world_id)
        }) {
            let Ok(cell_record) = plugin.record(entry) else {
                continue;
            };
            let Some(xclc) = subrecord_bytes(&cell_record.subrecords, SIG_XCLC) else {
                continue;
            };
            let (Some(cx), Some(cy)) = (u32_at(xclc, 0), u32_at(xclc, 4)) else {
                continue;
            };
            if cx as i32 != grid_x || cy as i32 != grid_y {
                continue;
            }
            found_cell = true;
            let cell_edid = record_editor_id(&cell_record);
            match legacy_cell_music_source(plugin, entry, &cell_record) {
                Some(source) => println!(
                    "cell Music Type candidate: CELL={:08X}:{cell_edid} music={:08X}:{} tracks={} (diagnostic fallback)",
                    entry.header.form_id.0,
                    source.music_form_id,
                    source.editor_id,
                    source.tracks.len()
                ),
                None => println!(
                    "cell Music Type candidate: CELL={:08X}:{cell_edid} has no resolved legacy Music Type",
                    entry.header.form_id.0
                ),
            }
            break;
        }
        if !found_cell {
            println!("cell Music Type candidate: no CELL matched grid ({grid_x},{grid_y})");
        }
    }
    Ok(())
}
/// Convert a plugin path to a safe path rooted below Data/Music.
pub fn normalize_music_path(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_matches('"').trim_matches('\'');
    let mut value = trimmed.replace('\\', "/");
    while value.starts_with("./") { value.drain(..2); }
    if value.get(..5).map_or(false, |prefix| prefix.eq_ignore_ascii_case("data/")) {
        value.drain(..5);
    }
    while value.starts_with('/') { value.remove(0); }
    if !value.get(..6).map_or(false, |prefix| prefix.eq_ignore_ascii_case("music/")) {
        value = format!("Music/{value}");
    }
    let path = Path::new(&value);
    if path.components().any(|component| matches!(component, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
        return None;
    }
    Some(value)
}

fn resolve_case_insensitive(root: &Path, relative: &str) -> Option<PathBuf> {
    let mut current = root.to_path_buf();
    for component in Path::new(relative).components() {
        let Component::Normal(wanted) = component else { continue; };
        let direct = current.join(wanted);
        if direct.exists() {
            current = direct;
            continue;
        }
        let wanted = wanted.to_string_lossy();
        let mut found = None;
        for entry in fs::read_dir(&current).ok()? {
            let entry = entry.ok()?;
            if entry.file_name().to_string_lossy().eq_ignore_ascii_case(&wanted) {
                found = Some(entry.path());
                break;
            }
        }
        current = found?;
    }
    Some(current)
}

fn walk_mp3_files(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("metadata {}: {error}", path.display()))?;
    if metadata.file_type().is_file() {
        if path.extension().and_then(|ext| ext.to_str()).map_or(false, |ext| ext.eq_ignore_ascii_case("mp3")) {
            out.push(path.to_path_buf());
        }
        return Ok(());
    }
    if !metadata.file_type().is_dir() {
        return Ok(());
    }
    let mut children = fs::read_dir(path)
        .map_err(|error| format!("read_dir {}: {error}", path.display()))?
        .map(|entry| entry.map(|entry| entry.path()).map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    children.sort_by_key(|child| child.file_name().map(|name| name.to_string_lossy().to_ascii_lowercase()));
    for child in children {
        // symlink_metadata in the recursive call deliberately avoids following symlink loops.
        walk_mp3_files(&child, out)?;
    }
    Ok(())
}

fn collect_music_files(data_dir: &Path, source_path: &str) -> Result<Vec<(PathBuf, String)>, String> {
    let relative = normalize_music_path(source_path)
        .ok_or_else(|| format!("unsafe music path {source_path:?}"))?;
    let resolved = resolve_case_insensitive(data_dir, &relative)
        .ok_or_else(|| format!("music path not found: {relative}"))?;
    let mut files = Vec::new();
    walk_mp3_files(&resolved, &mut files)?;
    files.sort_by_key(|path| path.to_string_lossy().to_ascii_lowercase());
    files.dedup();
    let mut result = Vec::with_capacity(files.len());
    for file in files {
        let rel = file.strip_prefix(data_dir)
            .map_err(|_| format!("music file escaped Data root: {}", file.display()))?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        result.push((file, rel));
    }
    Ok(result)
}

fn db_gain(db: f32) -> f32 {
    if !db.is_finite() { return 1.0; }
    10.0f32.powf(db.clamp(-60.0, 12.0) / 20.0).clamp(0.0, 4.0)
}

fn decode_mp3(path: &Path) -> Result<DecodedAudio, String> {
    // c-224: written against symphonia 0.5.4 (the helper's version mixed 0.5 and 0.6 APIs)
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
    use symphonia::core::errors::Error as SymphoniaError;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let file = fs::File::open(path)
        .map_err(|error| format!("open MP3 {}: {error}", path.display()))?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp3");
    let probed = symphonia::default::get_probe()
        .format(&hint, stream, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|error| format!("probe MP3 {}: {error}", path.display()))?;
    let mut format = probed.format;
    let track = format.tracks().iter().find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| format!("MP3 has no audio track: {}", path.display()))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|error| format!("create MP3 decoder {}: {error}", path.display()))?;

    let mut sample_rate = None;
    let mut channels = None;
    let mut samples = Vec::<i16>::new();
    let mut buffer: Option<SampleBuffer<i16>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymphoniaError::ResetRequired) => {
                return Err(format!("MP3 stream reset is unsupported: {}", path.display()));
            }
            Err(error) => return Err(format!("read MP3 packet {}: {error}", path.display())),
        };
        if packet.track_id() != track_id { continue; }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                let rate = spec.rate;
                let channel_count = spec.channels.count() as u16;
                if rate == 0 || (channel_count != 1 && channel_count != 2) {
                    return Err(format!("unsupported MP3 format (rate {rate}, channels {channel_count}): {}", path.display()));
                }
                if sample_rate.map_or(false, |previous| previous != rate)
                    || channels.map_or(false, |previous| previous != channel_count)
                {
                    return Err(format!("MP3 changes sample format mid-stream: {}", path.display()));
                }
                sample_rate = Some(rate);
                channels = Some(channel_count);
                let needed = decoded.capacity() as u64;
                if buffer.as_ref().map_or(true, |b| (b.capacity() as u64) < needed * u64::from(channel_count)) {
                    buffer = Some(SampleBuffer::<i16>::new(needed, spec));
                }
                let buf = buffer.as_mut().expect("sample buffer");
                buf.copy_interleaved_ref(decoded);
                samples.extend_from_slice(buf.samples());
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(error) => return Err(format!("decode MP3 {}: {error}", path.display())),
        }
    }
    let rate = sample_rate.ok_or_else(|| format!("MP3 contains no decodable audio: {}", path.display()))?;
    let channels = channels.unwrap_or(0);
    if samples.is_empty() || samples.len() % channels as usize != 0 {
        return Err(format!("MP3 produced incomplete PCM: {}", path.display()));
    }
    Ok(DecodedAudio { sample_rate: rate, channels, samples })
}

fn resample_linear(input: &DecodedAudio, target_rate: u32) -> Result<DecodedAudio, String> {
    let channels = input.channels as usize;
    if input.sample_rate == 0 || target_rate == 0 || (channels != 1 && channels != 2) {
        return Err("invalid PCM format for resampling".into());
    }
    let input_frames = input.samples.len() / channels;
    if input_frames == 0 { return Err("empty MP3 PCM".into()); }
    let output_frames = ((input_frames as u64 * target_rate as u64 + input.sample_rate as u64 / 2)
        / input.sample_rate as u64) as usize;
    if output_frames == 0 { return Err("resampling produced no frames".into()); }
    let mut output = Vec::with_capacity(output_frames * channels);
    for frame in 0..output_frames {
        let source_pos = frame as f64 * input.sample_rate as f64 / target_rate as f64;
        let left = (source_pos.floor() as usize).min(input_frames - 1);
        let right = (left + 1).min(input_frames - 1);
        let fraction = (source_pos - left as f64) as f32;
        for channel in 0..channels {
            let a = input.samples[left * channels + channel] as f32;
            let b = input.samples[right * channels + channel] as f32;
            let sample = a + (b - a) * fraction;
            output.push(sample.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16);
        }
    }
    Ok(DecodedAudio { sample_rate: target_rate, channels: input.channels, samples: output })
}

fn bake_pcm_file(
    source_file: &Path,
    relative_path: &str,
    volume_db: f32,
    music_dir: &Path,
    cache: &mut BTreeMap<(String, u32), u32>,
    total_pcm_bytes: &mut u64,
) -> Result<u32, String> {
    let gain = db_gain(volume_db);
    let cache_key = (relative_path.to_ascii_lowercase(), gain.to_bits());
    if let Some(index) = cache.get(&cache_key) { return Ok(*index); }
    let decoded = decode_mp3(source_file)?;
    let mut pcm = resample_linear(&decoded, TARGET_RATE)?;
    if gain != 1.0 {
        for sample in &mut pcm.samples {
            *sample = (*sample as f32 * gain).round()
                .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        }
    }
    let encoded = encode_vpc(&pcm).map_err(|error| format!("encode {}: {error}", source_file.display()))?;
    let index = cache.len() as u32;
    let destination = music_dir.join(format!("{index}.pcm"));
    fs::write(&destination, &encoded)
        .map_err(|error| format!("write {}: {error}", destination.display()))?;
    *total_pcm_bytes = total_pcm_bytes.saturating_add(encoded.len() as u64);
    cache.insert(cache_key, index);
    Ok(index)
}

/// Bake the vanilla title track to `music/title.pcm`.
pub fn bake_title_track(data_dir: &Path, out_dir: &Path) -> Result<(), String> {
    let source_file = resolve_case_insensitive(data_dir, "Music/Special/MainTitle.mp3")
        .ok_or_else(|| "Music/Special/MainTitle.mp3 was not found in the Data directory".to_owned())?;
    let decoded = decode_mp3(&source_file)?;
    let pcm = resample_linear(&decoded, TARGET_RATE)?;
    let encoded = encode_vpc(&pcm)
        .map_err(|error| format!("encode {}: {error}", source_file.display()))?;
    let music_dir = out_dir.join("music");
    fs::create_dir_all(&music_dir)
        .map_err(|error| format!("create {}: {error}", music_dir.display()))?;
    let destination = music_dir.join("title.pcm");
    fs::write(&destination, &encoded)
        .map_err(|error| format!("write {}: {error}", destination.display()))?;
    println!(
        "title music: {} -> {} ({} bytes, {} Hz)",
        source_file.display(),
        destination.display(),
        encoded.len(),
        TARGET_RATE,
    );
    Ok(())
}

fn remove_old_pcm_files(music_dir: &Path) -> Result<(), String> {
    for entry in fs::read_dir(music_dir).map_err(|error| format!("read {}: {error}", music_dir.display()))? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()).map_or(false, |ext| ext.eq_ignore_ascii_case("pcm")) {
            fs::remove_file(&path).map_err(|error| format!("remove {}: {error}", path.display()))?;
        }
    }
    Ok(())
}

pub fn run(plugin: &Plugin, data_dir: &Path, out_dir: &Path, selection: &str) -> Result<(), String> {
    let cell_names = selection.split(',').map(str::trim).filter(|name| !name.is_empty()).collect::<Vec<_>>();
    if cell_names.is_empty() {
        return Err("music requires a comma-separated CELL editor-ID list".into());
    }
    let music_dir = out_dir.join("music");
    fs::create_dir_all(&music_dir).map_err(|error| format!("create {}: {error}", music_dir.display()))?;
    remove_old_pcm_files(&music_dir)?;

    let mut index = MusicIndex::default();
    let mut pcm_cache = BTreeMap::<(String, u32), u32>::new();
    let mut total_pcm_bytes = 0u64;
    let mut missing_paths = 0usize;
    let runtime_names = crate::sfx::collect_runtime_cell_names(plugin); // c-224: exterior names like WastelandNV_-18_0 have no EDID
    let mut marker_cells = Vec::with_capacity(cell_names.len());
    for cell_name in cell_names {
        let by_edid = plugin.find_by_editor_id(cell_name, Some(sig::CELL))
            .map_err(|error| format!("find CELL {cell_name}: {error}"))?;
        let cell_entry = match by_edid {
            Some(entry) => entry,
            None => runtime_names.iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(cell_name))
                .and_then(|(form_id, _)| plugin.records().iter().find(|entry| entry.header.kind == sig::CELL && entry.header.form_id.0 == *form_id))
                .ok_or_else(|| format!("CELL {cell_name} not found"))?,
        };
        let cell_record = plugin.record(cell_entry)
            .map_err(|error| format!("decode CELL {cell_name}: {error}"))?;
        marker_cells.push(marker_ext::CellReach::from_cell(cell_entry, &cell_record));
        let source = resolve_cell_source(plugin, cell_entry, &cell_record);
        let mut cell = MusicCellEntry {
            cell_form_id: cell_entry.header.form_id.0,
            music_form_id: source.as_ref().map_or(0, |source| source.music_form_id),
            controller_form_id: source.as_ref().map_or(0, |source| source.controller_form_id),
            cell_editor_id: cell_name.to_string(),
            music_editor_id: source.as_ref().map_or_else(String::new, |source| source.editor_id.clone()),
            volume_db: source.as_ref().map_or(0.0, |source| source.volume_db),
            source_kind: source.as_ref().map_or(SRC_NONE, |source| source.source_kind),
            tracks: Vec::new(),
        };

        if let Some(source) = source {
            for spec in source.tracks {
                let files = match collect_music_files(data_dir, &spec.path) {
                    Ok(files) => files,
                    Err(error) => {
                        missing_paths += 1;
                        eprintln!("music: {}: {}", cell_name, error);
                        continue;
                    }
                };
                for (file, relative) in files {
                    let pcm_index = bake_pcm_file(
                        &file, &relative, spec.volume_db, &music_dir,
                        &mut pcm_cache, &mut total_pcm_bytes,
                    )?;
                    cell.tracks.push(MusicTrackEntry {
                        pcm_index,
                        source_path: relative,
                        volume_db: spec.volume_db,
                        layer: spec.layer,
                        looping: spec.looping,
                    });
                }
            }
        }

        println!("music {}: source={} form={:08X} controller={:08X} tracks={}",
            cell.cell_editor_id, cell.music_editor_id, cell.music_form_id,
            cell.controller_form_id, cell.tracks.len());
        for track in &cell.tracks {
            println!("  layer={} pcm={} loop={} dB={:.2} {}",
                track.layer, track.pcm_index, track.looping, track.volume_db, track.source_path);
        }
        index.cells.push(cell);
    }
    index.markers = marker_ext::bake_for_cells(
        plugin,
        data_dir,
        &music_dir,
        &marker_cells,
        &mut pcm_cache,
        &mut total_pcm_bytes,
        &mut missing_paths,
    )?;
    index.cell_worldspaces = marker_cells.iter().map(|cell| cell.worldspace_pair()).collect();
    // The runtime resolves the current worldspace from the current runtime
    // cell name. The explicit music selection is usually only a subset of a
    // worldspace, so add trackless lookup rows for the remaining exterior cells
    // anywhere an exported marker can be selected.
    let marker_worldspaces = index.markers.iter()
        .map(|marker| marker.worldspace_form_id)
        .filter(|worldspace| *worldspace != 0)
        .collect::<BTreeSet<_>>();
    if !marker_worldspaces.is_empty() {
        for entry in plugin.records().iter().filter(|entry| entry.header.kind == sig::CELL) {
            let Some(worldspace_form_id) = entry.world.map(|id| id.0) else { continue; };
            if !marker_worldspaces.contains(&worldspace_form_id) {
                continue;
            }
            let cell_form_id = entry.header.form_id.0;
            if index.cells.iter().any(|cell| cell.cell_form_id == cell_form_id) {
                continue;
            }
            let Some(runtime_name) = runtime_names.get(&cell_form_id) else { continue; };
            let Ok(record) = plugin.record(entry) else { continue; };
            // Only exterior cells have XCLC and the WRLD parent needed here.
            if record.get(SIG_XCLC).is_none() {
                continue;
            }
            append_marker_worldspace_lookup_cell(
                &mut index,
                cell_form_id,
                worldspace_form_id,
                runtime_name,
            );
        }
    }
    let index_bytes = encode_index(&index)?;
    fs::write(music_dir.join("index.bin"), &index_bytes)
        .map_err(|error| format!("write {}/index.bin: {error}", music_dir.display()))?;
    let marker_tracks = index.markers.iter().map(|marker| marker.tracks.len()).sum::<usize>();
    println!("music bake: cells={} cell_tracks={} markers={} marker_tracks={} pcm_files={} tracks={} pcm_bytes={} ({:.2} MiB) index_bytes={} missing_paths={} decoder=symphonia-0.6.1",
        index.cells.len(), index.cells.iter().map(|cell| cell.tracks.len()).sum::<usize>(),
        index.markers.len(), marker_tracks, pcm_cache.len(),
        index.cells.iter().map(|cell| cell.tracks.len()).sum::<usize>() + marker_tracks,
        total_pcm_bytes, total_pcm_bytes as f64 / (1024.0 * 1024.0), index_bytes.len(), missing_paths);
    Ok(())
}
fn append_marker_worldspace_lookup_cell(
    index: &mut MusicIndex,
    cell_form_id: u32,
    worldspace_form_id: u32,
    runtime_name: &str,
) {
    if cell_form_id == 0 || worldspace_form_id == 0 || runtime_name.is_empty() {
        return;
    }
    if !index.cells.iter().any(|cell| cell.cell_form_id == cell_form_id) {
        index.cells.push(MusicCellEntry {
            cell_form_id,
            music_form_id: 0,
            controller_form_id: 0,
            cell_editor_id: runtime_name.to_string(),
            music_editor_id: String::new(),
            volume_db: 0.0,
            source_kind: SRC_NONE,
            tracks: Vec::new(),
        });
    }
    if !index.cell_worldspaces.iter().any(|(id, _)| *id == cell_form_id) {
        index.cell_worldspaces.push((cell_form_id, worldspace_form_id));
    }
}
fn put_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_f32(out: &mut Vec<u8>, value: f32) { put_u32(out, value.to_bits()); }
fn append_string(pool: &mut Vec<u8>, value: &str) -> Result<(u32, u32), String> {
    let offset = u32::try_from(pool.len()).map_err(|_| "MUS1 string pool exceeds u32".to_string())?;
    let len = u32::try_from(value.len()).map_err(|_| "MUS1 string exceeds u32".to_string())?;
    pool.extend_from_slice(value.as_bytes());
    Ok((offset, len))
}

pub fn encode_index(index: &MusicIndex) -> Result<Vec<u8>, String> {
    let cell_count = u32::try_from(index.cells.len()).map_err(|_| "MUS1 cell count exceeds u32".to_string())?;
    let track_count = index.cells.iter().try_fold(0usize, |total, cell| total.checked_add(cell.tracks.len()))
        .ok_or_else(|| "MUS1 track count overflow".to_string())?;
    let track_count_u32 = u32::try_from(track_count).map_err(|_| "MUS1 track count exceeds u32".to_string())?;
    let mut cell_records = Vec::with_capacity(index.cells.len() * CELL_BYTES);
    let mut track_records = Vec::with_capacity(track_count * TRACK_BYTES);
    let mut pool = Vec::new();
    let mut first_track = 0u32;

    for cell in &index.cells {
        let (cell_name_off, cell_name_len) = append_string(&mut pool, &cell.cell_editor_id)?;
        let (music_name_off, music_name_len) = append_string(&mut pool, &cell.music_editor_id)?;
        for track in &cell.tracks {
            let (path_off, path_len) = append_string(&mut pool, &track.source_path)?;
            put_u32(&mut track_records, track.pcm_index);
            put_u32(&mut track_records, path_off);
            put_u32(&mut track_records, path_len);
            put_f32(&mut track_records, track.volume_db);
            put_u32(&mut track_records, track.layer);
            put_u32(&mut track_records, if track.looping { TRACK_LOOPING } else { 0 });
        }
        put_u32(&mut cell_records, cell.cell_form_id);
        put_u32(&mut cell_records, cell.music_form_id);
        put_u32(&mut cell_records, cell.controller_form_id);
        put_u32(&mut cell_records, cell_name_off);
        put_u32(&mut cell_records, cell_name_len);
        put_u32(&mut cell_records, music_name_off);
        put_u32(&mut cell_records, music_name_len);
        put_u32(&mut cell_records, first_track);
        put_u32(&mut cell_records, cell.tracks.len() as u32);
        put_f32(&mut cell_records, cell.volume_db);
        put_u32(&mut cell_records, cell.source_kind);
        first_track = first_track.checked_add(cell.tracks.len() as u32)
            .ok_or_else(|| "MUS1 track range overflow".to_string())?;
    }
    let marker_extension = marker_ext::encode_extension(&index.markers, &mut pool)?;
    let pool_len = u32::try_from(pool.len()).map_err(|_| "MUS1 string pool exceeds u32".to_string())?;
    let mut out = Vec::with_capacity(HEADER_BYTES + cell_records.len() + track_records.len() + pool.len() + marker_extension.len());
    out.extend_from_slice(MAGIC);
    put_u32(&mut out, VERSION);
    put_u32(&mut out, cell_count);
    put_u32(&mut out, track_count_u32);
    put_u32(&mut out, pool_len);
    out.extend_from_slice(&cell_records);
    out.extend_from_slice(&track_records);
    out.extend_from_slice(&pool);
    out.extend_from_slice(&marker_extension);
    out.extend_from_slice(b"WSP2");
    put_u32(&mut out, u32::try_from(index.cell_worldspaces.len())
        .map_err(|_| "MUS1 worldspace map exceeds u32".to_string())?);
    for (cell_form_id, worldspace_form_id) in &index.cell_worldspaces {
        put_u32(&mut out, *cell_form_id);
        put_u32(&mut out, *worldspace_form_id);
    }
    Ok(out)
}

fn read_string(pool: &[u8], offset: u32, len: u32) -> Result<String, String> {
    let start = offset as usize;
    let end = start.checked_add(len as usize).ok_or_else(|| "MUS1 string range overflow".to_string())?;
    let bytes = pool.get(start..end).ok_or_else(|| "MUS1 string range outside pool".to_string())?;
    String::from_utf8(bytes.to_vec()).map_err(|_| "MUS1 string is not UTF-8".to_string())
}

pub fn parse_index(bytes: &[u8]) -> Result<MusicIndex, String> {
    if bytes.len() < HEADER_BYTES || bytes.get(..4) != Some(&MAGIC[..]) {
        return Err("invalid or truncated MUS1 header".into());
    }
    let version = u32_at(bytes, 4).ok_or_else(|| "truncated MUS1 version".to_string())?;
    if version != VERSION_V1 && version != VERSION { return Err("unsupported MUS1 version".into()); }
    let cell_count = u32_at(bytes, 8).ok_or_else(|| "truncated MUS1 cell count".to_string())? as usize;
    let track_count = u32_at(bytes, 12).ok_or_else(|| "truncated MUS1 track count".to_string())? as usize;
    let pool_len = u32_at(bytes, 16).ok_or_else(|| "truncated MUS1 pool length".to_string())? as usize;
    let cells_bytes = cell_count.checked_mul(CELL_BYTES).ok_or_else(|| "MUS1 cell table overflow".to_string())?;
    let tracks_bytes = track_count.checked_mul(TRACK_BYTES).ok_or_else(|| "MUS1 track table overflow".to_string())?;
    let track_start = HEADER_BYTES.checked_add(cells_bytes).ok_or_else(|| "MUS1 track offset overflow".to_string())?;
    let pool_start = track_start.checked_add(tracks_bytes).ok_or_else(|| "MUS1 pool offset overflow".to_string())?;
    let pool_end = pool_start.checked_add(pool_len).ok_or_else(|| "MUS1 length overflow".to_string())?;
    if pool_end > bytes.len() || (version == VERSION_V1 && pool_end != bytes.len()) {
        return Err(format!("MUS1 length mismatch: pool ends at {pool_end}, file has {} bytes", bytes.len()));
    }
    let pool = &bytes[pool_start..pool_end];
    let mut flat_tracks = Vec::with_capacity(track_count);
    for index in 0..track_count {
        let start = track_start + index * TRACK_BYTES;
        flat_tracks.push(MusicTrackEntry {
            pcm_index: u32_at(bytes, start).ok_or_else(|| "truncated MUS1 track".to_string())?,
            source_path: read_string(pool,
                u32_at(bytes, start + 4).ok_or_else(|| "truncated MUS1 track path offset".to_string())?,
                u32_at(bytes, start + 8).ok_or_else(|| "truncated MUS1 track path length".to_string())?)?,
            volume_db: f32_at(bytes, start + 12).ok_or_else(|| "truncated MUS1 track volume".to_string())?,
            layer: u32_at(bytes, start + 16).ok_or_else(|| "truncated MUS1 track layer".to_string())?,
            looping: u32_at(bytes, start + 20).ok_or_else(|| "truncated MUS1 track flags".to_string())? & TRACK_LOOPING != 0,
        });
    }

    let mut cells = Vec::with_capacity(cell_count);
    for index in 0..cell_count {
        let start = HEADER_BYTES + index * CELL_BYTES;
        let first = u32_at(bytes, start + 28).ok_or_else(|| "truncated MUS1 first track".to_string())? as usize;
        let count = u32_at(bytes, start + 32).ok_or_else(|| "truncated MUS1 track count".to_string())? as usize;
        let end = first.checked_add(count).ok_or_else(|| "MUS1 cell track range overflow".to_string())?;
        let tracks = flat_tracks.get(first..end).ok_or_else(|| "MUS1 cell track range outside track table".to_string())?.to_vec();
        cells.push(MusicCellEntry {
            cell_form_id: u32_at(bytes, start).ok_or_else(|| "truncated MUS1 cell FormID".to_string())?,
            music_form_id: u32_at(bytes, start + 4).ok_or_else(|| "truncated MUS1 music FormID".to_string())?,
            controller_form_id: u32_at(bytes, start + 8).ok_or_else(|| "truncated MUS1 controller FormID".to_string())?,
            cell_editor_id: read_string(pool,
                u32_at(bytes, start + 12).ok_or_else(|| "truncated MUS1 cell name offset".to_string())?,
                u32_at(bytes, start + 16).ok_or_else(|| "truncated MUS1 cell name length".to_string())?)?,
            music_editor_id: read_string(pool,
                u32_at(bytes, start + 20).ok_or_else(|| "truncated MUS1 music name offset".to_string())?,
                u32_at(bytes, start + 24).ok_or_else(|| "truncated MUS1 music name length".to_string())?)?,
            volume_db: f32_at(bytes, start + 36).ok_or_else(|| "truncated MUS1 cell volume".to_string())?,
            source_kind: u32_at(bytes, start + 40).ok_or_else(|| "truncated MUS1 source kind".to_string())?,
            tracks,
        });
    }
    let (markers, cell_worldspaces) = if version == VERSION {
        marker_ext::parse_extension(&bytes[pool_end..], pool)?
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(MusicIndex { cells, markers, cell_worldspaces })
}

/// Select a random local track index without immediately repeating `previous`.
/// `next_random` is injected so the PC test and Vita runtime can share the rule.
pub fn choose_next_track<F>(count: usize, previous: Option<usize>, mut next_random: F) -> Option<usize>
where F: FnMut() -> u32 {
    if count == 0 { return None; }
    if count == 1 { return Some(0); }
    let previous = previous.filter(|&index| index < count);
    let choices = count - usize::from(previous.is_some());
    let mut selected = (next_random() as usize) % choices;
    if let Some(previous) = previous {
        if selected >= previous { selected += 1; }
    }
    Some(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_round_trip_keeps_controller_layers_and_volume() {
        let index = MusicIndex {
            cells: vec![MusicCellEntry {
                cell_form_id: 0x0010_0001,
                music_form_id: 0x0010_0002,
                controller_form_id: 0x0010_0003,
                cell_editor_id: "GSDocMitchellHouse".into(),
                music_editor_id: "musSetDocMitchell".into(),
                volume_db: -4.5,
                source_kind: SRC_MSET,
                tracks: vec![
                    MusicTrackEntry { pcm_index: 0, source_path: "Music/LOC/Interior/Day.mp3".into(), volume_db: -3.0, layer: 0, looping: false },
                    MusicTrackEntry { pcm_index: 1, source_path: "Music/LOC/Interior/Night.mp3".into(), volume_db: -6.0, layer: 3, looping: false },
                ],
            }],
            markers: vec![MusicMarkerEntry {
                worldspace_form_id: 0x0001_0001,
                reference_form_id: 0x0015_2433,
                controller_form_id: 0x0014_E8AD,
                media_set_form_id: 0x0011_0001,
                position: [-70849.0, 3430.0, 9501.0],
                radius: 5000.0,
                use_controller: true,
                second_layer_percent: 0.33,
                third_layer_percent: 0.67,
                location_delay: 12.5,
                day_start: 6,
                night_start: 18,
                retrigger_delay: 45.0,
                cell_form_id: 0x0010_0001,
                layer_boundaries: [1.0, 0.5, 0.25, 1.0, 0.5, 0.25],
                crossfade_seconds: 1.0,
                tracks: vec![
                    MusicTrackEntry { pcm_index: 2, source_path: "Music/LOC/Desert/DayOuter.mp3".into(), volume_db: -4.0, layer: 0, looping: false },
                    MusicTrackEntry { pcm_index: 3, source_path: "Music/LOC/Desert/DayMiddle.mp3".into(), volume_db: -5.0, layer: 1, looping: false },
                    MusicTrackEntry { pcm_index: 4, source_path: "Music/LOC/Desert/DayInner.mp3".into(), volume_db: -6.0, layer: 2, looping: false },
                    MusicTrackEntry { pcm_index: 5, source_path: "Music/LOC/Desert/NightOuter.mp3".into(), volume_db: -6.0, layer: 3, looping: false },
                    MusicTrackEntry { pcm_index: 6, source_path: "Music/LOC/Desert/NightMiddle.mp3".into(), volume_db: -7.0, layer: 4, looping: false },
                    MusicTrackEntry { pcm_index: 7, source_path: "Music/LOC/Desert/NightInner.mp3".into(), volume_db: -8.0, layer: 5, looping: false },
                ],
            }],
            cell_worldspaces: vec![(0x0010_0001, 0x0001_0001)],
        };
        let bytes = encode_index(&index).unwrap();
        assert_eq!(parse_index(&bytes).unwrap(), index);
    }

    #[test]
    fn index_round_trip_allows_a_cell_with_no_music() {
        let index = MusicIndex {
            cells: vec![MusicCellEntry {
                cell_form_id: 7, music_form_id: 0, controller_form_id: 0,
                cell_editor_id: "NoMusicCell".into(), music_editor_id: String::new(),
                volume_db: 0.0, source_kind: SRC_NONE, tracks: Vec::new(),
            }],
            markers: Vec::new(),
            cell_worldspaces: Vec::new(),
        };
        assert_eq!(parse_index(&encode_index(&index).unwrap()).unwrap(), index);
    }
    #[test]
    fn index_v1_without_marker_trailer_remains_readable() {
        let index = MusicIndex {
            cells: vec![MusicCellEntry {
                cell_form_id: 7, music_form_id: 8, controller_form_id: 0,
                cell_editor_id: "InteriorWithNoOptionalMusicName".into(),
                music_editor_id: String::new(), volume_db: 0.0,
                source_kind: SRC_NONE, tracks: Vec::new(),
            }],
            markers: Vec::new(),
            cell_worldspaces: Vec::new(),
        };
        let mut bytes = encode_index(&index).unwrap();
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), VERSION);
        let pool_start = HEADER_BYTES + CELL_BYTES;
        let pool_end = pool_start + u32_at(&bytes, 16).unwrap() as usize;
        bytes.truncate(pool_end);
        bytes[4..8].copy_from_slice(&VERSION_V1.to_le_bytes());
        assert_eq!(parse_index(&bytes).unwrap(), index);
    }

    #[test]
    fn chooser_avoids_immediate_repeat_with_fake_rng() {
        assert_eq!(choose_next_track(4, Some(2), || 2), Some(3));
        assert_eq!(choose_next_track(4, Some(2), || 1), Some(1));
        assert_eq!(choose_next_track(1, Some(0), || 99), Some(0));
        assert_eq!(choose_next_track(0, None, || 0), None);
    }

    #[test]
    fn path_normalization_handles_windows_data_paths_and_rejects_parent_escape() {
        assert_eq!(normalize_music_path(r"Data\Music\LOC\Desert\"), Some("Music/LOC/Desert/".into()));
        assert_eq!(normalize_music_path(r"Music/LOC/Desert.mp3"), Some("Music/LOC/Desert.mp3".into()));
        assert_eq!(normalize_music_path(r"..\outside.mp3"), None);
    }

    #[test]
    fn resampler_preserves_stereo_and_expected_duration() {
        let input = DecodedAudio { sample_rate: 48_000, channels: 2, samples: vec![0, 100, 1000, 1100, 2000, 2100, 3000, 3100] };
        let output = resample_linear(&input, 24_000).unwrap();
        assert_eq!(output.sample_rate, 24_000);
        assert_eq!(output.channels, 2);
        assert_eq!(output.samples.len(), 4);
        assert_eq!(output.samples[0], 0);
        assert_eq!(output.samples[1], 100);
        assert_eq!(output.samples[2], 2000);
        assert_eq!(output.samples[3], 2100);
    }
}
#[cfg(test)]
mod music_marker_tests {
    use super::*;
    use esm::FormId;
    use esm::record::RecordHeader;

    fn sub(kind: FourCC, data: &[u8]) -> Subrecord {
        Subrecord { kind, data: data.to_vec() }
    }

    fn synthetic_record(kind: FourCC, form_id: u32, subrecords: Vec<Subrecord>) -> Record {
        Record {
            header: RecordHeader {
                kind,
                data_size: 0,
                flags: 0,
                form_id: FormId(form_id),
                revision: 0,
                version: 0,
                unknown: 0,
            },
            subrecords,
        }
    }

    fn float_bytes(value: f32) -> Vec<u8> {
        value.to_le_bytes().to_vec()
    }

    fn refr_marker(
        id: u32,
        x: f32,
        y: f32,
        radius_candidate: f32,
        controller: u32,
    ) -> AudioMarkerProbe {
        let mut data = Vec::new();
        for value in [x, y, 0.0, 0.0, 0.0, 0.0] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        let reference = synthetic_record(
            sig::REFR,
            id,
            vec![
                sub(SIG_DATA, &data),
                sub(SIG_MMRK, &[]),
                sub(FourCC::new(b"FULL"), b"Goodsprings Audio Marker\0"),
                sub(SIG_CNAM, &controller.to_le_bytes()),
                sub(SIG_BNAM, &1u32.to_le_bytes()),
                sub(SIG_MNAM, &float_bytes(0.65)),
                sub(SIG_NNAM, &float_bytes(0.25)),
                sub(SIG_XRDS, &float_bytes(radius_candidate)),
                sub(SIG_XSRF, &[0xA1, 0xA2]),
                sub(SIG_XSRD, &[0xB1, 0xB2, 0xB3]),
            ],
        );
        parse_audio_marker_record(&reference).unwrap()
    }

    #[test]
    fn hand_built_refr_keeps_position_controller_and_unknown_subrecords() {
        let marker = refr_marker(0x0010_0100, -72000.0, 2000.0, 6000.0, 0x0010_0200);
        assert_eq!(marker.position, [-72000.0, 2000.0, 0.0]);
        assert_eq!(marker.controller_form_id, 0x0010_0200);
        assert_eq!(marker.radius_candidate(), Some(6000.0));
        assert_eq!(marker.mnam, Some(0.65));
        assert_eq!(marker.nnam, Some(0.25));
        assert_eq!(marker.xsrf, vec![0xA1, 0xA2]);
        assert_eq!(marker.xsrd, vec![0xB1, 0xB2, 0xB3]);
    }

    #[test]
    fn hand_built_refr_without_mmrk_is_not_an_audio_marker() {
        let mut data = Vec::new();
        for value in [0.0f32; 6] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        let reference = synthetic_record(
            sig::REFR,
            1,
            vec![sub(SIG_DATA, &data), sub(SIG_CNAM, &0x1234u32.to_le_bytes())],
        );
        assert!(parse_audio_marker_record(&reference).is_none());
    }

    #[test]
    fn hand_built_aloc_prefers_location_mset_then_neutral_fallback() {
        let aloc = synthetic_record(
            FourCC::new(b"ALOC"),
            0x0010_0300,
            vec![
                sub(SIG_LNAM, &0x0011_0001u32.to_le_bytes()),
                sub(SIG_HNAM, &0x0011_0002u32.to_le_bytes()),
            ],
        );
        assert_eq!(aloc_location_mset_id(&aloc), Some(0x0011_0001));
        let neutral_only = synthetic_record(
            FourCC::new(b"ALOC"),
            0x0010_0301,
            vec![sub(SIG_HNAM, &0x0011_0002u32.to_le_bytes())],
        );
        assert_eq!(aloc_location_mset_id(&neutral_only), Some(0x0011_0002));
    }

    #[test]
    fn mset_summary_uses_day_and_night_layer_paths_in_record_order() {
        let mset = synthetic_record(
            FourCC::new(b"MSET"),
            0x0011_0001,
            vec![
                sub(SIG_NAM1, &1u32.to_le_bytes()),
                sub(SIG_PNAM, &[0x09]),
                sub(SIG_NAM2, b"Music/LOC/Test_Day_1Low.mp3\0"),
                sub(SIG_NAM8, &(-4.0f32).to_le_bytes()),
                sub(SIG_NAM5, b"Music/LOC/Test_Night_1Low.mp3\0"),
                sub(SIG_ANAM, &(-6.0f32).to_le_bytes()),
            ],
        );
        let tracks = media_set_tracks(&mset);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].path, "Music/LOC/Test_Day_1Low.mp3");
        assert_eq!(tracks[0].layer, 0);
        assert_eq!(tracks[0].volume_db, -4.0);
        assert_eq!(tracks[1].path, "Music/LOC/Test_Night_1Low.mp3");
        assert_eq!(tracks[1].layer, 3);
        assert_eq!(tracks[1].volume_db, -6.0);
    }

    #[test]
    fn overlapping_markers_choose_nearest_candidate_and_ignore_out_of_radius() {
        let markers = vec![
            refr_marker(1, 0.0, 0.0, 100.0, 0x100),
            refr_marker(2, 45.0, 0.0, 100.0, 0x200),
            refr_marker(3, 500.0, 0.0, 10.0, 0x300),
        ];
        assert_eq!(closest_marker_within_radius(&markers, 40.0, 0.0), Some(1));
        assert_eq!(closest_marker_within_radius(&markers, 200.0, 0.0), None);
    }
}

#[cfg(test)]
mod music_worldspace_lookup_tests {
    use super::*;

    #[test]
    fn marker_worldspace_adds_trackless_runtime_cell_and_wsp2_pair() {
        let mut index = MusicIndex::default();
        append_marker_worldspace_lookup_cell(
            &mut index,
            0x0010_1800,
            0x000D_A726,
            "WastelandNV_-18_0",
        );
        append_marker_worldspace_lookup_cell(
            &mut index,
            0x0010_1800,
            0x000D_A726,
            "WastelandNV_-18_0",
        );

        assert_eq!(index.cells.len(), 1);
        assert_eq!(index.cells[0].cell_form_id, 0x0010_1800);
        assert_eq!(index.cells[0].cell_editor_id, "WastelandNV_-18_0");
        assert_eq!(index.cells[0].source_kind, SRC_NONE);
        assert!(index.cells[0].tracks.is_empty());
        assert_eq!(index.cell_worldspaces, vec![(0x0010_1800, 0x000D_A726)]);
    }
}
