//! PC-side end-to-end quest runner for `fnv-bake questrun <EditorID|FormID|all> [steps]`.
//!
//! The `all` mode prepares the ESM, CT1, globals, faction data, script assets,
//! and referenced-form metadata once, then runs each QUST against a fresh
//! GameState. This is a diagnostic harness, not a claim that world clocks,
//! conditioned stage results, or every host subsystem are fully simulated.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as FmtWrite;
use std::fs;
use std::path::Path;
use esm::{FourCC, FormId, LoadOrder, Plugin, Record, Subrecord};
use game::actor_values::ActorBaseRecord;
use game::factions::FactionTable;
use game::world::{WorldCellEntry, WorldRefEntry, WorldRefKind};
use game::host::{
    register_script_commands, FormMetadata, GameState, GlobalValue, HostLogKind,
    MessageKind, SoundSink, StageScriptRunner, Vec3, OP_SET_STAGE,
};
use game::params::CommandTable;
use game::operands::ScriptOperandEvaluator; // c-190 (53-B2)
use game::qpack::{Qpack, QpackLocal, QpackQuest, QpackScript, QpackStageScript, QpackWriter};
use game::vm::{
    CommandCall, CommandRegistry, ExpressionCommandCall, LocalDef, ScriptHost,
    ScriptLocals, ScriptProgram, ScriptReference, ScriptVm, VmError, OP_SET,
};
const PLAYER_REF_ID: u32 = 0x0000_0014;
const QUEST_FORM_TYPE: u8 = 0x47;
const UNKNOWN_FORM_TYPE: u8 = 0xff;
const FIXED_DT_SECONDS: f32 = 1.0 / 60.0;
const CT1_RELATIVE_PATH: &str = "cmdtable.ct1";
const CT1_HEADER_SIZE: usize = 16;
const CT1_COMMAND_SIZE: usize = 28;
const CT1_PARAM_SIZE: usize = 12;

// The PC quest runner is headless. Consume sound requests rather than making
// otherwise-valid quest scripts fail because no audio device is installed.
// The Vita runtime continues to install its real audio-backed SoundSink.
#[derive(Debug, Default, Clone, Copy)]
struct QuietSoundSink;

impl SoundSink for QuietSoundSink {
    fn play_sound(&mut self, _sound_form_id: u32, _source_ref: Option<u32>, _system_sound: bool) {}
}

#[inline]
const fn tag(bytes: [u8; 4]) -> FourCC { FourCC(bytes) }

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn i16_at(bytes: &[u8], at: usize) -> Option<i16> { u16_at(bytes, at).map(|v| v as i16) }

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn f32_at(bytes: &[u8], at: usize) -> Option<f32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn cstring(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len())]
}

fn fourcc_eq(value: FourCC, expected: [u8; 4]) -> bool { value == tag(expected) }

fn find_subrecord<'a>(record: &'a Record, kind: [u8; 4]) -> Option<&'a Subrecord> {
    record.subrecords.iter().find(|s| fourcc_eq(s.kind, kind))
}

const ACTORS_AV1_HEADER_SIZE: usize = 12;
const ACTORS_AV1_RECORD_SIZE: usize = 52;
const PLAYER_NPC_FORM_ID: u32 = 0x0000_0007;

fn actor_base_record_from_bytes(
    form_id: u32,
    acbs: &[u8],
    data: &[u8],
    dnam: &[u8],
) -> Option<ActorBaseRecord> {
    if form_id == 0 || acbs.len() < 24 || data.len() < 11 || dnam.len() < 28 {
        return None;
    }
    let mut special = [0u8; 7];
    special.copy_from_slice(&data[4..11]);
    let mut skills = [0u8; 14];
    skills.copy_from_slice(&dnam[..14]);
    let mut skill_offsets = [0u8; 14];
    skill_offsets.copy_from_slice(&dnam[14..28]);
    Some(ActorBaseRecord {
        form_id,
        level: i16_at(acbs, 8)?,
        flags: u32_at(acbs, 0)?,
        base_health: i32::from_le_bytes(data.get(0..4)?.try_into().ok()?),
        special,
        skills,
        skill_offsets,
    })
}

fn actor_base_record_from_esm(record: &Record) -> Option<ActorBaseRecord> {
    let acbs = find_subrecord(record, *b"ACBS")?;
    let data = find_subrecord(record, *b"DATA")?;
    let dnam = find_subrecord(record, *b"DNAM")?;
    actor_base_record_from_bytes(record.header.form_id.0, &acbs.data, &data.data, &dnam.data)
}

fn encode_actors_av1(records: &[ActorBaseRecord]) -> Result<Vec<u8>, String> {
    let mut sorted = records.to_vec();
    sorted.sort_unstable_by_key(|record| record.form_id);
    let count = u32::try_from(sorted.len())
        .map_err(|_| "actors.av1 contains more than u32::MAX records".to_owned())?;
    let payload_len = sorted.len().checked_mul(ACTORS_AV1_RECORD_SIZE)
        .ok_or_else(|| "actors.av1 size overflow".to_owned())?;
    let total_len = ACTORS_AV1_HEADER_SIZE.checked_add(payload_len)
        .ok_or_else(|| "actors.av1 size overflow".to_owned())?;
    let mut bytes = Vec::with_capacity(total_len);
    bytes.extend_from_slice(b"AV01");
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&(ACTORS_AV1_HEADER_SIZE as u16).to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    let mut previous = 0u32;
    for record in &sorted {
        if record.form_id == 0 || record.form_id <= previous {
            return Err(format!("actors.av1 has a zero or duplicate FormID {:08X}", record.form_id));
        }
        previous = record.form_id;
        bytes.extend_from_slice(&record.form_id.to_le_bytes());
        bytes.extend_from_slice(&record.level.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&record.flags.to_le_bytes());
        bytes.extend_from_slice(&record.base_health.to_le_bytes());
        bytes.extend_from_slice(&record.special);
        bytes.extend_from_slice(&record.skills);
        bytes.extend_from_slice(&record.skill_offsets);
        bytes.push(0);
    }
    if bytes.len() != total_len {
        return Err("internal actors.av1 encoder length mismatch".to_owned());
    }
    Ok(bytes)
}

fn build_actors_av1(plugin: &Plugin) -> Result<(Vec<u8>, Vec<ActorBaseRecord>, usize), String> {
    let mut records = Vec::new();
    let mut skipped = 0usize;
    for entry in plugin.records_of_type(tag(*b"NPC_")) {
        let record = plugin.record(&entry)
            .map_err(|error| format!("reading NPC_ actor-value record: {error}"))?;
        if record.header.flags & 0x20 != 0 {
            continue;
        }
        match actor_base_record_from_esm(&record) {
            Some(actor) => records.push(actor),
            None => skipped += 1,
        }
    }
    if !records.iter().any(|record| record.form_id == PLAYER_NPC_FORM_ID) {
        return Err("NPC_ Player (FormID 00000007) is missing ACBS/DATA/DNAM or is absent".to_owned());
    }
    let bytes = encode_actors_av1(&records)?;
    Ok((bytes, records, skipped))
}
fn editor_id(record: &Record) -> Option<String> {
    find_subrecord(record, *b"EDID")
        .map(|s| String::from_utf8_lossy(cstring(&s.data)).into_owned())
}

#[derive(Debug, Clone)]
struct ScriptAsset {
    form_id: u32,
    schr: Vec<u8>,
    code: Vec<u8>,
    locals: Vec<LocalDef>,
    local_records: Vec<QpackLocal>,
    references: Vec<ScriptReference>,
}

#[derive(Debug, Clone)]
struct StageResultScript {
    stage: u16,
    conditioned: bool,
    script: ScriptAsset,
}

#[derive(Debug, Default, Clone)]
struct QuestLayout {
    quest_script_id: Option<u32>,
    start_game_enabled: bool,
    /// c-294: QUST DATA +4 float (QUEST_DATA fQuestDelayTime). Script::Run (005ac1e0) uses it when > 0,
    /// else the default quest delay setting (the qpack writer maps 0 to 5 s).
    processing_delay: f32,
    stages: Vec<u16>,
    objectives: Vec<u32>,
    result_scripts: Vec<StageResultScript>,
}

#[derive(Debug)]
struct PreparedQuest {
    quest_id: u32,
    editor_id: String,
    layout: Option<QuestLayout>,
    quest_script: Option<ScriptAsset>,
    load_error: Option<String>,
}

#[derive(Debug)]
struct PreparedInfo {
    info_id: u32,
    dial_id: u32,
    quest_id: u32,
    begin_script: Option<ScriptAsset>,
    end_script: Option<ScriptAsset>,
}

/// Parse a normal SCPT record (or a non-empty embedded script group).
fn parse_script_subrecords(form_id: u32, subs: &[Subrecord]) -> Result<ScriptAsset, String> {
    let mut code = None;
    let mut definitions = Vec::new();
    let schr = subs.iter().find(|s| fourcc_eq(s.kind, *b"SCHR")).map(|s| s.data.clone()).unwrap_or_default();
    let mut local_records = Vec::new();
    let mut references = Vec::new();
    let mut pending_slsd: Option<Vec<u8>> = None;

    for sub in subs {
        if fourcc_eq(sub.kind, *b"SCDA") {
            code = Some(sub.data.clone());
        } else if fourcc_eq(sub.kind, *b"SLSD") {
            if pending_slsd.is_some() {
                return Err(format!("script {form_id:08X}: SLSD not followed by SCVR"));
            }
            pending_slsd = Some(sub.data.clone());
        } else if fourcc_eq(sub.kind, *b"SCVR") {
            let slsd = pending_slsd.take()
                .ok_or_else(|| format!("script {form_id:08X}: SCVR without preceding SLSD"))?;
            let def = LocalDef::from_slsd_scvr(&slsd, &sub.data)
                .map_err(|e| format!("script {form_id:08X}: invalid local definition: {e:?}"))?;
            definitions.push(def);
            local_records.push(QpackLocal::new(slsd, sub.data.clone()));
        } else if fourcc_eq(sub.kind, *b"SCRO") {
            let id = u32_at(&sub.data, 0)
                .ok_or_else(|| format!("script {form_id:08X}: truncated SCRO"))?;
            references.push(ScriptReference::from_scro(id));
        } else if fourcc_eq(sub.kind, *b"SCRV") {
            let id = u32_at(&sub.data, 0)
                .or_else(|| u16_at(&sub.data, 0).map(u32::from))
                .ok_or_else(|| format!("script {form_id:08X}: truncated SCRV"))?;
            references.push(ScriptReference::from_scrv(id));
        }
    }

    if pending_slsd.is_some() {
        return Err(format!("script {form_id:08X}: final SLSD has no SCVR"));
    }
    let code = code.ok_or_else(|| format!("script {form_id:08X}: missing SCDA"))?;
    Ok(ScriptAsset { form_id, schr, code, locals: definitions, local_records, references })
}

/// An embedded script can have its SCHR header but no SCDA when its compiled
/// size is zero. Such a group represents an empty result script and is skipped.
fn parse_embedded_script_subrecords(
    form_id: u32,
    subs: &[Subrecord],
) -> Result<Option<ScriptAsset>, String> {
    let sch = subs.iter().find(|s| fourcc_eq(s.kind, *b"SCHR"));
    let has_scda = subs.iter().any(|s| fourcc_eq(s.kind, *b"SCDA"));
    if !has_scda {
        let Some(header) = sch else {
            return Err(format!("embedded script in record {form_id:08X}: missing SCHR"));
        };
        let compiled_size = u32_at(&header.data, 8).ok_or_else(|| {
            format!("embedded script in record {form_id:08X}: SCHR shorter than compiled-size field")
        })?;
        if compiled_size == 0 { return Ok(None); }
        return Err(format!(
            "embedded script in record {form_id:08X}: SCHR declares {compiled_size} compiled bytes but has no SCDA"
        ));
    }
    parse_script_subrecords(form_id, subs).map(Some)
}

/// INFO stores its Begin and End result scripts in one subrecord stream; NEXT
/// is the separator. SCTX is intentionally not copied: it is editor source text,
/// while the shared script blob carries SCHR, SCDA, references and locals.
fn parse_info_result_scripts(
    info_id: u32,
    subs: &[Subrecord],
) -> Result<(Option<ScriptAsset>, Option<ScriptAsset>), String> {
    let next_positions: Vec<usize> = subs.iter().enumerate()
        .filter_map(|(index, sub)| fourcc_eq(sub.kind, *b"NEXT").then_some(index))
        .collect();
    if next_positions.len() > 1 {
        return Err(format!("INFO {info_id:08X}: more than one NEXT result-script separator"));
    }
    let (begin_subs, end_subs) = if let Some(&next) = next_positions.first() {
        (&subs[..next], &subs[next + 1..])
    } else {
        (subs, &[][..])
    };
    let parse_group = |group: &[Subrecord]| -> Result<Option<ScriptAsset>, String> {
        if !group.iter().any(|sub| fourcc_eq(sub.kind, *b"SCHR") || fourcc_eq(sub.kind, *b"SCDA")) {
            return Ok(None);
        }
        parse_embedded_script_subrecords(info_id, group)
    };
    Ok((parse_group(begin_subs)?, parse_group(end_subs)?))
}

