//! tools/fnv-bake/src/sfx.rs — sound effect baker for the Vita mixer ("VPC1" mono / "VPC2" stereo).
//! Subcommand: `"sfx"` (supports `FNV_SFX=EDID,EDID` env filter and `--cell <runtime-cell-key>` or a positional cell list).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::path::Path;

use esm::plugin::Plugin;
use esm::record::Record;
use esm::types::{sig, FourCC, FormId};
use lewton::inside_ogg::OggStreamReader;

use crate::bake::ArchiveSet;

const SIG_SOUN: FourCC = FourCC::new(b"SOUN");
const SIG_SNDD: FourCC = FourCC::new(b"SNDD");
const SIG_SNDX: FourCC = FourCC::new(b"SNDX");
const SIG_RNAM: FourCC = FourCC::new(b"RNAM");
const SIG_HNAM: FourCC = FourCC::new(b"HNAM");
const SIG_FNAM: FourCC = FourCC::new(b"FNAM");
const SIG_SCRI: FourCC = FourCC::new(b"SCRI");
const SIG_SNAM: FourCC = FourCC::new(b"SNAM");
const SIG_NAME: FourCC = FourCC::new(b"NAME");
const SIG_DATA: FourCC = FourCC::new(b"DATA");
const SIG_XCLC: FourCC = FourCC::new(b"XCLC");
const SIG_XCLR: FourCC = FourCC::new(b"XCLR");
const SIG_WNAM: FourCC = FourCC::new(b"WNAM");
const SIG_RPLD: FourCC = FourCC::new(b"RPLD");
const SIG_RDAT: FourCC = FourCC::new(b"RDAT");
const SIG_RDSD: FourCC = FourCC::new(b"RDSD");
const SIG_REGN: FourCC = FourCC::new(b"REGN");
pub const SFX_INDEX_MAGIC: &[u8; 4] = b"SFXI";
pub const SFX_INDEX_VERSION: u32 = 3;
pub const SFX_INDEX_RECORD_BYTES: usize = 24;
pub const SFX_INDEX_V2_FIXED_BYTES: usize = 49;
/// SFXI v3 fixed row: v2's 48-byte payload, RDSD flags/chance, then name length.
pub const SFX_INDEX_V3_FIXED_BYTES: usize = 57;
const SFX_INDEX_ROW_PLACED: u8 = 0;
const SFX_INDEX_ROW_REGION: u8 = 1;
// ---------------------------------------------------------------------------
// Inlined sound.rs helpers (30-E2)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct SounData {
    pub form_id: u32,
    pub editor_id: String,
    pub filename: String,
    pub min_attenuation: u8,
    pub max_attenuation: u8,
    pub freq_adjust: i8,
    pub flags: u32,
    pub static_attenuation: i16,
    pub stop_time: u8,
    pub start_time: u8,
    pub random_chance: Option<u8>,
    pub priority: u8,
    pub is_folder: bool,
}

impl SounData {
    pub fn min_dist(&self) -> f32 {
        self.min_attenuation as f32 * 5.0
    }

    pub fn max_dist(&self) -> f32 {
        self.max_attenuation as f32 * 100.0
    }

    pub fn is_looping(&self) -> bool {
        // fopdoc SNDD/SNDX flags: 0x10 = Loop; 0x08 = Random Location.
        (self.flags & 0x0010) != 0
    }

    pub fn from_record(rec: &Record) -> Option<Self> {
        let form_id = rec.header.form_id.0;
        let editor_id = rec.editor_id().unwrap_or_default();
        let filename = rec.get(SIG_FNAM)?.zstring();
        if filename.is_empty() {
            return None;
        }

        let mut d = Self {
            form_id,
            editor_id,
            filename: filename.clone(),
            ..Default::default()
        };
        d.is_folder = filename.ends_with('\\')
            || filename.ends_with('/')
            || Path::new(&filename).extension().is_none();

        if let Some(s) = rec.get(SIG_SNDD).or_else(|| rec.get(SIG_SNDX)) {
            let b = &s.data;
            if b.len() >= 8 {
                d.min_attenuation = b[0];
                d.max_attenuation = b[1];
                d.freq_adjust = b[2] as i8;
                d.flags = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            } else if b.len() >= 6 {
                d.min_attenuation = b[0];
                d.max_attenuation = b[1];
                d.freq_adjust = b[2] as i8;
            }
            if b.len() >= 10 {
                d.static_attenuation = i16::from_le_bytes([b[8], b[9]]);
            }
            if b.len() >= 12 {
                d.stop_time = b[10];
                d.start_time = b[11];
            }
        }
        if let Some(r) = rec.get(SIG_RNAM) {
            d.random_chance = r.data.first().copied();
        }
        if let Some(h) = rec.get(SIG_HNAM) {
            d.priority = read_u32_le(&h.data, 0).unwrap_or(0).min(u8::MAX as u32) as u8;
        }
        Some(d)
    }
}

pub(crate) fn soun_path(fnam: &str) -> String {
    let f = fnam.trim_start_matches(['\\', '/']);
    format!("sound\\{}", f.to_ascii_lowercase().replace('/', "\\"))
}

pub(crate) fn sound_candidates(path: &str) -> Vec<String> {
    let mut v = vec![path.to_string()];
    if let Some(stem) = path.rsplit_once('.').map(|(s, _)| s) {
        for ext in &["wav", "ogg", "mp3"] {
            v.push(format!("{}.{}", stem, ext));
        }
    }
    v
}

