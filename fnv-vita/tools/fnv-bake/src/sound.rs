//! tools/fnv-bake/src/sound.rs — sound/voice/music resolver + report.
//! Subcommand: `sound-scan` prints counts only (no game text).
//!
//! Verified rules (sources: #3914, #5395, #5521, GECK wiki):
//!   SOUN.FNAM is relative to Data\Sound\ — prefix "sound\" before lookup.
//!   50.8% of FNV SOUN.FNAM values are *folders* (end in '\').
//!   Voice stem: truncate only when quest.len() + topic.len() > 25
//!     → quest[..10], topic[..15]; otherwise full EDIDs (radio included).
//!   FormID in voice filename = plugin-local object id (top byte zeroed).

use std::collections::BTreeMap;
use std::path::Path;

use esm::plugin::Plugin;
use esm::record::Record;
use esm::types::{sig, FourCC};

use crate::bake::ArchiveSet;

const SIG_SNDD: FourCC = FourCC::new(b"SNDD");
const SIG_SNDX: FourCC = FourCC::new(b"SNDX");
const SIG_RNAM: FourCC = FourCC::new(b"RNAM");
const SIG_VTCK: FourCC = FourCC::new(b"VTCK");
const SIG_QSTI: FourCC = FourCC::new(b"QSTI");
const SIG_TRDT: FourCC = FourCC::new(b"TRDT");
const SIG_NAM1: FourCC = FourCC::new(b"NAM1");

// ---------------------------------------------------------------------------
// SOUN decoding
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
    pub is_folder: bool,
}

impl SounData {
    pub fn min_dist(&self) -> f32 { self.min_attenuation as f32 * 5.0 }
    pub fn max_dist(&self) -> f32 { self.max_attenuation as f32 * 100.0 }

    pub fn from_record(rec: &Record) -> Option<Self> {
        let form_id = rec.header.form_id.0;
        let editor_id = rec.editor_id().unwrap_or_default();
        let filename = rec.get(FourCC::new(b"FNAM"))?.zstring();
        if filename.is_empty() { return None; }

        let mut d = Self { form_id, editor_id, filename: filename.clone(), ..Default::default() };
        d.is_folder = filename.ends_with('\\') || filename.ends_with('/')
            || Path::new(&filename).extension().is_none();

        if let Some(s) = rec.get(SIG_SNDD).or_else(|| rec.get(SIG_SNDX)) {
            let b = &s.data;
            if b.len() >= 6 {
                d.min_attenuation = b[0];
                d.max_attenuation = b[1];
                d.freq_adjust = b[2] as i8;
                d.flags = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            }
            if b.len() >= 10 { d.static_attenuation = i16::from_le_bytes([b[8], b[9]]); }
            if b.len() >= 12 { d.stop_time = b[10]; d.start_time = b[11]; }
        }
        if let Some(r) = rec.get(SIG_RNAM) { d.random_chance = r.data.first().copied(); }
        Some(d)
    }
}

/// SOUN paths are relative to Data\Sound\ (verified #3914).
fn soun_path(fnam: &str) -> String {
    let f = fnam.trim_start_matches(['\\', '/']);
    format!("sound\\{}", f.to_ascii_lowercase().replace('/', "\\"))
}

/// Original engine accepts .wav, .ogg, .mp3 for sounds; voice is .ogg.
fn sound_candidates(path: &str) -> Vec<String> {
    let mut v = vec![path.to_string()];
    if let Some(stem) = path.rsplit_once('.').map(|(s, _)| s) {
        for ext in &["wav", "ogg", "mp3"] {
            v.push(format!("{}.{}", stem, ext));
        }
    }
    v
}

// ---------------------------------------------------------------------------
// Voice type resolution
// ---------------------------------------------------------------------------

pub fn voice_type_of(plugin: &Plugin, npc_fid: u32) -> Option<String> {
    let entry = plugin.get(esm::types::FormId(npc_fid))?;
    if entry.header.kind != sig::NPC_ { return None; }
    let rec = plugin.record(entry).ok()?;
    let v = rec.get(SIG_VTCK)?;
    if v.data.len() < 4 { return None; }
    let vtyp_fid = u32::from_le_bytes([v.data[0], v.data[1], v.data[2], v.data[3]]);
    let vtyp_entry = plugin.get(esm::types::FormId(vtyp_fid))?;
    if vtyp_entry.header.kind != FourCC::new(b"VTYP") { return None; }
    let vtyp_rec = plugin.record(vtyp_entry).ok()?;
    Some(vtyp_rec.editor_id().unwrap_or_default().to_ascii_lowercase())
}