fn load_info_result_scripts(plugin: &Plugin) -> Result<Vec<PreparedInfo>, String> {
    let mut infos = Vec::new();
    let mut current_dial_id = None;
    for entry in plugin.records() {
        if fourcc_eq(entry.header.kind, *b"DIAL") {
            current_dial_id = Some(entry.header.form_id.0);
            continue;
        }
        if fourcc_eq(entry.header.kind, *b"INFO") {
            let info_id = entry.header.form_id.0;
            let record = plugin.record(entry)
                .map_err(|e| format!("reading INFO {info_id:08X}: {e}"))?;
            let (begin_script, end_script) = parse_info_result_scripts(info_id, &record.subrecords)
                .map_err(|e| format!("parsing INFO {info_id:08X}: {e}"))?;
            if begin_script.is_none() && end_script.is_none() { continue; }
            let dial_id = entry.topic.map(|id| id.0).or_else(|| {
                if entry.top_group == tag(*b"DIAL") { current_dial_id } else { None }
            }).unwrap_or(0);
            let quest_id = find_subrecord(&record, *b"QSTI")
                .and_then(|sub| u32_at(&sub.data, 0)).unwrap_or(0);
            if dial_id == 0 || quest_id == 0 {
                return Err(format!("INFO {info_id:08X} has result bytecode but missing owning DIAL or QSTI"));
            }
            infos.push(PreparedInfo { info_id, dial_id, quest_id, begin_script, end_script });
        } else if entry.top_group != tag(*b"DIAL") {
            current_dial_id = None;
        }
    }
    infos.sort_unstable_by_key(|info| info.info_id);
    if infos.windows(2).any(|w| w[0].info_id == w[1].info_id) {
        return Err("duplicate INFO FormID while building result-script table".to_owned());
    }
    Ok(infos)
}

fn info_script_blob_len(script: &ScriptAsset) -> usize {
    20 + script.schr.len() + script.code.len()
        + script.references.len() * 8
        + script.local_records.iter().map(|local| 8 + local.slsd.len() + local.scvr.len()).sum::<usize>()
}

fn is_embedded_script_boundary(kind: FourCC) -> bool {
    [*b"INDX", *b"QSDT", *b"QOBJ", *b"QSTA", *b"ALST", *b"ALLS", *b"ANAM", *b"NEXT", *b"NAM0"]
        .iter().any(|k| fourcc_eq(kind, *k))
}

fn parse_quest_layout(record: &Record) -> Result<QuestLayout, String> {
    parse_quest_subrecords(record.header.form_id.0, &record.subrecords)
}