fn list_under(arch: &ArchiveSet, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    let p = prefix.to_ascii_lowercase().replace('/', "\\");
    for (_name, a) in &arch.archives {
        for f in a.files() {
            let lower = f.path.to_ascii_lowercase();
            if lower.starts_with(&p) {
                out.push(lower);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

// ---------------------------------------------------------------------------
// Decoded PCM + VPC1 / VPC2 encoding
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: u16,
    /// Interleaved samples (length is a multiple of `channels` when stereo).
    pub samples: Vec<i16>,
}

/// Encodes decoded PCM into `"VPC1"` (mono) or `"VPC2"` (stereo).
pub fn encode_vpc(audio: &DecodedAudio) -> Result<Vec<u8>, &'static str> {
    if audio.sample_rate == 0 || audio.samples.is_empty() {
        return Err("empty_or_zero_rate_pcm");
    }
    let ch = audio.channels as usize;
    if ch != 1 && ch != 2 {
        return Err("unsupported_channel_count");
    }
    let frames = (audio.samples.len() / ch) as u32;
    if frames == 0 {
        return Err("zero_frames");
    }
    let magic: &[u8; 4] = if ch == 1 { b"VPC1" } else { b"VPC2" };
    let sample_bytes = (frames as usize) * ch * 2;
    let mut out = Vec::with_capacity(12 + sample_bytes);
    out.extend_from_slice(magic);
    out.extend_from_slice(&audio.sample_rate.to_le_bytes());
    out.extend_from_slice(&frames.to_le_bytes());
    for &s in &audio.samples[..(frames as usize) * ch] {
        out.extend_from_slice(&s.to_le_bytes());
    }
    Ok(out)
}

/// Decodes WAV (PCM 8-bit unsigned, PCM 16-bit signed, or IMA ADPCM format 0x0011) or OGG Vorbis.
pub fn decode_audio_bytes(path_hint: &str, bytes: &[u8]) -> Result<DecodedAudio, &'static str> {
    if bytes.len() >= 4 && &bytes[0..4] == b"OggS" {
        return decode_ogg_bytes(bytes);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return decode_wav_bytes(bytes);
    }
    let lower = path_hint.to_ascii_lowercase();
    if lower.ends_with(".ogg") {
        decode_ogg_bytes(bytes)
    } else if lower.ends_with(".wav") {
        decode_wav_bytes(bytes)
    } else {
        Err("unsupported_container_or_format")
    }
}

fn decode_ogg_bytes(bytes: &[u8]) -> Result<DecodedAudio, &'static str> {
    let cursor = Cursor::new(bytes);
    let mut reader = OggStreamReader::new(cursor).map_err(|_| "ogg_header_error")?;
    let rate = reader.ident_hdr.audio_sample_rate;
    let channels = reader.ident_hdr.audio_channels as u16;
    if rate == 0 || (channels != 1 && channels != 2) {
        return Err("ogg_unsupported_stream");
    }
    let mut samples = Vec::new();
    while let Ok(Some(pkt)) = reader.read_dec_packet_itl() {
        samples.extend_from_slice(&pkt);
    }
    if samples.is_empty() {
        return Err("ogg_no_samples");
    }
    Ok(DecodedAudio {
        sample_rate: rate,
        channels,
        samples,
    })
}

fn decode_wav_bytes(bytes: &[u8]) -> Result<DecodedAudio, &'static str> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("wav_bad_riff");
    }
    let mut fmt_tag: Option<u16> = None;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut block_align: u16 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let ck_id = &bytes[pos..pos + 4];
        let ck_sz = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        pos += 8;
        if pos + ck_sz > bytes.len() {
            break;
        }
        let ck_data = &bytes[pos..pos + ck_sz];
        if ck_id == b"fmt " && ck_data.len() >= 16 {
            fmt_tag = Some(u16::from_le_bytes([ck_data[0], ck_data[1]]));
            channels = u16::from_le_bytes([ck_data[2], ck_data[3]]);
            sample_rate = u32::from_le_bytes([ck_data[4], ck_data[5], ck_data[6], ck_data[7]]);
            block_align = u16::from_le_bytes([ck_data[12], ck_data[13]]);
            bits_per_sample = u16::from_le_bytes([ck_data[14], ck_data[15]]);
        } else if ck_id == b"data" {
            data_slice = Some(ck_data);
        }
        pos += ck_sz + (ck_sz & 1);
    }

    let tag = fmt_tag.ok_or("wav_missing_fmt")?;
    let data = data_slice.ok_or("wav_missing_data")?;
    if sample_rate == 0 || (channels != 1 && channels != 2) {
        return Err("wav_unsupported_format");
    }

    match tag {
        // Uncompressed PCM
        1 => {
            if bits_per_sample == 16 {
                let mut out = Vec::with_capacity(data.len() / 2);
                for chunk in data.chunks_exact(2) {
                    out.push(i16::from_le_bytes([chunk[0], chunk[1]]));
                }
                Ok(DecodedAudio { sample_rate, channels, samples: out })
            } else if bits_per_sample == 8 {
                let mut out = Vec::with_capacity(data.len());
                for &u in data {
                    let s = ((u as i16) - 128) << 8;
                    out.push(s);
                }
                Ok(DecodedAudio { sample_rate, channels, samples: out })
            } else {
                Err("wav_pcm_unsupported_bits")
            }
        }
        // IMA ADPCM (format 0x0011)
        0x0011 => decode_ima_adpcm_wav(data, channels, block_align, sample_rate),
        _ => Err("wav_unsupported_codec"),
    }
}

const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408,
    449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630,
    9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];

const IMA_INDEX_TABLE: [i32; 16] = [
    -1, -1, -1, -1, 2, 4, 6, 8,
    -1, -1, -1, -1, 2, 4, 6, 8,
];

fn ima_step_nibble(nibble: u8, pred: &mut i32, index: &mut i32) -> i16 {
    let step = IMA_STEP_TABLE[(*index).clamp(0, 88) as usize];
    let mut diff = step >> 3;
    if (nibble & 1) != 0 { diff += step >> 2; }
    if (nibble & 2) != 0 { diff += step >> 1; }
    if (nibble & 4) != 0 { diff += step; }
    if (nibble & 8) != 0 { *pred -= diff; } else { *pred += diff; }
    *pred = (*pred).clamp(-32768, 32767);
    *index = (*index + IMA_INDEX_TABLE[(nibble & 0x0F) as usize]).clamp(0, 88);
    *pred as i16
}