// ---------------------------------------------------------------------------
// Voice path construction (verified length rule, no radio exception)
// ---------------------------------------------------------------------------

pub fn voice_stem(quest: &str, topic: &str, info_fid: u32, response_n: u32) -> String {
    let q = quest.to_ascii_lowercase();
    let t = topic.to_ascii_lowercase();
    // c-177 (verified on Voices1.bsa: quest+topic never exceed 25 chars; quest parts up to 22 exist when the sum fits):
    // over 25 → quest capped at 10, topic fills the rest up to 25 (vdoctors_doctormedical33ye, vcg01_vcg01docmitchelltopi)
    let (q_part, t_part) = if q.len() + t.len() > 25 {
        let qp = q.get(..10).unwrap_or(&q);
        (qp, t.get(..25 - qp.len()).unwrap_or(&t))
    } else {
        (q.as_str(), t.as_str())
    };
    let local = info_fid & 0x00FF_FFFF;
    format!("{}_{}_{:08x}_{}", q_part, t_part, local, response_n)
}

pub fn voice_path(voicetype: &str, quest: &str, topic: &str, info_fid: u32, response_n: u32) -> String {
    format!(
        "sound\\voice\\falloutnv.esm\\{}\\{}.ogg",
        voicetype.to_ascii_lowercase(),
        voice_stem(quest, topic, info_fid, response_n)
    )
}

// ---------------------------------------------------------------------------
// Archive helpers (bsa crate API: Archive::files() -> &[FileEntry])
// ---------------------------------------------------------------------------

fn list_under(arch: &ArchiveSet, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    let p = prefix.to_ascii_lowercase().replace('/', "\\");
    for (_name, a) in &arch.archives {
        for f in a.files() {
            let lower = f.path.to_ascii_lowercase();
            if lower.starts_with(&p) { out.push(lower); }
        }
    }
    out.sort(); out.dedup(); out
}

// ---------------------------------------------------------------------------
// Scan
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct ScanReport {
    pub soun_total: usize, pub soun_ok: usize, pub soun_missing: usize,
    pub soun_folder: usize, pub soun_folder_ok: usize,
    pub voice_total: usize, pub voice_ok: usize, pub voice_missing: usize,
    pub voice_by_type: BTreeMap<String, (usize, usize)>,
    pub miss_classes: BTreeMap<&'static str, usize>,
    pub music_loose: usize, pub music_bsa: usize,
    pub musc_count: usize, pub mset_count: usize,
}