fn parse_quest_subrecords(quest_id: u32, subs: &[Subrecord]) -> Result<QuestLayout, String> {
    let mut out = QuestLayout::default();
    let mut current_stage = None;
    let mut current_log_conditioned = false;
    let mut stage_conditioned = false;
    let mut saw_qsdt = false;
    let mut i = 0usize;

    while i < subs.len() {
        let sub = &subs[i];
        if fourcc_eq(sub.kind, *b"SCRI") {
            let script_id = u32_at(&sub.data, 0)
                .ok_or_else(|| "QUST SCRI is shorter than FormID".to_owned())?;
            out.quest_script_id = if script_id == 0 { None } else { Some(script_id) };
        } else if fourcc_eq(sub.kind, *b"DATA") {
            let flags = *sub.data.first().ok_or_else(|| "QUST DATA is empty".to_owned())?;
            out.start_game_enabled = flags & 0x01 != 0;
            out.processing_delay = sub.data.get(4..8).map_or(0.0, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        } else if fourcc_eq(sub.kind, *b"INDX") {
            let stage = i16_at(&sub.data, 0)
                .ok_or_else(|| "QUST INDX is shorter than int16".to_owned())?;
            if stage < 0 { return Err(format!("QUST INDX has negative stage index {stage}")); }
            current_stage = Some(stage as u16);
            out.stages.push(stage as u16);
            current_log_conditioned = false;
            stage_conditioned = false;
            saw_qsdt = false;
        } else if fourcc_eq(sub.kind, *b"QSDT") {
            current_log_conditioned = stage_conditioned;
            saw_qsdt = true;
        } else if fourcc_eq(sub.kind, *b"CTDA") {
            if current_stage.is_some() {
                if saw_qsdt { current_log_conditioned = true; }
                else { stage_conditioned = true; }
            }
        } else if fourcc_eq(sub.kind, *b"QOBJ") {
            let objective = u32_at(&sub.data, 0)
                .ok_or_else(|| "QUST QOBJ is shorter than int32".to_owned())?;
            out.objectives.push(objective);
            current_stage = None;
            current_log_conditioned = false;
            stage_conditioned = false;
            saw_qsdt = false;
        } else if fourcc_eq(sub.kind, *b"SCHR") {
            if let Some(stage) = current_stage {
                let mut end = i + 1;
                while end < subs.len()
                    && !fourcc_eq(subs[end].kind, *b"SCHR")
                    && !is_embedded_script_boundary(subs[end].kind)
                { end += 1; }
                if let Some(script) = parse_embedded_script_subrecords(quest_id, &subs[i..end])? {
                    out.result_scripts.push(StageResultScript { stage, conditioned: current_log_conditioned, script });
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }

    out.stages.sort_unstable();
    out.stages.dedup();
    out.objectives.sort_unstable();
    out.objectives.dedup();
    out.result_scripts.sort_by_key(|s| s.stage);
    Ok(out)
}

fn parse_form_id(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    let digits = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")).unwrap_or(trimmed);
    if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// Collect all requested QUSTs, preserving plugin order. In `all` mode, a bad
/// QUST is retained as a per-quest load error rather than aborting the batch.
fn load_quest_records(
    plugin: &Plugin,
    selector: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<PreparedQuest>, String> {
    let wanted_id = selector.and_then(parse_form_id);
    let mut found = false;
    let mut quests = Vec::new();
    let mut examined = 0usize;

    for entry in plugin.records_of_type(tag(*b"QUST")) {
        if let Some(maximum) = limit {
            if examined >= maximum { break; }
        }
        examined += 1;
        let hinted_id = entry.header.form_id.0;
        match plugin.record(&entry) {
            Ok(record) => {
                let id = record.header.form_id.0;
                let edid = editor_id(&record).unwrap_or_default();
                if let Some(wanted) = selector {
                    let matches = wanted_id.map(|v| v == id)
                        .unwrap_or_else(|| edid.eq_ignore_ascii_case(wanted));
                    if !matches { continue; }
                    found = true;
                }
                let (layout, load_error) = match parse_quest_layout(&record) {
                    Ok(layout) => (Some(layout), None),
                    Err(error) => (None, Some(error)),
                };
                quests.push(PreparedQuest { quest_id: id, editor_id: edid, layout, quest_script: None, load_error });
                if selector.is_some() { break; }
            }
            Err(error) => {
                if selector.is_some() {
                    if wanted_id == Some(hinted_id) {
                        found = true;
                        quests.push(PreparedQuest {
                            quest_id: hinted_id,
                            editor_id: "<record-read-error>".to_owned(),
                            layout: None,
                            quest_script: None,
                            load_error: Some(format!("reading QUST {hinted_id:08X}: {error}")),
                        });
                        break;
                    }
                } else {
                    quests.push(PreparedQuest {
                        quest_id: hinted_id,
                        editor_id: "<record-read-error>".to_owned(),
                        layout: None,
                        quest_script: None,
                        load_error: Some(format!("reading QUST {hinted_id:08X}: {error}")),
                    });
                }
            }
        }
    }

    if selector.is_some() && !found {
        return Err(format!("quest '{}' was not found in FalloutNV.esm", selector.unwrap_or("")));
    }

    // Resolve each distinct QUST.SCRI only once through the plugin's FormID
    // index. This avoids rescanning every SCPT record for every quest.
    let mut needed_scripts = BTreeSet::new();
    for quest in &quests {
        if let Some(layout) = quest.layout.as_ref() {
            if let Some(id) = layout.quest_script_id { needed_scripts.insert(id); }
        }
    }
    let mut script_cache = BTreeMap::<u32, Result<ScriptAsset, String>>::new();
    for id in needed_scripts {
        let loaded = match plugin.get(FormId(id)) {
            Some(entry) if entry.header.kind == tag(*b"SCPT") => {
                match plugin.record(&entry) {
                    Ok(record) => parse_script_subrecords(id, &record.subrecords),
                    Err(error) => Err(format!("reading SCPT {id:08X}: {error}")),
                }
            }
            Some(entry) => Err(format!("QUST SCRI {id:08X} resolves to {}, not SCPT", entry.header.kind)),
            None => Err(format!("QUST SCRI references missing SCPT {id:08X}")),
        };
        script_cache.insert(id, loaded);
    }

    for quest in &mut quests {
        if quest.load_error.is_some() { continue; }
        let Some(script_id) = quest.layout.as_ref().and_then(|layout| layout.quest_script_id) else { continue; };
        match script_cache.get(&script_id) {
            Some(Ok(script)) => quest.quest_script = Some(script.clone()),
            Some(Err(error)) => quest.load_error = Some(error.clone()),
            None => quest.load_error = Some(format!("QUST {0:08X}: missing cached SCPT {1:08X}", quest.quest_id, script_id)),
        }
    }
    Ok(quests)
}

fn read_globals(plugin: &Plugin) -> Result<Vec<(u32, f64)>, String> {
    let mut values = Vec::new();
    for entry in plugin.records_of_type(tag(*b"GLOB")) {
        let record = plugin.record(&entry).map_err(|e| format!("reading GLOB record: {e}"))?;
        let Some(data) = find_subrecord(&record, *b"FLTV").or_else(|| find_subrecord(&record, *b"DATA")) else {
            continue;
        };
        let form_id = record.header.form_id.0;
        let value = f32_at(&data.data, 0)
            .ok_or_else(|| format!("GLOB {form_id:08X}: DATA/FLTV shorter than float32"))?;
        values.push((form_id, f64::from(value)));
    }
    values.sort_by_key(|v| v.0);
    Ok(values)
}

/// GLOB EDIDs accompany the existing FormID/value rows in QPK v4. Keep the
/// selection predicate identical to `read_globals` so both tables cover the
/// same records.
fn read_global_editor_ids(plugin: &Plugin) -> Result<Vec<(u32, String)>, String> {
    let mut values = Vec::new();
    for entry in plugin.records_of_type(tag(*b"GLOB")) {
        let record = plugin.record(&entry).map_err(|e| format!("reading GLOB record: {e}"))?;
        if find_subrecord(&record, *b"FLTV").or_else(|| find_subrecord(&record, *b"DATA")).is_none() {
            continue;
        }
        let form_id = record.header.form_id.0;
        let editor_id = record.editor_id()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| format!("GLOB {form_id:08X}: missing or empty EDID"))?;
        values.push((form_id, editor_id));
    }
    values.sort_by_key(|entry| entry.0);
    if values.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err("FalloutNV.esm contains duplicate GLOB FormIDs".to_owned());
    }
    Ok(values)
}

/// Merge the optional Fallout 3 executable layer, GECK defaults overlay, and
/// FalloutNV.esm in the explicitly requested order: exe < TSV < ESM.
fn build_qpk_gmst_blob(data_dir: &Path, plugin: &Plugin) -> Result<(Vec<u8>, crate::gmst::GmstCounts), String> {
    let exe_layer = match data_dir.parent().map(|root| root.join("Fallout3.exe")) {
        Some(path) if path.is_file() => {
            let bytes = fs::read(&path).map_err(|e| format!("reading optional {}: {e}", path.display()))?;
            crate::gmst::read_exe_defaults(&bytes)
                .map_err(|e| format!("decoding optional {} GameSettings: {e}", path.display()))?
        }
        _ => crate::gmst::GmstTable::default(),
    };
    let defaults_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/fnv_gmst_defaults.tsv");
    let defaults_text = fs::read_to_string(&defaults_path)
        .map_err(|e| format!("reading required GECK GMST defaults {}: {e}", defaults_path.display()))?;
    let tsv_layer = crate::gmst::read_defaults_tsv(&defaults_text)
        .map_err(|e| format!("parsing {}: {e}", defaults_path.display()))?;
    let esm_layer = crate::gmst::read_gmst(plugin)?;
    let merged = crate::gmst::merge(&[exe_layer, tsv_layer, esm_layer]);
    let counts = merged.counts();
    Ok((crate::gmst::encode_gms1(&merged), counts))
}

#[derive(Debug, Default, Clone, Copy)]
struct FactionLoadStats {
    fact_records: usize,
    npc_records: usize,
    xnam_seen: usize,
    snam_seen: usize,
    xnam_rejected: usize,
    snam_rejected: usize,
    malformed_xnam: usize,
    malformed_snam: usize,
    record_errors: usize,
}

/// Read every FACT/XNAM and NPC_/SNAM once. The cloned table is then shared as
/// immutable baked base state and copied into each quest's fresh GameState.
fn load_factions(plugin: &Plugin) -> (FactionTable, FactionLoadStats) {
    let mut table = FactionTable::new();
    let mut stats = FactionLoadStats::default();

    for entry in plugin.records_of_type(tag(*b"FACT")) {
        stats.fact_records += 1;
        let record = match plugin.record(&entry) {
            Ok(record) => record,
            Err(_) => { stats.record_errors += 1; continue; }
        };
        let faction_id = record.header.form_id.0;
        for sub in record.subrecords.iter().filter(|s| fourcc_eq(s.kind, *b"XNAM")) {
            stats.xnam_seen += 1;
            if !table.add_fact_xnam(faction_id, &sub.data) {
                let structurally_valid = sub.data.len() == 12
                    && faction_id != 0
                    && u32_at(&sub.data, 0).unwrap_or(0) != 0;
                if structurally_valid { stats.xnam_rejected += 1; }
                else { stats.malformed_xnam += 1; }
            }
        }
    }

    for entry in plugin.records_of_type(tag(*b"NPC_")) {
        stats.npc_records += 1;
        let record = match plugin.record(&entry) {
            Ok(record) => record,
            Err(_) => { stats.record_errors += 1; continue; }
        };
        let npc_base = record.header.form_id.0;
        for sub in record.subrecords.iter().filter(|s| fourcc_eq(s.kind, *b"SNAM")) {
            stats.snam_seen += 1;
            if !table.add_npc_snam(npc_base, &sub.data) {
                let structurally_valid = sub.data.len() == 8
                    && npc_base != 0
                    && u32_at(&sub.data, 0).unwrap_or(0) != 0;
                if structurally_valid { stats.snam_rejected += 1; }
                else { stats.malformed_snam += 1; }
            }
        }
    }
    (table, stats)
}

fn print_faction_summary(out: &mut String, table: &FactionTable, stats: FactionLoadStats) {
    let _ = writeln!(out,
        "factions={} relations={} npc_memberships={} capacity_rejections={} (xnam={} snam={}) malformed_subrecords={} (xnam={} snam={}) fact_records={} npc_records={} xnam_seen={} snam_seen={} record_errors={}",
        stats.fact_records, table.relation_count(), table.rank_entry_count(),
        stats.xnam_rejected + stats.snam_rejected, stats.xnam_rejected, stats.snam_rejected,
        stats.malformed_xnam + stats.malformed_snam, stats.malformed_xnam, stats.malformed_snam,
        stats.fact_records, stats.npc_records, stats.xnam_seen, stats.snam_seen, stats.record_errors);
    if stats.xnam_rejected != 0 || stats.snam_rejected != 0 {
        // For valid, unique ESM entries this is the minimum capacity required
        // to retain every attempted pair/membership. Duplicate or malformed
        // subrecords can make this a conservative upper bound.
        let _ = writeln!(out,
            "faction_capacity_hint: set MAX_RELATIONS >= {}, MAX_ACTOR_FACTION_RANKS >= {} in factions.rs (minimum observed attempts)",
            table.relation_count().saturating_add(stats.xnam_rejected),
            table.rank_entry_count().saturating_add(stats.snam_rejected));
    }
}

fn read_ct1_name_map(bytes: &[u8]) -> Result<BTreeMap<u16, String>, String> {
    if bytes.len() < CT1_HEADER_SIZE || bytes.get(0..4) != Some(&b"CT1\0"[..]) {
        return Err("cmdtable.ct1 has an invalid CT1 header".to_owned());
    }
    let command_count = u16_at(bytes, 6).ok_or("truncated CT1 command count")? as usize;
    let param_count = u32_at(bytes, 8).ok_or("truncated CT1 parameter count")? as usize;
    let string_bytes = u32_at(bytes, 12).ok_or("truncated CT1 string-table size")? as usize;
    let commands_end = CT1_HEADER_SIZE.checked_add(command_count.checked_mul(CT1_COMMAND_SIZE)
        .ok_or("CT1 command size overflow")?).ok_or("CT1 command end overflow")?;
    let params_end = commands_end.checked_add(param_count.checked_mul(CT1_PARAM_SIZE)
        .ok_or("CT1 parameter size overflow")?).ok_or("CT1 parameter end overflow")?;
    let strings_end = params_end.checked_add(string_bytes).ok_or("CT1 string-table end overflow")?;
    if strings_end != bytes.len() { return Err("cmdtable.ct1 length does not match its header".to_owned()); }
    let strings = &bytes[params_end..strings_end];
    let mut names = BTreeMap::new();
    for index in 0..command_count {
        let at = CT1_HEADER_SIZE + index * CT1_COMMAND_SIZE;
        let opcode = u32_at(bytes, at).ok_or("truncated CT1 command opcode")? as u16;
        let long_name_offset = u32_at(bytes, at + 4).ok_or("truncated CT1 long-name offset")? as usize;
        let short_name_offset = u32_at(bytes, at + 8).ok_or("truncated CT1 short-name offset")? as usize;
        let name = read_ct1_string(strings, long_name_offset)
            .or_else(|| read_ct1_string(strings, short_name_offset))
            .unwrap_or_else(|| "<unnamed>".to_owned());
        names.insert(opcode, name);
    }
    Ok(names)
}

fn read_ct1_string(strings: &[u8], offset: usize) -> Option<String> {
    let value = strings.get(offset..)?;
    let end = value.iter().position(|b| *b == 0)?;
    Some(String::from_utf8_lossy(&value[..end]).into_owned())
}

fn collect_script_references(
    quest_id: u32,
    quest_script: Option<&ScriptAsset>,
    stage_scripts: &[StageResultScript],
) -> Vec<u32> {
    let mut ids = BTreeSet::new();
    ids.insert(quest_id);
    ids.insert(PLAYER_REF_ID);
    if let Some(script) = quest_script {
        for reference in &script.references {
            if let Some(id) = reference.form_id { if id != 0 { ids.insert(id); } }
        }
    }
    for result in stage_scripts {
        for reference in &result.script.references {
            if let Some(id) = reference.form_id { if id != 0 { ids.insert(id); } }
        }
    }
    ids.into_iter().collect()
}

fn fnv_form_type_from_kind(kind: &str) -> u8 {
    match kind {
        "GMST" => 0x03, "TXST" => 0x04, "MICN" => 0x05, "GLOB" => 0x06,
        "CLAS" => 0x07, "FACT" => 0x08, "HDPT" => 0x09, "HAIR" => 0x0A,
        "EYES" => 0x0B, "RACE" => 0x0C, "SOUN" => 0x0D, "ASPC" => 0x0E,
        "SKIL" => 0x0F, "MGEF" => 0x10, "SCPT" => 0x11, "LTEX" => 0x12,
        "ENCH" => 0x13, "SPEL" => 0x14, "ACTI" => 0x15, "TACT" => 0x16,
        "TERM" => 0x17, "ARMO" => 0x18, "BOOK" => 0x19, "CLOT" => 0x1A,
        "CONT" => 0x1B, "DOOR" => 0x1C, "INGR" => 0x1D, "LIGH" => 0x1E,
        "MISC" => 0x1F, "STAT" => 0x20, "SCOL" => 0x21, "MSTT" => 0x22,
        "PWAT" => 0x23, "GRAS" => 0x24, "TREE" => 0x25, "FLOR" => 0x26,
        "FURN" => 0x27, "WEAP" => 0x28, "AMMO" => 0x29, "NPC_" => 0x2A,
        "CREA" => 0x2B, "LVLC" => 0x2C, "LVLN" => 0x2D, "KEYM" => 0x2E,
        "ALCH" => 0x2F, "IDLM" => 0x30, "NOTE" => 0x31, "COBJ" => 0x32,
        "PROJ" => 0x33, "LVLI" => 0x34, "WTHR" => 0x35, "CLMT" => 0x36,
        "REGN" => 0x37, "NAVI" => 0x38, "CELL" => 0x39, "REFR" => 0x3A,
        "ACHR" => 0x3B, "ACRE" => 0x3C, "PMIS" => 0x3D, "PGRE" => 0x3E,
        "PBEA" => 0x3F, "PFLA" => 0x40, "WRLD" => 0x41, "LAND" => 0x42,
        "NAVM" => 0x43, "TLOD" => 0x44, "DIAL" => 0x45, "INFO" => 0x46,
        "QUST" => 0x47, "IDLE" => 0x48, "PACK" => 0x49, "CSTY" => 0x4A,
        "LSCR" => 0x4B, "LVSP" => 0x4C, "ANIO" => 0x4D, "WATR" => 0x4E,
        "EFSH" => 0x4F, "TOFT" => 0x50, "EXPL" => 0x51, "DEBR" => 0x52,
        "IMGS" => 0x53, "IMAD" => 0x54, "FLST" => 0x55, "PERK" => 0x56,
        "BPTD" => 0x57, "ADDN" => 0x58, "AVIF" => 0x59, "RADS" => 0x5A,
        "CAMS" => 0x5B, "CPTH" => 0x5C, "VTYP" => 0x5D, "IPCT" => 0x5E,
        "IPDS" => 0x5F, "ARMA" => 0x60, "ECZN" => 0x61, "MESG" => 0x62,
        "RGDL" => 0x63, "DOBJ" => 0x64, "LGTM" => 0x65, "MUSC" => 0x66,
        "IMOD" => 0x67, "REPU" => 0x68, "PCBE" => 0x69, "RCPE" => 0x6A,
        "RCCT" => 0x6B, "CHIP" => 0x6C, "CSNO" => 0x6D, "LSCT" => 0x6E,
        "MSET" => 0x6F, "ALOC" => 0x70, "CHAL" => 0x71, "AMEF" => 0x72,
        "CCRD" => 0x73, "CMNY" => 0x74, "CDCK" => 0x75, "DEHY" => 0x76,
        "HUNG" => 0x77, "SLPD" => 0x78, _ => UNKNOWN_FORM_TYPE,
    }
}

/// Build metadata for the union of referenced forms once. Each per-quest
/// GameState only copies the small subset used by that quest's scripts.
fn build_runtime_metadata_cache(
    plugin: &Plugin,
    ids: &BTreeSet<u32>,
    quest_ids: &BTreeSet<u32>,
    global_ids: &BTreeSet<u32>,
) -> BTreeMap<u32, FormMetadata> {
    let mut cache = BTreeMap::new();
    for id in ids {
        let signature = plugin.get(FormId(*id)).map(|entry| entry.header.kind.to_string()).unwrap_or_default();
        let mut form_type = fnv_form_type_from_kind(&signature);
        if form_type == UNKNOWN_FORM_TYPE {
            if quest_ids.contains(id) { form_type = QUEST_FORM_TYPE; }
            else if *id == PLAYER_REF_ID { form_type = 0x3B; }
            else if global_ids.contains(id) { form_type = 0x06; }
        }
        let mut metadata = FormMetadata::new(*id, form_type);
        metadata.has_script = matches!(signature.as_str(),
            "QUST" | "REFR" | "ACHR" | "ACRE" | "PMIS" | "PGRE" | "PBEA" | "PFLA" | "PCBE");
        metadata.has_inventory = matches!(signature.as_str(), "CONT" | "NPC_" | "CREA" | "ACHR" | "ACRE");
        // Script parameter type 0x1F is EffectSetting (MGEF); the runtime
        // casts it through RTTI_TARGET_FORM_31.
        metadata.rtti_target_31 = signature == "MGEF";
        if *id == PLAYER_REF_ID { metadata.has_script = true; metadata.has_inventory = true; }
        // TESContainer::ContainerCanHoldType (nv-rs tescontainer.rs, vcall 0xE8).
        metadata.container_can_hold = matches!(form_type,
            0x18 | 0x19 | 0x1a | 0x1d | 0x1e | 0x1f | 0x28 | 0x29 | 0x2e | 0x2f
                | 0x31 | 0x32 | 0x34 | 0x67 | 0x6c | 0x73 | 0x74);
        cache.insert(*id, metadata);
    }
    cache
}

fn register_runtime_metadata(
    game: &mut GameState<'_, '_>,
    cache: &BTreeMap<u32, FormMetadata>,
    form_ids: &[u32],
) -> Result<usize, String> {
    let mut count = 0;
    for id in form_ids {
        let metadata = cache.get(id).copied().unwrap_or_else(|| FormMetadata::new(*id, UNKNOWN_FORM_TYPE));
        if !game.register_form(metadata) {
            return Err(format!("GameState form metadata capacity exhausted at {id:08X}"));
        }
        count += 1;
        if *id == PLAYER_REF_ID
            && !game.register_reference(*id, *id, 0, Vec3::new(0.0, 0.0, 0.0))
        {
            return Err("GameState reference capacity exhausted while seeding PlayerRef".to_owned());
        }
    }
    Ok(count)
}

fn build_set_stage_program(quest_id: u32, stage: u16) -> (Vec<u8>, [ScriptReference; 1]) {
    let mut payload = Vec::with_capacity(10);
    payload.extend_from_slice(&2u16.to_le_bytes());
    payload.push(b'r');
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.push(b'n');
    payload.extend_from_slice(&i32::from(stage).to_le_bytes());
    let mut code = Vec::with_capacity(payload.len() + 4);
    code.extend_from_slice(&OP_SET_STAGE.to_le_bytes());
    code.extend_from_slice(&(payload.len() as i16).to_le_bytes());
    code.extend_from_slice(&payload);
    (code, [ScriptReference::from_scro(quest_id)])
}

#[derive(Default, Clone)]
struct StepStats {
    messages: BTreeMap<(&'static str, u32, u32, u32, u32, u32), u32>,
    item_added: BTreeMap<(u32, u32), i32>,
    item_removed: BTreeMap<(u32, u32), i32>,
    first_unimplemented: BTreeSet<u16>,
}

#[derive(Debug, Clone, Copy)]
struct StepFailure {
    opcode: u16,
    error: VmError,
}

struct CountingHost<'a> {
    inner: &'a mut dyn ScriptHost,
    commands: &'a RefCell<BTreeMap<u16, u32>>,
    fixed_delta_opcode: Option<u16>,
    step_unimplemented: &'a RefCell<BTreeSet<(bool, u16)>>,
    failure: &'a RefCell<Option<StepFailure>>,
}
impl CountingHost<'_> {
    fn count(&self, opcode: u16) {
        let mut counts = self.commands.borrow_mut();
        *counts.entry(opcode).or_insert(0) += 1;
    }
    fn record_failure(&self, opcode: u16, error: VmError) {
        let mut failure = self.failure.borrow_mut();
        if failure.is_none() {
            *failure = Some(StepFailure { opcode, error });
        }
    }
}
impl ScriptHost for CountingHost<'_> {
    fn menu_mode_matches(&mut self, menu_type: u32) -> bool { self.inner.menu_mode_matches(menu_type) }
    fn event_matches(&mut self, event_id: u16, target: Option<ScriptReference>) -> bool {
        self.inner.event_matches(event_id, target)
    }
    fn set_global(&mut self, id: u32, value: f64) -> Result<(), VmError> {
        let result = self.inner.set_global(id, value);
        if let Err(error) = &result { self.record_failure(OP_SET, *error); }
        result
    }
    fn set_reference_variable(&mut self, target: ScriptReference, id: u32, value: f64) -> Result<(), VmError> {
        let result = self.inner.set_reference_variable(target, id, value);
        if let Err(error) = &result { self.record_failure(OP_SET, *error); }
        result
    }
    fn execute_command(&mut self, call: &mut CommandCall<'_>) -> Result<(), VmError> {
        let opcode = call.opcode;
        self.count(opcode);
        let result = self.inner.execute_command(call);
        if let Err(error) = &result { self.record_failure(opcode, *error); }
        // SetStage can propagate UnknownCommand from an embedded result script.
        // Its nested CountingHost records the actual missing opcode; do not
        // incorrectly rank the implemented SetStage wrapper itself.
        if opcode != OP_SET_STAGE && matches!(&result, Err(VmError::UnknownCommand)) {
            self.step_unimplemented.borrow_mut().insert((false, opcode));
        }
        result
    }
    fn log_unknown_command_once(&mut self, opcode: u16) { self.inner.log_unknown_command_once(opcode); }
    fn get_global_value(&mut self, id: u32) -> Result<f64, VmError> { self.inner.get_global_value(id) }
    fn get_reference_variable(&mut self, target: ScriptReference, id: u16) -> Result<f64, VmError> {
        self.inner.get_reference_variable(target, id)
    }
    fn execute_expression_command(&mut self, call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> {
        let opcode = call.opcode;
        self.count(opcode);
        if self.fixed_delta_opcode == Some(opcode) && call.payload.is_empty() {
            return Ok(f64::from(FIXED_DT_SECONDS));
        }
        let result = self.inner.execute_expression_command(call);
        if let Err(error) = &result { self.record_failure(opcode, *error); }
        if matches!(&result, Err(VmError::UnknownCommand)) {
            self.step_unimplemented.borrow_mut().insert((true, opcode));
        }
        result
    }
}

struct QuestStageRunner<'a, 'ct1> {
    table: &'a CommandTable<'ct1>,
    scripts: Vec<StageResultScript>,
    command_counts: &'a RefCell<BTreeMap<u16, u32>>,
    step_unimplemented: &'a RefCell<BTreeSet<(bool, u16)>>,
    failure: &'a RefCell<Option<StepFailure>>,
    fixed_delta_opcode: Option<u16>,
    conditioned_skips: RefCell<Vec<u16>>,
}

impl StageScriptRunner for QuestStageRunner<'_, '_> {
    fn run_stage_result(&self, quest_form_id: u32, stage: u16, host: &mut dyn ScriptHost) -> Result<(), VmError> {
        for entry in self.scripts.iter().filter(|s| s.stage == stage) {
            if entry.conditioned {
                self.conditioned_skips.borrow_mut().push(stage);
                continue;
            }
            let mut registry = CommandRegistry::new();
            register_script_commands(self.table, &mut registry).map_err(|_| VmError::HostRejected)?;
            let mut locals = ScriptLocals::from_definitions(&entry.script.locals).map_err(|_| VmError::HostRejected)?;
            let program = ScriptProgram {
                form_id: if entry.script.form_id == 0 { quest_form_id } else { entry.script.form_id },
                code: &entry.script.code,
                references: &entry.script.references,
            };
            let mut counted = CountingHost {
                inner: host,
                commands: self.command_counts,
                fixed_delta_opcode: self.fixed_delta_opcode,
                step_unimplemented: self.step_unimplemented,
                failure: self.failure,
            };
            let mut vm = ScriptVm::new();
            vm.run(&program, &mut locals, &mut counted, &mut registry)?;
        }
        Ok(())
    }
}

fn snapshot_items(game: &GameState<'_, '_>) -> BTreeMap<(u32, u32), i32> {
    let mut items = BTreeMap::new();
    for reference in &game.references[..game.reference_count] {
        for slot in &reference.inventory.slots[..reference.inventory.slot_count] {
            items.insert((reference.form_id, slot.item_id), slot.count);
        }
    }
    items
}

fn collect_step_outputs(
    game: &mut GameState<'_, '_>,
    before: &BTreeMap<(u32, u32), i32>,
    after: &BTreeMap<(u32, u32), i32>,
    stats: &mut StepStats,
    seen: &mut BTreeSet<u16>,
) {
    while let Some(message) = game.pop_message() {
        let label = match message.kind {
            MessageKind::ShowMessage => "show-message",
            MessageKind::ObjectiveDisplayed => "objective-displayed",
            MessageKind::ObjectiveCompleted => "objective-completed",
            MessageKind::ItemAdded => "item-added",
            MessageKind::ItemRemoved => "item-removed",
            MessageKind::StartConversation => "start-conversation",
            MessageKind::ForceGreet => "force-greet",
        };
        let key = (label, message.form_id, message.quest_id, message.objective_id, message.source_ref, message.target_ref);
        *stats.messages.entry(key).or_insert(0) += 1;
    }
    while game.pop_say_request().is_some() {}
    while game.pop_animation_request().is_some() {}
    while game.pop_menu_request().is_some() {}
    while let Some(log) = game.pop_log() {
        if log.kind == HostLogKind::UnknownCommand && log.opcode >= 0x1000 && seen.insert(log.opcode) {
            stats.first_unimplemented.insert(log.opcode);
        }
    }
    let keys: BTreeSet<(u32, u32)> = before.keys().chain(after.keys()).copied().collect();
    for key in keys {
        let delta = after.get(&key).copied().unwrap_or(0) - before.get(&key).copied().unwrap_or(0);
        if delta > 0 { *stats.item_added.entry(key).or_insert(0) += delta; }
        else if delta < 0 { *stats.item_removed.entry(key).or_insert(0) += -delta; }
    }
}

fn objective_ids(game: &GameState<'_, '_>, quest_id: u32) -> (Vec<u32>, Vec<u32>) {
    let Some(quest) = game.quest(quest_id) else { return (Vec::new(), Vec::new()); };
    let mut displayed = Vec::new();
    let mut completed = Vec::new();
    for objective in &quest.objectives[..quest.objective_count] {
        if objective.displayed { displayed.push(objective.objective_id); }
        if objective.completed { completed.push(objective.objective_id); }
    }
    displayed.sort_unstable();
    completed.sort_unstable();
    (displayed, completed)
}

/// Single-quest per-step output, including first-failure attribution.
fn format_step(
    out: &mut String,
    label: &str,
    quest_id: u32,
    table: &CommandTable<'_>,
    game: &GameState<'_, '_>,
    counts: &BTreeMap<u16, u32>,
    stats: &StepStats,
    failure: Option<StepFailure>,
    vm_error: Option<VmError>,
) {
    let stage = game.quests.get_stage(quest_id);
    let (displayed, completed) = objective_ids(game, quest_id);
    let _ = writeln!(out,
        "[{label}] stage={stage} displayed_count={} displayed_ids={displayed:?} completed_count={} completed_ids={completed:?}",
        displayed.len(), completed.len());
    let _ = writeln!(out, "  vm_error={vm_error:?}");
    if let Some(failure) = failure {
        out.push_str(&format_failure_diagnostic(table, game, failure));
    }
    let command_total: u32 = counts.values().copied().sum();
    let command_ids: Vec<(u16, u32)> = counts.iter().map(|(id, count)| (*id, *count)).collect();
    let _ = writeln!(out, "  command_count={command_total} opcode_counts={command_ids:?}");
    let unimplemented: Vec<u16> = stats.first_unimplemented.iter().copied().filter(|opcode| *opcode >= 0x1000).collect();
    let _ = writeln!(out, "  first_unimplemented_count={} ids={unimplemented:?}", unimplemented.len());
    let message_count: u32 = stats.messages.values().copied().sum();
    let messages: Vec<(&str, u32, u32, u32, u32, u32, u32)> = stats.messages.iter()
        .map(|((kind, form, quest, objective, source, target), count)| (*kind, *form, *quest, *objective, *source, *target, *count)).collect();
    let _ = writeln!(out, "  message_count={message_count} id_counts={messages:?}");
    let added: Vec<((u32, u32), i32)> = stats.item_added.iter().map(|(id, n)| (*id, *n)).collect();
    let removed: Vec<((u32, u32), i32)> = stats.item_removed.iter().map(|(id, n)| (*id, *n)).collect();
    let added_total: i32 = stats.item_added.values().copied().sum();
    let removed_total: i32 = stats.item_removed.values().copied().sum();
    let _ = writeln!(out,
        "  item_added_total={added_total} target_item_counts={added:?} item_removed_total={removed_total} target_item_counts={removed:?}");
}

fn format_failure_diagnostic(
    table: &CommandTable<'_>,
    game: &GameState<'_, '_>,
    failure: StepFailure,
) -> String {
    let command = table.lookup(failure.opcode);
    let name = if failure.opcode == OP_SET {
        "SET"
    } else {
        command.map(|entry| entry.name).unwrap_or("<not-in-CT1>")
    };
    let schema = command.map(|entry| {
        (0..entry.params.len())
            .filter_map(|index| entry.params.get(index).map(|param| {
                format!("{index}:{}(0x{:02X})", param.type_name, param.type_id)
            }))
            .collect::<Vec<_>>()
            .join(", ")
    }).unwrap_or_else(|| "<no CT1 schema>".to_owned());
    let mut out = String::new();
    let _ = writeln!(out, "  failing_command=0x{:04X} name={} error={:?}", failure.opcode, name, failure.error);
    match failure.error {
        VmError::HostRejected => {
            if let Some((opcode, command_name, reason)) = game.last_host_rejection
                .filter(|(opcode, _, _)| *opcode == failure.opcode)
            {
                let _ = writeln!(out,
                    "  rejection_site=0x{opcode:04X} {command_name} reason={reason}");
            } else {
                let _ = writeln!(out, "  rejection_site=<no matching host detail retained>");
            }
        }
        VmError::InvalidCommandParameter => {
            let retained = game.last_param_error.filter(|(opcode, _)| *opcode == failure.opcode);
            if let Some((_, error)) = retained {
                let type_id = error.parameter_type().or_else(|| {
                    error.parameter_index().and_then(|index| command.and_then(|entry| entry.params.get(index)).map(|p| p.type_id))
                });
                let parameter_type = type_id.map(|id| {
                    let type_name = command.and_then(|entry| {
                        (0..entry.params.len()).find_map(|index| {
                            entry.params.get(index)
                                .filter(|param| param.type_id == id)
                                .map(|param| param.type_name)
                        })
                    });
                    type_name.map(|name| format!("{name}(0x{id:02X})"))
                        .unwrap_or_else(|| format!("0x{id:02X}"))
                }).unwrap_or_else(|| format!("see_schema[{schema}]"));
                let _ = writeln!(out,
                    "  parameter_error={} parameter_type={} detail={}",
                    error.variant_name(), parameter_type, error);
            } else {
                let _ = writeln!(out,
                    "  parameter_error=<none; decode succeeded> parameter_types=[{schema}] source=host accessor or numeric guard");
            }
        }
        _ => {
            let _ = writeln!(out, "  command_parameter_schema=[{schema}]");
        }
    }
    out
}
fn ranked_host_rejection_site(
    game: &GameState<'_, '_>,
    failure: Option<StepFailure>,
) -> Option<String> {
    let failure = failure.filter(|failure| failure.error == VmError::HostRejected)?;
    let (opcode, command_name, reason) = game.last_host_rejection
        .filter(|(opcode, _, _)| *opcode == failure.opcode)
        .unwrap_or((failure.opcode, "<command-name-unavailable>", "no matching host reason retained"));
    Some(format!("0x{opcode:04X} {command_name} | {reason}"))
}
fn ranked_param_error_kind(
    table: &CommandTable<'_>,
    game: &GameState<'_, '_>,
    failure: Option<StepFailure>,
) -> Option<String> {
    let failure = failure.filter(|failure| failure.error == VmError::InvalidCommandParameter)?;
    let (opcode, error) = game.last_param_error
        .filter(|(opcode, _)| *opcode == failure.opcode)?;
    let command = table.lookup(opcode);
    let schema_type = error.parameter_index().and_then(|index| {
        command.and_then(|entry| entry.params.get(index)).map(|param| param.type_id)
    });
    let key = error.diagnostic_key(schema_type);
    let parameter_type = key.parameter_type.map(|type_id| {
        let type_name = command.and_then(|entry| {
            (0..entry.params.len()).find_map(|index| {
                entry.params.get(index)
                    .filter(|param| param.type_id == type_id)
                    .map(|param| param.type_name)
            })
        });
        type_name.map(|name| format!("{name}(0x{type_id:02X})"))
            .unwrap_or_else(|| format!("0x{type_id:02X}"))
    }).unwrap_or_else(|| "<unknown>".to_owned());
    Some(format!("{} + {parameter_type}", key.variant))
}
#[derive(Debug, Default)]
struct RankedCount {
    steps: u64,
    quests: BTreeSet<u32>,
}

#[derive(Debug, Default)]
struct AllStats {
    unimplemented: BTreeMap<(bool, u16), RankedCount>,
    vm_errors: BTreeMap<String, RankedCount>,
    expression_failed_causes: BTreeMap<String, RankedCount>,
    param_errors: BTreeMap<String, RankedCount>,
    host_rejected: BTreeMap<String, RankedCount>,
}

fn expression_failure_cause(debug: &str) -> Option<String> {
    let body = debug.strip_prefix("ExpressionFailed(")?;
    Some(body.strip_suffix(')')?.to_owned())
}

fn error_variant_name(debug: &str) -> String {
    let end = debug.find(|ch| ch == '(' || ch == '{').unwrap_or(debug.len());
    debug[..end].to_owned()
}

impl AllStats {
    fn add(map: &mut BTreeMap<String, RankedCount>, key: String, quest_id: u32) {
        let entry = map.entry(key).or_default();
        entry.steps += 1;
        entry.quests.insert(quest_id);
    }
    fn add_step(
        &mut self,
        quest_id: u32,
        unimplemented: &BTreeSet<(bool, u16)>,
        error: Option<&str>,
        host_site: Option<String>,
        param_kind: Option<String>,
    ) {
        for opcode in unimplemented {
            let entry = self.unimplemented.entry(*opcode).or_default();
            entry.steps += 1;
            entry.quests.insert(quest_id);
        }
        if let Some(debug) = error {
            let kind = error_variant_name(debug);
            if let Some(cause) = expression_failure_cause(debug) {
                Self::add(&mut self.expression_failed_causes, cause, quest_id);
            }
            Self::add(&mut self.vm_errors, kind.clone(), quest_id);
            if kind == "InvalidCommandParameter" {
                let key = param_kind.unwrap_or_else(|| "NoDecoderParamError + <unknown>".to_owned());
                Self::add(&mut self.param_errors, key, quest_id);
            }
            if kind == "HostRejected" {
                let key = host_site.unwrap_or_else(|| "<host command and reason unavailable>".to_owned());
                Self::add(&mut self.host_rejected, key, quest_id);
            }
        }
    }
}

struct QuestRunSummary {
    output: String,
    steps: u64,
    clean_steps: u64,
    first_error: Option<String>,
}

fn run_prepared_quest(
    asset: &PreparedQuest,
    steps: u32,
    table: &CommandTable<'_>,
    globals: &[(u32, f64)],
    base_factions: &FactionTable,
    metadata_cache: &BTreeMap<u32, FormMetadata>,
    fixed_delta_opcode: Option<u16>,
    all_stats: &mut AllStats,
) -> Result<QuestRunSummary, String> {
    if let Some(error) = asset.load_error.as_ref() { return Err(error.clone()); }
    let layout = asset.layout.as_ref().ok_or_else(|| "quest layout unavailable".to_owned())?;
    let quest_id = asset.quest_id;
    let quest_script = asset.quest_script.as_ref();
    let mut all_form_ids = collect_script_references(quest_id, quest_script, &layout.result_scripts);
    // Globals were part of the original per-quest metadata seed; retain that
    // behavior while sourcing their metadata from the one-time shared cache.
    all_form_ids.extend(globals.iter().map(|(id, _)| *id));
    all_form_ids.sort_unstable();
    all_form_ids.dedup();
    let command_counts = RefCell::new(BTreeMap::<u16, u32>::new());
    let step_unimplemented = RefCell::new(BTreeSet::<(bool, u16)>::new());
    let step_failure = RefCell::new(None::<StepFailure>);
    let stage_runner = QuestStageRunner {
        table,
        scripts: layout.result_scripts.clone(),
        command_counts: &command_counts,
        step_unimplemented: &step_unimplemented,
        failure: &step_failure,
        fixed_delta_opcode,
        conditioned_skips: RefCell::new(Vec::new()),
    };
    let mut operand_evaluator = ScriptOperandEvaluator;
    let mut quiet_sound_sink = QuietSoundSink;
    let mut game = GameState::new(*table, PLAYER_REF_ID, &mut operand_evaluator);
    game.set_sound_sink(&mut quiet_sound_sink);
    game.factions = base_factions.clone();
    let metadata_count = register_runtime_metadata(&mut game, metadata_cache, &all_form_ids)?;
    if !game.register_quest_definition(quest_id, &layout.stages, &layout.objectives) {
        return Err("quest definition exceeds GameState stage/objective capacity".to_owned());
    }
    if globals.len() > game.globals.len() {
        return Err(format!("{} GLOB records exceed GameState global capacity {}", globals.len(), game.globals.len()));
    }
    for (index, (form_id, value)) in globals.iter().enumerate() {
        game.globals[index] = GlobalValue { form_id: *form_id, value: *value, used: true };
    }
    if layout.start_game_enabled {
        let Some(state) = game.quests.get_or_create(quest_id) else {
            return Err("QuestLog capacity exhausted while activating start-enabled quest".to_owned());
        };
        state.active = true;
    }
    game.set_stage_runner(&stage_runner);

    let mut registry = CommandRegistry::new();
    register_script_commands(game.command_table(), &mut registry)
        .map_err(|e| format!("registering CT1 script commands: {e:?}"))?;

    let mut out = String::new();
    let _ = writeln!(out,
        "quest_id=0x{quest_id:08X} editor_id={} start_game_enabled={} initial_stage={} globals_loaded={} forms_seeded={} stages={} objectives={} quest_script_id={}",
        if asset.editor_id.is_empty() { "<no-edid>" } else { &asset.editor_id },
        layout.start_game_enabled,
        game.quests.get_stage(quest_id),
        globals.len(), metadata_count, layout.stages.len(), layout.objectives.len(),
        quest_script.map(|s| format!("0x{:08X}", s.form_id)).unwrap_or_else(|| "none".to_owned()));
    let _ = writeln!(out,
        "requested_frames={} fixed_dt={:.6}s GetSecondsPassed_opcode={}",
        steps, FIXED_DT_SECONDS,
        fixed_delta_opcode.map(|v| format!("0x{v:04X}")).unwrap_or_else(|| "not-found".to_owned()));
    let _ = writeln!(out, "note: GetSecondsPassed is pinned only; other world/game clocks are not advanced");

    let mut seen_unimplemented = BTreeSet::new();
    let mut step_total = 0u64;
    let mut clean_steps = 0u64;
    let mut first_error = None;
    let mut frame_vm = ScriptVm::new();
    if let Some(script) = quest_script {
        let mut locals = ScriptLocals::from_definitions(&script.locals)
            .map_err(|e| format!("creating quest script locals: {e:?}"))?;
        let program = ScriptProgram { form_id: script.form_id, code: &script.code, references: &script.references };
        for frame in 0..steps {
            step_total += 1;
            *command_counts.borrow_mut() = BTreeMap::new();
            step_unimplemented.borrow_mut().clear();
            *step_failure.borrow_mut() = None;
            game.last_param_error = None;
            game.last_host_rejection = None;
            let before = snapshot_items(&game);
            game.set_active_event(0, None);
            let run_result = {
                let mut counted = CountingHost {
                    inner: &mut game,
                    commands: &command_counts,
                    fixed_delta_opcode,
                    step_unimplemented: &step_unimplemented,
                    failure: &step_failure,
                };
                frame_vm.run(&program, &mut locals, &mut counted, &mut registry)
            };
            let after = snapshot_items(&game);
            let mut stats = StepStats::default();
            collect_step_outputs(&mut game, &before, &after, &mut stats, &mut seen_unimplemented);
            let error_text = run_result.as_ref().err().map(|e| format!("{e:?}"));
            let unimplemented = step_unimplemented.borrow().clone();
            let failure = *step_failure.borrow();
            let host_site = ranked_host_rejection_site(&game, failure);
            let param_kind = ranked_param_error_kind(table, &game, failure);
            all_stats.add_step(quest_id, &unimplemented, error_text.as_deref(), host_site, param_kind);
            if run_result.is_ok() { clean_steps += 1; }
            else if first_error.is_none() { first_error = error_text.clone(); }
            let counts = command_counts.borrow().clone();
            format_step(&mut out, &format!("frame {}", frame + 1), quest_id, table, &game, &counts, &stats, failure, run_result.err());
        }
    } else {
        let _ = writeln!(out, "quest_script_missing_or_unreferenced=true");
    }

    let mut stage_vm = ScriptVm::new();
    let mut stage_locals = ScriptLocals::new();
    for stage in &layout.stages {
        step_total += 1;
        *command_counts.borrow_mut() = BTreeMap::new();
        step_unimplemented.borrow_mut().clear();
        *step_failure.borrow_mut() = None;
        game.last_param_error = None;
        game.last_host_rejection = None;
        let before = snapshot_items(&game);
        let (code, references) = build_set_stage_program(quest_id, *stage);
        let program = ScriptProgram { form_id: quest_id, code: &code, references: &references };
        let run_result = {
            let mut counted = CountingHost {
                inner: &mut game,
                commands: &command_counts,
                fixed_delta_opcode,
                step_unimplemented: &step_unimplemented,
                failure: &step_failure,
            };
            stage_vm.run(&program, &mut stage_locals, &mut counted, &mut registry)
        };
        let after = snapshot_items(&game);
        let mut stats = StepStats::default();
        collect_step_outputs(&mut game, &before, &after, &mut stats, &mut seen_unimplemented);
        let error_text = run_result.as_ref().err().map(|e| format!("{e:?}"));
        let unimplemented = step_unimplemented.borrow().clone();
        let failure = *step_failure.borrow();
        let host_site = ranked_host_rejection_site(&game, failure);
        let param_kind = ranked_param_error_kind(table, &game, failure);
        all_stats.add_step(quest_id, &unimplemented, error_text.as_deref(), host_site, param_kind);
        if run_result.is_ok() { clean_steps += 1; }
        else if first_error.is_none() { first_error = error_text.clone(); }
        let counts = command_counts.borrow().clone();
        format_step(&mut out, &format!("SetStage {stage}"), quest_id, table, &game, &counts, &stats, failure, run_result.err());
    }

    let conditioned = stage_runner.conditioned_skips.borrow();
    if !conditioned.is_empty() {
        let mut unique = conditioned.clone();
        unique.sort_unstable();
        unique.dedup();
        let _ = writeln!(out, "conditioned_stage_results_skipped_count={} ids={unique:?}", unique.len());
    }
    let unimplemented: Vec<u16> = seen_unimplemented.iter().copied().collect();
    let _ = writeln!(out, "first_unimplemented_overall_count={} ids={unimplemented:?}", unimplemented.len());
    Ok(QuestRunSummary { output: out, steps: step_total, clean_steps, first_error })
}

fn sorted_ranked<K: Ord + Clone>(map: &BTreeMap<K, RankedCount>) -> Vec<(K, u64, usize)> {
    let mut rows: Vec<(K, u64, usize)> = map.iter().map(|(key, value)| (key.clone(), value.steps, value.quests.len())).collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows
}

fn write_all_rankings(out: &mut String, stats: &AllStats, names: &BTreeMap<u16, String>) {
    let _ = writeln!(out, "\nranked_unimplemented_statement_expression_opcodes (steps desc):");
    let mut opcodes: Vec<_> = stats.unimplemented.iter().map(|(key, count)| (*key, count.steps, count.quests.len())).collect();
    opcodes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if opcodes.is_empty() { let _ = writeln!(out, "  <none>"); }
    for ((expression, opcode), steps, quests) in opcodes {
        let name = names.get(&opcode).map(String::as_str).unwrap_or("<not-in-CT1>");
        let kind = if expression { "expression" } else { "statement" };
        let _ = writeln!(out, "  {kind} 0x{opcode:04X} {name} steps={steps} quests={quests}");
    }

    let _ = writeln!(out, "\nranked_VmError_kinds (steps desc):");
    let rows = sorted_ranked(&stats.vm_errors);
    if rows.is_empty() { let _ = writeln!(out, "  <none>"); }
    for (kind, steps, quests) in rows { let _ = writeln!(out, "  {kind} steps={steps} quests={quests}"); }
    let _ = writeln!(out, "\nranked_ExpressionFailed_causes (steps desc):");
    let rows = sorted_ranked(&stats.expression_failed_causes);
    if rows.is_empty() { let _ = writeln!(out, "  <none>"); }
    for (cause, steps, quests) in rows { let _ = writeln!(out, "  {cause} steps={steps} quests={quests}"); }
    let _ = writeln!(out, "\nranked_ParamError_kinds (steps desc):");
    let rows = sorted_ranked(&stats.param_errors);
    if rows.is_empty() { let _ = writeln!(out, "  <none>"); }
    for (kind, steps, quests) in rows { let _ = writeln!(out, "  {kind} steps={steps} quests={quests}"); }
    let _ = writeln!(out, "  note: keys are ParamError variant + CT1 parameter type; NoDecoderParamError marks accessor failures without a retained decoder error.");
    let _ = writeln!(out, "\nranked_HostRejected_sites (steps desc):");
    let rows = sorted_ranked(&stats.host_rejected);
    if rows.is_empty() { let _ = writeln!(out, "  <none>"); }
    for (site, steps, quests) in rows { let _ = writeln!(out, "  {site} steps={steps} quests={quests}"); }
    let _ = writeln!(out, "  note: keys are rejecting CT1 command (opcode + name) + host reason; generic reasons indicate no branch-specific reason was attached.");
}

fn build_metadata_for_quests(
    plugin: &Plugin,
    quests: &[PreparedQuest],
    infos: &[PreparedInfo],
    globals: &[(u32, f64)],
) -> BTreeMap<u32, FormMetadata> {
    let mut ids = BTreeSet::new();
    let mut quest_ids = BTreeSet::new();
    for quest in quests {
        quest_ids.insert(quest.quest_id);
        if let Some(layout) = quest.layout.as_ref() {
            let refs = collect_script_references(quest.quest_id, quest.quest_script.as_ref(), &layout.result_scripts);
            ids.extend(refs);
        }
    }
    for info in infos {
        ids.insert(info.info_id);
        ids.insert(info.dial_id);
        quest_ids.insert(info.quest_id);
        for script in [info.begin_script.as_ref(), info.end_script.as_ref()].into_iter().flatten() {
            ids.extend(script.references.iter().filter_map(|reference| reference.form_id).filter(|id| *id != 0));
        }
    }
    ids.insert(PLAYER_REF_ID);
    let global_ids: BTreeSet<u32> = globals.iter().map(|(id, _)| *id).collect();
    ids.extend(global_ids.iter().copied());
    build_runtime_metadata_cache(plugin, &ids, &quest_ids, &global_ids)
}

fn qpack_script(script: &ScriptAsset) -> QpackScript {
    QpackScript {
        form_id: script.form_id,
        schr: script.schr.clone(),
        code: script.code.clone(),
        references: script.references.iter().copied().map(Into::into).collect(),
        locals: script.local_records.clone(),
    }
}

fn qpack_quest(asset: &PreparedQuest) -> QpackQuest {
    let mut quest = QpackQuest::new(asset.quest_id, asset.editor_id.clone());
    quest.load_error = asset.load_error.clone();
    if let Some(layout) = asset.layout.as_ref() {
        quest.start_game_enabled = layout.start_game_enabled;
        if layout.processing_delay > 0.0 { quest.processing_delay = layout.processing_delay; }
        quest.stages = layout.stages.clone();
        quest.objectives = layout.objectives.clone();
        quest.result_scripts = layout.result_scripts.iter().map(|entry| QpackStageScript {
            stage: entry.stage,
            conditioned: entry.conditioned,
            script: qpack_script(&entry.script),
        }).collect();
    }
    quest.quest_script = asset.quest_script.as_ref().map(qpack_script);
    quest
}
fn message_text_from_record(
    record: &Record,
    icon_path: String,
) -> Result<(u32, String, String, u32, u32, String), String> {
    let form_id = record.header.form_id.0;
    let editor_id = find_subrecord(record, *b"EDID")
        .map(Subrecord::zstring)
        .unwrap_or_default();
    let title = find_subrecord(record, *b"FULL")
        .map(Subrecord::zstring)
        .unwrap_or(editor_id);
    let text = find_subrecord(record, *b"DESC")
        .map(Subrecord::zstring)
        .unwrap_or_default();
    let flags = match find_subrecord(record, *b"DNAM") {
        Some(sub) => u32_at(&sub.data, 0)
            .ok_or_else(|| format!("MESG {form_id:08X}: DNAM shorter than uint32"))?,
        None => 0,
    };
    let display_time = match find_subrecord(record, *b"TNAM") {
        Some(sub) => u32_at(&sub.data, 0)
            .ok_or_else(|| format!("MESG {form_id:08X}: TNAM shorter than uint32"))?,
        None => 0,
    };
    Ok((form_id, title, text, flags, display_time, icon_path))
}
fn read_message_texts(
    plugin: &Plugin,
) -> Result<Vec<(u32, String, String, u32, u32, String)>, String> {
    let mut messages = Vec::new();
    for entry in plugin.records_of_type(tag(*b"MESG")) {
        let record = plugin.record(entry)
            .map_err(|e| format!("reading MESG {:08X}: {e}", entry.header.form_id.0))?;
        let form_id = record.header.form_id.0;
        let icon_id = match find_subrecord(&record, *b"INAM") {
            Some(sub) => u32_at(&sub.data, 0)
                .ok_or_else(|| format!("MESG {form_id:08X}: INAM shorter than FormID"))?,
            None => 0,
        };
        let icon_path = if icon_id == 0 {
            String::new()
        } else if let Some(icon_entry) = plugin.get(FormId(icon_id)) {
            if fourcc_eq(icon_entry.header.kind, *b"MICN") {
                let icon_record = plugin.record(icon_entry)
                    .map_err(|e| format!("reading MICN {icon_id:08X} referenced by MESG {form_id:08X}: {e}"))?;
                find_subrecord(&icon_record, *b"ICON")
                    .or_else(|| find_subrecord(&icon_record, *b"MICO"))
                    .map(Subrecord::zstring)
                    .unwrap_or_default()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        messages.push(message_text_from_record(&record, icon_path)?);
    }
    Ok(messages)
}
fn quest_texts_from_record(
    record: &Record,
) -> Result<(u32, Option<String>, Vec<(u32, String)>), String> {
    let quest_id = record.header.form_id.0;
    let name = find_subrecord(record, *b"FULL").map(Subrecord::zstring);
    let mut objectives = Vec::new();
    let mut current_objective = None;
    for sub in &record.subrecords {
        if fourcc_eq(sub.kind, *b"QOBJ") {
            if sub.data.len() < 4 {
                return Err(format!("QUST {quest_id:08X}: QOBJ shorter than int32"));
            }
            let signed_index = i32::from_le_bytes([sub.data[0], sub.data[1], sub.data[2], sub.data[3]]);
            let objective_index = u32::try_from(signed_index)
                .map_err(|_| format!("QUST {quest_id:08X}: negative QOBJ index {signed_index}"))?;
            current_objective = Some(objective_index);
        } else if fourcc_eq(sub.kind, *b"NNAM") {
            if let Some(objective_index) = current_objective.take() {
                objectives.push((objective_index, sub.zstring()));
            }
        }
        // QSTA and CTDA belong to the current objective's target collection;
        // neither changes which QOBJ the following NNAM describes.
    }
    Ok((quest_id, name, objectives))
}
fn read_quest_texts(
    plugin: &Plugin,
) -> Result<(Vec<(u32, String)>, Vec<(u32, u32, String)>), String> {
    let mut quest_names = Vec::new();
    let mut objective_texts = Vec::new();
    for entry in plugin.records_of_type(tag(*b"QUST")) {
        let record = plugin.record(entry)
            .map_err(|e| format!("reading QUST {:08X}: {e}", entry.header.form_id.0))?;
        let (quest_id, name, objectives) = quest_texts_from_record(&record)?;
        if let Some(name) = name {
            quest_names.push((quest_id, name));
        }
        objective_texts.extend(objectives.into_iter().map(|(index, text)| (quest_id, index, text)));
    }
    Ok((quest_names, objective_texts))
}
/// c-114 (GPT 38-B): `fnv-bake qpack` → logs/bake/quests.qpk (QPK1) for the shared PC/Vita runner.
pub fn build_qpack(data_dir: &Path, out_dir: &Path) -> Result<String, String> {
    let esm_path = crate::esm_path(&data_dir);
    let plugin = Plugin::open(&esm_path).map_err(|e| format!("opening {}: {e}", esm_path.display()))?;
    let (actors_av1, actor_bases, actor_base_skipped) = build_actors_av1(&plugin)?;
    let actor_base_count = actor_bases.len();
    let globals = read_globals(&plugin)?;
    let global_editor_ids = read_global_editor_ids(&plugin)?;
    let (gmst_blob, gmst_counts) = build_qpk_gmst_blob(data_dir, &plugin)?;
    let message_texts = read_message_texts(&plugin)?;
    let (quest_names, objective_texts) = read_quest_texts(&plugin)?;
    let quests = load_quest_records(&plugin, None, None)?;
    let mut infos = load_info_result_scripts(&plugin)?;
    // c-296: trigger-volume scripts ride in the INFO script table (dial = quest = script id).
    let (trigger_volumes, trigger_scripts) = collect_trigger_volumes(&plugin)?;
    write_triggers_txt(&plugin, out_dir, &trigger_volumes)?;
    infos.extend(trigger_scripts);
    infos.sort_unstable_by_key(|info| info.info_id);
    let metadata = build_metadata_for_quests(&plugin, &quests, &infos, &globals);
    let mut writer = QpackWriter::new();
    writer.set_gmst_blob(&gmst_blob).map_err(|e| format!("QPK GMST: {e}"))?;
    for actor in &actor_bases {
        writer.add_actor_base_level(actor.form_id, actor.level)
            .map_err(|e| format!("QPK actor base level {:08X}: {e}", actor.form_id))?;
    }
    for (id, value) in &globals {
        writer.add_global(*id, *value).map_err(|e| format!("QPK global: {e}"))?;
    }
    for (id, editor_id) in &global_editor_ids {
        writer.add_global_editor_id(*id, editor_id.clone())
            .map_err(|e| format!("QPK GLOB EDID {id:08X}: {e}"))?;
    }
    let mut reputation_count = 0usize;
    for entry in plugin.records_of_type(tag(*b"REPU")) {
        let record = plugin.record(&entry).map_err(|e| format!("reading REPU record: {e}"))?;
        let form_id = record.header.form_id.0;
        let editor_id = record.editor_id()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| format!("REPU {form_id:08X}: missing or empty EDID"))?;
        let data = find_subrecord(&record, *b"DATA")
            .ok_or_else(|| format!("REPU {form_id:08X}: missing DATA"))?;
        let value = f32_at(&data.data, 0)
            .ok_or_else(|| format!("REPU {form_id:08X}: DATA shorter than float32"))?;
        writer.add_reputation(form_id, editor_id, value)
            .map_err(|e| format!("QPK REPU {form_id:08X}: {e}"))?;
        reputation_count += 1;
    }
    for (id, title, text, flags, display_time, icon_path) in &message_texts {
        writer.add_message(*id, title, text, *flags, *display_time, icon_path)
            .map_err(|e| format!("QPK MESG {id:08X}: {e}"))?;
    }
    for entry in metadata.values() {
        writer.add_form_metadata(*entry).map_err(|e| format!("QPK metadata: {e}"))?;
    }
    let (mut fact_xnam, mut npc_snam, mut bad) = (0usize, 0usize, 0usize);
    for entry in plugin.records_of_type(tag(*b"FACT")) {
        let record = plugin.record(&entry).map_err(|e| format!("reading FACT record: {e}"))?;
        for sub in record.subrecords.iter().filter(|s| fourcc_eq(s.kind, *b"XNAM")) {
            if writer.add_fact_xnam(record.header.form_id.0, &sub.data).is_ok() { fact_xnam += 1 } else { bad += 1 }
        }
    }
    for entry in plugin.records_of_type(tag(*b"NPC_")) {
        let record = plugin.record(&entry).map_err(|e| format!("reading NPC_ record: {e}"))?;
        for sub in record.subrecords.iter().filter(|s| fourcc_eq(s.kind, *b"SNAM")) {
            if writer.add_npc_snam(record.header.form_id.0, &sub.data).is_ok() { npc_snam += 1 } else { bad += 1 }
        }
    }
    for quest in &quests {
        writer.add_quest(qpack_quest(quest)).map_err(|e| format!("QPK quest 0x{:08X}: {e}", quest.quest_id))?;
    }
    for (quest_id, name) in &quest_names {
        writer.set_quest_name(*quest_id, name)
            .map_err(|e| format!("QPK quest name {quest_id:08X}: {e}"))?;
    }
    for (quest_id, objective_index, text) in &objective_texts {
        writer.add_objective_text(*quest_id, *objective_index, text)
            .map_err(|e| format!("QPK objective text {quest_id:08X}/{objective_index}: {e}"))?;
    }
    let mut info_script_blob_bytes = 0usize;
    for info in &infos {
        info_script_blob_bytes += info.begin_script.as_ref().map_or(0, info_script_blob_len);
        info_script_blob_bytes += info.end_script.as_ref().map_or(0, info_script_blob_len);
        writer.add_info(
            info.info_id,
            info.dial_id,
            info.quest_id,
            info.begin_script.as_ref().map(qpack_script),
            info.end_script.as_ref().map(qpack_script),
        ).map_err(|e| format!("QPK INFO 0x{:08X}: {e}", info.info_id))?;
    }
    let info_bytes_added = 8usize + infos.len() * 28 + info_script_blob_bytes;
    eprintln!("qpack INFO: records={} script_blob_bytes={} section_bytes_added={info_bytes_added}", infos.len(), info_script_blob_bytes);
    // c-118 (GPT 39-A): every CELL and every placed REFR/ACHR/ACRE (persistent + temporary groups)
    let order = LoadOrder::single("FalloutNV.esm", Some(esm_path.clone()), plugin)
        .map_err(|e| format!("building FalloutNV.esm load order: {e}"))?;
    let (mut world_ref_count, mut world_cell_count) = (0usize, 0usize);
    for cell_ref in order.records_of_type(tag(*b"CELL")) {
        let record = cell_ref.record().map_err(|e| format!("reading CELL record: {e}"))?;
        if record.header.flags & 0x20 != 0 { continue; } // deleted
        let cell_id = record.header.form_id.0;
        let editor_id = cell_ref.editor_id().map_err(|e| format!("reading CELL EDID {cell_id:08X}: {e}"))?.unwrap_or_default();
        let data = find_subrecord(&record, *b"DATA").map(|s| s.data.first().copied().unwrap_or(0)).unwrap_or(0);
        let worldspace_id = order.world_of(&cell_ref).map(|id| id.0).unwrap_or(0);
        let cell = WorldCellEntry::new(cell_id, worldspace_id, data & 0x01 != 0, data & 0x80 != 0, editor_id)
            .ok_or_else(|| format!("invalid CELL FormID {cell_id:08X}"))?;
        writer.add_world_cell(cell).map_err(|e| format!("QPK CELL {cell_id:08X}: {e}"))?;
        world_cell_count += 1;
    }
    for (record_type, kind) in [
        (tag(*b"REFR"), WorldRefKind::Reference),
        (tag(*b"ACHR"), WorldRefKind::PlacedNpc),
        (tag(*b"ACRE"), WorldRefKind::PlacedCreature),
    ] {
        for placed_ref in order.records_of_type(record_type) {
            let record = placed_ref.record().map_err(|e| format!("reading placed reference: {e}"))?;
            if record.header.flags & 0x20 != 0 { continue; }
            let form_id = record.header.form_id.0;
            let base_form_id = find_subrecord(&record, *b"NAME").and_then(|s| u32_at(&s.data, 0)).unwrap_or(0);
            let position = find_subrecord(&record, *b"DATA").filter(|s| s.data.len() >= 12)
                .map(|s| [f32_at(&s.data, 0).unwrap_or(0.0), f32_at(&s.data, 4).unwrap_or(0.0), f32_at(&s.data, 8).unwrap_or(0.0)])
                .unwrap_or([0.0, 0.0, 0.0]);
            let cell_id = order.cell_of(&placed_ref).map(|id| id.0).unwrap_or(0);
            let worldspace_id = order.world_of(&placed_ref).map(|id| id.0).unwrap_or(0);
            if let Some(entry) = WorldRefEntry::from_record(form_id, base_form_id, cell_id, worldspace_id, position, record.header.flags, kind, false) {
                writer.add_world_reference(entry).map_err(|e| format!("QPK reference {form_id:08X}: {e}"))?;
                world_ref_count += 1;
            }
        }
    }
    eprintln!("qpack world: refs={world_ref_count} cells={world_cell_count}");
    let bytes = writer.finish().map_err(|e| format!("encoding QPK1: {e}"))?;
    eprintln!("qpack v5 runtime data: messages={} quest_names={} objective_texts={} named_GLOBs={} REPU={} GMST={} (s={} f={} i={} b={} raw={})",
        message_texts.len(), quest_names.len(), objective_texts.len(), global_editor_ids.len(), reputation_count,
        gmst_counts.strings + gmst_counts.floats + gmst_counts.ints + gmst_counts.bools + gmst_counts.raw,
        gmst_counts.strings, gmst_counts.floats, gmst_counts.ints, gmst_counts.bools, gmst_counts.raw);
    fs::create_dir_all(out_dir).map_err(|e| format!("creating {}: {e}", out_dir.display()))?;
    let path = out_dir.join("quests.qpk");
    fs::write(&path, &bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
    let actors_path = out_dir.join("actors.av1");
    fs::write(&actors_path, &actors_av1)
        .map_err(|e| format!("writing {}: {e}", actors_path.display()))?;
    Ok(format!(
        "Wrote {} (QPK v6) and {} (AV1): quests={} quest_names={} objective_texts={} MESG={} INFO_scripts={} INFO_bytes_added={} globals={} named_GLOBs={} REPU={} GMST={} form_metadata={} FACT_XNAM={fact_xnam} NPC_SNAM={npc_snam} malformed_faction_subrecords={bad} NPC_actor_bases={} skipped_NPC_actor_bases={} qpk_bytes={} av1_bytes={}",
        path.display(), actors_path.display(), quests.len(), quest_names.len(), objective_texts.len(), message_texts.len(), infos.len(), info_bytes_added, globals.len(), global_editor_ids.len(), reputation_count,
        gmst_counts.strings + gmst_counts.floats + gmst_counts.ints + gmst_counts.bools + gmst_counts.raw, metadata.len(), actor_base_count, actor_base_skipped, bytes.len(), actors_av1.len()
    ))
}

#[cfg(test)]
mod actor_values_bake_tests {
    use super::*;
    use game::actor_values::ActorBaseTable;

    fn raw_record(form_id: u32, level: i16, health: i32, special: [u8; 7]) -> ActorBaseRecord {
        let mut acbs = [0u8; 24];
        acbs[0..4].copy_from_slice(&0x10u32.to_le_bytes());
        acbs[8..10].copy_from_slice(&level.to_le_bytes());
        // Include nonzero trailing ACBS bytes to exercise the full struct layout.
        acbs[10..24].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
        let mut data = [0u8; 15];
        data[0..4].copy_from_slice(&health.to_le_bytes());
        data[4..11].copy_from_slice(&special);
        data[11..15].copy_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
        let mut dnam = [0u8; 28];
        for index in 0..14 {
            dnam[index] = index as u8 + 10;
            dnam[14 + index] = index as u8 + 30;
        }
        actor_base_record_from_bytes(form_id, &acbs, &data, &dnam).unwrap()
    }

    #[test]
    fn av1_writer_sorts_and_round_trips_realistic_npc_subrecord_layouts() {
        let player = raw_record(7, 1, 100, [5, 6, 7, 8, 9, 10, 5]);
        let other = raw_record(0x0100_1234, 18, 245, [4, 3, 8, 6, 7, 5, 9]);
        let bytes = encode_actors_av1(&[other, player]).unwrap();
        let table = ActorBaseTable::parse(&bytes).unwrap();
        assert_eq!(table.len(), 2);
        let loaded_player = table.get(7).unwrap();
        assert_eq!(loaded_player.level, 1);
        assert_eq!(loaded_player.base_health, 100);
        assert_eq!(loaded_player.special, [5, 6, 7, 8, 9, 10, 5]);
        assert_eq!(loaded_player.skills, [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23]);
        assert_eq!(loaded_player.skill_offsets, [30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43]);
        assert_eq!(table.get(0x0100_1234).unwrap().base_health, 245);
    }

    #[test]
    fn av1_subrecord_reader_rejects_truncated_sections() {
        assert!(actor_base_record_from_bytes(7, &[0; 23], &[0; 11], &[0; 28]).is_none());
        assert!(actor_base_record_from_bytes(7, &[0; 24], &[0; 10], &[0; 28]).is_none());
        assert!(actor_base_record_from_bytes(7, &[0; 24], &[0; 11], &[0; 27]).is_none());
    }
}

/// Run one selected quest, or every QUST when `quest_selector == "all"`.
/// `FNV_QR_LIMIT=N` caps the first N QUST records in all mode only.
pub fn run_questrun(
    data_dir: &Path,
    out_dir: &Path,
    quest_selector: &str,
    steps: u32,
) -> Result<String, String> {
    // One CT1 read and parse for the entire invocation.
    let ct1_path = out_dir.join(CT1_RELATIVE_PATH);
    let ct1_bytes = fs::read(&ct1_path).map_err(|e| format!(
        "cannot read {}: {e}; run `fnv-bake cmdtable` first", ct1_path.display()))?;
    let table = CommandTable::parse(&ct1_bytes).map_err(|e| format!("invalid cmdtable.ct1: {e}"))?;
    // c-114 (GPT 38-B): `all` runs the shared qpack runner (same code as the Vita self-test);
    // `all-esm` keeps the direct-ESM path for comparison.
    if quest_selector.eq_ignore_ascii_case("all") {
        let qpk_path = out_dir.join("quests.qpk");
        let qpk_bytes = fs::read(&qpk_path).map_err(|e| format!(
            "cannot read {}: {e}; run `fnv-bake qpack` first", qpk_path.display()))?;
        let pack = Qpack::parse(&qpk_bytes).map_err(|e| format!("invalid quests.qpk: {e}"))?;
        let limit = std::env::var("FNV_QR_LIMIT").ok().and_then(|v| v.parse::<usize>().ok());
        return Ok(game::qpack::run_all_with_limit(&pack, table, steps, limit).output);
    }
    let quest_selector = if quest_selector.eq_ignore_ascii_case("all-esm") { "all" } else { quest_selector };
    let command_names = read_ct1_name_map(&ct1_bytes)?;
    let fixed_delta_opcode = command_names.iter().find_map(|(opcode, name)| {
        name.eq_ignore_ascii_case("GetSecondsPassed").then_some(*opcode)
    });

    // One plugin open; all subsequent lookups use this in-memory record index.
    let esm_path = crate::esm_path(&data_dir);
    let plugin = Plugin::open(&esm_path).map_err(|e| format!("opening {}: {e}", esm_path.display()))?;
    let globals = read_globals(&plugin)?;
    let (base_factions, faction_stats) = load_factions(&plugin);
    let all_mode = quest_selector.eq_ignore_ascii_case("all");
    let limit = if all_mode {
        std::env::var("FNV_QR_LIMIT").ok().and_then(|value| value.parse::<usize>().ok())
    } else { None };
    let quests = if all_mode {
        load_quest_records(&plugin, None, limit)?
    } else {
        load_quest_records(&plugin, Some(quest_selector), None)?
    };
    let metadata_cache = build_metadata_for_quests(&plugin, &quests, &[], &globals); // c-143: direct-ESM path has no INFO scripts

    if !all_mode {
        let mut stats = AllStats::default();
        let summary = run_prepared_quest(
            quests.first().ok_or_else(|| format!("quest '{quest_selector}' was not found in FalloutNV.esm"))?,
            steps, &table, &globals, &base_factions, &metadata_cache, fixed_delta_opcode, &mut stats,
        )?;
        return Ok(summary.output);
    }

    let mut out = String::new();
    print_faction_summary(&mut out, &base_factions, faction_stats);
    let _ = writeln!(out, "all_mode=true quest_records_selected={} qr_limit={}", quests.len(),
        limit.map(|n| n.to_string()).unwrap_or_else(|| "unlimited".to_owned()));
    let mut stats = AllStats::default();
    let mut total_steps = 0u64;
    let mut clean_steps = 0u64;
    let mut quests_clean = 0usize;

    for quest in &quests {
        match run_prepared_quest(quest, steps, &table, &globals, &base_factions, &metadata_cache, fixed_delta_opcode, &mut stats) {
            Ok(summary) => {
                total_steps += summary.steps;
                clean_steps += summary.clean_steps;
                if summary.clean_steps == summary.steps { quests_clean += 1; }
                let first = summary.first_error.as_deref().unwrap_or("none");
                let _ = writeln!(out, "{} 0x{:08X} steps={} clean={}/{} first_error={}",
                    if quest.editor_id.is_empty() { "<no-edid>" } else { &quest.editor_id },
                    quest.quest_id, summary.steps, summary.clean_steps, summary.steps, first);
            }
            Err(error) => {
                let _ = writeln!(out, "{} 0x{:08X} steps=0 clean=0/0 first_error=setup: {}",
                    if quest.editor_id.is_empty() { "<no-edid>" } else { &quest.editor_id },
                    quest.quest_id, error.replace('\n', " "));
            }
        }
    }
    let clean_percent = if total_steps == 0 { 100.0 } else { clean_steps as f64 * 100.0 / total_steps as f64 };
    let _ = writeln!(out, "totals quests={} quests_all_steps_clean={} steps={} clean_steps={} clean_percent={:.2}%",
        quests.len(), quests_clean, total_steps, clean_steps, clean_percent);
    write_all_rankings(&mut out, &stats, &command_names);
    let _ = writeln!(out, "\nclock_note: GetSecondsPassed is pinned to 1/60s when used; other world/game clocks are not advanced.");
    let _ = writeln!(out, "counting_note: opcode/error counts are deduplicated per execution step; quests are distinct FormIDs.");
    let _ = writeln!(out, "fixed_delta_opcode={}", fixed_delta_opcode.map(|v| format!("0x{v:04X}")).unwrap_or_else(|| "not-found".to_owned()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use esm::RecordHeader;

    #[test]
    fn quiet_sound_sink_accepts_reference_and_system_sound_requests() {
        let mut sink = QuietSoundSink;
        sink.play_sound(0x0100_5555, Some(0x0100_4444), false);
        sink.play_sound(0x0100_6666, None, true);
    }

    fn sub(kind: [u8; 4], bytes: &[u8]) -> Subrecord { Subrecord { kind: tag(kind), data: bytes.to_vec() } }
    fn test_record(kind: [u8; 4], form_id: u32, subrecords: Vec<Subrecord>) -> Record {
        Record {
            header: RecordHeader {
                kind: tag(kind),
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

    #[test]
    fn parses_mesg_full_desc_flags_and_time_without_inam() {
        let record = test_record(*b"MESG", 0x0100_1234, vec![
            sub(*b"EDID", b"Message_Test\0"),
            sub(*b"DESC", b"Caf\xE9\0"),
            sub(*b"FULL", b"Test title\0"),
            sub(*b"DNAM", &0x0000_0003u32.to_le_bytes()),
            sub(*b"TNAM", &9u32.to_le_bytes()),
        ]);
        let message = message_text_from_record(&record, String::new()).unwrap();
        assert_eq!(message, (0x0100_1234, "Test title".into(), "Café".into(), 3, 9, String::new()));
    }

    #[test]
    fn parses_quest_full_and_objective_nnam_after_target_subrecords() {
        let record = test_record(*b"QUST", 0x0100_5678, vec![
            sub(*b"FULL", b"A test quest\0"),
            sub(*b"QOBJ", &7i32.to_le_bytes()),
            sub(*b"QSTA", &[0; 8]),
            sub(*b"CTDA", &[0; 24]),
            sub(*b"NNAM", b"First objective\0"),
            sub(*b"QOBJ", &12i32.to_le_bytes()),
            sub(*b"NNAM", b"Second objective\0"),
        ]);
        let (quest_id, name, objectives) = quest_texts_from_record(&record).unwrap();
        assert_eq!(quest_id, 0x0100_5678);
        assert_eq!(name.as_deref(), Some("A test quest"));
        assert_eq!(objectives, vec![(7, "First objective".into()), (12, "Second objective".into())]);
    }

    fn tiny_script_subs(code: &[u8]) -> Vec<Subrecord> {
        let mut header = vec![0u8; 20];
        header[8..12].copy_from_slice(&(code.len() as u32).to_le_bytes());
        vec![sub(*b"SCHR", &header), sub(*b"SCDA", code)]
    }

    #[test]
    fn reads_quest_scri_as_a_scpt_form_id_not_as_quest_script_bytes() {
        let scri = 0x0010_4c00u32.to_le_bytes();
        let mut data = vec![0u8; 8]; data[0] = 1;
        let subs = vec![sub(*b"SCRI", &scri), sub(*b"DATA", &data)];
        let layout = parse_quest_subrecords(0x0010_4c1c, &subs).unwrap();
        assert_eq!(layout.quest_script_id, Some(0x0010_4c00));
        assert!(layout.result_scripts.is_empty());
    }

    #[test]
    fn parses_quest_stage_objective_and_embedded_result_script() {
        let mut data = vec![0u8; 8]; data[0] = 1;
        let subs = vec![
            sub(*b"DATA", &data), sub(*b"INDX", &10i16.to_le_bytes()),
            sub(*b"QSDT", &[0]), sub(*b"CNAM", b"ignored journal bytes\0"),
        ].into_iter().chain(tiny_script_subs(&[0x1e, 0, 0, 0]))
            .chain([sub(*b"QOBJ", &20u32.to_le_bytes())]).collect::<Vec<_>>();
        let layout = parse_quest_subrecords(0x0010_4c1c, &subs).unwrap();
        assert!(layout.start_game_enabled);
        assert_eq!(layout.stages, [10]);
        assert_eq!(layout.objectives, [20]);
        assert_eq!(layout.result_scripts.len(), 1);
        assert_eq!(layout.result_scripts[0].stage, 10);
        assert_eq!(layout.result_scripts[0].script.code, [0x1e, 0, 0, 0]);
        assert!(!layout.result_scripts[0].conditioned);
    }

    #[test]
    fn skips_zero_size_embedded_script_without_scda() {
        let subs = vec![
            sub(*b"INDX", &15i16.to_le_bytes()), sub(*b"QSDT", &[0]),
            sub(*b"CNAM", b"empty result script\0"), sub(*b"SCHR", &[0; 20]),
        ];
        let layout = parse_quest_subrecords(0x0010_4c1c, &subs).unwrap();
        assert!(layout.result_scripts.is_empty());
    }

    #[test]
    fn marks_ctda_log_entry_as_conditioned_instead_of_running_it_blindly() {
        let subs = vec![
            sub(*b"INDX", &30i16.to_le_bytes()), sub(*b"QSDT", &[0]),
            sub(*b"CTDA", &[0; 20]), sub(*b"CNAM", b"ignored\0"),
        ].into_iter().chain(tiny_script_subs(&[0x1e, 0, 0, 0])).collect::<Vec<_>>();
        let layout = parse_quest_subrecords(0x0100_0001, &subs).unwrap();
        assert_eq!(layout.result_scripts.len(), 1);
        assert!(layout.result_scripts[0].conditioned);
    }

    #[test]
    fn scpt_pairs_slsd_scvr_and_keeps_scro_scrv_order() {
        let mut slsd = vec![0u8; 0x18];
        slsd[0..4].copy_from_slice(&7u32.to_le_bytes());
        slsd[8..16].copy_from_slice(&2.5f64.to_le_bytes());
        let subs = vec![
            sub(*b"SLSD", &slsd), sub(*b"SCVR", b"fValue\0"),
            sub(*b"SCRO", &0x0100_1234u32.to_le_bytes()), sub(*b"SCRV", &5u32.to_le_bytes()),
            sub(*b"SCDA", &[0x1e, 0, 0, 0]),
        ];
        let script = parse_script_subrecords(0x0100_9999, &subs).unwrap();
        assert_eq!(script.locals.len(), 1);
        assert_eq!(script.locals[0].id, 7);
        assert_eq!(script.references[0], ScriptReference::from_scro(0x0100_1234));
        assert_eq!(script.references[1], ScriptReference::from_scrv(5));
        assert_eq!(script.code, [0x1e, 0, 0, 0]);
    }

    #[test]
    fn info_result_scripts_split_at_next_and_preserve_both_locals_and_refs() {
        let mut begin_schr = vec![0u8; 20];
        begin_schr[8..12].copy_from_slice(&4u32.to_le_bytes());
        let mut end_schr = vec![0u8; 20];
        end_schr[8..12].copy_from_slice(&4u32.to_le_bytes());
        let mut local = vec![0u8; 0x18];
        local[0..4].copy_from_slice(&3u32.to_le_bytes());
        let subs = vec![
            sub(*b"SCHR", &begin_schr),
            sub(*b"SCDA", &[0x11, 0, 0, 0]),
            sub(*b"SCRO", &0x0100_1234u32.to_le_bytes()),
            sub(*b"SCTX", b"begin source\0"),
            sub(*b"SLSD", &local),
            sub(*b"SCVR", b"fBegin\0"),
            sub(*b"NEXT", &[]),
            sub(*b"SCHR", &end_schr),
            sub(*b"SCDA", &[0x1e, 0, 0, 0]),
            sub(*b"SCRV", &7u32.to_le_bytes()),
        ];
        let (begin, end) = parse_info_result_scripts(0x0100_0001, &subs).unwrap();
        let begin = begin.unwrap();
        let end = end.unwrap();
        assert_eq!(begin.code, [0x11, 0, 0, 0]);
        assert_eq!(begin.references, [ScriptReference::from_scro(0x0100_1234)]);
        assert_eq!(begin.local_records.len(), 1);
        assert_eq!(end.code, [0x1e, 0, 0, 0]);
        assert_eq!(end.references, [ScriptReference::from_scrv(7)]);
        assert!(parse_info_result_scripts(1, &[sub(*b"NEXT", &[]), sub(*b"NEXT", &[])]).is_err());
    }

    #[test]
    fn ct1_path_is_relative_to_out_directory() {
        assert_eq!(CT1_RELATIVE_PATH, "cmdtable.ct1");
        assert_eq!(Path::new("logs/bake").join(CT1_RELATIVE_PATH), Path::new("logs/bake/cmdtable.ct1"));
    }

    #[test]
    fn all_stats_count_unimplemented_opcodes_once_per_step_and_distinct_quests() {
        let mut stats = AllStats::default();
        let mut unimplemented = BTreeSet::new();
        unimplemented.insert((false, 0x1234));
        unimplemented.insert((true, 0x1235));
        stats.add_step(0x0100_0001, &unimplemented, Some("HostRejected"), None, None);
        // The same opcode in another step of the same quest increments steps,
        // but the quest cardinality remains one.
        let mut repeated = BTreeSet::new();
        repeated.insert((false, 0x1234));
        stats.add_step(0x0100_0001, &repeated, None, None, None);
        let mut other_quest = BTreeSet::new();
        other_quest.insert((false, 0x1234));
        stats.add_step(0x0100_0002, &other_quest, Some("InvalidCommandParameter"), None, None);
        let statement = stats.unimplemented.get(&(false, 0x1234)).unwrap();
        assert_eq!(statement.steps, 3);
        assert_eq!(statement.quests.len(), 2);
        assert_eq!(stats.host_rejected.values().next().unwrap().steps, 1);
        assert_eq!(stats.param_errors.values().next().unwrap().steps, 1);
    }

    #[test]
    fn error_variant_names_drop_debug_payloads_for_ranking() {
        assert_eq!(error_variant_name("InvalidReferenceIndex(0)"), "InvalidReferenceIndex");
        assert_eq!(error_variant_name("HostRejected"), "HostRejected");
    }
    #[test]
    fn ranked_host_rejection_sites_use_command_and_reason() {
        let mut stats = AllStats::default();
        let none = BTreeSet::new();
        let site = "0x1001 GetDistance | target reference has no position".to_owned();
        stats.add_step(0x0100_0001, &none, Some("HostRejected"), Some(site.clone()), None);
        stats.add_step(0x0100_0001, &none, Some("HostRejected"), Some(site.clone()), None);
        stats.add_step(0x0100_0002, &none, Some("HostRejected"),
            Some("0x1042 GetShouldAttack | actor state unavailable".to_owned()), None);
        let rows = sorted_ranked(&stats.host_rejected);
        assert_eq!(rows[0].0, site);
        assert_eq!((rows[0].1, rows[0].2), (2, 1));
        let mut output = String::new();
        write_all_rankings(&mut output, &stats, &BTreeMap::new());
        assert!(output.contains("ranked_HostRejected_sites (steps desc):"));
        assert!(output.contains("0x1001 GetDistance | target reference has no position steps=2 quests=1"));
    }
    #[test]
    fn ranked_param_error_kinds_keep_variant_and_parameter_type() {
        let mut stats = AllStats::default();
        let none = BTreeSet::new();
        let key = "ReferenceRejected + Quest(0x07)".to_owned();
        stats.add_step(0x0100_0001, &none, Some("InvalidCommandParameter"), None, Some(key.clone()));
        stats.add_step(0x0100_0002, &none, Some("InvalidCommandParameter"), None, Some(key.clone()));
        stats.add_step(0x0100_0002, &none, Some("InvalidCommandParameter"), None,
            Some("Truncated + String(0x00)".to_owned()));
        let rows = sorted_ranked(&stats.param_errors);
        assert_eq!(rows[0].0, key);
        assert_eq!((rows[0].1, rows[0].2), (2, 2));
        let mut output = String::new();
        write_all_rankings(&mut output, &stats, &BTreeMap::new());
        assert!(output.contains("ranked_ParamError_kinds (steps desc):"));
        assert!(output.contains("ReferenceRejected + Quest(0x07) steps=2 quests=2"));
    }

    #[test]
    fn generated_set_stage_line_is_a_normal_vm_command() {
        let (code, refs) = build_set_stage_program(0x0100_2000, 42);
        let statement = game::vm::parse_statement(&code, 0, &refs).unwrap();
        assert_eq!(statement.opcode, OP_SET_STAGE);
        assert_eq!(u16_at(statement.payload, 0), Some(2));
        assert_eq!(statement.payload[2], b'r');
        assert_eq!(u16_at(statement.payload, 3), Some(1));
        assert_eq!(statement.payload[5], b'n');
        assert_eq!(u32_at(statement.payload, 6), Some(42));
    }
}

#[cfg(test)]
mod expression_failure_report_tests {
    use super::*;

    #[test]
    fn expression_failure_causes_are_ranked_by_reason() {
        let mut stats = AllStats::default();
        let none = BTreeSet::new();
        stats.add_step(0x0100_0001, &none, Some("ExpressionFailed(UnknownFunction { opcode: 6001 })"), None, None);
        stats.add_step(0x0100_0002, &none, Some("ExpressionFailed(UnknownFunction { opcode: 6001 })"), None, None);
        stats.add_step(0x0100_0002, &none, Some("ExpressionFailed(LocalVariableNotFound { marker: 102, variable_id: 7 })"), None, None);
        let rows = sorted_ranked(&stats.expression_failed_causes);
        assert_eq!(rows[0].0, "UnknownFunction { opcode: 6001 }");
        assert_eq!(rows[0].1, 2);
        assert_eq!(rows[0].2, 2);
    }
}

/// c-296: trigger volumes. Every placed REFR with an XPRM primitive whose base has a script
/// (VCG01VigorTesterTrigger, GSDocMitchellExitTrigger, …). XPRM (exe 004a4e90): bounds = half
/// extents (the exe doubles them into the box size); +0x1c primitive type 1 box, 2 sphere
/// (radius = bounds.x), 3 plane. Returns the volumes and their scripts as qpack script entries
/// (keyed by the SCPT form id, dial = quest = that id marks an object script).
struct TriggerVolume {
    ref_id: u32,
    cell_id: u32,
    base_id: u32,
    script_id: u32,
    kind: u32,
    half: [f32; 3],
    pos: [f32; 3],
    rot: [f32; 3],
}

fn collect_trigger_volumes(plugin: &Plugin) -> Result<(Vec<TriggerVolume>, Vec<PreparedInfo>), String> {
    let f32_at = |d: &[u8], o: usize| d.get(o..o + 4).map_or(0.0, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut volumes = Vec::new();
    let mut scripts: BTreeMap<u32, PreparedInfo> = BTreeMap::new();
    for entry in plugin.records() {
        if !fourcc_eq(entry.header.kind, *b"REFR") { continue; }
        let Ok(record) = plugin.record(entry) else { continue };
        let Some(base_id) = find_subrecord(&record, *b"NAME").and_then(|s| u32_at(&s.data, 0)) else { continue };
        let Some(base_entry) = plugin.get(FormId(base_id)) else { continue };
        let xprm = find_subrecord(&record, *b"XPRM").filter(|x| x.data.len() >= 32);
        // c-298: scripted activators (no XPRM) need their SCPT in the table too (OnActivate etc.).
        if xprm.is_none() && !fourcc_eq(base_entry.header.kind, *b"ACTI") { continue; }
        let Ok(base) = plugin.record(base_entry) else { continue };
        let Some(script_id) = find_subrecord(&base, *b"SCRI").and_then(|s| u32_at(&s.data, 0)).filter(|id| *id != 0) else { continue };
        if let Some(xprm) = xprm {
        let data = find_subrecord(&record, *b"DATA").map(|s| s.data.clone()).unwrap_or_default();
        let kind = u32_at(&xprm.data, 28).unwrap_or(0);
        volumes.push(TriggerVolume {
            ref_id: entry.header.form_id.0,
            cell_id: entry.cell.map_or(0, |c| c.0),
            base_id,
            script_id,
            kind,
            half: [f32_at(&xprm.data, 0), f32_at(&xprm.data, 4), f32_at(&xprm.data, 8)],
            pos: [f32_at(&data, 0), f32_at(&data, 4), f32_at(&data, 8)],
            rot: [f32_at(&data, 12), f32_at(&data, 16), f32_at(&data, 20)],
        });
        }
        if scripts.contains_key(&script_id) { continue; }
        let Some(script_entry) = plugin.get(FormId(script_id)) else { continue };
        if !fourcc_eq(script_entry.header.kind, *b"SCPT") { continue; }
        let script_record = plugin.record(script_entry).map_err(|e| format!("reading SCPT {script_id:08X}: {e}"))?;
        match parse_script_subrecords(script_id, &script_record.subrecords) {
            Ok(asset) => { scripts.insert(script_id, PreparedInfo { info_id: script_id, dial_id: script_id, quest_id: script_id, begin_script: Some(asset), end_script: None }); }
            Err(error) => eprintln!("trigger script {script_id:08X}: {error}"),
        }
    }
    Ok((volumes, scripts.into_values().collect()))
}

fn write_triggers_txt(plugin: &Plugin, out_dir: &Path, volumes: &[TriggerVolume]) -> Result<(), String> {
    let names: BTreeMap<u32, String> = crate::sfx::collect_runtime_cell_names(plugin).into_iter().collect();
    let mut text = String::from("# c-296 trigger volumes: ref cell base script kind half_x half_y half_z pos_x pos_y pos_z rot_x rot_y rot_z cell_name\n");
    for v in volumes {
        let _ = write!(text, "{:08X} {:08X} {:08X} {:08X} {} {} {} {} {} {} {} {} {} {}\n",
            v.ref_id, v.cell_id, v.base_id, v.script_id, v.kind,
            v.half[0], v.half[1], v.half[2], v.pos[0], v.pos[1], v.pos[2], v.rot[0], v.rot[1], v.rot[2]);
        text.pop();
        let _ = writeln!(text, " {}", names.get(&v.cell_id).map_or("-", |n| n.as_str()));
    }
    let path = out_dir.join("triggers.txt");
    fs::write(&path, text).map_err(|e| format!("writing {}: {e}", path.display()))?;
    eprintln!("triggers: {} volumes -> {}", volumes.len(), path.display());
    Ok(())
}