fn decode_ima_adpcm_wav(
    data: &[u8],
    channels: u16,
    block_align: u16,
    sample_rate: u32,
) -> Result<DecodedAudio, &'static str> {
    let ch = channels as usize;
    let blk = if block_align > 0 { block_align as usize } else { 36 * ch };
    let hdr_bytes = ch * 4;
    if blk <= hdr_bytes || data.is_empty() {
        return Err("ima_bad_block_align");
    }

    let mut samples = Vec::new();
    for block in data.chunks(blk) {
        if block.len() < hdr_bytes {
            break;
        }
        let mut pred = [0i32; 2];
        let mut idx = [0i32; 2];
        for c in 0..ch {
            pred[c] = i16::from_le_bytes([block[c * 4], block[c * 4 + 1]]) as i32;
            idx[c] = (block[c * 4 + 2] as i32).clamp(0, 88);
            samples.push(pred[c].clamp(-32768, 32767) as i16);
        }

        let payload = &block[hdr_bytes..];
        if ch == 1 {
            for &b in payload {
                let lo = b & 0x0F;
                let hi = (b >> 4) & 0x0F;
                samples.push(ima_step_nibble(lo, &mut pred[0], &mut idx[0]));
                samples.push(ima_step_nibble(hi, &mut pred[0], &mut idx[0]));
            }
        } else {
            // Standard MS IMA ADPCM stereo interleaving: 4 bytes (8 nibbles) per channel per group
            for grp in payload.chunks(8) {
                if grp.len() < 8 {
                    break;
                }
                let mut l_s = [0i16; 8];
                let mut r_s = [0i16; 8];
                for i in 0..4 {
                    let b = grp[i];
                    l_s[i * 2] = ima_step_nibble(b & 0x0F, &mut pred[0], &mut idx[0]);
                    l_s[i * 2 + 1] = ima_step_nibble((b >> 4) & 0x0F, &mut pred[0], &mut idx[0]);
                }
                for i in 0..4 {
                    let b = grp[4 + i];
                    r_s[i * 2] = ima_step_nibble(b & 0x0F, &mut pred[1], &mut idx[1]);
                    r_s[i * 2 + 1] = ima_step_nibble((b >> 4) & 0x0F, &mut pred[1], &mut idx[1]);
                }
                for i in 0..8 {
                    samples.push(l_s[i]);
                    samples.push(r_s[i]);
                }
            }
        }
    }

    if samples.is_empty() {
        return Err("ima_empty_output");
    }
    Ok(DecodedAudio { sample_rate, channels, samples })
}

// ---------------------------------------------------------------------------
// Cell / filter resolution + SFX baking
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct SfxBakeReport {
    pub baked_files: usize,
    pub baked_soun_records: usize,
    pub total_bytes: usize,
    pub failed_by_reason: BTreeMap<&'static str, usize>,
}

fn record_failure(report: &mut SfxBakeReport, reason: &'static str) {
    *report.failed_by_reason.entry(reason).or_insert(0) += 1;
}

fn read_u32_le(b: &[u8], off: usize) -> Option<u32> {
    if off + 4 <= b.len() {
        Some(u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]))
    } else {
        None
    }
}
fn read_f32_le(b: &[u8], off: usize) -> Option<f32> {
    if off + 4 <= b.len() {
        let value = f32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
        value.is_finite().then_some(value)
    } else {
        None
    }
}