pub fn run_sound_scan(plugin: &Plugin, arch: &ArchiveSet) -> Result<(), String> {
    let mut r = ScanReport::default();

    // ——— SOUN ———
    for entry in plugin.records_of_type(FourCC::new(b"SOUN")) {
        let Ok(rec) = plugin.record(entry) else { continue };
        let Some(s) = SounData::from_record(&rec) else { continue };
        r.soun_total += 1;
        let path = soun_path(&s.filename);
        if s.is_folder {
            r.soun_folder += 1;
            let files = list_under(arch, &path);
            if files.is_empty() { r.soun_missing += 1; } else { r.soun_folder_ok += 1; r.soun_ok += 1; }
        } else if sound_candidates(&path).iter().any(|p| arch.read(p).is_some()) {
            r.soun_ok += 1;
        } else {
            r.soun_missing += 1;
        }
    }

    // ——— Voice ———
    let mut current_topic_eid: Option<String> = None;
    let mut current_quest_eid: Option<String> = None;

    for entry in plugin.records() {
        let kind = entry.header.kind;
        if kind == sig::DIAL {
            let Ok(rec) = plugin.record(entry) else { continue };
            current_topic_eid = Some(rec.editor_id().unwrap_or_default());
            current_quest_eid = None;
        } else if kind == sig::INFO {
            let Ok(rec) = plugin.record(entry) else { continue };
            let quest_eid = rec.get(SIG_QSTI).filter(|s| s.data.len() >= 4).and_then(|s| {
                let qfid = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                let qe = plugin.get(esm::types::FormId(qfid))?;
                plugin.record(qe).ok()?.editor_id()
            }).unwrap_or_else(|| current_quest_eid.clone().unwrap_or_default());
            current_quest_eid = Some(quest_eid.clone());
            let topic_eid = current_topic_eid.clone().unwrap_or_default();
            let info_fid = entry.header.form_id.0;

            // Miss classification — only count INFOs that have NAM1 text.
            let has_nam1 = rec.get(SIG_NAM1).is_some();
            if !has_nam1 {
                *r.miss_classes.entry("INFO has no NAM1 text").or_insert(0) += 1;
                continue; // no voice expected for this response
            }

            // Speaker: first CTDA GetIsID (func 72).
            let speaker_fid = rec.get_all(FourCC::new(b"CTDA")).filter(|s| s.data.len() >= 16).find_map(|s| {
                let func = u16::from_le_bytes([s.data[8], s.data[9]]);
                if func == 72 { Some(u32::from_le_bytes([s.data[12], s.data[13], s.data[14], s.data[15]])) } else { None }
            });
            let Some(speaker_fid) = speaker_fid else {
                *r.miss_classes.entry("INFO has no GetIsID speaker").or_insert(0) += 1;
                continue;
            };
            let Some(vt) = voice_type_of(plugin, speaker_fid) else {
                *r.miss_classes.entry("speaker has no VTCK/VTYP").or_insert(0) += 1;
                continue;
            };

            // Response count = TRDT count; voice files are numbered 1..n.
            let resp_count = rec.get_all(SIG_TRDT).count() as u32;
            for n in 1..=resp_count {
                r.voice_total += 1;
                let path = voice_path(&vt, &quest_eid, &topic_eid, info_fid, n);
                let e = r.voice_by_type.entry(vt.clone()).or_insert((0, 0));
                if arch.read(&path).is_some() {
                    r.voice_ok += 1; e.0 += 1;
                } else {
                    r.voice_missing += 1; e.1 += 1;
                    // Classify: is the stem present under any voice type?
                    let stem = voice_stem(&quest_eid, &topic_eid, info_fid, n);
                    let anywhere = list_under(arch, "sound\\voice\\").iter().any(|p| p.ends_with(&format!("\\{}.ogg", stem)));
                    let class = if anywhere { "present under another voice type" } else { "genuinely absent" };
                    *r.miss_classes.entry(class).or_insert(0) += 1;
                }
            }
        } else if entry.top_group != sig::DIAL {
            current_topic_eid = None; current_quest_eid = None;
        }
    }

    // ——— Music ———
    r.music_loose = list_under(arch, "music\\").len();
    r.music_bsa = list_under(arch, "sound\\songs\\").len();
    r.musc_count = plugin.count_of_type(FourCC::new(b"MUSC"));
    r.mset_count = plugin.count_of_type(FourCC::new(b"MSET"));

    print_report(&r);
    Ok(())
}

fn print_report(r: &ScanReport) {
    println!("sound-scan:");
    println!("  SOUN total {} ok {} missing {} | folder-type {} (ok {})",
             r.soun_total, r.soun_ok, r.soun_missing, r.soun_folder, r.soun_folder_ok);
    println!("  voice total {} ok {} missing {}",
             r.voice_total, r.voice_ok, r.voice_missing);
    for (vt, (ok, miss)) in &r.voice_by_type {
        println!("    {}: ok {} missing {}", vt, ok, miss);
    }
    println!("  miss classes:");
    for (k, v) in &r.miss_classes { println!("    {}× {}", v, k); }
    println!("  music: loose {} bsa {} | MUSC {} MSET {}",
             r.music_loose, r.music_bsa, r.musc_count, r.mset_count);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_stem_truncates_when_long() {
        assert_eq!(
            voice_stem("VCG02", "VCG02GSSunnySmilesTopic", 0x0010A214, 2),
            "vcg02_vcg02gssunnysmilesto_0010a214_2"
        );
    }
    #[test]
    fn voice_stem_keeps_short_edids() {
        assert_eq!(
            voice_stem("VDoctors", "DoctorMedical", 0x00104C1C, 1),
            "vdoctors_doctormedical_00104c1c_1"
        );
    }
    #[test]
    fn voice_stem_no_radio_exception() {
        // RadioNewVegas (13) + topic (10) = 23 ≤ 25 → full shape.
        assert_eq!(
            voice_stem("RadioNewVegas", "RadioTopic", 0x00123456, 1),
            "radionewvegas_radiotopic_00123456_1"
        );
    }
    #[test]
    fn soun_path_prefixes_sound() {
        assert_eq!(soun_path("fx\\npc\\dog\\bark\\"), "sound\\fx\\npc\\dog\\bark\\");
    }
    #[test]
    fn sound_candidates_try_three_extensions() {
        let c = sound_candidates("sound\\fx\\test.wav");
        assert!(c.contains(&"sound\\fx\\test.wav".to_string()));
        assert!(c.contains(&"sound\\fx\\test.ogg".to_string()));
        assert!(c.contains(&"sound\\fx\\test.mp3".to_string()));
    }
}