#[derive(Clone, Debug)]
struct PlacedSoundRef {
    ref_form_id: u32,
    cell_form_id: u32,
    cell_name: String,
    pos: [f32; 3],
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct RegionSoundDef {
    sound_form_id: u32,
    flags: u32,
    chance: u32,
}
#[derive(Clone, Debug)]
struct RegionRecordData {
    form_id: u32,
    world_form_id: u32,
    polygons: Vec<Vec<[f32; 2]>>,
    sounds: Vec<RegionSoundDef>,
}
#[derive(Clone, Debug)]
struct CellRegionProbe {
    form_id: u32,
    world_form_id: u32,
    center: [f32; 2],
    explicit_regions: Option<Vec<u32>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct RegionSoundRef {
    region_form_id: u32,
    cell_form_id: u32,
    cell_name: String,
    region_flags: u32,
    chance: u32,
}
/// Build the same cell key that `cells::load_cell` receives. Interior cells
/// use their CELL EDID; exterior cells use `<WRLD EDID>_<XCLC x>_<XCLC y>`,
/// matching `bake-world` output names and the streamed-cell pack names.
pub(crate) fn collect_runtime_cell_names(plugin: &Plugin) -> BTreeMap<u32, String> {
    let mut names = BTreeMap::new();
    for entry in plugin.records().iter().filter(|entry| entry.header.kind == sig::CELL) {
        let Ok(rec) = plugin.record(entry) else { continue };
        let cell_name = if let Some(xclc) = rec.get(SIG_XCLC) {
            if xclc.data.len() < 8 { continue; }
            let Some(world_id) = entry.world else { continue };
            let Some(world_entry) = plugin.get(world_id) else { continue };
            let Ok(world_rec) = plugin.record(world_entry) else { continue };
            let world_edid = world_rec.editor_id().unwrap_or_default();
            if world_edid.is_empty() { continue; }
            let grid_x = i32::from_le_bytes([xclc.data[0], xclc.data[1], xclc.data[2], xclc.data[3]]);
            let grid_y = i32::from_le_bytes([xclc.data[4], xclc.data[5], xclc.data[6], xclc.data[7]]);
            format!("{world_edid}_{grid_x}_{grid_y}")
        } else {
            rec.editor_id().unwrap_or_default()
        };
        if !cell_name.is_empty() {
            names.insert(entry.header.form_id.0, cell_name);
        }
    }
    names
}
fn read_i32_le(b: &[u8], off: usize) -> Option<i32> {
    if off.checked_add(4)? <= b.len() {
        Some(i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]))
    } else {
        None
    }
}
/// RDSD is an array of 12-byte entries: SOUN FormID, weather flags, chance.
/// Incomplete trailing bytes are ignored rather than interpreted as a row.
fn parse_rdsd_rows(data: &[u8]) -> Vec<RegionSoundDef> {
    data.chunks_exact(12)
        .filter_map(|row| {
            let sound_form_id = read_u32_le(row, 0)?;
            let flags = read_u32_le(row, 4)?;
            let chance = read_u32_le(row, 8)?;
            (sound_form_id != 0).then_some(RegionSoundDef {
                sound_form_id,
                flags,
                chance,
            })
        })
        .collect()
}
fn polygon_contains_xy(polygon: &[[f32; 2]], point: [f32; 2]) -> bool {
    if polygon.len() < 3 || point.iter().any(|v| !v.is_finite()) {
        return false;
    }
    let mut inside = false;
    let mut previous = polygon.len() - 1;
    for current in 0..polygon.len() {
        let a = polygon[previous];
        let b = polygon[current];
        if a.iter().chain(b.iter()).any(|v| !v.is_finite()) {
            previous = current;
            continue;
        }
        let cross = (point[0] - a[0]) * (b[1] - a[1])
            - (point[1] - a[1]) * (b[0] - a[0]);
        if cross.abs() <= 0.01
            && point[0] >= a[0].min(b[0]) - 0.01
            && point[0] <= a[0].max(b[0]) + 0.01
            && point[1] >= a[1].min(b[1]) - 0.01
            && point[1] <= a[1].max(b[1]) + 0.01
        {
            return true;
        }
        if (a[1] > point[1]) != (b[1] > point[1]) {
            let crossing_x = a[0]
                + (point[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if point[0] < crossing_x {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}
fn region_contains_xy(region: &RegionRecordData, point: [f32; 2]) -> bool {
    region.polygons.iter().any(|polygon| polygon_contains_xy(polygon, point))
}
/// Decode the ordered REGN subrecord stream. RDSD rows belong to the most
/// recent RDAT header, and are collected only while its type is 7 (Sound).
fn parse_region_record_data(rec: &Record) -> Option<RegionRecordData> {
    let form_id = rec.header.form_id.0;
    let world_form_id = rec.get(SIG_WNAM).and_then(|sub| read_u32_le(&sub.data, 0))?;
    let mut polygons = Vec::new();
    let mut sounds = Vec::new();
    let mut sound_data_active = false;
    for sub in rec.subrecords.iter() {
        if sub.kind == SIG_RDAT {
            sound_data_active = read_u32_le(&sub.data, 0) == Some(7);
        } else if sub.kind == SIG_RDSD && sound_data_active {
            sounds.extend(parse_rdsd_rows(&sub.data));
        } else if sub.kind == SIG_RPLD {
            let points: Vec<[f32; 2]> = sub
                .data
                .chunks_exact(8)
                .filter_map(|point| Some([read_f32_le(point, 0)?, read_f32_le(point, 4)?]))
                .collect();
            if points.len() >= 3 {
                polygons.push(points);
            }
        }
    }
    if form_id == 0 || world_form_id == 0 || sounds.is_empty() {
        return None;
    }
    Some(RegionRecordData { form_id, world_form_id, polygons, sounds })
}
/// Associate a hand-built cell/region record set. CELL.XCLR has precedence;
/// polygon containment is used only when XCLR is absent.
fn associate_region_sounds(
    cell_names: &BTreeMap<u32, String>,
    cells: &[CellRegionProbe],
    regions: &[RegionRecordData],
) -> BTreeMap<u32, Vec<RegionSoundRef>> {
    let regions_by_id: BTreeMap<u32, &RegionRecordData> =
        regions.iter().map(|region| (region.form_id, region)).collect();
    let mut by_soun: BTreeMap<u32, Vec<RegionSoundRef>> = BTreeMap::new();
    for cell in cells {
        let Some(cell_name) = cell_names.get(&cell.form_id) else { continue };
        let mut matched_regions = BTreeSet::new();
        if let Some(explicit) = &cell.explicit_regions {
            matched_regions.extend(explicit.iter().copied());
        } else {
            for region in regions {
                if region.world_form_id == cell.world_form_id
                    && region_contains_xy(region, cell.center)
                {
                    matched_regions.insert(region.form_id);
                }
            }
        }
        for region_id in matched_regions {
            let Some(region) = regions_by_id.get(&region_id) else { continue };
            for sound in &region.sounds {
                by_soun.entry(sound.sound_form_id).or_default().push(RegionSoundRef {
                    region_form_id: region.form_id,
                    cell_form_id: cell.form_id,
                    cell_name: cell_name.clone(),
                    region_flags: sound.flags,
                    chance: sound.chance,
                });
            }
        }
    }
    by_soun
}
/// Resolve every exterior cell's region sounds. Exterior coordinates use the
/// centre of the XCLC grid square (grid * 4096 + 2048), in worldspace units.
fn collect_region_sound_refs(plugin: &Plugin) -> BTreeMap<u32, Vec<RegionSoundRef>> {
    let cell_names = collect_runtime_cell_names(plugin);
    let mut cells = Vec::new();
    for entry in plugin.records() {
        if entry.header.kind != sig::CELL {
            continue;
        }
        let Some(world) = entry.world else { continue };
        let Some(cell_name) = cell_names.get(&entry.header.form_id.0) else { continue };
        let Ok(rec) = plugin.record(entry) else { continue };
        let Some(xclc) = rec.get(SIG_XCLC) else { continue };
        let (Some(grid_x), Some(grid_y)) =
            (read_i32_le(&xclc.data, 0), read_i32_le(&xclc.data, 4))
        else {
            continue;
        };
        let explicit_regions = rec.get(SIG_XCLR).map(|sub| {
            sub.data
                .chunks_exact(4)
                .filter_map(|row| read_u32_le(row, 0))
                .filter(|form_id| *form_id != 0)
                .collect::<Vec<_>>()
        });
        let _ = cell_name;
        cells.push(CellRegionProbe {
            form_id: entry.header.form_id.0,
            world_form_id: world.0,
            center: [grid_x as f32 * 4096.0 + 2048.0, grid_y as f32 * 4096.0 + 2048.0],
            explicit_regions,
        });
    }
    let mut regions = Vec::new();
    for entry in plugin.records() {
        if entry.header.kind != SIG_REGN {
            continue;
        }
        let Ok(rec) = plugin.record(entry) else { continue };
        if let Some(region) = parse_region_record_data(&rec) {
            regions.push(region);
        }
    }
    associate_region_sounds(&cell_names, &cells, &regions)
}
/// Builds SOUN → placed reference rows using the parser's explicit CELL
/// ownership links, avoiding assumptions about flattened record ordering.
fn collect_placed_sound_refs(plugin: &Plugin) -> BTreeMap<u32, Vec<PlacedSoundRef>> {
    let cell_names = collect_runtime_cell_names(plugin);
    let mut out: BTreeMap<u32, Vec<PlacedSoundRef>> = BTreeMap::new();

    for entry in plugin.records().iter() {
        let kind = entry.header.kind;
        if kind != sig::REFR && kind != sig::ACHR && kind != sig::ACRE {
            continue;
        }
        let Some(cell_id) = entry.cell else { continue };
        let Some(cell_name) = cell_names.get(&cell_id.0) else { continue };
        let Ok(ref_rec) = plugin.record(entry) else { continue };
        let Some(data) = ref_rec.get(SIG_DATA) else { continue };
        let Some(pos) = (|| {
            Some([
                read_f32_le(&data.data, 0)?,
                read_f32_le(&data.data, 4)?,
                read_f32_le(&data.data, 8)?,
            ])
        })() else { continue };
        let Some(base_form_id) = ref_rec.get(SIG_NAME).and_then(|sub| read_u32_le(&sub.data, 0)) else {
            continue;
        };
        let Some(base_entry) = plugin.get(FormId(base_form_id)) else { continue };
        let Ok(base_rec) = plugin.record(base_entry) else { continue };
        let mut linked = BTreeSet::new();
        if base_rec.header.kind == SIG_SOUN && linked.insert(base_form_id) {
            out.entry(base_form_id).or_default().push(PlacedSoundRef {
                ref_form_id: ref_rec.header.form_id.0,
                cell_form_id: cell_id.0,
                cell_name: cell_name.clone(),
                pos,
            });
        }
        for tag in [SIG_SNAM, SIG_SCRI] {
            if let Some(sub) = base_rec.get(tag) {
                if let Some(sound_form_id) = read_u32_le(&sub.data, 0) {
                    if sound_form_id != 0 && linked.insert(sound_form_id) {
                        out.entry(sound_form_id).or_default().push(PlacedSoundRef {
                            ref_form_id: ref_rec.header.form_id.0,
                            cell_form_id: cell_id.0,
                            cell_name: cell_name.clone(),
                            pos,
                        });
                    }
                }
            }
        }
    }
    out
}
/// Appends one SFXI v3 row followed by the UTF-8 runtime cell key.
/// Returns false rather than emitting a row that the runtime cannot resolve.
fn append_v3_index_record(
    out: &mut Vec<u8>,
    soun: &SounData,
    file_count: u32,
    cell_form_id: u32,
    cell_name: &str,
    ref_form_id: u32,
    pos: [f32; 3],
    region: Option<(u32, u32)>,
) -> bool {
    let name = cell_name.as_bytes();
    if name.is_empty()
        || name.len() > u8::MAX as usize
        || cell_form_id == 0
        || file_count == 0
        || !soun.min_dist().is_finite()
        || !soun.max_dist().is_finite()
        || pos.iter().any(|component| !component.is_finite())
    {
        return false;
    }
    out.extend_from_slice(&soun.form_id.to_le_bytes());
    out.extend_from_slice(&file_count.to_le_bytes());
    out.extend_from_slice(&soun.flags.to_le_bytes());
    out.extend_from_slice(&soun.min_dist().to_le_bytes());
    out.extend_from_slice(&soun.max_dist().to_le_bytes());
    out.extend_from_slice(&soun.static_attenuation.to_le_bytes());
    out.push(u8::from(soun.is_looping()));
    out.push(if region.is_some() { SFX_INDEX_ROW_REGION } else { SFX_INDEX_ROW_PLACED });
    out.extend_from_slice(&ref_form_id.to_le_bytes());
    out.extend_from_slice(&cell_form_id.to_le_bytes());
    for component in pos {
        out.extend_from_slice(&component.to_le_bytes());
    }
    out.push(soun.random_chance.unwrap_or(u8::MAX));
    out.push(soun.stop_time);
    out.push(soun.start_time);
    out.push(soun.priority);
    let (region_flags, region_chance) = region.unwrap_or((0, 0));
    out.extend_from_slice(&region_flags.to_le_bytes());
    out.extend_from_slice(&region_chance.to_le_bytes());
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    debug_assert_eq!(SFX_INDEX_V3_FIXED_BYTES, 57);
    true
}
/// Finds a CELL FormID by the same runtime key used by streamed-cell packs.
/// Interior keys are CELL EDIDs; exterior keys are `<WRLD EDID>_<XCLC x>_<XCLC y>`.
fn find_runtime_cell_form_id(
    cell_names: &BTreeMap<u32, String>,
    requested_name: &str,
) -> Option<u32> {
    let requested_name = requested_name.trim();
    if requested_name.is_empty() {
        return None;
    }
    cell_names.iter().find_map(|(&form_id, runtime_name)| {
        runtime_name
            .eq_ignore_ascii_case(requested_name)
            .then_some(form_id)
    })
}

/// Collects SOUN form_ids referenced by placed references owned by a runtime CELL key.
pub fn collect_cell_soun_ids(plugin: &Plugin, cell_name: &str) -> BTreeSet<u32> {
    let mut soun_ids = BTreeSet::new();
    let cell_names = collect_runtime_cell_names(plugin);
    let Some(target_cell_id) = find_runtime_cell_form_id(&cell_names, cell_name) else {
        return soun_ids;
    };
    for entry in plugin.records() {
        let kind = entry.header.kind;
        if kind != sig::REFR && kind != sig::ACHR && kind != sig::ACRE {
            continue;
        }
        let Some(cell_id) = entry.cell else { continue };
        if cell_id.0 != target_cell_id {
            continue;
        }
        let Ok(ref_rec) = plugin.record(entry) else { continue };
        if let Some(base_fid) = ref_rec.get(SIG_NAME).and_then(|s| read_u32_le(&s.data, 0)) {
            if let Some(base_entry) = plugin.get(FormId(base_fid)) {
                if let Ok(base_rec) = plugin.record(base_entry) {
                    // A placed sound emitter can use a SOUN record directly as its base.
                    if base_rec.header.kind == SIG_SOUN {
                        soun_ids.insert(base_fid);
                    }
                    for tag in [SIG_SNAM, SIG_SCRI] {
                        if let Some(sub) = base_rec.get(tag) {
                            if let Some(fid) = read_u32_le(&sub.data, 0) {
                                if fid != 0 {
                                    soun_ids.insert(fid);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for (sound_form_id, regions) in collect_region_sound_refs(plugin) {
        if regions.iter().any(|region| region.cell_form_id == target_cell_id) {
            soun_ids.insert(sound_form_id);
        }
    }
    soun_ids
}
fn parse_env_filter() -> Option<BTreeSet<String>> {
    let raw = std::env::var("FNV_SFX").ok()?;
    let mut set = BTreeSet::new();
    for part in raw.split(',') {
        let t = part.trim().to_ascii_lowercase();
        if !t.is_empty() {
            set.insert(t);
        }
    }
    if set.is_empty() { None } else { Some(set) }
}
fn parse_cell_arg(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--cell" && i + 1 < args.len() {
            return Some(args[i + 1].clone());
        }
        i += 1;
    }
    args.iter().find(|arg| !arg.starts_with('-')).cloned()
}

pub fn bake_sfx(
    plugin: &Plugin,
    arch: &ArchiveSet,
    out_dir: &Path,
    edid_filter: Option<&BTreeSet<String>>,
    form_id_filter: Option<&BTreeSet<u32>>,
) -> Result<SfxBakeReport, String> {
    let sfx_dir = out_dir.join("sfx");
    fs::create_dir_all(&sfx_dir).map_err(|e| format!("mkdir {} failed: {e}", sfx_dir.display()))?;

    let mut report = SfxBakeReport::default();
    let mut index_records: Vec<u8> = Vec::new();
    let placed_by_soun = collect_placed_sound_refs(plugin);
    let region_by_soun = collect_region_sound_refs(plugin);
    let mut index_record_count = 0u32;
    for entry in plugin.records_of_type(SIG_SOUN) {
        let Ok(rec) = plugin.record(entry) else {
            record_failure(&mut report, "record_read_error");
            continue;
        };
        let Some(soun) = SounData::from_record(&rec) else {
            record_failure(&mut report, "missing_or_empty_fnam");
            continue;
        };

        if let Some(fids) = form_id_filter {
            if !fids.contains(&soun.form_id) {
                continue;
            }
        }
        if let Some(edids) = edid_filter {
            if !edids.contains(&soun.editor_id.to_ascii_lowercase()) {
                continue;
            }
        }

        let base_path = soun_path(&soun.filename);
        let resolved_files: Vec<String> = if soun.is_folder {
            list_under(arch, &base_path)
        } else {
            sound_candidates(&base_path)
                .into_iter()
                .find(|p| arch.read(p).is_some())
                .into_iter()
                .collect()
        };

        if resolved_files.is_empty() {
            record_failure(&mut report, "archive_file_not_found");
            continue;
        }
        let mut written_for_soun: u32 = 0;
        for vpath in resolved_files.iter() {
            let Some(raw_bytes) = arch.read(vpath) else {
                record_failure(&mut report, "archive_read_none");
                continue;
            };
            let decoded = match decode_audio_bytes(vpath, &raw_bytes.0) {
                Ok(d) => d,
                Err(reason) => {
                    record_failure(&mut report, reason);
                    continue;
                }
            };
            let encoded = match encode_vpc(&decoded) {
                Ok(e) => e,
                Err(reason) => {
                    record_failure(&mut report, reason);
                    continue;
                }
            };
            let out_name = format!("{:08x}_{}.pcm", soun.form_id, written_for_soun);
            let out_path = sfx_dir.join(&out_name);
            if fs::write(&out_path, &encoded).is_err() {
                record_failure(&mut report, "disk_write_error");
                continue;
            }
            report.baked_files += 1;
            report.total_bytes += encoded.len();
            written_for_soun += 1;
        }
        if written_for_soun > 0 {
            report.baked_soun_records += 1;
            if let Some(placements) = placed_by_soun.get(&soun.form_id) {
                for placed in placements {
                    if append_v3_index_record(
                        &mut index_records,
                        &soun,
                        written_for_soun,
                        placed.cell_form_id,
                        &placed.cell_name,
                        placed.ref_form_id,
                        placed.pos,
                        None,
                    ) {
                        index_record_count = index_record_count.saturating_add(1);
                    }
                }
            }
            if let Some(region_rows) = region_by_soun.get(&soun.form_id) {
                for region in region_rows {
                    if append_v3_index_record(
                        &mut index_records,
                        &soun,
                        written_for_soun,
                        region.cell_form_id,
                        &region.cell_name,
                        0,
                        [0.0; 3],
                        Some((region.region_flags, region.chance)),
                    ) {
                        index_record_count = index_record_count.saturating_add(1);
                    }
                }
            }
        }
    }
    let mut index_blob = Vec::with_capacity(12 + index_records.len());
    index_blob.extend_from_slice(SFX_INDEX_MAGIC);
    index_blob.extend_from_slice(&SFX_INDEX_VERSION.to_le_bytes());
    index_blob.extend_from_slice(&index_record_count.to_le_bytes());
    index_blob.extend_from_slice(&index_records);
    report.total_bytes += index_blob.len();

    let index_path = sfx_dir.join("index.bin");
    fs::write(&index_path, &index_blob)
        .map_err(|e| format!("write {} failed: {e}", index_path.display()))?;

    println!("sfx bake report:");
    println!("  baked_soun_records: {}", report.baked_soun_records);
    println!("  baked_files: {}", report.baked_files);
    println!("  total_bytes: {}", report.total_bytes);
    println!("  failed_by_reason:");
    for (reason, cnt) in &report.failed_by_reason {
        println!("    {}: {}", reason, cnt);
    }

    Ok(report)
}

pub fn run_subcommand(
    cmd: &str,
    args: &[String],
    data_dir: &Path,
    out_dir: &Path,
) -> Result<bool, String> {
    if cmd != "sfx" {
        return Ok(false);
    }
    let esm_path = data_dir.join("FalloutNV.esm");
    let plugin = Plugin::open(&esm_path)
        .map_err(|e| format!("open {} failed: {e}", esm_path.display()))?;
    let arch = ArchiveSet::open(data_dir, &["Update.bsa", "Fallout - Sound.bsa", "Fallout - Misc.bsa"])?;
    let edid_filter = parse_env_filter();
    // `--cell A,B,C` or positional `A,B,C` bakes the union using runtime cell keys.
    let form_id_filter = parse_cell_arg(args).map(|c| c.split(',').flat_map(|name| collect_cell_soun_ids(&plugin, name)).collect::<BTreeSet<u32>>());

    let _ = bake_sfx(
        &plugin,
        &arch,
        out_dir,
        edid_filter.as_ref(),
        form_id_filter.as_ref(),
    )?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Tests (hand-built bytes only)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn build_pcm16_wav(sample_rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data_bytes = samples.len() * 2;
        let fmt_chunk_sz: u32 = 16;
        let riff_sz: u32 = 4 + (8 + fmt_chunk_sz as usize) as u32 + (8 + data_bytes) as u32;
        let byte_rate = sample_rate * (channels as u32) * 2;
        let block_align = channels * 2;

        let mut out = Vec::with_capacity((riff_sz + 8) as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_sz.to_le_bytes());
        out.extend_from_slice(b"WAVE");

        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&fmt_chunk_sz.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());

        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_bytes as u32).to_le_bytes());
        for &s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    fn build_pcm8_wav(sample_rate: u32, channels: u16, u8_samples: &[u8]) -> Vec<u8> {
        let data_bytes = u8_samples.len();
        let fmt_chunk_sz: u32 = 16;
        let riff_sz: u32 = 4 + (8 + fmt_chunk_sz as usize) as u32 + (8 + data_bytes) as u32;
        let byte_rate = sample_rate * (channels as u32);
        let block_align = channels;

        let mut out = Vec::with_capacity((riff_sz + 8) as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_sz.to_le_bytes());
        out.extend_from_slice(b"WAVE");

        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&fmt_chunk_sz.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());

        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_bytes as u32).to_le_bytes());
        out.extend_from_slice(u8_samples);
        out
    }

    fn build_ima_mono_wav(sample_rate: u32, predictor: i16, step_idx: u8, nibbles: &[u8]) -> Vec<u8> {
        let block_align: u16 = (4 + nibbles.len()) as u16;
        let data_bytes = block_align as usize;
        let fmt_chunk_sz: u32 = 20;
        let riff_sz: u32 = 4 + (8 + fmt_chunk_sz as usize) as u32 + (8 + data_bytes) as u32;

        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_sz.to_le_bytes());
        out.extend_from_slice(b"WAVE");

        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&fmt_chunk_sz.to_le_bytes());
        out.extend_from_slice(&0x0011u16.to_le_bytes()); // IMA ADPCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate / 2).to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes()); // cbSize
        out.extend_from_slice(&((nibbles.len() * 2 + 1) as u16).to_le_bytes());

        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_bytes as u32).to_le_bytes());
        out.extend_from_slice(&predictor.to_le_bytes());
        out.push(step_idx);
        out.push(0);
        out.extend_from_slice(nibbles);
        out
    }

    #[test]
    fn wav_pcm16_mono_to_vpc1_and_stereo_to_vpc2() {
        let mono_wav = build_pcm16_wav(22050, 1, &[1000, -1000, 500, -500]);
        let dec_m = decode_audio_bytes("test.wav", &mono_wav).expect("decode mono");
        assert_eq!(dec_m.channels, 1);
        assert_eq!(dec_m.sample_rate, 22050);
        let vpc1 = encode_vpc(&dec_m).expect("encode VPC1");
        assert_eq!(&vpc1[0..4], b"VPC1");
        assert_eq!(u32::from_le_bytes([vpc1[4], vpc1[5], vpc1[6], vpc1[7]]), 22050);
        assert_eq!(u32::from_le_bytes([vpc1[8], vpc1[9], vpc1[10], vpc1[11]]), 4);
        assert_eq!(vpc1.len(), 12 + 4 * 2);

        let stereo_wav = build_pcm16_wav(44100, 2, &[100, 200, 300, 400]);
        let dec_s = decode_audio_bytes("test_st.wav", &stereo_wav).expect("decode stereo");
        assert_eq!(dec_s.channels, 2);
        let vpc2 = encode_vpc(&dec_s).expect("encode VPC2");
        assert_eq!(&vpc2[0..4], b"VPC2");
        assert_eq!(u32::from_le_bytes([vpc2[8], vpc2[9], vpc2[10], vpc2[11]]), 2);
        assert_eq!(vpc2.len(), 12 + 2 * 2 * 2);
    }

    #[test]
    fn wav_pcm8_and_ima_adpcm_decode() {
        let wav8 = build_pcm8_wav(11025, 1, &[0, 128, 255]);
        let dec8 = decode_audio_bytes("u8.wav", &wav8).expect("decode 8-bit");
        assert_eq!(dec8.samples[0], -32768);
        assert_eq!(dec8.samples[1], 0);
        assert_eq!(dec8.samples[2], 32512);

        let ima_wav = build_ima_mono_wav(22050, 123, 0, &[0x00, 0x00]);
        let dec_ima = decode_audio_bytes("ima.wav", &ima_wav).expect("decode ima");
        assert_eq!(dec_ima.channels, 1);
        assert_eq!(dec_ima.samples.len(), 5);
        assert_eq!(dec_ima.samples[0], 123);
    }

    #[test]
    fn soun_path_and_candidates_match_30e2_rules() {
        assert_eq!(soun_path("fx\\npc\\dog\\bark\\"), "sound\\fx\\npc\\dog\\bark\\");
        let c = sound_candidates("sound\\fx\\test.wav");
        assert!(c.contains(&"sound\\fx\\test.wav".to_string()));
        assert!(c.contains(&"sound\\fx\\test.ogg".to_string()));
        assert!(c.contains(&"sound\\fx\\test.mp3".to_string()));
    }
    #[test]
    fn soun_loop_flag_is_distinct_from_random_location() {
        let mut sound = SounData::default();
        sound.flags = 0x0008;
        assert!(!sound.is_looping());
        sound.flags = 0x0010;
        assert!(sound.is_looping());
    }

    #[test]
    fn runtime_cell_filter_matches_exterior_keys_and_interior_edids() {
        let mut names = BTreeMap::new();
        names.insert(0x0000_1234, "WastelandNV_-18_0".to_owned());
        names.insert(0x0000_5678, "GoodspringsGeneralStore".to_owned());

        assert_eq!(find_runtime_cell_form_id(&names, "WastelandNV_-18_0"), Some(0x1234));
        assert_eq!(find_runtime_cell_form_id(&names, " wastelandnv_-18_0 "), Some(0x1234));
        assert_eq!(find_runtime_cell_form_id(&names, "GoodspringsGeneralStore"), Some(0x5678));
        assert_eq!(find_runtime_cell_form_id(&names, "WastelandNV_-18_1"), None);
        assert_eq!(find_runtime_cell_form_id(&names, "  "), None);
    }

    #[test]
    fn cell_filter_accepts_positional_and_flagged_forms() {
        let positional = vec!["WastelandNV_-18_0,WastelandNV_-17_0".to_owned()];
        let flagged = vec!["--cell".to_owned(), "WastelandNV_-18_0".to_owned()];
        assert_eq!(parse_cell_arg(&positional).as_deref(), Some("WastelandNV_-18_0,WastelandNV_-17_0"));
        assert_eq!(parse_cell_arg(&flagged).as_deref(), Some("WastelandNV_-18_0"));
    }
    #[test]
    fn rdsd_rows_are_twelve_byte_records_and_keep_weather_flags_and_chance() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x0102_0304u32.to_le_bytes());
        bytes.extend_from_slice(&0x1u32.to_le_bytes());
        bytes.extend_from_slice(&5_000_000u32.to_le_bytes());
        bytes.extend_from_slice(&0x1122_3344u32.to_le_bytes());
        bytes.extend_from_slice(&0x8u32.to_le_bytes());
        bytes.extend_from_slice(&20_000_000u32.to_le_bytes());
        bytes.extend_from_slice(&[0xAA, 0xBB]);
        let rows = parse_rdsd_rows(&bytes);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], RegionSoundDef {
            sound_form_id: 0x0102_0304,
            flags: 1,
            chance: 5_000_000,
        });
        assert_eq!(rows[1], RegionSoundDef {
            sound_form_id: 0x1122_3344,
            flags: 8,
            chance: 20_000_000,
        });
    }
    #[test]
    fn cell_xclr_precedes_region_polygon_and_polygon_fallback_uses_cell_center() {
        let mut names = BTreeMap::new();
        names.insert(0x100, "WastelandNV_-18_0".to_owned());
        names.insert(0x101, "WastelandNV_-17_0".to_owned());
        let cells = vec![
            CellRegionProbe {
                form_id: 0x100,
                world_form_id: 0x500,
                center: [2048.0, 2048.0],
                explicit_regions: Some(vec![0xA]),
            },
            CellRegionProbe {
                form_id: 0x101,
                world_form_id: 0x500,
                center: [6144.0, 2048.0],
                explicit_regions: None,
            },
        ];
        let regions = vec![
            RegionRecordData {
                form_id: 0xA,
                world_form_id: 0x500,
                polygons: vec![vec![
                    [0.0, 0.0], [4096.0, 0.0], [4096.0, 4096.0], [0.0, 4096.0],
                ]],
                sounds: vec![RegionSoundDef { sound_form_id: 0x900, flags: 1, chance: 5_000_000 }],
            },
            RegionRecordData {
                form_id: 0xB,
                world_form_id: 0x500,
                // This overlaps cell 0x100, but its explicit XCLR list excludes it.
                polygons: vec![vec![
                    [0.0, 0.0], [8192.0, 0.0], [8192.0, 4096.0], [0.0, 4096.0],
                ]],
                sounds: vec![RegionSoundDef { sound_form_id: 0x901, flags: 2, chance: 10_000_000 }],
            },
        ];
        let rows = associate_region_sounds(&names, &cells, &regions);
        assert_eq!(rows[&0x900].len(), 1);
        assert_eq!(rows[&0x900][0].cell_form_id, 0x100);
        assert_eq!(rows[&0x900][0].cell_name, "WastelandNV_-18_0");
        assert_eq!(rows[&0x901].len(), 1);
        assert_eq!(rows[&0x901][0].cell_form_id, 0x101);
        assert_eq!(rows[&0x901][0].region_flags, 2);
        assert!(!rows[&0x901].iter().any(|row| row.cell_form_id == 0x100));
    }
    #[test]
    fn v3_region_row_has_stable_fixed_offsets_and_cell_key() {
        let mut sound = SounData::default();
        sound.form_id = 0x0102_0304;
        sound.flags = 0x10;
        let mut row = Vec::new();
        assert!(append_v3_index_record(
            &mut row,
            &sound,
            2,
            0x2222,
            "WastelandNV_-18_0",
            0,
            [0.0; 3],
            Some((0x4, 12_500_000)),
        ));
        assert_eq!(row.len(), SFX_INDEX_V3_FIXED_BYTES + "WastelandNV_-18_0".len());
        assert_eq!(row[23], SFX_INDEX_ROW_REGION);
        assert_eq!(u32::from_le_bytes(row[48..52].try_into().unwrap()), 0x4);
        assert_eq!(u32::from_le_bytes(row[52..56].try_into().unwrap()), 12_500_000);
        assert_eq!(row[56] as usize, "WastelandNV_-18_0".len());
        assert_eq!(&row[57..], b"WastelandNV_-18_0");
    }
}

