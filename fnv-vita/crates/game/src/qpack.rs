//! QPK1: portable, zero-copy quest execution pack shared by fnv-bake and Vita.
//!
//! The PC baker extracts ESM records into this format. This module has no ESM
//! dependency: it only knows the engine's compact script, form, global and
//! faction data. The reader borrows the pack bytes; it does not copy the pack.
//!
//! QPK1 v5 layout (all little-endian):
//! - 132-byte header: the v4 header plus (108 count, 112 offset) for messages,
//!   (116 count, 120 offset) for quest names, and (124 count, 128 offset) for objectives;
//! - the v2 quest, global, metadata, faction, NPC and world tables;
//! - 28-byte INFO index rows (INFO/DIAL/QUST FormIDs plus Begin/End blob spans);
//! - FormID-sorted editor-ID keyed GLOB rows, REPU rows, a shared name pool,
//!   and a complete GMS1 GMST blob. V5 appends message titles/text/icons, QUST FULL names and QOBJ NNAM
//!   strings to that shared name pool, followed by 36-byte MESG rows sorted by
//!   message FormID, 12-byte quest-name rows sorted by quest FormID, and 16-byte
//!   objective rows sorted by (quest FormID, objective index). String offsets are absolute;
//! - variable quest and INFO script blobs. Script blobs preserve SCHR, SCDA,
//!   ordered SCRO/SCRV references, and raw SLSD/SCVR local pairs.
//! The reader also accepts v3's 80-byte header and v2's 72-byte header.
//!
//! Runtime execution mirrors fnv-bake's questrun path: one fresh GameState per
//! quest, same frame count, SetStage for each declared stage, same pinned
//! GetSecondsPassed value, and the same per-step opcode/error aggregation.
//! Temporary script locals/references are decoded once per quest (not per
//! frame); per-frame counters and queues use fixed storage.

use core::fmt;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt::Write as FmtWrite;
use std::rc::Rc;
use std::time::Instant;
use crate::factions::FactionTable;
use crate::reputation::ReputationTable;
use crate::host::{
    register_script_commands, FormMetadata, GameState, GlobalValue,
    StageScriptRunner, Vec3, SoundSink, OP_SET_STAGE, MAX_FORMS, MAX_GLOBALS,
};
use crate::params::CommandTable;
#[cfg(test)]
use crate::params::ParamError;
use crate::vm::{OP_SET, 
    CommandCall, CommandRegistry, ExpressionCommandCall, LocalDef, RunReport, ScriptHost,
    ScriptLocals, ScriptProgram, ScriptReference, ScriptVm, VmError,
};
use crate::world::{WorldCellEntry, WorldQuestEntry, WorldQuests, WorldRefEntry, WorldRefs, WorldState};

// The host's player reference is engine-created, not an ESM record.
const PLAYER_REF_ID: u32 = 0x0000_0014;
const FIRST_COMMAND_OPCODE: u16 = 0x1000;
const COMMAND_SLOTS: usize = 0x280;
const FIXED_DT_SECONDS: f32 = 1.0 / 60.0;
const QPK_VERSION_V2: u16 = 2;
const QPK_VERSION_V3: u16 = 3;
const QPK_VERSION: u16 = 4;
const QPK_VERSION_V5: u16 = 5;
const QPK_VERSION_V6: u16 = 6;
const QPK_V2_HEADER_SIZE: usize = 72;
const QPK_V3_HEADER_SIZE: usize = 80;
const QPK_HEADER_SIZE: usize = 108;
const QPK_V5_HEADER_SIZE: usize = 132;
const QPK_V6_FOOTER_SIZE: usize = 12;
const ACTOR_BASE_LEVEL_SIZE: usize = 8;
const QUEST_INDEX_SIZE: usize = 16;
const GLOBAL_SIZE: usize = 12;
const METADATA_SIZE: usize = 16;
const FACT_SIZE: usize = 16;
const NPC_SIZE: usize = 12;
const WORLD_REF_SIZE: usize = 32;
const WORLD_CELL_SIZE: usize = 16;
const INFO_INDEX_SIZE: usize = 28;
const NAMED_GLOBAL_SIZE: usize = 12;
const REPUTATION_SIZE: usize = 16;
const MESSAGE_SIZE: usize = 36;
const QUEST_NAME_SIZE: usize = 12;
const OBJECTIVE_TEXT_SIZE: usize = 16;
const GMS1_HEADER_SIZE: usize = 16;
const GMS1_ENTRY_SIZE: usize = 20;

// `run_quest_with_factions` is a diagnostic runner, not the live Vita audio
// path. Consume sound requests so a headless QPK run does not reject scripts.
#[derive(Debug, Default, Clone, Copy)]
struct QuietSoundSink;
impl SoundSink for QuietSoundSink {
    fn play_sound(&mut self, _sound_form_id: u32, _source_ref: Option<u32>, _system_sound: bool) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QpackError {
    Truncated,
    BadMagic,
    UnsupportedVersion(u16),
    BadHeader,
    LengthMismatch,
    OffsetOverflow,
    InvalidQuestIndex,
    InvalidInfoIndex,
    InvalidQuestBlob,
    InvalidScriptBlob,
    InvalidReferenceKind(u8),
    InvalidMetadataFlags(u8),
    InvalidUtf8,
    InvalidGmstData,
    TooManyRecords,
    InvalidWriterInput,
    DuplicateMessage(u32),
}

impl fmt::Display for QpackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("truncated QPK1 data"),
            Self::BadMagic => f.write_str("invalid QPK1 magic"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported QPK1 version {v}"),
            Self::BadHeader => f.write_str("invalid QPK1 header or section offsets"),
            Self::LengthMismatch => f.write_str("QPK1 total length does not match header"),
            Self::OffsetOverflow => f.write_str("QPK1 size arithmetic overflow"),
            Self::InvalidQuestIndex => f.write_str("invalid QPK1 quest index entry"),
            Self::InvalidInfoIndex => f.write_str("invalid QPK1 INFO index entry"),
            Self::InvalidQuestBlob => f.write_str("invalid QPK1 quest blob"),
            Self::InvalidScriptBlob => f.write_str("invalid QPK1 script blob"),
            Self::InvalidReferenceKind(v) => write!(f, "invalid QPK1 script-reference kind {v}"),
            Self::InvalidMetadataFlags(v) => write!(f, "invalid QPK1 form-metadata flags 0x{v:02X}"),
            Self::InvalidUtf8 => f.write_str("QPK1 text field is not UTF-8"),
            Self::InvalidGmstData => f.write_str("invalid embedded GMS1 GameSettings table"),
            Self::TooManyRecords => f.write_str("QPK1 record count exceeds u32"),
            Self::InvalidWriterInput => f.write_str("invalid QPK1 writer input"),
            Self::DuplicateMessage(id) => write!(f, "duplicate QPK1 message FormID {id:08X}"),
        }
    }
}

impl std::error::Error for QpackError {}

#[inline]
fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

#[inline]
fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[inline]
fn read_u64(bytes: &[u8], at: usize) -> Option<u64> {
    let b = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

#[inline]
fn slice_at(bytes: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    bytes.get(at..at.checked_add(len)?)
}

#[inline]
fn push_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
#[inline]
fn push_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
#[inline]
fn write_u32(out: &mut [u8], at: usize, value: u32) -> Result<(), QpackError> {
    let target = out.get_mut(at..at.checked_add(4).ok_or(QpackError::OffsetOverflow)?)
        .ok_or(QpackError::Truncated)?;
    target.copy_from_slice(&value.to_le_bytes());
    Ok(())
}
#[inline]
fn push_u64(out: &mut Vec<u8>, value: u64) { out.extend_from_slice(&value.to_le_bytes()); }

fn u32_len(len: usize) -> Result<u32, QpackError> {
    u32::try_from(len).map_err(|_| QpackError::TooManyRecords)
}

/// One raw script-local pair from the original SLSD and SCVR subrecords.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QpackLocal {
    pub slsd: Vec<u8>,
    pub scvr: Vec<u8>,
}

impl QpackLocal {
    pub fn new(slsd: Vec<u8>, scvr: Vec<u8>) -> Self { Self { slsd, scvr } }
}

/// Portable representation of one ordered SCRO or SCRV table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QpackReference {
    pub form_id: Option<u32>,
    pub variable_id: Option<u32>,
}

impl From<ScriptReference> for QpackReference {
    fn from(reference: ScriptReference) -> Self {
        Self { form_id: reference.form_id, variable_id: reference.variable_id }
    }
}

/// Owned script input accepted by QpackWriter. `schr` is retained verbatim;
/// execution uses the decoded locals, references and SCDA bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct QpackScript {
    pub form_id: u32,
    pub schr: Vec<u8>,
    pub code: Vec<u8>,
    pub references: Vec<QpackReference>,
    pub locals: Vec<QpackLocal>,
}

impl QpackScript {
    pub fn new(form_id: u32, schr: Vec<u8>, code: Vec<u8>) -> Self {
        Self { form_id, schr, code, references: Vec::new(), locals: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct QpackStageScript {
    pub stage: u16,
    pub conditioned: bool,
    pub script: QpackScript,
}

/// One QUST entry. A load error is preserved so `run_all` reports that quest
/// without aborting the rest of the pack.
#[derive(Debug, Clone, PartialEq)]
pub struct QpackQuest {
    pub quest_id: u32,
    pub editor_id: String,
    pub start_game_enabled: bool,
    pub processing_delay: f32,
    pub stages: Vec<u16>,
    pub objectives: Vec<u32>,
    pub quest_script: Option<QpackScript>,
    pub result_scripts: Vec<QpackStageScript>,
    pub load_error: Option<String>,
}

impl QpackQuest {
    pub fn new(quest_id: u32, editor_id: impl Into<String>) -> Self {
        Self {
            quest_id,
            editor_id: editor_id.into(),
            start_game_enabled: false,
            processing_delay: 5.0,
            stages: Vec::new(),
            objectives: Vec::new(),
            quest_script: None,
            result_scripts: Vec::new(),
            load_error: None,
        }
    }
}

/// One INFO response and its optional Begin/End result scripts.
#[derive(Debug, Clone, PartialEq)]
pub struct QpackInfo {
    pub info_id: u32,
    pub dial_id: u32,
    pub quest_id: u32,
    pub begin_script: Option<QpackScript>,
    pub end_script: Option<QpackScript>,
}

/// One REPU record, kept in its native DATA float representation.
#[derive(Debug, Clone, PartialEq)]
pub struct QpackReputation {
    pub form_id: u32,
    pub editor_id: String,
    pub data: f32,
}
#[derive(Debug, Clone)]
struct QpackMessageOwned {
    form_id: u32,
    title: String,
    text: String,
    flags: u32,
    display_time: u32,
    icon_path: String,
}
#[derive(Debug, Default)]
pub struct QpackWriter {
    quests: Vec<QpackQuest>,
    infos: Vec<QpackInfo>,
    globals: Vec<(u32, f64)>,
    metadata: Vec<FormMetadata>,
    facts: Vec<(u32, [u8; 12])>,
    npcs: Vec<(u32, [u8; 8])>,
    world_refs: Vec<WorldRefEntry>,
    world_cells: Vec<WorldCellEntry>,
    named_globals: Vec<(u32, String)>,
    reputations: Vec<QpackReputation>,
    gmst_blob: Vec<u8>,
    messages: Vec<QpackMessageOwned>,
    quest_names: Vec<(u32, String)>,
    objective_texts: Vec<(u32, u32, String)>,
    actor_base_levels: Vec<(u32, i16)>,
}

impl QpackWriter {
    pub fn new() -> Self { Self::default() }

    pub fn add_quest(&mut self, quest: QpackQuest) -> Result<(), QpackError> {
        if quest.quest_id == 0 { return Err(QpackError::InvalidWriterInput); }
        self.quests.push(quest);
        Ok(())
    }

    /// Add one INFO response. Embedded script blobs use the INFO FormID as
    /// their script identity; an INFO with no Begin or End bytecode is omitted.
    pub fn add_info(
        &mut self,
        info_id: u32,
        dial_id: u32,
        quest_id: u32,
        begin_script: Option<QpackScript>,
        end_script: Option<QpackScript>,
    ) -> Result<(), QpackError> {
        if info_id == 0 || dial_id == 0 || quest_id == 0
            || (begin_script.is_none() && end_script.is_none())
            || begin_script.as_ref().is_some_and(|script| script.form_id != info_id)
            || end_script.as_ref().is_some_and(|script| script.form_id != info_id)
        {
            return Err(QpackError::InvalidWriterInput);
        }
        self.infos.push(QpackInfo { info_id, dial_id, quest_id, begin_script, end_script });
        Ok(())
    }

    pub fn add_global(&mut self, form_id: u32, value: f64) -> Result<(), QpackError> {
        if form_id == 0 { return Err(QpackError::InvalidWriterInput); }
        self.globals.push((form_id, value));
        Ok(())
    }
    /// Attach the editor ID for a GLOB already added with `add_global`.
    pub fn add_global_editor_id(&mut self, form_id: u32, editor_id: impl Into<String>) -> Result<(), QpackError> {
        let editor_id = editor_id.into();
        if form_id == 0 || editor_id.is_empty() || editor_id.len() > u16::MAX as usize {
            return Err(QpackError::InvalidWriterInput);
        }
        self.named_globals.push((form_id, editor_id));
        Ok(())
    }
    /// Add one FalloutNV REPU record. DATA is the record's float32 value.
    pub fn add_reputation(
        &mut self,
        form_id: u32,
        editor_id: impl Into<String>,
        data: f32,
    ) -> Result<(), QpackError> {
        let editor_id = editor_id.into();
        if form_id == 0 || editor_id.is_empty() || editor_id.len() > u16::MAX as usize {
            return Err(QpackError::InvalidWriterInput);
        }
        self.reputations.push(QpackReputation { form_id, editor_id, data });
        Ok(())
    }
    /// Add one NPC_ base FormID and its ACBS level for GetLevel.
    /// Rows are sorted and checked for duplicate FormIDs during finish.
    pub fn add_actor_base_level(&mut self, base_form_id: u32, level: i16) -> Result<(), QpackError> {
        if base_form_id == 0 { return Err(QpackError::InvalidWriterInput); }
        self.actor_base_levels.push((base_form_id, level));
        Ok(())
    }
    /// Embed the complete GMS1 table produced by fnv-bake's GMST merger.
    /// An empty slice means that this writer intentionally carries no GMSTs.
    pub fn set_gmst_blob(&mut self, bytes: &[u8]) -> Result<(), QpackError> {
        if !bytes.is_empty() { validate_gms1(bytes)?; }
        self.gmst_blob.clear();
        self.gmst_blob.extend_from_slice(bytes);
        Ok(())
    }

    pub fn add_form_metadata(&mut self, metadata: FormMetadata) -> Result<(), QpackError> {
        if metadata.form_id == 0 { return Err(QpackError::InvalidWriterInput); }
        self.metadata.push(metadata);
        Ok(())
    }

    /// Add one already-parsed 12-byte FACT/XNAM record.
    pub fn add_fact_xnam(&mut self, faction: u32, xnam: &[u8]) -> Result<(), QpackError> {
        if faction == 0 || xnam.len() != 12 || read_u32(xnam, 0).unwrap_or(0) == 0 {
            return Err(QpackError::InvalidWriterInput);
        }
        let mut bytes = [0u8; 12];
        bytes.copy_from_slice(xnam);
        self.facts.push((faction, bytes));
        Ok(())
    }

    /// Add one already-parsed 8-byte NPC_/SNAM record.
    pub fn add_npc_snam(&mut self, npc_base: u32, snam: &[u8]) -> Result<(), QpackError> {
        if npc_base == 0 || snam.len() != 8 || read_u32(snam, 0).unwrap_or(0) == 0 {
            return Err(QpackError::InvalidWriterInput);
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(snam);
        self.npcs.push((npc_base, bytes));
        Ok(())
    }

    pub fn add_world_reference(&mut self, entry: WorldRefEntry) -> Result<(), QpackError> {
        if entry.form_id() == 0 { return Err(QpackError::InvalidWriterInput); }
        self.world_refs.push(entry);
        Ok(())
    }

    pub fn add_world_cell(&mut self, entry: WorldCellEntry) -> Result<(), QpackError> {
        if entry.form_id() == 0 || entry.editor_id().len() > u16::MAX as usize {
            return Err(QpackError::InvalidWriterInput);
        }
        self.world_cells.push(entry);
        Ok(())
    }
    pub fn add_message(
        &mut self,
        form_id: u32,
        title: &str,
        text: &str,
        flags: u32,
        display_time: u32,
        icon_path: &str,
    ) -> Result<(), QpackError> {
        if form_id == 0 { return Err(QpackError::InvalidWriterInput); }
        if self.messages.iter().any(|message| message.form_id == form_id) {
            return Err(QpackError::DuplicateMessage(form_id));
        }
        self.messages.push(QpackMessageOwned {
            form_id,
            title: title.to_owned(),
            text: text.to_owned(),
            flags,
            display_time,
            icon_path: icon_path.to_owned(),
        });
        Ok(())
    }
    /// Set or replace a QUST FULL string. The last call for a FormID wins.
    pub fn set_quest_name(&mut self, quest_id: u32, name: &str) -> Result<(), QpackError> {
        if quest_id == 0 { return Err(QpackError::InvalidWriterInput); }
        if let Some((_, current)) = self.quest_names.iter_mut().find(|entry| entry.0 == quest_id) {
            current.clear();
            current.push_str(name);
        } else {
            self.quest_names.push((quest_id, name.to_owned()));
        }
        Ok(())
    }
    /// Add or replace one QOBJ NNAM string. The last call for a key wins.
    pub fn add_objective_text(
        &mut self,
        quest_id: u32,
        objective_index: u32,
        text: &str,
    ) -> Result<(), QpackError> {
        if quest_id == 0 { return Err(QpackError::InvalidWriterInput); }
        if let Some((_, _, current)) = self.objective_texts.iter_mut()
            .find(|entry| entry.0 == quest_id && entry.1 == objective_index)
        {
            current.clear();
            current.push_str(text);
        } else {
            self.objective_texts.push((quest_id, objective_index, text.to_owned()));
        }
        Ok(())
    }
    /// Encode the complete portable pack. Tables with ID keys are sorted so
    /// the zero-copy reader can use binary search and validate monotonic spans.
    fn finish_v3(&mut self) -> Result<Vec<u8>, QpackError> {
        self.globals.sort_by_key(|entry| entry.0);
        self.metadata.sort_by_key(|entry| entry.form_id);
        self.infos.sort_by_key(|entry| entry.info_id);
        self.globals.dedup_by_key(|entry| entry.0);
        self.metadata.dedup_by_key(|entry| entry.form_id);
        if self.infos.windows(2).any(|w| w[0].info_id == w[1].info_id) {
            return Err(QpackError::InvalidWriterInput);
        }

        let quest_count = u32_len(self.quests.len())?;
        let global_count = u32_len(self.globals.len())?;
        let metadata_count = u32_len(self.metadata.len())?;
        let fact_count = u32_len(self.facts.len())?;
        let npc_count = u32_len(self.npcs.len())?;
        let info_count = u32_len(self.infos.len())?;
        // c-118 (GPT 39-A): world tables, sorted, unique
        self.world_refs.sort_unstable_by_key(WorldRefEntry::form_id);
        self.world_cells.sort_unstable_by_key(WorldCellEntry::form_id);
        if self.world_refs.windows(2).any(|w| w[0].form_id() == w[1].form_id())
            || self.world_cells.windows(2).any(|w| w[0].form_id() == w[1].form_id())
        { return Err(QpackError::InvalidWriterInput); }
        let world_ref_count = u32_len(self.world_refs.len())?;
        let world_cell_count = u32_len(self.world_cells.len())?;
        let quest_index_at = QPK_V3_HEADER_SIZE;
        let globals_at = quest_index_at.checked_add(self.quests.len().checked_mul(QUEST_INDEX_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let metadata_at = globals_at.checked_add(self.globals.len().checked_mul(GLOBAL_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let facts_at = metadata_at.checked_add(self.metadata.len().checked_mul(METADATA_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let npcs_at = facts_at.checked_add(self.facts.len().checked_mul(FACT_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let world_refs_at = npcs_at.checked_add(self.npcs.len().checked_mul(NPC_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let world_cells_at = world_refs_at.checked_add(self.world_refs.len().checked_mul(WORLD_REF_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let cell_names_at = world_cells_at.checked_add(self.world_cells.len().checked_mul(WORLD_CELL_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let cell_names_len = self.world_cells.iter().try_fold(0usize, |t, c| t.checked_add(c.editor_id().len()).ok_or(QpackError::OffsetOverflow))?;
        let info_index_at = cell_names_at.checked_add(cell_names_len).ok_or(QpackError::OffsetOverflow)?;
        let blobs_at = info_index_at.checked_add(self.infos.len().checked_mul(INFO_INDEX_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;

        let mut index_records = Vec::<(u32, u32, u32)>::with_capacity(self.quests.len());
        let mut blobs = Vec::new();
        for quest in &self.quests {
            let blob = encode_quest_blob(quest)?;
            let offset = blobs_at.checked_add(blobs.len()).ok_or(QpackError::OffsetOverflow)?;
            index_records.push((quest.quest_id, u32_len(offset)?, u32_len(blob.len())?));
            blobs.extend_from_slice(&blob);
        }

        // INFO rows refer to script blobs appended after all QUST blobs.
        // Each (offset,length) pair is either (0,0) or a complete script blob.
        let mut info_index_records = Vec::with_capacity(self.infos.len());
        let mut info_blobs = Vec::new();
        for info in &self.infos {
            let mut begin_span = (0u32, 0u32);
            let mut end_span = (0u32, 0u32);
            if let Some(script) = &info.begin_script {
                let mut blob = Vec::new();
                encode_script_blob(script, &mut blob)?;
                let offset = blobs_at.checked_add(blobs.len()).and_then(|v| v.checked_add(info_blobs.len())).ok_or(QpackError::OffsetOverflow)?;
                begin_span = (u32_len(offset)?, u32_len(blob.len())?);
                info_blobs.extend_from_slice(&blob);
            }
            if let Some(script) = &info.end_script {
                let mut blob = Vec::new();
                encode_script_blob(script, &mut blob)?;
                let offset = blobs_at.checked_add(blobs.len()).and_then(|v| v.checked_add(info_blobs.len())).ok_or(QpackError::OffsetOverflow)?;
                end_span = (u32_len(offset)?, u32_len(blob.len())?);
                info_blobs.extend_from_slice(&blob);
            }
            info_index_records.push((info.info_id, info.dial_id, info.quest_id,
                begin_span.0, begin_span.1, end_span.0, end_span.1));
        }

        let total_len = blobs_at.checked_add(blobs.len()).and_then(|v| v.checked_add(info_blobs.len())).ok_or(QpackError::OffsetOverflow)?;
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(b"QPK1");
        push_u16(&mut out, QPK_VERSION_V3);
        push_u16(&mut out, QPK_V3_HEADER_SIZE as u16);
        for count in [quest_count, global_count, metadata_count, fact_count, npc_count, world_ref_count, world_cell_count] { push_u32(&mut out, count); }
        for offset in [quest_index_at, globals_at, metadata_at, facts_at, npcs_at, world_refs_at, world_cells_at, blobs_at] { push_u32(&mut out, u32_len(offset)?); }
        push_u32(&mut out, u32_len(total_len)?);
        push_u32(&mut out, info_count);
        push_u32(&mut out, u32_len(info_index_at)?);

        for (quest_id, offset, len) in index_records {
            push_u32(&mut out, quest_id);
            push_u32(&mut out, offset);
            push_u32(&mut out, len);
            push_u32(&mut out, 0);
        }
        for (form_id, value) in &self.globals {
            push_u32(&mut out, *form_id);
            push_u64(&mut out, value.to_bits());
        }
        for metadata in &self.metadata {
            push_u32(&mut out, metadata.form_id);
            out.push(metadata.form_type);
            let flags = u8::from(metadata.has_script)
                | (u8::from(metadata.container_can_hold) << 1)
                | (u8::from(metadata.has_inventory) << 2)
                | (u8::from(metadata.virtual_e8_accepts) << 3)
                | (u8::from(metadata.rtti_target_11) << 4)
                | (u8::from(metadata.rtti_target_31) << 5);
            out.push(flags);
            push_u16(&mut out, 0);
            push_u32(&mut out, metadata.unit_weight.to_bits());
            push_u32(&mut out, metadata.unit_value as u32);
        }
        for (faction, xnam) in &self.facts {
            push_u32(&mut out, *faction);
            out.extend_from_slice(xnam);
        }
        for (npc, snam) in &self.npcs {
            push_u32(&mut out, *npc);
            out.extend_from_slice(snam);
        }
        for entry in &self.world_refs { out.extend_from_slice(&entry.to_pack_bytes()); }
        // CELL rows: id, worldspace, flags, reserved, name length, absolute name offset
        let mut name_offset = cell_names_at;
        for cell in &self.world_cells {
            let name = cell.editor_id().as_bytes();
            push_u32(&mut out, cell.form_id());
            push_u32(&mut out, cell.worldspace_id());
            out.push(cell.flags());
            out.push(0);
            push_u16(&mut out, u16::try_from(name.len()).map_err(|_| QpackError::InvalidWriterInput)?);
            push_u32(&mut out, u32_len(name_offset)?);
            name_offset = name_offset.checked_add(name.len()).ok_or(QpackError::OffsetOverflow)?;
        }
        for cell in &self.world_cells { out.extend_from_slice(cell.editor_id().as_bytes()); }
        for (info_id, dial_id, quest_id, begin_at, begin_len, end_at, end_len) in info_index_records {
            for value in [info_id, dial_id, quest_id, begin_at, begin_len, end_at, end_len] {
                push_u32(&mut out, value);
            }
        }
        out.extend_from_slice(&blobs);
        out.extend_from_slice(&info_blobs);
        if out.len() != total_len { return Err(QpackError::LengthMismatch); }
        Ok(out)
    }

    /// Encode QPK v4 by inserting the new runtime tables after the INFO index
    /// and before the existing QUST/INFO blobs. Existing v3 offsets are moved
    /// mechanically; the v3 serializer above remains the single source of
    /// truth for the legacy tables and script encodings.
    pub fn finish(mut self) -> Result<Vec<u8>, QpackError> {
        let needs_v6 = !self.actor_base_levels.is_empty();
        let needs_v5 = !self.messages.is_empty()
            || !self.quest_names.is_empty()
            || !self.objective_texts.is_empty();
        let v4 = self.finish_v4()?;
        if !needs_v5 && !needs_v6 { return Ok(v4); }
        self.messages.sort_by_key(|entry| entry.form_id);
        self.quest_names.sort_by_key(|entry| entry.0);
        self.objective_texts.sort_by_key(|entry| (entry.0, entry.1));
        let v5 = self.finish_v5(&v4)?;
        if needs_v6 { self.finish_v6(&v5) } else { Ok(v5) }
    }
    fn finish_v4(&mut self) -> Result<Vec<u8>, QpackError> {
        self.named_globals.sort_by_key(|entry| entry.0);
        self.reputations.sort_by_key(|entry| entry.form_id);
        if self.named_globals.windows(2).any(|w| w[0].0 == w[1].0)
            || self.reputations.windows(2).any(|w| w[0].form_id == w[1].form_id)
        {
            return Err(QpackError::InvalidWriterInput);
        }
        for (id, _) in &self.named_globals {
            if !self.globals.iter().any(|entry| entry.0 == *id) {
                return Err(QpackError::InvalidWriterInput);
            }
        }

        let v3 = self.finish_v3()?;
        let info_count = read_u32(&v3, 72).ok_or(QpackError::Truncated)? as usize;
        let info_index_v3 = read_u32(&v3, 76).ok_or(QpackError::Truncated)? as usize;
        let blobs_v3 = read_u32(&v3, 64).ok_or(QpackError::Truncated)? as usize;
        if blobs_v3 != info_index_v3.checked_add(info_count.checked_mul(INFO_INDEX_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)? {
            return Err(QpackError::BadHeader);
        }

        let named_global_count = u32_len(self.named_globals.len())?;
        let reputation_count = u32_len(self.reputations.len())?;
        let named_globals_at = blobs_v3.checked_add(QPK_HEADER_SIZE - QPK_V3_HEADER_SIZE).ok_or(QpackError::OffsetOverflow)?;
        let reputations_at = named_globals_at.checked_add(self.named_globals.len().checked_mul(NAMED_GLOBAL_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let name_pool_at = reputations_at.checked_add(self.reputations.len().checked_mul(REPUTATION_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;

        let mut name_pool = Vec::new();
        let mut named_rows = Vec::with_capacity(self.named_globals.len() * NAMED_GLOBAL_SIZE);
        for (form_id, editor_id) in &self.named_globals {
            let name_at = name_pool_at.checked_add(name_pool.len()).ok_or(QpackError::OffsetOverflow)?;
            push_u32(&mut named_rows, *form_id);
            push_u32(&mut named_rows, u32_len(name_at)?);
            push_u16(&mut named_rows, u16::try_from(editor_id.len()).map_err(|_| QpackError::InvalidWriterInput)?);
            push_u16(&mut named_rows, 0);
            name_pool.extend_from_slice(editor_id.as_bytes());
        }
        let mut reputation_rows = Vec::with_capacity(self.reputations.len() * REPUTATION_SIZE);
        for entry in &self.reputations {
            let name_at = name_pool_at.checked_add(name_pool.len()).ok_or(QpackError::OffsetOverflow)?;
            push_u32(&mut reputation_rows, entry.form_id);
            push_u32(&mut reputation_rows, entry.data.to_bits());
            push_u32(&mut reputation_rows, u32_len(name_at)?);
            push_u16(&mut reputation_rows, u16::try_from(entry.editor_id.len()).map_err(|_| QpackError::InvalidWriterInput)?);
            push_u16(&mut reputation_rows, 0);
            name_pool.extend_from_slice(entry.editor_id.as_bytes());
        }
        let gmst_at = name_pool_at.checked_add(name_pool.len()).ok_or(QpackError::OffsetOverflow)?;
        let gmst_len = self.gmst_blob.len();
        let new_blobs_at = gmst_at.checked_add(gmst_len).ok_or(QpackError::OffsetOverflow)?;
        let extension_len = new_blobs_at.checked_sub(named_globals_at).ok_or(QpackError::OffsetOverflow)?;
        let shift = (QPK_HEADER_SIZE - QPK_V3_HEADER_SIZE).checked_add(extension_len).ok_or(QpackError::OffsetOverflow)?;
        let total_len = v3.len().checked_add(shift).ok_or(QpackError::OffsetOverflow)?;

        let mut extension = Vec::with_capacity(extension_len);
        extension.extend_from_slice(&named_rows);
        extension.extend_from_slice(&reputation_rows);
        extension.extend_from_slice(&name_pool);
        extension.extend_from_slice(&self.gmst_blob);
        if extension.len() != extension_len { return Err(QpackError::LengthMismatch); }

        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(&v3[..QPK_V3_HEADER_SIZE]);
        out[4..6].copy_from_slice(&QPK_VERSION.to_le_bytes());
        out[6..8].copy_from_slice(&(QPK_HEADER_SIZE as u16).to_le_bytes());
        for at in [36usize, 40, 44, 48, 52, 56, 60] {
            let old = read_u32(&v3, at).ok_or(QpackError::Truncated)? as usize;
            write_u32(&mut out, at, u32_len(old.checked_add(QPK_HEADER_SIZE - QPK_V3_HEADER_SIZE).ok_or(QpackError::OffsetOverflow)?)?)?;
        }
        write_u32(&mut out, 64, u32_len(new_blobs_at)?)?;
        write_u32(&mut out, 68, u32_len(total_len)?)?;
        write_u32(&mut out, 72, u32_len(info_count)?)?;
        write_u32(&mut out, 76, u32_len(info_index_v3 + QPK_HEADER_SIZE - QPK_V3_HEADER_SIZE)?)?;
        push_u32(&mut out, named_global_count);
        push_u32(&mut out, u32_len(named_globals_at)?);
        push_u32(&mut out, reputation_count);
        push_u32(&mut out, u32_len(reputations_at)?);
        push_u32(&mut out, u32_len(name_pool_at)?);
        push_u32(&mut out, u32_len(gmst_at)?);
        push_u32(&mut out, u32_len(gmst_len)?);
        out.extend_from_slice(&v3[QPK_V3_HEADER_SIZE..blobs_v3]);
        out.extend_from_slice(&extension);
        out.extend_from_slice(&v3[blobs_v3..]);
        if out.len() != total_len { return Err(QpackError::LengthMismatch); }

        // Absolute offsets embedded in the legacy rows move with the inserted
        // header and extension. Cell-name strings move only with the header.
        let quest_count = read_u32(&out, 8).ok_or(QpackError::Truncated)? as usize;
        let quest_index_at = read_u32(&out, 36).ok_or(QpackError::Truncated)? as usize;
        for index in 0..quest_count {
            let at = quest_index_at + index * QUEST_INDEX_SIZE + 4;
            let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
            write_u32(&mut out, at, u32_len(old.checked_add(shift).ok_or(QpackError::OffsetOverflow)?)?)?;
        }
        let world_cell_count = read_u32(&out, 32).ok_or(QpackError::Truncated)? as usize;
        let world_cells_at = read_u32(&out, 60).ok_or(QpackError::Truncated)? as usize;
        for index in 0..world_cell_count {
            let at = world_cells_at + index * WORLD_CELL_SIZE + 12;
            let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
            write_u32(&mut out, at, u32_len(old.checked_add(QPK_HEADER_SIZE - QPK_V3_HEADER_SIZE).ok_or(QpackError::OffsetOverflow)?)?)?;
        }
        let info_index_at = read_u32(&out, 76).ok_or(QpackError::Truncated)? as usize;
        for index in 0..info_count {
            let row = info_index_at + index * INFO_INDEX_SIZE;
            for field in [12usize, 20] {
                let at = row + field;
                let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
                if old != 0 {
                    write_u32(&mut out, at, u32_len(old.checked_add(shift).ok_or(QpackError::OffsetOverflow)?)?)?;
                }
            }
        }
        Ok(out)
    }
    fn finish_v5(&self, v4: &[u8]) -> Result<Vec<u8>, QpackError> {
        if self.messages.windows(2).any(|w| w[0].form_id == w[1].form_id)
            || self.quest_names.windows(2).any(|w| w[0].0 == w[1].0)
            || self.objective_texts.windows(2).any(|w| (w[0].0, w[0].1) == (w[1].0, w[1].1))
        { return Err(QpackError::InvalidWriterInput); }
        let old_gmst_at = read_u32(v4, 100).ok_or(QpackError::Truncated)? as usize;
        let old_blobs_at = read_u32(v4, 64).ok_or(QpackError::Truncated)? as usize;
        if old_gmst_at < QPK_HEADER_SIZE || old_gmst_at > old_blobs_at || old_blobs_at > v4.len() {
            return Err(QpackError::BadHeader);
        }
        let header_shift = QPK_V5_HEADER_SIZE - QPK_HEADER_SIZE;
        let pool_at = old_gmst_at.checked_add(header_shift).ok_or(QpackError::OffsetOverflow)?;
        let mut pool = Vec::new();
        let mut message_rows = Vec::with_capacity(self.messages.len().checked_mul(MESSAGE_SIZE).ok_or(QpackError::OffsetOverflow)?);
        let mut quest_rows = Vec::with_capacity(self.quest_names.len().checked_mul(QUEST_NAME_SIZE).ok_or(QpackError::OffsetOverflow)?);
        let mut objective_rows = Vec::with_capacity(self.objective_texts.len().checked_mul(OBJECTIVE_TEXT_SIZE).ok_or(QpackError::OffsetOverflow)?);
        for entry in &self.messages {
            let (title_at, title_len) = append_v5_text(&mut pool, pool_at, &entry.title)?;
            let (text_at, text_len) = append_v5_text(&mut pool, pool_at, &entry.text)?;
            let (icon_at, icon_len) = append_v5_text(&mut pool, pool_at, &entry.icon_path)?;
            push_u32(&mut message_rows, entry.form_id);
            push_u32(&mut message_rows, entry.flags);
            push_u32(&mut message_rows, entry.display_time);
            push_u32(&mut message_rows, title_at);
            push_u32(&mut message_rows, title_len);
            push_u32(&mut message_rows, text_at);
            push_u32(&mut message_rows, text_len);
            push_u32(&mut message_rows, icon_at);
            push_u32(&mut message_rows, icon_len);
        }
        for (quest_id, name) in &self.quest_names {
            let (name_at, name_len) = append_v5_text(&mut pool, pool_at, name)?;
            push_u32(&mut quest_rows, *quest_id);
            push_u32(&mut quest_rows, name_at);
            push_u32(&mut quest_rows, name_len);
        }
        for (quest_id, objective_index, text) in &self.objective_texts {
            let (text_at, text_len) = append_v5_text(&mut pool, pool_at, text)?;
            push_u32(&mut objective_rows, *quest_id);
            push_u32(&mut objective_rows, *objective_index);
            push_u32(&mut objective_rows, text_at);
            push_u32(&mut objective_rows, text_len);
        }
        let messages_at = pool_at.checked_add(pool.len()).ok_or(QpackError::OffsetOverflow)?;
        let quest_names_at = messages_at.checked_add(message_rows.len()).ok_or(QpackError::OffsetOverflow)?;
        let objective_texts_at = quest_names_at.checked_add(quest_rows.len()).ok_or(QpackError::OffsetOverflow)?;
        let new_gmst_at = objective_texts_at.checked_add(objective_rows.len()).ok_or(QpackError::OffsetOverflow)?;
        let extension_len = new_gmst_at.checked_sub(pool_at).ok_or(QpackError::OffsetOverflow)?;
        let tail_shift = header_shift.checked_add(extension_len).ok_or(QpackError::OffsetOverflow)?;
        let new_blobs_at = old_blobs_at.checked_add(tail_shift).ok_or(QpackError::OffsetOverflow)?;
        let total_len = v4.len().checked_add(tail_shift).ok_or(QpackError::OffsetOverflow)?;
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(&v4[..QPK_HEADER_SIZE]);
        push_u32(&mut out, u32_len(self.messages.len())?);
        push_u32(&mut out, u32_len(messages_at)?);
        push_u32(&mut out, u32_len(self.quest_names.len())?);
        push_u32(&mut out, u32_len(quest_names_at)?);
        push_u32(&mut out, u32_len(self.objective_texts.len())?);
        push_u32(&mut out, u32_len(objective_texts_at)?);
        out.extend_from_slice(&v4[QPK_HEADER_SIZE..old_gmst_at]);
        out.extend_from_slice(&pool);
        out.extend_from_slice(&message_rows);
        out.extend_from_slice(&quest_rows);
        out.extend_from_slice(&objective_rows);
        out.extend_from_slice(&v4[old_gmst_at..]);
        if out.len() != total_len { return Err(QpackError::LengthMismatch); }
        out[4..6].copy_from_slice(&QPK_VERSION_V5.to_le_bytes());
        out[6..8].copy_from_slice(&(QPK_V5_HEADER_SIZE as u16).to_le_bytes());
        for at in [36usize, 40, 44, 48, 52, 56, 60, 76, 84, 92, 96] {
            let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
            write_u32(&mut out, at, u32_len(old.checked_add(header_shift).ok_or(QpackError::OffsetOverflow)?)?)?;
        }
        write_u32(&mut out, 64, u32_len(new_blobs_at)?)?;
        write_u32(&mut out, 68, u32_len(total_len)?)?;
        write_u32(&mut out, 100, u32_len(new_gmst_at)?)?;
        let quest_count = read_u32(&out, 8).ok_or(QpackError::Truncated)? as usize;
        let quest_index_at = read_u32(&out, 36).ok_or(QpackError::Truncated)? as usize;
        for index in 0..quest_count {
            let at = quest_index_at + index * QUEST_INDEX_SIZE + 4;
            let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
            write_u32(&mut out, at, u32_len(old.checked_add(tail_shift).ok_or(QpackError::OffsetOverflow)?)?)?;
        }
        let info_count = read_u32(&out, 72).ok_or(QpackError::Truncated)? as usize;
        let info_index_at = read_u32(&out, 76).ok_or(QpackError::Truncated)? as usize;
        for index in 0..info_count {
            let row = info_index_at + index * INFO_INDEX_SIZE;
            for field in [12usize, 20] {
                let at = row + field;
                let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
                if old != 0 {
                    write_u32(&mut out, at, u32_len(old.checked_add(tail_shift).ok_or(QpackError::OffsetOverflow)?)?)?;
                }
            }
        }
        let world_cell_count = read_u32(&out, 32).ok_or(QpackError::Truncated)? as usize;
        let world_cells_at = read_u32(&out, 60).ok_or(QpackError::Truncated)? as usize;
        for index in 0..world_cell_count {
            let at = world_cells_at + index * WORLD_CELL_SIZE + 12;
            let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
            write_u32(&mut out, at, u32_len(old.checked_add(header_shift).ok_or(QpackError::OffsetOverflow)?)?)?;
        }
        let named_global_count = read_u32(&out, 80).ok_or(QpackError::Truncated)? as usize;
        let named_globals_at = read_u32(&out, 84).ok_or(QpackError::Truncated)? as usize;
        for index in 0..named_global_count {
            let at = named_globals_at + index * NAMED_GLOBAL_SIZE + 4;
            let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
            write_u32(&mut out, at, u32_len(old.checked_add(header_shift).ok_or(QpackError::OffsetOverflow)?)?)?;
        }
        let reputation_count = read_u32(&out, 88).ok_or(QpackError::Truncated)? as usize;
        let reputations_at = read_u32(&out, 92).ok_or(QpackError::Truncated)? as usize;
        for index in 0..reputation_count {
            let at = reputations_at + index * REPUTATION_SIZE + 8;
            let old = read_u32(&out, at).ok_or(QpackError::Truncated)? as usize;
            write_u32(&mut out, at, u32_len(old.checked_add(header_shift).ok_or(QpackError::OffsetOverflow)?)?)?;
        }
        Ok(out)
    }
    fn finish_v6(&mut self, v5: &[u8]) -> Result<Vec<u8>, QpackError> {
        self.actor_base_levels.sort_unstable_by_key(|entry| entry.0);
        if self.actor_base_levels.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(QpackError::InvalidWriterInput);
        }
        let count = u32_len(self.actor_base_levels.len())?;
        let table_at = v5.len();
        let rows_len = self.actor_base_levels.len()
            .checked_mul(ACTOR_BASE_LEVEL_SIZE)
            .ok_or(QpackError::OffsetOverflow)?;
        let footer_at = table_at.checked_add(rows_len).ok_or(QpackError::OffsetOverflow)?;
        let total_len = footer_at.checked_add(QPK_V6_FOOTER_SIZE).ok_or(QpackError::OffsetOverflow)?;
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(v5);
        for (form_id, level) in &self.actor_base_levels {
            push_u32(&mut out, *form_id);
            out.extend_from_slice(&level.to_le_bytes());
            push_u16(&mut out, 0);
        }
        out.extend_from_slice(b"ABLV");
        push_u32(&mut out, count);
        push_u32(&mut out, u32_len(table_at)?);
        if out.len() != total_len { return Err(QpackError::LengthMismatch); }
        out[4..6].copy_from_slice(&QPK_VERSION_V6.to_le_bytes());
        write_u32(&mut out, 68, u32_len(total_len)?)?;
        Ok(out)
    }
}
fn append_v5_text(pool: &mut Vec<u8>, pool_at: usize, text: &str) -> Result<(u32, u32), QpackError> {
    let at = pool_at.checked_add(pool.len()).ok_or(QpackError::OffsetOverflow)?;
    let len = text.len();
    pool.extend_from_slice(text.as_bytes());
    Ok((u32_len(at)?, u32_len(len)?))
}
fn cmp_ascii_case_insensitive(left: &str, right: &str) -> core::cmp::Ordering {
    left.bytes().map(|b| b.to_ascii_lowercase())
        .cmp(right.bytes().map(|b| b.to_ascii_lowercase()))
}

/// Validate the embedded GMS1 blob using the same fixed-width format emitted
/// by tools/fnv-bake/src/gmst.rs. This keeps the Vita reader independent of the
/// PC-side `esm` dependency and does not allocate.
fn validate_gms1(bytes: &[u8]) -> Result<(), QpackError> {
    if bytes.len() < GMS1_HEADER_SIZE || bytes.get(..4) != Some(&b"GMS1"[..])
        || read_u16(bytes, 4) != Some(1) || read_u16(bytes, 6) != Some(GMS1_ENTRY_SIZE as u16)
    { return Err(QpackError::InvalidGmstData); }
    let count = read_u32(bytes, 8).ok_or(QpackError::InvalidGmstData)? as usize;
    let pool_len = read_u32(bytes, 12).ok_or(QpackError::InvalidGmstData)? as usize;
    let pool_at = GMS1_HEADER_SIZE.checked_add(count.checked_mul(GMS1_ENTRY_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
    if pool_at.checked_add(pool_len).ok_or(QpackError::OffsetOverflow)? != bytes.len() {
        return Err(QpackError::InvalidGmstData);
    }
    let pool = slice_at(bytes, pool_at, pool_len).ok_or(QpackError::InvalidGmstData)?;
    let mut previous: Option<&str> = None;
    for index in 0..count {
        let at = GMS1_HEADER_SIZE + index * GMS1_ENTRY_SIZE;
        let name_at = read_u32(bytes, at).ok_or(QpackError::InvalidGmstData)? as usize;
        let name_len = read_u32(bytes, at + 4).ok_or(QpackError::InvalidGmstData)? as usize;
        let kind = *bytes.get(at + 8).ok_or(QpackError::InvalidGmstData)?;
        if bytes.get(at + 9..at + 12) != Some(&[0, 0, 0][..]) { return Err(QpackError::InvalidGmstData); }
        let value_a = read_u32(bytes, at + 12).ok_or(QpackError::InvalidGmstData)? as usize;
        let value_b = read_u32(bytes, at + 16).ok_or(QpackError::InvalidGmstData)? as usize;
        let name_bytes = slice_at(pool, name_at, name_len).ok_or(QpackError::InvalidGmstData)?;
        if name_bytes.is_empty() { return Err(QpackError::InvalidGmstData); }
        let name = std::str::from_utf8(name_bytes).map_err(|_| QpackError::InvalidUtf8)?;
        let expected_kind = match name.as_bytes()[0].to_ascii_lowercase() {
            b's' => 1, b'f' => 2, b'i' => 3, b'b' => 4, _ => 5,
        };
        if kind != expected_kind || !matches!(kind, 1..=5) { return Err(QpackError::InvalidGmstData); }
        if previous.is_some_and(|prior| cmp_ascii_case_insensitive(prior, name) == core::cmp::Ordering::Greater) {
            return Err(QpackError::InvalidGmstData);
        }
        previous = Some(name);
        if kind == 1 {
            let value = slice_at(pool, value_a, value_b).ok_or(QpackError::InvalidGmstData)?;
            std::str::from_utf8(value).map_err(|_| QpackError::InvalidUtf8)?;
        } else if value_b != 0 {
            return Err(QpackError::InvalidGmstData);
        }
    }
    Ok(())
}

fn encode_script_blob(script: &QpackScript, out: &mut Vec<u8>) -> Result<(), QpackError> {
    if script.form_id == 0 { return Err(QpackError::InvalidWriterInput); }
    push_u32(out, script.form_id);
    push_u32(out, u32_len(script.schr.len())?);
    push_u32(out, u32_len(script.code.len())?);
    push_u32(out, u32_len(script.references.len())?);
    push_u32(out, u32_len(script.locals.len())?);
    out.extend_from_slice(&script.schr);
    out.extend_from_slice(&script.code);
    for reference in &script.references {
        let (kind, id) = match (reference.form_id, reference.variable_id) {
            (Some(id), None) => (1u8, id),
            (None, Some(id)) => (2u8, id),
            _ => return Err(QpackError::InvalidWriterInput),
        };
        out.push(kind);
        out.extend_from_slice(&[0, 0, 0]);
        push_u32(out, id);
    }
    for local in &script.locals {
        push_u32(out, u32_len(local.slsd.len())?);
        push_u32(out, u32_len(local.scvr.len())?);
        out.extend_from_slice(&local.slsd);
        out.extend_from_slice(&local.scvr);
    }
    Ok(())
}

fn encode_quest_blob(quest: &QpackQuest) -> Result<Vec<u8>, QpackError> {
    let editor = quest.editor_id.as_bytes();
    let error = quest.load_error.as_deref().unwrap_or("").as_bytes();
    let mut out = Vec::new();
    push_u32(&mut out, u32_len(editor.len())?);
    let flags = (quest.start_game_enabled as u32) | ((quest.quest_script.is_some() as u32) << 1);
    push_u32(&mut out, flags);
    push_u32(&mut out, u32_len(quest.stages.len())?);
    push_u32(&mut out, u32_len(quest.objectives.len())?);
    push_u32(&mut out, u32_len(quest.result_scripts.len())?);
    push_u32(&mut out, u32_len(error.len())?);
    out.extend_from_slice(editor);
    out.extend_from_slice(error);
    for stage in &quest.stages { push_u16(&mut out, *stage); }
    for objective in &quest.objectives { push_u32(&mut out, *objective); }
    if let Some(script) = &quest.quest_script {
        let mut blob = Vec::new();
        encode_script_blob(script, &mut blob)?;
        push_u32(&mut out, u32_len(blob.len())?);
        out.extend_from_slice(&blob);
    }
    for entry in &quest.result_scripts {
        push_u16(&mut out, entry.stage);
        out.push(u8::from(entry.conditioned));
        out.push(0);
        let mut blob = Vec::new();
        encode_script_blob(&entry.script, &mut blob)?;
        push_u32(&mut out, u32_len(blob.len())?);
        out.extend_from_slice(&blob);
    }
    let processing_delay = if quest.processing_delay == 0.0 { 5.0 } else { quest.processing_delay };
    out.extend_from_slice(&processing_delay.to_le_bytes());
    Ok(out)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QpackMessage<'a> {
    pub form_id: u32,
    pub title: &'a str,
    pub text: &'a str,
    pub flags: u32,
    pub display_time: u32,
    pub icon_path: &'a str,
}
/// Validated zero-copy view of the complete QPK1 file.
#[derive(Debug, Clone, Copy)]
pub struct Qpack<'a> {
    bytes: &'a [u8],
    version: u16,
    quest_count: usize,
    global_count: usize,
    metadata_count: usize,
    fact_count: usize,
    npc_count: usize,
    world_ref_count: usize,
    world_cell_count: usize,
    quest_index_at: usize,
    globals_at: usize,
    metadata_at: usize,
    facts_at: usize,
    npcs_at: usize,
    world_refs_at: usize,
    world_cells_at: usize,
    info_count: usize,
    info_index_at: usize,
    named_global_count: usize,
    named_globals_at: usize,
    reputation_count: usize,
    reputations_at: usize,
    name_pool_at: usize,
    gmst_at: usize,
    gmst_len: usize,
    message_count: usize,
    messages_at: usize,
    quest_name_count: usize,
    quest_names_at: usize,
    objective_text_count: usize,
    objective_texts_at: usize,
    actor_base_level_count: usize,
    actor_base_levels_at: usize,
    #[allow(dead_code)] // validated in parse; kept for future direct blob access
    blobs_at: usize,
}

impl<'a> Qpack<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, QpackError> {
        if bytes.len() < QPK_V2_HEADER_SIZE { return Err(QpackError::Truncated); }
        if bytes.get(0..4) != Some(&b"QPK1"[..]) { return Err(QpackError::BadMagic); }
        let version = read_u16(bytes, 4).ok_or(QpackError::Truncated)?;
        let header_size = match version {
            QPK_VERSION_V2 => QPK_V2_HEADER_SIZE,
            QPK_VERSION_V3 => QPK_V3_HEADER_SIZE,
            QPK_VERSION => QPK_HEADER_SIZE,
            QPK_VERSION_V5 => QPK_V5_HEADER_SIZE,
            // v6 retains the v5 header and stores its table locator at EOF.
            QPK_VERSION_V6 => QPK_V5_HEADER_SIZE,
            other => return Err(QpackError::UnsupportedVersion(other)),
        };
        if read_u16(bytes, 6) != Some(header_size as u16) || bytes.len() < header_size {
            return Err(QpackError::BadHeader);
        }
        // The first 72 bytes retain the QPK v2 fields; v3 adds INFO metadata;
        // v4 adds named GLOBs/REPU/GMS1; v5 adds text-table spans; v6 appends
        // actor-base levels and an ABLV trailer without moving v5 offsets.
        let counts = [8usize, 12, 16, 20, 24, 28, 32].map(|at| read_u32(bytes, at).unwrap_or(u32::MAX) as usize);
        let offsets = [36usize, 40, 44, 48, 52, 56, 60, 64].map(|at| read_u32(bytes, at).unwrap_or(u32::MAX) as usize);
        let total_len = read_u32(bytes, 68).ok_or(QpackError::Truncated)? as usize;
        if total_len != bytes.len() { return Err(QpackError::LengthMismatch); }
        let [quest_count, global_count, metadata_count, fact_count, npc_count, world_ref_count, world_cell_count] = counts;
        let [quest_index_at, globals_at, metadata_at, facts_at, npcs_at, world_refs_at, world_cells_at, blobs_at] = offsets;
        let (info_count, info_index_at) = if version >= QPK_VERSION_V3 {
            (read_u32(bytes, 72).ok_or(QpackError::Truncated)? as usize,
             read_u32(bytes, 76).ok_or(QpackError::Truncated)? as usize)
        } else {
            (0, blobs_at)
        };
        let (named_global_count, named_globals_at, reputation_count, reputations_at, name_pool_at, gmst_at, gmst_len) =
            if version == QPK_VERSION || version == QPK_VERSION_V5 || version == QPK_VERSION_V6 {
                (
                    read_u32(bytes, 80).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 84).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 88).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 92).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 96).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 100).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 104).ok_or(QpackError::Truncated)? as usize,
                )
            } else { (0, 0, 0, 0, 0, 0, 0) };
        let (message_count, messages_at, quest_name_count, quest_names_at, objective_text_count, objective_texts_at) =
            if version == QPK_VERSION_V5 || version == QPK_VERSION_V6 {
                (
                    read_u32(bytes, 108).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 112).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 116).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 120).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 124).ok_or(QpackError::Truncated)? as usize,
                    read_u32(bytes, 128).ok_or(QpackError::Truncated)? as usize,
                )
            } else { (0, 0, 0, 0, 0, 0) };
        let (actor_base_level_count, actor_base_levels_at) = if version == QPK_VERSION_V6 {
            let trailer_at = total_len.checked_sub(QPK_V6_FOOTER_SIZE).ok_or(QpackError::BadHeader)?;
            if bytes.get(trailer_at..trailer_at + 4) != Some(&b"ABLV"[..]) {
                return Err(QpackError::BadHeader);
            }
            (
                read_u32(bytes, trailer_at + 4).ok_or(QpackError::BadHeader)? as usize,
                read_u32(bytes, trailer_at + 8).ok_or(QpackError::BadHeader)? as usize,
            )
        } else {
            (0, total_len)
        };
        let expected_globals = quest_index_at.checked_add(quest_count.checked_mul(QUEST_INDEX_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let expected_metadata = globals_at.checked_add(global_count.checked_mul(GLOBAL_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let expected_facts = metadata_at.checked_add(metadata_count.checked_mul(METADATA_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let expected_npcs = facts_at.checked_add(fact_count.checked_mul(FACT_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let expected_world_refs = npcs_at.checked_add(npc_count.checked_mul(NPC_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let expected_world_cells = world_refs_at.checked_add(world_ref_count.checked_mul(WORLD_REF_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let cell_names_at = world_cells_at.checked_add(world_cell_count.checked_mul(WORLD_CELL_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let expected_info_end = info_index_at.checked_add(info_count.checked_mul(INFO_INDEX_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let info_layout_valid = match version {
            QPK_VERSION_V2 => info_index_at == blobs_at && info_count == 0,
            QPK_VERSION_V3 => blobs_at == expected_info_end,
            QPK_VERSION => {
                let expected_reputations = named_globals_at.checked_add(named_global_count.checked_mul(NAMED_GLOBAL_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
                let expected_pool = reputations_at.checked_add(reputation_count.checked_mul(REPUTATION_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
                let expected_blobs = gmst_at.checked_add(gmst_len).ok_or(QpackError::OffsetOverflow)?;
                named_globals_at == expected_info_end
                    && reputations_at == expected_reputations
                    && name_pool_at == expected_pool
                    && blobs_at == expected_blobs
                    && gmst_at >= name_pool_at
            }
            QPK_VERSION_V5 | QPK_VERSION_V6 => {
                let expected_reputations = named_globals_at.checked_add(named_global_count.checked_mul(NAMED_GLOBAL_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
                let expected_pool = reputations_at.checked_add(reputation_count.checked_mul(REPUTATION_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
                let expected_messages = messages_at.checked_add(message_count.checked_mul(MESSAGE_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
                let expected_quest_names = quest_names_at.checked_add(quest_name_count.checked_mul(QUEST_NAME_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
                let expected_objectives = objective_texts_at.checked_add(objective_text_count.checked_mul(OBJECTIVE_TEXT_SIZE).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
                let expected_blobs = gmst_at.checked_add(gmst_len).ok_or(QpackError::OffsetOverflow)?;
                named_globals_at == expected_info_end
                    && reputations_at == expected_reputations
                    && name_pool_at == expected_pool
                    && messages_at >= name_pool_at
                    && quest_names_at == expected_messages
                    && objective_texts_at == expected_quest_names
                    && gmst_at == expected_objectives
                    && blobs_at == expected_blobs
            }
            _ => false,
        };
        if quest_index_at != header_size || globals_at != expected_globals
            || metadata_at != expected_metadata || facts_at != expected_facts
            || npcs_at != expected_npcs || world_refs_at != expected_world_refs
            || world_cells_at != expected_world_cells || !info_layout_valid
            || cell_names_at > info_index_at || blobs_at > total_len
        { return Err(QpackError::BadHeader); }
        let pack = Self { bytes, version, quest_count, global_count, metadata_count, fact_count, npc_count,
            world_ref_count, world_cell_count, info_count,
            quest_index_at, globals_at, metadata_at, facts_at, npcs_at, world_refs_at, world_cells_at,
            named_global_count, named_globals_at, reputation_count, reputations_at, name_pool_at, gmst_at, gmst_len,
            message_count, messages_at, quest_name_count, quest_names_at, objective_text_count, objective_texts_at,
            actor_base_level_count, actor_base_levels_at,
            info_index_at, blobs_at };
        pack.validate_fixed_tables()?;
        let mut previous_end = blobs_at;
        for index in 0..quest_count {
            let at = quest_index_at + index * QUEST_INDEX_SIZE;
            let id = read_u32(bytes, at).ok_or(QpackError::Truncated)?;
            let offset = read_u32(bytes, at + 4).ok_or(QpackError::Truncated)? as usize;
            let len = read_u32(bytes, at + 8).ok_or(QpackError::Truncated)? as usize;
            if id == 0 || read_u32(bytes, at + 12) != Some(0) || offset < previous_end {
                return Err(QpackError::InvalidQuestIndex);
            }
            let blob = slice_at(bytes, offset, len).ok_or(QpackError::InvalidQuestIndex)?;
            let _ = QpackQuestView::parse(id, blob)?;
            previous_end = offset.checked_add(len).ok_or(QpackError::OffsetOverflow)?;
        }
        pack.validate_info_table(previous_end)?;
        pack.validate_actor_base_levels()?;
        Ok(pack)
    }

    fn validate_info_table(&self, quest_blobs_end: usize) -> Result<(), QpackError> {
        let mut previous_id = 0u32;
        let mut previous_blob_end = quest_blobs_end;
        for index in 0..self.info_count {
            let at = self.info_index_at + index * INFO_INDEX_SIZE;
            let info_id = read_u32(self.bytes, at).ok_or(QpackError::InvalidInfoIndex)?;
            let dial_id = read_u32(self.bytes, at + 4).ok_or(QpackError::InvalidInfoIndex)?;
            let quest_id = read_u32(self.bytes, at + 8).ok_or(QpackError::InvalidInfoIndex)?;
            if info_id == 0 || dial_id == 0 || quest_id == 0 || (index != 0 && info_id <= previous_id) {
                return Err(QpackError::InvalidInfoIndex);
            }
            let mut has_script = false;
            for (offset_at, len_at) in [(at + 12, at + 16), (at + 20, at + 24)] {
                let offset = read_u32(self.bytes, offset_at).ok_or(QpackError::InvalidInfoIndex)? as usize;
                let len = read_u32(self.bytes, len_at).ok_or(QpackError::InvalidInfoIndex)? as usize;
                match (offset, len) {
                    (0, 0) => {}
                    (0, _) | (_, 0) => return Err(QpackError::InvalidInfoIndex),
                    (offset, len) => {
                        if offset != previous_blob_end { return Err(QpackError::InvalidInfoIndex); }
                        let blob = slice_at(self.bytes, offset, len).ok_or(QpackError::InvalidInfoIndex)?;
                        let script = QpackScriptView::parse(blob)?;
                        if script.form_id != info_id { return Err(QpackError::InvalidInfoIndex); }
                        previous_blob_end = offset.checked_add(len).ok_or(QpackError::OffsetOverflow)?;
                        has_script = true;
                    }
                }
            }
            if !has_script { return Err(QpackError::InvalidInfoIndex); }
            previous_id = info_id;
        }
        let expected_end = if self.version == QPK_VERSION_V6 {
            self.actor_base_levels_at
        } else {
            self.bytes.len()
        };
        if previous_blob_end != expected_end { return Err(QpackError::LengthMismatch); }
        Ok(())
    }
    fn validate_actor_base_levels(&self) -> Result<(), QpackError> {
        if self.version != QPK_VERSION_V6 { return Ok(()); }
        let trailer_at = self.bytes.len().checked_sub(QPK_V6_FOOTER_SIZE).ok_or(QpackError::BadHeader)?;
        let rows_len = self.actor_base_level_count.checked_mul(ACTOR_BASE_LEVEL_SIZE)
            .ok_or(QpackError::OffsetOverflow)?;
        if self.actor_base_level_count == 0
            || self.actor_base_levels_at < self.blobs_at
            || self.actor_base_levels_at.checked_add(rows_len) != Some(trailer_at)
        {
            return Err(QpackError::BadHeader);
        }
        let mut previous = 0u32;
        for index in 0..self.actor_base_level_count {
            let at = self.actor_base_levels_at + index * ACTOR_BASE_LEVEL_SIZE;
            let form_id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            let _level = read_u16(self.bytes, at + 4).ok_or(QpackError::Truncated)?;
            if form_id == 0 || (index != 0 && form_id <= previous)
                || read_u16(self.bytes, at + 6) != Some(0)
            {
                return Err(QpackError::BadHeader);
            }
            previous = form_id;
        }
        Ok(())
    }
    pub const fn world_ref_count(&self) -> usize { self.world_ref_count }
    pub const fn world_cell_count(&self) -> usize { self.world_cell_count }
    pub const fn info_count(&self) -> usize { self.info_count }
    pub const fn actor_base_level_count(&self) -> usize { self.actor_base_level_count }
    /// Read one NPC_ base record's ACBS level by FormID.
    pub fn actor_base_level(&self, base_form_id: u32) -> Option<i16> {
        let mut low = 0usize;
        let mut high = self.actor_base_level_count;
        while low < high {
            let mid = low + (high - low) / 2;
            let at = self.actor_base_levels_at + mid * ACTOR_BASE_LEVEL_SIZE;
            let found = read_u32(self.bytes, at)?;
            match found.cmp(&base_form_id) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => return read_u16(self.bytes, at + 4).map(|value| value as i16),
            }
        }
        None
    }
    /// Borrow the sorted on-disk actor-level rows (8 bytes each).
    /// The caller can retain this slice for the lifetime of the QPK image.
    pub fn actor_base_level_bytes(&self) -> &'a [u8] {
        let Some(len) = self.actor_base_level_count.checked_mul(ACTOR_BASE_LEVEL_SIZE) else { return &[]; };
        slice_at(self.bytes, self.actor_base_levels_at, len).unwrap_or(&[])
    }
    /// Find a response's result scripts by INFO FormID.
    pub fn info_scripts(&self, info_id: u32) -> Option<QpackInfoView<'a>> {
        let mut lo = 0usize;
        let mut hi = self.info_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = self.info_index_at + mid * INFO_INDEX_SIZE;
            let found = read_u32(self.bytes, at)?;
            match found.cmp(&info_id) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => return Some(QpackInfoView {
                    bytes: self.bytes,
                    info_id,
                    dial_id: read_u32(self.bytes, at + 4)?,
                    quest_id: read_u32(self.bytes, at + 8)?,
                    begin_at: read_u32(self.bytes, at + 12)? as usize,
                    begin_len: read_u32(self.bytes, at + 16)? as usize,
                    end_at: read_u32(self.bytes, at + 20)? as usize,
                    end_len: read_u32(self.bytes, at + 24)? as usize,
                }),
            }
        }
        None
    }
    pub fn world_ref_at(&self, index: usize) -> Option<WorldRefEntry> {
        if index >= self.world_ref_count { return None; }
        let at = self.world_refs_at + index * WORLD_REF_SIZE;
        WorldRefEntry::from_pack_bytes(slice_at(self.bytes, at, WORLD_REF_SIZE)?)
    }
    pub fn world_cell_at(&self, index: usize) -> Option<(u32, u32, u8, &'a str)> {
        if index >= self.world_cell_count { return None; }
        let at = self.world_cells_at + index * WORLD_CELL_SIZE;
        let form_id = read_u32(self.bytes, at)?;
        let worldspace_id = read_u32(self.bytes, at + 4)?;
        let flags = *self.bytes.get(at + 8)?;
        let name_len = read_u16(self.bytes, at + 10)? as usize;
        let name_at = read_u32(self.bytes, at + 12)? as usize;
        let name = std::str::from_utf8(slice_at(self.bytes, name_at, name_len)?).ok()?;
        Some((form_id, worldspace_id, flags, name))
    }

    /// c-118 (GPT 39-A): world reference rows sorted, cell rows sorted with contiguous names.
    fn validate_world_tables(&self) -> Result<(), QpackError> {
        let mut previous_ref = 0u32;
        for index in 0..self.world_ref_count {
            let at = self.world_refs_at + index * WORLD_REF_SIZE;
            let bytes = slice_at(self.bytes, at, WORLD_REF_SIZE).ok_or(QpackError::Truncated)?;
            let entry = WorldRefEntry::from_pack_bytes(bytes).ok_or(QpackError::BadHeader)?;
            if index != 0 && entry.form_id() <= previous_ref { return Err(QpackError::BadHeader); }
            previous_ref = entry.form_id();
        }
        let mut next_name = self.world_cells_at + self.world_cell_count * WORLD_CELL_SIZE;
        let mut previous_cell = 0u32;
        for index in 0..self.world_cell_count {
            let at = self.world_cells_at + index * WORLD_CELL_SIZE;
            let id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            let flags = *self.bytes.get(at + 8).ok_or(QpackError::Truncated)?;
            let name_len = read_u16(self.bytes, at + 10).ok_or(QpackError::Truncated)? as usize;
            let name_at = read_u32(self.bytes, at + 12).ok_or(QpackError::Truncated)? as usize;
            if id == 0 || (index != 0 && id <= previous_cell) || flags & !0x03 != 0
                || self.bytes.get(at + 9) != Some(&0) || name_at != next_name
            { return Err(QpackError::BadHeader); }
            let name = slice_at(self.bytes, name_at, name_len).ok_or(QpackError::BadHeader)?;
            std::str::from_utf8(name).map_err(|_| QpackError::InvalidUtf8)?;
            next_name = next_name.checked_add(name_len).ok_or(QpackError::OffsetOverflow)?;
            previous_cell = id;
        }
        if next_name != self.info_index_at { return Err(QpackError::BadHeader); }
        Ok(())
    }

    fn validate_fixed_tables(&self) -> Result<(), QpackError> {
        self.validate_world_tables()?;
        if self.version == QPK_VERSION || self.version == QPK_VERSION_V5 || self.version == QPK_VERSION_V6 {
            self.validate_v4_tables()?;
        }
        if self.version == QPK_VERSION_V5 || self.version == QPK_VERSION_V6 { self.validate_v5_tables()?; }
        let mut previous = 0u32;
        for index in 0..self.global_count {
            let at = self.globals_at + index * GLOBAL_SIZE;
            let id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            if id == 0 || (index != 0 && id <= previous) { return Err(QpackError::BadHeader); }
            let _ = read_u64(self.bytes, at + 4).ok_or(QpackError::Truncated)?;
            previous = id;
        }
        previous = 0;
        for index in 0..self.metadata_count {
            let at = self.metadata_at + index * METADATA_SIZE;
            let id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            let flags = *self.bytes.get(at + 5).ok_or(QpackError::Truncated)?;
            if id == 0 || (index != 0 && id <= previous) { return Err(QpackError::BadHeader); }
            if flags & !0x3f != 0 { return Err(QpackError::InvalidMetadataFlags(flags)); }
            if read_u16(self.bytes, at + 6) != Some(0) { return Err(QpackError::BadHeader); }
            let _ = read_u32(self.bytes, at + 8).ok_or(QpackError::Truncated)?;
            let _ = read_u32(self.bytes, at + 12).ok_or(QpackError::Truncated)?;
            previous = id;
        }
        for index in 0..self.fact_count {
            let at = self.facts_at + index * FACT_SIZE;
            if read_u32(self.bytes, at).unwrap_or(0) == 0
                || read_u32(self.bytes, at + 4).unwrap_or(0) == 0
            { return Err(QpackError::BadHeader); }
        }
        for index in 0..self.npc_count {
            let at = self.npcs_at + index * NPC_SIZE;
            if read_u32(self.bytes, at).unwrap_or(0) == 0
                || read_u32(self.bytes, at + 4).unwrap_or(0) == 0
            { return Err(QpackError::BadHeader); }
        }
        Ok(())
    }

    pub const fn quest_count(&self) -> usize { self.quest_count }
    pub const fn global_count(&self) -> usize { self.global_count }
    pub const fn metadata_count(&self) -> usize { self.metadata_count }
    pub const fn fact_entry_count(&self) -> usize { self.fact_count }
    pub const fn npc_entry_count(&self) -> usize { self.npc_count }

    /// Number of distinct FACT FormIDs represented by at least one XNAM.
    /// A FACT with no XNAM has no runtime relation data and is not counted.
    pub fn faction_count(&self) -> usize {
        let mut ids = Vec::with_capacity(self.fact_count);
        for index in 0..self.fact_count {
            if let Some((id, _)) = self.fact_at(index) { ids.push(id); }
        }
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    }

    pub fn quest(&self, index: usize) -> Option<QpackQuestView<'a>> {
        if index >= self.quest_count { return None; }
        let at = self.quest_index_at + index * QUEST_INDEX_SIZE;
        let quest_id = read_u32(self.bytes, at)?;
        let offset = read_u32(self.bytes, at + 4)? as usize;
        let len = read_u32(self.bytes, at + 8)? as usize;
        QpackQuestView::parse(quest_id, slice_at(self.bytes, offset, len)?).ok()
    }

    pub fn global_at(&self, index: usize) -> Option<(u32, f64)> {
        if index >= self.global_count { return None; }
        let at = self.globals_at + index * GLOBAL_SIZE;
        Some((read_u32(self.bytes, at)?, f64::from_bits(read_u64(self.bytes, at + 4)?)))
    }
    pub const fn message_count(&self) -> usize { self.message_count }
    pub const fn quest_name_count(&self) -> usize { self.quest_name_count }
    pub const fn objective_text_count(&self) -> usize { self.objective_text_count }
    pub fn message(&self, form_id: u32) -> Option<QpackMessage<'a>> {
        let mut low = 0usize;
        let mut high = self.message_count;
        while low < high {
            let mid = low + (high - low) / 2;
            let at = self.messages_at + mid * MESSAGE_SIZE;
            let found = read_u32(self.bytes, at)?;
            match found.cmp(&form_id) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => {
                    let string_at = |offset_at: usize, len_at: usize| -> Option<&'a str> {
                        let start = read_u32(self.bytes, at + offset_at)? as usize;
                        let len = read_u32(self.bytes, at + len_at)? as usize;
                        std::str::from_utf8(slice_at(self.bytes, start, len)?).ok()
                    };
                    return Some(QpackMessage {
                        form_id,
                        flags: read_u32(self.bytes, at + 4)?,
                        display_time: read_u32(self.bytes, at + 8)?,
                        title: string_at(12, 16)?,
                        text: string_at(20, 24)?,
                        icon_path: string_at(28, 32)?,
                    });
                }
            }
        }
        None
    }
    pub fn quest_name(&self, quest_id: u32) -> Option<&'a str> {
        let mut low = 0usize;
        let mut high = self.quest_name_count;
        while low < high {
            let mid = low + (high - low) / 2;
            let at = self.quest_names_at + mid * QUEST_NAME_SIZE;
            let found = read_u32(self.bytes, at)?;
            match found.cmp(&quest_id) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => {
                    let start = read_u32(self.bytes, at + 4)? as usize;
                    let len = read_u32(self.bytes, at + 8)? as usize;
                    return std::str::from_utf8(slice_at(self.bytes, start, len)?).ok();
                }
            }
        }
        None
    }
    pub fn objective_text(&self, quest_id: u32, objective_index: u32) -> Option<&'a str> {
        let key = (quest_id, objective_index);
        let mut low = 0usize;
        let mut high = self.objective_text_count;
        while low < high {
            let mid = low + (high - low) / 2;
            let at = self.objective_texts_at + mid * OBJECTIVE_TEXT_SIZE;
            let found = (read_u32(self.bytes, at)?, read_u32(self.bytes, at + 4)?);
            match found.cmp(&key) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => {
                    let start = read_u32(self.bytes, at + 8)? as usize;
                    let len = read_u32(self.bytes, at + 12)? as usize;
                    return std::str::from_utf8(slice_at(self.bytes, start, len)?).ok();
                }
            }
        }
        None
    }
    pub const fn version(&self) -> u16 { self.version }
    /// Editor ID for one named global, in FormID-sorted order.
    pub fn global_editor_id_at(&self, index: usize) -> Option<(u32, &'a str)> {
        if index >= self.named_global_count { return None; }
        let at = self.named_globals_at + index * NAMED_GLOBAL_SIZE;
        let id = read_u32(self.bytes, at)?;
        let name_at = read_u32(self.bytes, at + 4)? as usize;
        let name_len = read_u16(self.bytes, at + 8)? as usize;
        let name = std::str::from_utf8(slice_at(self.bytes, name_at, name_len)?).ok()?;
        Some((id, name))
    }
    pub const fn named_global_count(&self) -> usize { self.named_global_count }
    pub fn global_by_editor_id(&self, editor_id: &str) -> Option<(u32, f64)> {
        for index in 0..self.named_global_count {
            let (id, name) = self.global_editor_id_at(index)?;
            if name.eq_ignore_ascii_case(editor_id) {
                let mut low = 0usize;
                let mut high = self.global_count;
                while low < high {
                    let mid = low + (high - low) / 2;
                    let (found, value) = self.global_at(mid)?;
                    match found.cmp(&id) {
                        core::cmp::Ordering::Less => low = mid + 1,
                        core::cmp::Ordering::Greater => high = mid,
                        core::cmp::Ordering::Equal => return Some((id, value)),
                    }
                }
                return None;
            }
        }
        None
    }
    pub const fn reputation_count(&self) -> usize { self.reputation_count }
    pub fn reputation_at(&self, index: usize) -> Option<QpackReputationView<'a>> {
        if index >= self.reputation_count { return None; }
        let at = self.reputations_at + index * REPUTATION_SIZE;
        let form_id = read_u32(self.bytes, at)?;
        let data = f32::from_bits(read_u32(self.bytes, at + 4)?);
        let name_at = read_u32(self.bytes, at + 8)? as usize;
        let name_len = read_u16(self.bytes, at + 12)? as usize;
        let editor_id = std::str::from_utf8(slice_at(self.bytes, name_at, name_len)?).ok()?;
        Some(QpackReputationView { form_id, editor_id, data })
    }
    pub fn reputation_by_form_id(&self, form_id: u32) -> Option<QpackReputationView<'a>> {
        let mut low = 0usize;
        let mut high = self.reputation_count;
        while low < high {
            let mid = low + (high - low) / 2;
            let value = self.reputation_at(mid)?;
            match value.form_id.cmp(&form_id) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => return Some(value),
            }
        }
        None
    }
    pub fn reputation_by_editor_id(&self, editor_id: &str) -> Option<QpackReputationView<'a>> {
        (0..self.reputation_count).filter_map(|index| self.reputation_at(index))
            .find(|entry| entry.editor_id.eq_ignore_ascii_case(editor_id))
    }
    pub fn gmst_string(&self, name: &str) -> Option<&'a str> {
        let (kind, value_a, value_b) = self.find_gmst(name)?;
        if kind != 1 { return None; }
        let pool_at = self.gmst_at + GMS1_HEADER_SIZE + self.gmst_count().checked_mul(GMS1_ENTRY_SIZE)?;
        std::str::from_utf8(slice_at(self.bytes, pool_at + value_a as usize, value_b as usize)?).ok()
    }
    pub fn gmst_f32(&self, name: &str) -> Option<f32> {
        let (kind, value_a, _) = self.find_gmst(name)?;
        (kind == 2).then(|| f32::from_bits(value_a))
    }
    pub fn gmst_i32(&self, name: &str) -> Option<i32> {
        let (kind, value_a, _) = self.find_gmst(name)?;
        (kind == 3).then_some(value_a as i32)
    }
    pub fn gmst_bool_u32(&self, name: &str) -> Option<u32> {
        let (kind, value_a, _) = self.find_gmst(name)?;
        (kind == 4).then_some(value_a)
    }
    pub fn gmst_raw_u32(&self, name: &str) -> Option<u32> {
        let (kind, value_a, _) = self.find_gmst(name)?;
        (kind == 5).then_some(value_a)
    }
    fn gmst_count(&self) -> usize {
        if self.gmst_len == 0 { 0 } else { read_u32(self.bytes, self.gmst_at + 8).unwrap_or(0) as usize }
    }
    fn find_gmst(&self, name: &str) -> Option<(u8, u32, u32)> {
        if self.gmst_len == 0 { return None; }
        let count = self.gmst_count();
        let pool_at = self.gmst_at.checked_add(GMS1_HEADER_SIZE)?.checked_add(count.checked_mul(GMS1_ENTRY_SIZE)?)?;
        let mut low = 0usize;
        let mut high = count;
        while low < high {
            let mid = low + (high - low) / 2;
            let at = self.gmst_at + GMS1_HEADER_SIZE + mid * GMS1_ENTRY_SIZE;
            let offset = read_u32(self.bytes, at)? as usize;
            let len = read_u32(self.bytes, at + 4)? as usize;
            let candidate = std::str::from_utf8(slice_at(self.bytes, pool_at + offset, len)?).ok()?;
            match cmp_ascii_case_insensitive(candidate, name) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => {
                    return Some((
                        *self.bytes.get(at + 8)?,
                        read_u32(self.bytes, at + 12)?,
                        read_u32(self.bytes, at + 16)?,
                    ));
                }
            }
        }
        None
    }
    pub fn gmst_blob(&self) -> Option<&'a [u8]> {
        (self.gmst_len != 0).then(|| slice_at(self.bytes, self.gmst_at, self.gmst_len)).flatten()
    }

    /// c-294: number of baked form-metadata rows and the form id of one (sorted ascending).
    pub fn metadata_form_id(&self, index: usize) -> Option<u32> {
        if index >= self.metadata_count { return None; }
        read_u32(self.bytes, self.metadata_at + index * METADATA_SIZE)
    }
    pub fn form_metadata(&self, form_id: u32) -> Option<FormMetadata> {
        let mut lo = 0usize;
        let mut hi = self.metadata_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = self.metadata_at + mid * METADATA_SIZE;
            let found = read_u32(self.bytes, at)?;
            match found.cmp(&form_id) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => {
                    let flags = *self.bytes.get(at + 5)?;
                    return Some(FormMetadata {
                        form_id,
                        form_type: *self.bytes.get(at + 4)?,
                        has_script: flags & 1 != 0,
                        container_can_hold: flags & 2 != 0,
                        has_inventory: flags & 4 != 0,
                        virtual_e8_accepts: flags & 8 != 0,
                        rtti_target_11: flags & 16 != 0,
                        rtti_target_31: flags & 32 != 0,
                        unit_weight: f32::from_bits(read_u32(self.bytes, at + 8)?),
                        unit_value: read_u32(self.bytes, at + 12)? as i32,
                    });
                }
            }
        }
        None
    }

    fn fact_at(&self, index: usize) -> Option<(u32, &'a [u8])> {
        if index >= self.fact_count { return None; }
        let at = self.facts_at + index * FACT_SIZE;
        Some((read_u32(self.bytes, at)?, slice_at(self.bytes, at + 4, 12)?))
    }

    fn npc_at(&self, index: usize) -> Option<(u32, &'a [u8])> {
        if index >= self.npc_count { return None; }
        let at = self.npcs_at + index * NPC_SIZE;
        Some((read_u32(self.bytes, at)?, slice_at(self.bytes, at + 4, 8)?))
    }
    fn validate_v4_tables(&self) -> Result<(), QpackError> {
        let mut previous = 0u32;
        let mut next_name = self.name_pool_at;
        for index in 0..self.named_global_count {
            let at = self.named_globals_at + index * NAMED_GLOBAL_SIZE;
            let id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            let name_at = read_u32(self.bytes, at + 4).ok_or(QpackError::Truncated)? as usize;
            let name_len = read_u16(self.bytes, at + 8).ok_or(QpackError::Truncated)? as usize;
            if id == 0 || (index != 0 && id <= previous) || name_at != next_name
                || read_u16(self.bytes, at + 10) != Some(0)
            { return Err(QpackError::BadHeader); }
            let bytes = slice_at(self.bytes, name_at, name_len).ok_or(QpackError::BadHeader)?;
            if bytes.is_empty() { return Err(QpackError::BadHeader); }
            std::str::from_utf8(bytes).map_err(|_| QpackError::InvalidUtf8)?;
            if !(0..self.global_count).any(|g| self.global_at(g).is_some_and(|(form_id, _)| form_id == id)) {
                return Err(QpackError::BadHeader);
            }
            next_name = next_name.checked_add(name_len).ok_or(QpackError::OffsetOverflow)?;
            previous = id;
        }
        previous = 0;
        for index in 0..self.reputation_count {
            let at = self.reputations_at + index * REPUTATION_SIZE;
            let id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            let _data = read_u32(self.bytes, at + 4).ok_or(QpackError::Truncated)?;
            let name_at = read_u32(self.bytes, at + 8).ok_or(QpackError::Truncated)? as usize;
            let name_len = read_u16(self.bytes, at + 12).ok_or(QpackError::Truncated)? as usize;
            if id == 0 || (index != 0 && id <= previous) || name_at != next_name
                || read_u16(self.bytes, at + 14) != Some(0)
            { return Err(QpackError::BadHeader); }
            let bytes = slice_at(self.bytes, name_at, name_len).ok_or(QpackError::BadHeader)?;
            if bytes.is_empty() { return Err(QpackError::BadHeader); }
            std::str::from_utf8(bytes).map_err(|_| QpackError::InvalidUtf8)?;
            next_name = next_name.checked_add(name_len).ok_or(QpackError::OffsetOverflow)?;
            previous = id;
        }
        if self.version == QPK_VERSION && next_name != self.gmst_at {
            return Err(QpackError::BadHeader);
        }
        if (self.version == QPK_VERSION_V5 || self.version == QPK_VERSION_V6) && next_name > self.messages_at {
            return Err(QpackError::BadHeader);
        }
        if self.gmst_len != 0 {
            let gmst = slice_at(self.bytes, self.gmst_at, self.gmst_len).ok_or(QpackError::InvalidGmstData)?;
            validate_gms1(gmst)?;
        }
        Ok(())
    }
    fn validate_v5_tables(&self) -> Result<(), QpackError> {
        let mut next_name = self.name_pool_at;
        for index in 0..self.named_global_count {
            let at = self.named_globals_at + index * NAMED_GLOBAL_SIZE;
            let len = read_u16(self.bytes, at + 8).ok_or(QpackError::Truncated)? as usize;
            next_name = next_name.checked_add(len).ok_or(QpackError::OffsetOverflow)?;
        }
        for index in 0..self.reputation_count {
            let at = self.reputations_at + index * REPUTATION_SIZE;
            let len = read_u16(self.bytes, at + 12).ok_or(QpackError::Truncated)? as usize;
            next_name = next_name.checked_add(len).ok_or(QpackError::OffsetOverflow)?;
        }
        let mut previous_id = 0u32;
        for index in 0..self.message_count {
            let at = self.messages_at + index * MESSAGE_SIZE;
            let id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            if id == 0 || (index != 0 && id <= previous_id) { return Err(QpackError::BadHeader); }
            for (offset_field, len_field) in [(12usize, 16usize), (20, 24), (28, 32)] {
                let name_at = read_u32(self.bytes, at + offset_field).ok_or(QpackError::Truncated)? as usize;
                let name_len = read_u32(self.bytes, at + len_field).ok_or(QpackError::Truncated)? as usize;
                if name_at != next_name { return Err(QpackError::BadHeader); }
                let text = slice_at(self.bytes, name_at, name_len).ok_or(QpackError::BadHeader)?;
                std::str::from_utf8(text).map_err(|_| QpackError::InvalidUtf8)?;
                next_name = next_name.checked_add(name_len).ok_or(QpackError::OffsetOverflow)?;
            }
            previous_id = id;
        }
        previous_id = 0;
        for index in 0..self.quest_name_count {
            let at = self.quest_names_at + index * QUEST_NAME_SIZE;
            let id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            let name_at = read_u32(self.bytes, at + 4).ok_or(QpackError::Truncated)? as usize;
            let name_len = read_u32(self.bytes, at + 8).ok_or(QpackError::Truncated)? as usize;
            if id == 0 || (index != 0 && id <= previous_id) || name_at != next_name {
                return Err(QpackError::BadHeader);
            }
            let name = slice_at(self.bytes, name_at, name_len).ok_or(QpackError::BadHeader)?;
            std::str::from_utf8(name).map_err(|_| QpackError::InvalidUtf8)?;
            next_name = next_name.checked_add(name_len).ok_or(QpackError::OffsetOverflow)?;
            previous_id = id;
        }
        let mut previous_objective = None;
        for index in 0..self.objective_text_count {
            let at = self.objective_texts_at + index * OBJECTIVE_TEXT_SIZE;
            let quest_id = read_u32(self.bytes, at).ok_or(QpackError::Truncated)?;
            let objective_index = read_u32(self.bytes, at + 4).ok_or(QpackError::Truncated)?;
            let text_at = read_u32(self.bytes, at + 8).ok_or(QpackError::Truncated)? as usize;
            let text_len = read_u32(self.bytes, at + 12).ok_or(QpackError::Truncated)? as usize;
            let key = (quest_id, objective_index);
            if quest_id == 0 || previous_objective.is_some_and(|prior| key <= prior) || text_at != next_name {
                return Err(QpackError::BadHeader);
            }
            let text = slice_at(self.bytes, text_at, text_len).ok_or(QpackError::BadHeader)?;
            std::str::from_utf8(text).map_err(|_| QpackError::InvalidUtf8)?;
            next_name = next_name.checked_add(text_len).ok_or(QpackError::OffsetOverflow)?;
            previous_objective = Some(key);
        }
        if next_name != self.messages_at { return Err(QpackError::BadHeader); }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct QpackQuestView<'a> {
    pub quest_id: u32,
    pub editor_id: &'a str,
    pub start_game_enabled: bool,
    pub processing_delay: f32,
    pub load_error: Option<&'a str>,
    bytes: &'a [u8],
    stages_at: usize,
    stage_count: usize,
    objectives_at: usize,
    objective_count: usize,
    quest_script: Option<&'a [u8]>,
    results_at: usize,
    result_count: usize,
}

impl<'a> QpackQuestView<'a> {
    fn parse(quest_id: u32, bytes: &'a [u8]) -> Result<Self, QpackError> {
        if bytes.len() < 24 { return Err(QpackError::InvalidQuestBlob); }
        let editor_len = read_u32(bytes, 0).ok_or(QpackError::InvalidQuestBlob)? as usize;
        let flags = read_u32(bytes, 4).ok_or(QpackError::InvalidQuestBlob)?;
        let stage_count = read_u32(bytes, 8).ok_or(QpackError::InvalidQuestBlob)? as usize;
        let objective_count = read_u32(bytes, 12).ok_or(QpackError::InvalidQuestBlob)? as usize;
        let result_count = read_u32(bytes, 16).ok_or(QpackError::InvalidQuestBlob)? as usize;
        let error_len = read_u32(bytes, 20).ok_or(QpackError::InvalidQuestBlob)? as usize;
        if flags & !3 != 0 { return Err(QpackError::InvalidQuestBlob); }
        let editor_at: usize = 24;
        let error_at = editor_at.checked_add(editor_len).ok_or(QpackError::OffsetOverflow)?;
        let stages_at = error_at.checked_add(error_len).ok_or(QpackError::OffsetOverflow)?;
        let objectives_at = stages_at.checked_add(stage_count.checked_mul(2).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let mut cursor = objectives_at.checked_add(objective_count.checked_mul(4).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        let editor_id = core::str::from_utf8(slice_at(bytes, editor_at, editor_len).ok_or(QpackError::InvalidQuestBlob)?)
            .map_err(|_| QpackError::InvalidUtf8)?;
        let error_bytes = slice_at(bytes, error_at, error_len).ok_or(QpackError::InvalidQuestBlob)?;
        let load_error = if error_len == 0 { None } else { Some(core::str::from_utf8(error_bytes).map_err(|_| QpackError::InvalidUtf8)?) };
        let quest_script = if flags & 2 != 0 {
            let len = read_u32(bytes, cursor).ok_or(QpackError::InvalidQuestBlob)? as usize;
            cursor = cursor.checked_add(4).ok_or(QpackError::OffsetOverflow)?;
            let blob = slice_at(bytes, cursor, len).ok_or(QpackError::InvalidQuestBlob)?;
            let _ = QpackScriptView::parse(blob)?;
            cursor = cursor.checked_add(len).ok_or(QpackError::OffsetOverflow)?;
            Some(blob)
        } else { None };
        let results_at = cursor;
        for _ in 0..result_count {
            let stage = read_u16(bytes, cursor).ok_or(QpackError::InvalidQuestBlob)?;
            let conditioned = *bytes.get(cursor + 2).ok_or(QpackError::InvalidQuestBlob)?;
            let reserved = *bytes.get(cursor + 3).ok_or(QpackError::InvalidQuestBlob)?;
            let len = read_u32(bytes, cursor + 4).ok_or(QpackError::InvalidQuestBlob)? as usize;
            if conditioned > 1 || reserved != 0 { return Err(QpackError::InvalidQuestBlob); }
            cursor = cursor.checked_add(8).ok_or(QpackError::OffsetOverflow)?;
            let blob = slice_at(bytes, cursor, len).ok_or(QpackError::InvalidQuestBlob)?;
            let _ = QpackScriptView::parse(blob)?;
            cursor = cursor.checked_add(len).ok_or(QpackError::OffsetOverflow)?;
            let _ = stage;
        }
        let processing_delay = match bytes.len().checked_sub(cursor) {
            Some(0) => 5.0,
            Some(4) => {
                let value = f32::from_bits(read_u32(bytes, cursor).ok_or(QpackError::InvalidQuestBlob)?);
                if value == 0.0 { 5.0 } else { value }
            }
            _ => return Err(QpackError::InvalidQuestBlob),
        };
        Ok(Self {
            quest_id,
            editor_id,
            start_game_enabled: flags & 1 != 0,
            processing_delay,
            load_error,
            bytes,
            stages_at,
            stage_count,
            objectives_at,
            objective_count,
            quest_script,
            results_at,
            result_count,
        })
    }

    pub const fn stage_count(&self) -> usize { self.stage_count }
    pub const fn objective_count(&self) -> usize { self.objective_count }
    pub const fn result_script_count(&self) -> usize { self.result_count }
    pub fn stage_at(&self, index: usize) -> Option<u16> {
        if index >= self.stage_count { return None; }
        read_u16(self.bytes, self.stages_at + index * 2)
    }
    pub fn objective_at(&self, index: usize) -> Option<u32> {
        if index >= self.objective_count { return None; }
        read_u32(self.bytes, self.objectives_at + index * 4)
    }
    pub fn quest_script(&self) -> Option<QpackScriptView<'a>> {
        QpackScriptView::parse(self.quest_script?).ok()
    }
    pub fn result_script_at(&self, index: usize) -> Option<QpackStageScriptView<'a>> {
        if index >= self.result_count { return None; }
        let mut cursor = self.results_at;
        for current in 0..=index {
            let stage = read_u16(self.bytes, cursor)?;
            let conditioned = *self.bytes.get(cursor + 2)? != 0;
            let len = read_u32(self.bytes, cursor + 4)? as usize;
            cursor = cursor.checked_add(8)?;
            let blob = slice_at(self.bytes, cursor, len)?;
            if cursor.checked_add(len)? > self.bytes.len() { return None; }
            if current == index {
                return Some(QpackStageScriptView { stage, conditioned, script: QpackScriptView::parse(blob).ok()? });
            }
            cursor = cursor.checked_add(len)?;
        }
        None
    }
}

#[derive(Debug, Clone, Copy)]
pub struct QpackStageScriptView<'a> {
    pub stage: u16,
    pub conditioned: bool,
    pub script: QpackScriptView<'a>,
}

/// Zero-copy view of one INFO's Begin and End result scripts.
#[derive(Debug, Clone, Copy)]
pub struct QpackInfoView<'a> {
    bytes: &'a [u8],
    pub info_id: u32,
    pub dial_id: u32,
    pub quest_id: u32,
    begin_at: usize,
    begin_len: usize,
    end_at: usize,
    end_len: usize,
}

impl<'a> QpackInfoView<'a> {
    pub fn begin_script(&self) -> Option<QpackScriptView<'a>> {
        if self.begin_len == 0 { return None; }
        QpackScriptView::parse(slice_at(self.bytes, self.begin_at, self.begin_len)?).ok()
    }

    pub fn end_script(&self) -> Option<QpackScriptView<'a>> {
        if self.end_len == 0 { return None; }
        QpackScriptView::parse(slice_at(self.bytes, self.end_at, self.end_len)?).ok()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct QpackScriptView<'a> {
    bytes: &'a [u8],
    pub form_id: u32,
    schr_at: usize,
    schr_len: usize,
    code_at: usize,
    code_len: usize,
    refs_at: usize,
    ref_count: usize,
    locals_at: usize,
    local_count: usize,
}

impl<'a> QpackScriptView<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, QpackError> {
        if bytes.len() < 20 { return Err(QpackError::InvalidScriptBlob); }
        let form_id = read_u32(bytes, 0).ok_or(QpackError::InvalidScriptBlob)?;
        let schr_len = read_u32(bytes, 4).ok_or(QpackError::InvalidScriptBlob)? as usize;
        let code_len = read_u32(bytes, 8).ok_or(QpackError::InvalidScriptBlob)? as usize;
        let ref_count = read_u32(bytes, 12).ok_or(QpackError::InvalidScriptBlob)? as usize;
        let local_count = read_u32(bytes, 16).ok_or(QpackError::InvalidScriptBlob)? as usize;
        if form_id == 0 { return Err(QpackError::InvalidScriptBlob); }
        let schr_at: usize = 20;
        let code_at = schr_at.checked_add(schr_len).ok_or(QpackError::OffsetOverflow)?;
        let refs_at = code_at.checked_add(code_len).ok_or(QpackError::OffsetOverflow)?;
        let locals_at = refs_at.checked_add(ref_count.checked_mul(8).ok_or(QpackError::OffsetOverflow)?).ok_or(QpackError::OffsetOverflow)?;
        if locals_at > bytes.len() { return Err(QpackError::InvalidScriptBlob); }
        for index in 0..ref_count {
            let at = refs_at + index * 8;
            let kind = *bytes.get(at).ok_or(QpackError::InvalidScriptBlob)?;
            if kind != 1 && kind != 2 { return Err(QpackError::InvalidReferenceKind(kind)); }
            if slice_at(bytes, at + 1, 3).ok_or(QpackError::InvalidScriptBlob)? != &[0, 0, 0]
                || read_u32(bytes, at + 4).is_none()
            { return Err(QpackError::InvalidScriptBlob); }
        }
        let mut cursor = locals_at;
        for _ in 0..local_count {
            let slsd_len = read_u32(bytes, cursor).ok_or(QpackError::InvalidScriptBlob)? as usize;
            let scvr_len = read_u32(bytes, cursor + 4).ok_or(QpackError::InvalidScriptBlob)? as usize;
            cursor = cursor.checked_add(8).ok_or(QpackError::OffsetOverflow)?;
            cursor = cursor.checked_add(slsd_len).and_then(|v| v.checked_add(scvr_len)).ok_or(QpackError::OffsetOverflow)?;
            if cursor > bytes.len() { return Err(QpackError::InvalidScriptBlob); }
        }
        if cursor != bytes.len() { return Err(QpackError::InvalidScriptBlob); }
        Ok(Self { bytes, form_id, schr_at, schr_len, code_at, code_len, refs_at, ref_count, locals_at, local_count })
    }

    pub fn schr(&self) -> &'a [u8] { slice_at(self.bytes, self.schr_at, self.schr_len).unwrap_or(&[]) }
    pub fn code(&self) -> &'a [u8] { slice_at(self.bytes, self.code_at, self.code_len).unwrap_or(&[]) }
    pub const fn reference_count(&self) -> usize { self.ref_count }
    pub const fn local_count(&self) -> usize { self.local_count }

    pub fn reference_at(&self, index: usize) -> Option<ScriptReference> {
        if index >= self.ref_count { return None; }
        let at = self.refs_at + index * 8;
        let id = read_u32(self.bytes, at + 4)?;
        match *self.bytes.get(at)? {
            1 => Some(ScriptReference::from_scro(id)),
            2 => Some(ScriptReference::from_scrv(id)),
            _ => None,
        }
    }

    fn runtime_references(&self) -> Result<Vec<ScriptReference>, VmError> {
        let mut references = Vec::with_capacity(self.ref_count);
        for index in 0..self.ref_count {
            references.push(self.reference_at(index).ok_or(VmError::HostRejected)?);
        }
        Ok(references)
    }

    pub fn runtime_locals(&self) -> Result<Vec<LocalDef>, VmError> {
        let mut definitions = Vec::with_capacity(self.local_count);
        let mut cursor = self.locals_at;
        for _ in 0..self.local_count {
            let slsd_len = read_u32(self.bytes, cursor).ok_or(VmError::HostRejected)? as usize;
            let scvr_len = read_u32(self.bytes, cursor + 4).ok_or(VmError::HostRejected)? as usize;
            cursor += 8;
            let slsd = slice_at(self.bytes, cursor, slsd_len).ok_or(VmError::HostRejected)?;
            cursor += slsd_len;
            let scvr = slice_at(self.bytes, cursor, scvr_len).ok_or(VmError::HostRejected)?;
            cursor += scvr_len;
            definitions.push(LocalDef::from_slsd_scvr(slsd, scvr)?);
        }
        Ok(definitions)
    }
}

struct OwnedRuntimeScript<'a> {
    stage: u16,
    conditioned: bool,
    form_id: u32,
    code: &'a [u8],
    locals: Vec<LocalDef>,
    references: Vec<ScriptReference>,
}

impl<'a> OwnedRuntimeScript<'a> {
    fn new(stage: u16, conditioned: bool, script: QpackScriptView<'a>) -> Result<Self, VmError> {
        Ok(Self {
            stage,
            conditioned,
            form_id: script.form_id,
            code: script.code(),
            locals: script.runtime_locals()?,
            references: script.runtime_references()?,
        })
    }
}

struct FixedCounters {
    command_calls: RefCell<[u32; COMMAND_SLOTS]>,
    unimplemented: RefCell<[u8; COMMAND_SLOTS]>,
    last_failure: Cell<Option<(u16, VmError)>>,
}
impl FixedCounters {
    fn new() -> Self {
        Self {
            command_calls: RefCell::new([0; COMMAND_SLOTS]),
            unimplemented: RefCell::new([0; COMMAND_SLOTS]),
            last_failure: Cell::new(None),
        }
    }
    fn clear_step(&self) {
        self.command_calls.borrow_mut().fill(0);
        self.unimplemented.borrow_mut().fill(0);
        self.last_failure.set(None);
    }
    fn record_failure(&self, opcode: u16, error: VmError) {
        // SetStage can return an error from a nested result script. Preserve
        // the inner failing opcode instead of replacing it with 0x1039.
        if opcode == OP_SET_STAGE && self.last_failure.get().is_some() { return; }
        self.last_failure.set(Some((opcode, error)));
    }
    fn count(&self, opcode: u16) {
        if let Some(index) = opcode.checked_sub(FIRST_COMMAND_OPCODE).map(usize::from).filter(|i| *i < COMMAND_SLOTS) {
            let mut calls = self.command_calls.borrow_mut();
            calls[index] = calls[index].saturating_add(1);
        }
    }
    fn mark_unimplemented(&self, opcode: u16, expression: bool) {
        if let Some(index) = opcode.checked_sub(FIRST_COMMAND_OPCODE).map(usize::from).filter(|i| *i < COMMAND_SLOTS) {
            self.unimplemented.borrow_mut()[index] |= if expression { 2 } else { 1 };
        }
    }
}

struct CountingHost<'a> {
    inner: &'a mut dyn ScriptHost,
    counters: &'a FixedCounters,
    fixed_delta_opcode: Option<u16>,
}

impl ScriptHost for CountingHost<'_> {
    fn menu_mode_matches(&mut self, menu_type: u32) -> bool { self.inner.menu_mode_matches(menu_type) }
    fn event_matches(&mut self, event_id: u16, target: Option<ScriptReference>) -> bool {
        self.inner.event_matches(event_id, target)
    }
    fn set_global(&mut self, id: u32, value: f64) -> Result<(), VmError> {
        let result = self.inner.set_global(id, value);
        if let Err(error) = &result { self.counters.record_failure(OP_SET, *error); }
        result
    }
    fn set_reference_variable(&mut self, target: ScriptReference, id: u32, value: f64) -> Result<(), VmError> {
        let result = self.inner.set_reference_variable(target, id, value);
        if let Err(error) = &result { self.counters.record_failure(OP_SET, *error); }
        result
    }
    fn execute_command(&mut self, call: &mut CommandCall<'_>) -> Result<(), VmError> {
        let opcode = call.opcode;
        self.counters.count(opcode);
        let result = self.inner.execute_command(call);
        if let Err(error) = &result { self.counters.record_failure(opcode, *error); }
        // SetStage can return an error from a nested stage-result script; the
        // nested CountingHost records the actual unsupported opcode.
        if opcode != 0x1039 && matches!(&result, Err(VmError::UnknownCommand)) {
            self.counters.mark_unimplemented(opcode, false);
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
        self.counters.count(opcode);
        if self.fixed_delta_opcode == Some(opcode) && call.payload.is_empty() {
            return Ok(f64::from(FIXED_DT_SECONDS));
        }
        let result = self.inner.execute_expression_command(call);
        if let Err(error) = &result { self.counters.record_failure(opcode, *error); }
        if matches!(&result, Err(VmError::UnknownCommand)) {
            self.counters.mark_unimplemented(opcode, true);
        }
        result
    }
    fn execute_set_expression_command(&mut self, call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> {
        let opcode = call.opcode;
        self.counters.count(opcode);
        let result = self.inner.execute_set_expression_command(call);
        if let Err(error) = &result { self.counters.record_failure(opcode, *error); }
        if matches!(&result, Err(VmError::UnknownCommand)) {
            self.counters.mark_unimplemented(opcode, true);
        }
        result
    }
}

struct QuestStageRunner<'a, 'p> {
    table: &'a CommandTable<'p>,
    scripts: &'a [OwnedRuntimeScript<'p>],
    counters: &'a FixedCounters,
    fixed_delta_opcode: Option<u16>,
    conditioned_skips: RefCell<u32>,
}

impl StageScriptRunner for QuestStageRunner<'_, '_> {
    fn run_stage_result(&self, quest_form_id: u32, stage: u16, host: &mut dyn ScriptHost) -> Result<(), VmError> {
        for script in self.scripts.iter().filter(|script| script.stage == stage) {
            if script.conditioned {
                let mut skipped = self.conditioned_skips.borrow_mut();
                *skipped = (*skipped).saturating_add(1);
                continue;
            }
            let mut registry = CommandRegistry::new();
            register_script_commands(self.table, &mut registry).map_err(|_| VmError::HostRejected)?;
            let mut locals = ScriptLocals::from_definitions(&script.locals)?;
            let program = ScriptProgram {
                form_id: if script.form_id == 0 { quest_form_id } else { script.form_id },
                code: script.code,
                references: &script.references,
            };
            let mut counted = CountingHost { inner: host, counters: self.counters, fixed_delta_opcode: self.fixed_delta_opcode };
            let mut vm = ScriptVm::new();
            vm.run(&program, &mut locals, &mut counted, &mut registry)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnimplementedOpcode {
    pub expression: bool,
    pub opcode: u16,
    pub name: String,
    pub steps: u64,
    pub quests: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorCount {
    pub kind: String,
    pub steps: u64,
    pub quests: usize,
}

#[derive(Debug, Clone)]
pub struct QuestReport {
    pub quest_index: usize,
    pub quest_id: u32,
    pub editor_id: String,
    pub steps: u64,
    pub clean_steps: u64,
    pub first_error: Option<String>,
    pub setup_error: Option<String>,
    pub unimplemented: Vec<UnimplementedOpcode>,
    pub vm_errors: Vec<ErrorCount>,
    pub param_errors: Vec<ErrorCount>,
    pub host_rejected: Vec<ErrorCount>,
}

impl QuestReport {
    pub fn clean_percent(&self) -> f64 {
        if self.steps == 0 { 100.0 } else { self.clean_steps as f64 * 100.0 / self.steps as f64 }
    }
    pub fn summary_line(&self) -> String {
        if let Some(error) = &self.setup_error {
            return format!("{} 0x{:08X} steps=0 clean=0/0 first_error=setup: {}", self.editor_id, self.quest_id, error.replace('\n', " "));
        }
        format!("{} 0x{:08X} steps={} clean={}/{} first_error={}",
            self.editor_id, self.quest_id, self.steps, self.clean_steps, self.steps,
            self.first_error.as_deref().unwrap_or("none"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureRank {
    pub label: String,
    pub steps: u64,
    pub quests: usize,
}

#[derive(Debug, Clone)]
pub struct AllReport {
    pub quest_count: usize,
    pub quests_all_steps_clean: usize,
    pub steps: u64,
    pub clean_steps: u64,
    pub clean_percent: f64,
    pub totals_line: String,
    pub top_failures: Vec<FailureRank>,
    pub output: String,
}

#[derive(Default)]
struct Ranked {
    steps: u64,
    quests: usize,
}

#[derive(Default)]
struct Aggregate {
    opcodes: BTreeMap<(bool, u16), Ranked>,
    vm_errors: BTreeMap<String, Ranked>,
    param_errors: BTreeMap<String, Ranked>,
    host_rejected: BTreeMap<String, Ranked>,
}

fn merge_error_map(target: &mut BTreeMap<String, Ranked>, rows: &[ErrorCount]) {
    for row in rows {
        let entry = target.entry(row.kind.clone()).or_default();
        entry.steps += row.steps;
        if row.steps != 0 { entry.quests += 1; }
    }
}
fn error_variant_name(debug: &str) -> &str {
    let end = debug.find(|ch| ch == '(' || ch == '{').unwrap_or(debug.len());
    &debug[..end]
}
#[cfg(test)] // c-267: used only by the qpack tests
fn param_error_label(table: CommandTable<'_>, opcode: u16, error: ParamError) -> String {
    let command = table.lookup(opcode);
    let command_name = command.map(|info| info.name).unwrap_or("<not-in-CT1>");
    let schema_parameter_type = error.parameter_index()
        .and_then(|index| command.and_then(|info| info.params.get(index)))
        .map(|parameter| parameter.type_id);
    let key = error.diagnostic_key(schema_parameter_type);
    let parameter_type = key.parameter_type.map(|type_id| {
        let type_name = command.and_then(|info| {
            (0..info.params.len()).find_map(|index| {
                let parameter = info.params.get(index)?;
                (parameter.type_id == type_id).then_some(parameter.type_name)
            })
        });
        match type_name {
            Some(name) => format!("{name}/0x{type_id:02X}"),
            None => format!("0x{type_id:02X}"),
        }
    });
    match parameter_type {
        Some(parameter_type) => format!(
            "{command_name} 0x{opcode:04X}: {} param_type={parameter_type}",
            key.variant,
        ),
        None => format!("{command_name} 0x{opcode:04X}: {}", key.variant),
    }
}
#[cfg(test)] // c-267: used only by the qpack tests
fn host_rejection_label(opcode: u16, command_name: &str, reason: &str) -> String {
    format!("{command_name} 0x{opcode:04X}: {reason}")
}
fn accumulate_execution_error_details(
    kind: &str,
    table: CommandTable<'_>,
    game: &GameState<'_, '_>,
    counters: &FixedCounters,
    param_errors: &mut BTreeMap<String, u64>,
    host_rejected: &mut BTreeMap<String, u64>,
) {
    let failure = counters.last_failure.get();
    if kind == "InvalidCommandParameter" {
        let opcode = failure
            .filter(|(_, error)| *error == VmError::InvalidCommandParameter)
            .map(|(opcode, _)| opcode);
        let label = ranked_param_error_site(table, opcode, game.last_param_error);
        *param_errors.entry(label).or_default() += 1;
    } else if kind == "HostRejected" {
        let opcode = failure
            .filter(|(_, error)| *error == VmError::HostRejected)
            .map(|(opcode, _)| opcode);
        let label = ranked_host_rejection_site(table, opcode, game.last_host_rejection);
        *host_rejected.entry(label).or_default() += 1;
    }
}
#[derive(Clone, Copy)]
struct FixedText {
    bytes: [u8; 64],
    len: usize,
}

impl FixedText {
    const EMPTY: Self = Self { bytes: [0; 64], len: 0 };
    fn new() -> Self { Self::EMPTY }
    fn as_str(&self) -> &str { core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("") }
}

impl fmt::Write for FixedText {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let available = self.bytes.len().saturating_sub(self.len);
        let mut count = value.len().min(available);
        while !value.is_char_boundary(count) { count -= 1; }
        self.bytes[self.len..self.len + count].copy_from_slice(&value.as_bytes()[..count]);
        self.len += count;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct FixedErrorSlot {
    used: bool,
    name: FixedText,
    steps: u64,
}

impl FixedErrorSlot {
    const EMPTY: Self = Self { used: false, name: FixedText::EMPTY, steps: 0 };
}

struct FixedErrorCounts {
    entries: [FixedErrorSlot; 16],
    len: usize,
}

impl FixedErrorCounts {
    fn new() -> Self { Self { entries: [FixedErrorSlot::EMPTY; 16], len: 0 } }
    fn add(&mut self, name: &str) {
        if let Some(entry) = self.entries[..self.len].iter_mut().find(|entry| entry.name.as_str() == name) {
            entry.steps += 1;
            return;
        }
        if self.len < self.entries.len() {
            let mut fixed = FixedText::new();
            let _ = fixed.write_str(name);
            self.entries[self.len] = FixedErrorSlot { used: true, name: fixed, steps: 1 };
            self.len += 1;
        }
    }
}

fn drain_transient_queues(game: &mut GameState<'_, '_>) {
    while game.pop_message().is_some() {}
    while game.pop_say_request().is_some() {}
    while game.pop_animation_request().is_some() {}
    while game.pop_menu_request().is_some() {}
    while game.pop_log().is_some() {}
}

fn decode_runtime_script<'a>(script: QpackScriptView<'a>, stage: u16, conditioned: bool) -> Result<OwnedRuntimeScript<'a>, VmError> {
    OwnedRuntimeScript::new(stage, conditioned, script)
}

fn load_base_factions(pack: &Qpack<'_>) -> (Box<FactionTable>, usize) {
    let mut table = Box::new(FactionTable::new());
    let mut rejected = 0usize;
    for index in 0..pack.fact_entry_count() {
        if let Some((faction, xnam)) = pack.fact_at(index) {
            if !table.add_fact_xnam(faction, xnam) { rejected += 1; }
        }
    }
    for index in 0..pack.npc_entry_count() {
        if let Some((npc, snam)) = pack.npc_at(index) {
            if !table.add_npc_snam(npc, snam) { rejected += 1; }
        }
    }
    (table, rejected)
}

fn collect_quest_form_ids(pack: &Qpack<'_>, quest: QpackQuestView<'_>) -> Result<Vec<u32>, VmError> {
    let mut ids = Vec::new();
    ids.push(quest.quest_id);
    ids.push(PLAYER_REF_ID);
    for index in 0..pack.global_count() {
        if let Some((id, _)) = pack.global_at(index) { ids.push(id); }
    }
    if let Some(script) = quest.quest_script() {
        for i in 0..script.reference_count() {
            if let Some(reference) = script.reference_at(i) {
                if let Some(id) = reference.form_id { if id != 0 { ids.push(id); } }
            }
        }
    }
    for index in 0..quest.result_script_count() {
        let entry = quest.result_script_at(index).ok_or(VmError::HostRejected)?;
        for i in 0..entry.script.reference_count() {
            if let Some(reference) = entry.script.reference_at(i) {
                if let Some(id) = reference.form_id { if id != 0 { ids.push(id); } }
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn build_runtime_stage_scripts<'a>(quest: QpackQuestView<'a>) -> Result<Vec<OwnedRuntimeScript<'a>>, VmError> {
    let mut scripts = Vec::with_capacity(quest.result_script_count());
    for index in 0..quest.result_script_count() {
        let entry = quest.result_script_at(index).ok_or(VmError::HostRejected)?;
        scripts.push(decode_runtime_script(entry.script, entry.stage, entry.conditioned)?);
    }
    Ok(scripts)
}

fn build_runtime_quest_script<'a>(quest: QpackQuestView<'a>) -> Result<Option<OwnedRuntimeScript<'a>>, VmError> {
    match quest.quest_script() {
        Some(script) => Ok(Some(decode_runtime_script(script, 0, false)?)),
        None => Ok(None),
    }
}

struct PersistentQuestScript<'p> {
    quest_id: u32,
    script: OwnedRuntimeScript<'p>,
    locals: RefCell<ScriptLocals>,
}
impl<'p> PersistentQuestScript<'p> {
    fn new(quest_id: u32, script: OwnedRuntimeScript<'p>) -> Result<Self, VmError> {
        let locals = ScriptLocals::from_definitions(&script.locals)?;
        Ok(Self { quest_id, script, locals: RefCell::new(locals) })
    }
    fn run(&self, registry: &CommandRegistry, host: &mut dyn ScriptHost) -> Result<RunReport, VmError> {
        let program = ScriptProgram {
            form_id: self.quest_id,
            code: self.script.code,
            references: &self.script.references,
        };
        let mut locals = self.locals.borrow_mut();
        let mut vm = ScriptVm::new();
        vm.run(&program, &mut *locals, host, registry)
    }
}
#[derive(Clone, Copy)]
struct QuestProfileSample {
    quest_id: u32,
    elapsed_us: u64,
    ops: u32,
}
impl QuestProfileSample {
    const EMPTY: Self = Self { quest_id: 0, elapsed_us: 0, ops: 0 };
}
struct QuestProfileStats {
    top: [QuestProfileSample; 10],
    len: usize,
    runs: u64,
}
impl QuestProfileStats {
    const fn new() -> Self {
        Self { top: [QuestProfileSample::EMPTY; 10], len: 0, runs: 0 }
    }
    fn record(&mut self, quest_id: u32, elapsed_us: u64, ops: u32) {
        self.runs = self.runs.saturating_add(1);
        if let Some(existing) = self.top[..self.len].iter_mut().find(|sample| sample.quest_id == quest_id) {
            if elapsed_us > existing.elapsed_us {
                existing.elapsed_us = elapsed_us;
                existing.ops = ops;
            }
            return;
        }
        let sample = QuestProfileSample { quest_id, elapsed_us, ops };
        if self.len < self.top.len() {
            self.top[self.len] = sample;
            self.len += 1;
            return;
        }
        let mut smallest = 0usize;
        for index in 1..self.len {
            if self.top[index].elapsed_us < self.top[smallest].elapsed_us { smallest = index; }
        }
        if elapsed_us > self.top[smallest].elapsed_us { self.top[smallest] = sample; }
    }
}
struct PersistentQuestRunner<'p> {
    registry: CommandRegistry,
    registry_build_us: u128,
    profile: bool,
    profile_stats: RefCell<QuestProfileStats>,
    quest_scripts: Vec<PersistentQuestScript<'p>>,
    stage_scripts: Vec<(u32, OwnedRuntimeScript<'p>)>,
    /// c-292: `Quest.var` writes made while that quest's own script runs (its locals are borrowed);
    /// applied right after the run.
    pending_local_writes: RefCell<Vec<(u32, u32, f64)>>,
}
impl PersistentQuestRunner<'_> {
    fn quest_script(&self, quest_form_id: u32) -> Option<&PersistentQuestScript<'_>> {
        let index = self.quest_scripts.binary_search_by_key(&quest_form_id, |script| script.quest_id).ok()?;
        let first = (0..=index).rev().take_while(|&i| self.quest_scripts[i].quest_id == quest_form_id).last().unwrap_or(index);
        self.quest_scripts.get(first)
    }
    fn write_local(locals: &mut ScriptLocals, variable_id: u32, value: f64) -> bool {
        let Some(kind) = locals.get(variable_id).map(|local| if local.is_integer { b'l' } else { b'f' }) else { return false };
        locals.set(variable_id, kind, value).is_ok()
    }
}
impl StageScriptRunner for PersistentQuestRunner<'_> {
    fn quest_local(&self, quest_form_id: u32, variable_id: u32) -> Option<f64> {
        let script = self.quest_script(quest_form_id)?;
        let locals = script.locals.try_borrow().ok()?;
        locals.get(variable_id).map(|local| local.value)
    }
    fn set_quest_local(&self, quest_form_id: u32, variable_id: u32, value: f64) -> bool {
        let Some(script) = self.quest_script(quest_form_id) else { return false };
        match script.locals.try_borrow_mut() {
            Ok(mut locals) => Self::write_local(&mut locals, variable_id, value),
            Err(_) => { self.pending_local_writes.borrow_mut().push((quest_form_id, variable_id, value)); true }
        }
    }
    fn run_stage_result(&self, quest_form_id: u32, stage: u16, host: &mut dyn ScriptHost) -> Result<(), VmError> {
        let key = (quest_form_id, stage);
        let Ok(mut index) = self.stage_scripts.binary_search_by_key(&key, |(owner, script)| (*owner, script.stage)) else {
            return Ok(());
        };
        while index > 0 {
            let (owner, script) = &self.stage_scripts[index - 1];
            if *owner != quest_form_id || script.stage != stage { break; }
            index -= 1;
        }
        while index < self.stage_scripts.len() {
            let (owner, script) = &self.stage_scripts[index];
            if *owner != quest_form_id || script.stage != stage { break; }
            index += 1;
            if script.conditioned { continue; }
            let mut locals = ScriptLocals::from_definitions(&script.locals)?;
            let program = ScriptProgram {
                form_id: if script.form_id == 0 { quest_form_id } else { script.form_id },
                code: script.code,
                references: &script.references,
            };
            let mut vm = ScriptVm::new();
            vm.run(&program, &mut locals, host, &self.registry)?;
        }
        Ok(())
    }
    fn has_quest_script(&self, quest_form_id: u32) -> bool {
        self.quest_scripts.binary_search_by_key(&quest_form_id, |script| script.quest_id).is_ok()
    }

    fn run_quest_script(&self, quest_form_id: u32, host: &mut dyn ScriptHost) -> Result<(), VmError> {
        let Ok(mut index) = self.quest_scripts.binary_search_by_key(&quest_form_id, |script| script.quest_id) else {
            return Ok(());
        };
        while index > 0 && self.quest_scripts[index - 1].quest_id == quest_form_id { index -= 1; }
        while index < self.quest_scripts.len() && self.quest_scripts[index].quest_id == quest_form_id {
            let script = &self.quest_scripts[index];
            index += 1;
            if self.profile {
                let started = Instant::now();
                let result = script.run(&self.registry, host);
                let elapsed_us = started.elapsed().as_micros().min(u64::MAX as u128) as u64;
                let ops = result.as_ref().map(|report| report.lines_parsed).unwrap_or(0);
                self.profile_stats.borrow_mut().record(quest_form_id, elapsed_us, ops);
                result.map(|_| ())?;
            } else {
                script.run(&self.registry, host).map(|_| ())?;
            }
            // c-292: apply `Quest.var` writes made while this script held its locals.
            if !self.pending_local_writes.borrow().is_empty() {
                let mut locals = script.locals.borrow_mut();
                self.pending_local_writes.borrow_mut().retain(|&(quest, variable, value)| {
                    if quest != quest_form_id { return true; }
                    Self::write_local(&mut locals, variable, value);
                    false
                });
            }
        }
        Ok(())
    }
    fn save_quest_script_locals(&self) -> Vec<(u32, u32, f64)> {
        let capacity = self.quest_scripts.iter()
            .map(|script| script.locals.borrow().len())
            .sum();
        let mut rows = Vec::with_capacity(capacity);
        for script in &self.quest_scripts {
            let locals = script.locals.borrow();
            for local in locals.as_slice() {
                rows.push((script.quest_id, local.id, local.value));
            }
        }
        rows.sort_unstable_by_key(|row| (row.0, row.1));
        rows
    }

    fn restore_quest_script_locals(&self, rows: &[(u32, u32, f64)]) -> Result<(), VmError> {
        // Validate the entire input before changing any live ScriptLocals.
        let mut previous_key = None;
        for &(quest_id, local_id, _) in rows {
            let key = (quest_id, local_id);
            if quest_id == 0 || previous_key.map_or(false, |previous| previous >= key) {
                return Err(VmError::HostRejected);
            }
            previous_key = Some(key);
            let index = self.quest_scripts
                .binary_search_by_key(&quest_id, |script| script.quest_id)
                .map_err(|_| VmError::HostRejected)?;
            if self.quest_scripts[index].locals.borrow().get(local_id).is_none() {
                return Err(VmError::LocalNotFound);
            }
        }

        // Empty rows (SAV v1-v6) restore the original QPK/SLSD defaults.
        // quest_scripts and rows are both sorted by quest FormID.
        let mut row_at = 0usize;
        for script in &self.quest_scripts {
            let mut locals = ScriptLocals::from_definitions(&script.script.locals)?;
            while row_at < rows.len() && rows[row_at].0 == script.quest_id {
                let (_, local_id, value) = rows[row_at];
                // 'f' assigns the stored f64 verbatim; do not re-normalize it.
                locals.set(local_id, b'f', value)?;
                row_at += 1;
            }
            *script.locals.borrow_mut() = locals;
        }
        if row_at != rows.len() { return Err(VmError::HostRejected); }
        Ok(())
    }
}
impl Drop for PersistentQuestRunner<'_> {
    fn drop(&mut self) {
        if !self.profile { return; }
        let stats = self.profile_stats.get_mut();
        stats.top[..stats.len].sort_unstable_by(|a, b| b.elapsed_us.cmp(&a.elapsed_us));
        eprintln!("[FNV_QUEST_PROFILE] registry_build={} us; quest_script_runs={}", self.registry_build_us, stats.runs);
        for sample in &stats.top[..stats.len] {
            eprintln!("[FNV_QUEST_PROFILE] quest={:08X} elapsed={} us ops={}", sample.quest_id, sample.elapsed_us, sample.ops);
        }
    }
}

/// Install all QUST definitions and their scripts into a persistent GameState.
/// Script locals for QUST scripts live in the owned runner and survive ticks.
pub fn install_quest_runtime<'p, 't, 'ct1, 'hooks>(
    game: &mut GameState<'ct1, 'hooks>,
    pack: &Qpack<'p>,
    runner_table: &'t CommandTable<'ct1>,
) -> Result<(), String>
where
    'p: 'hooks,
    't: 'hooks,
    'ct1: 'hooks,
{
    let (base_factions, _) = load_base_factions(pack);
    game.factions = *base_factions;
    game.set_actor_base_level_table(pack.actor_base_level_bytes());
    game.reputation = ReputationTable::from_qpack(pack)
        .ok_or_else(|| "invalid or over-capacity QPK REPU/GMS1 data".to_owned())?;
    game.world = load_world_state(pack)?;
    if pack.global_count() > game.globals.len() {
        return Err(format!("{} GLOB records exceed GameState global capacity {}", pack.global_count(), game.globals.len()));
    }

    let mut form_ids = Vec::new();
    for index in 0..pack.quest_count() {
        let quest = pack.quest(index).ok_or_else(|| format!("invalid QUST row {index}"))?;
        form_ids.extend(collect_quest_form_ids(pack, quest).map_err(|e| format!("collecting quest form references: {e:?}"))?);
    }
    // c-294: INFO Begin/End scripts reference forms too (VCG01 INFO 00104BF9: AddScriptPackage
    // VCG01PlayerSection2); the bake already stores their metadata, so register every row.
    form_ids.extend((0..pack.metadata_count()).filter_map(|index| pack.metadata_form_id(index)));
    form_ids.sort_unstable();
    form_ids.dedup();
    if form_ids.len() > game.forms.len() {
        return Err(format!("quest form metadata needs {} slots; GameState capacity is {}", form_ids.len(), game.forms.len()));
    }
    for id in form_ids {
        let metadata = pack.form_metadata(id).unwrap_or_else(|| FormMetadata::new(id, 0xff));
        if !game.register_form(metadata) {
            return Err(format!("GameState form metadata capacity exhausted at {id:08X}"));
        }
        if id == PLAYER_REF_ID && !game.register_reference(id, id, 0, Vec3::new(0.0, 0.0, 0.0)) {
            return Err("GameState reference capacity exhausted while seeding PlayerRef".to_owned());
        }
    }
    for index in 0..pack.global_count() {
        let (form_id, value) = pack.global_at(index).ok_or_else(|| "invalid QPK1 global entry".to_owned())?;
        game.globals[index] = GlobalValue { form_id, value, used: true };
    }
    for index in 0..pack.named_global_count() {
        let (form_id, editor_id) = pack.global_editor_id_at(index).ok_or_else(|| format!("invalid QPK1 named global entry {index}"))?;
        game.bind_clock_global(form_id, editor_id);
    }
    let mut quest_scripts = Vec::new();
    let mut stage_scripts = Vec::new();
    for index in 0..pack.quest_count() {
        let quest = pack.quest(index).ok_or_else(|| format!("invalid QUST row {index}"))?;
        let mut stages = Vec::with_capacity(quest.stage_count());
        let mut objectives = Vec::with_capacity(quest.objective_count());
        for stage_index in 0..quest.stage_count() {
            stages.push(quest.stage_at(stage_index).ok_or_else(|| format!("invalid QUST stage {stage_index}"))?);
        }
        for objective_index in 0..quest.objective_count() {
            objectives.push(quest.objective_at(objective_index).ok_or_else(|| format!("invalid QUST objective {objective_index}"))?);
        }
        if !game.register_quest_definition(quest.quest_id, &stages, &objectives) {
            return Err(format!("quest definition/runtime capacity exhausted at {:08X} ({} stages, {} objectives)", quest.quest_id, stages.len(), objectives.len()));
        }
        if !game.set_quest_processing_delay(quest.quest_id, f64::from(quest.processing_delay)) {
            return Err(format!("invalid QUST processing delay for {:08X}", quest.quest_id));
        }
        if quest.start_game_enabled {
            let state = game.quests.get_or_create(quest.quest_id)
                .ok_or_else(|| "QuestLog capacity exhausted while activating start-enabled quest".to_owned())?;
            state.active = true;
        }
        if quest.load_error.is_some() { continue; }
        if let Some(script) = build_runtime_quest_script(quest).map_err(|e| format!("decoding quest script: {e:?}"))? {
            quest_scripts.push(PersistentQuestScript::new(quest.quest_id, script)
                .map_err(|e| format!("creating persistent quest locals: {e:?}"))?);
        }
        stage_scripts.extend(build_runtime_stage_scripts(quest)
            .map_err(|e| format!("decoding stage scripts: {e:?}"))?
            .into_iter().map(|script| (quest.quest_id, script)));
    }
    quest_scripts.sort_by_key(|script| script.quest_id);
    stage_scripts.sort_by_key(|(owner, script)| (*owner, script.stage));
    let profile = std::env::var_os("FNV_QUEST_PROFILE").is_some();
    let registry_started = Instant::now();
    let mut registry = CommandRegistry::new();
    register_script_commands(runner_table, &mut registry).map_err(|_| "building quest command registry failed".to_owned())?;
    let registry_build_us = registry_started.elapsed().as_micros();
    game.set_stage_runner_owned(Rc::new(PersistentQuestRunner {
        registry,
        registry_build_us,
        profile,
        profile_stats: RefCell::new(QuestProfileStats::new()),
        quest_scripts,
        stage_scripts,
        pending_local_writes: RefCell::new(Vec::new()),
    }));
    Ok(())
}

fn accumulate_unimplemented(counters: &FixedCounters, totals: &mut [u64; COMMAND_SLOTS * 2]) {
    let flags = counters.unimplemented.borrow();
    for index in 0..COMMAND_SLOTS {
        if flags[index] & 1 != 0 { totals[index * 2] += 1; }
        if flags[index] & 2 != 0 { totals[index * 2 + 1] += 1; }
    }
}
fn ranked_command_name(table: CommandTable<'_>, opcode: u16) -> String {
    if opcode == OP_SET { "SET".to_owned() }
    else { table.lookup(opcode).map(|entry| entry.name.to_owned()).unwrap_or_else(|| "<not-in-CT1>".to_owned()) }
}
fn ranked_param_error_site(
    table: CommandTable<'_>,
    opcode: Option<u16>,
    retained: Option<(u16, crate::params::ParamError)>,
) -> String {
    let opcode = opcode.or_else(|| retained.map(|(seen, _)| seen));
    let Some(opcode) = opcode else { return "<opcode unavailable; InvalidCommandParameter>".to_owned(); };
    let command = table.lookup(opcode);
    let name = ranked_command_name(table, opcode);
    let Some(error) = retained.filter(|(seen, _)| *seen == opcode).map(|(_, error)| error) else {
        return format!("0x{opcode:04X} {name} | host accessor/numeric guard (decoder detail unavailable)");
    };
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
    format!("0x{opcode:04X} {name} | {} + {} ({error})", key.variant, parameter_type)
}
fn ranked_host_rejection_site(
    table: CommandTable<'_>,
    opcode: Option<u16>,
    detail: Option<(u16, &str, &'static str)>,
) -> String {
    let opcode = opcode.or_else(|| detail.map(|(seen, _, _)| seen));
    let Some(opcode) = opcode else { return "<opcode unavailable; HostRejected>".to_owned(); };
    if let Some((seen, name, reason)) = detail.filter(|(seen, _, _)| *seen == opcode) {
        format!("0x{seen:04X} {name} | {reason}")
    } else {
        format!("0x{opcode:04X} {} | no static host rejection reason retained", ranked_command_name(table, opcode))
    }
}
fn run_quest_with_factions<'p, 'ct1>(
    pack: &Qpack<'p>,
    quest_index: usize,
    quest: QpackQuestView<'p>,
    table: CommandTable<'ct1>,
    steps: u32,
    base_factions: &FactionTable,
    base_world: &WorldState,
    faction_rejections: usize,
) -> QuestReport {
    let mut report = QuestReport {
        quest_index,
        quest_id: quest.quest_id,
        editor_id: quest.editor_id.to_owned(),
        steps: 0,
        clean_steps: 0,
        first_error: None,
        setup_error: None,
        unimplemented: Vec::new(),
        vm_errors: Vec::new(),
        param_errors: Vec::new(),
        host_rejected: Vec::new(),
    };
    if let Some(error) = quest.load_error {
        report.setup_error = Some(error.to_owned());
        report.first_error = Some(format!("setup: {error}"));
        return report;
    }

    let setup = (|| -> Result<(), String> {
        let form_ids = collect_quest_form_ids(pack, quest).map_err(|e| format!("collecting quest form references: {e:?}"))?;
        if form_ids.len() > MAX_FORMS {
            return Err(format!("quest form metadata needs {} slots; GameState capacity is {MAX_FORMS}", form_ids.len()));
        }
        if pack.global_count() > MAX_GLOBALS {
            return Err(format!("{} GLOB records exceed GameState global capacity {MAX_GLOBALS}", pack.global_count()));
        }
        let quest_script = build_runtime_quest_script(quest).map_err(|e| format!("decoding quest script: {e:?}"))?;
        let stage_scripts = build_runtime_stage_scripts(quest).map_err(|e| format!("decoding stage scripts: {e:?}"))?;
        // Declare the borrowed hooks before GameState so they outlive it.
        let counters = FixedCounters::new();
        let fixed_delta_opcode = (0..table.len()).filter_map(|i| table.command_at(i))
            .find(|cmd| cmd.name.eq_ignore_ascii_case("GetSecondsPassed")).map(|cmd| cmd.opcode);
        let stage_runner = QuestStageRunner {
            table: &table,
            scripts: &stage_scripts,
            counters: &counters,
            fixed_delta_opcode,
            conditioned_skips: RefCell::new(0),
        };
        let mut evaluator = crate::operands::ScriptOperandEvaluator;
        let mut quiet_sound_sink = QuietSoundSink;
        // GameState is intentionally boxed: on Vita its fixed reference,
        // inventory, quest and faction arrays are too large for the main stack.
        let mut game = Box::new(GameState::new(table, PLAYER_REF_ID, &mut evaluator));
        game.set_sound_sink(&mut quiet_sound_sink);
        game.set_actor_base_level_table(pack.actor_base_level_bytes());
        game.factions = (*base_factions).clone();
        game.reputation = ReputationTable::from_qpack(pack)
            .ok_or_else(|| "invalid or over-capacity QPK REPU/GMS1 data".to_owned())?;
        game.world = base_world.fresh_clone();
        for id in &form_ids {
            let metadata = pack.form_metadata(*id).unwrap_or_else(|| FormMetadata::new(*id, 0xff));
            if !game.register_form(metadata) { return Err(format!("GameState form metadata capacity exhausted at {id:08X}")); }
            if *id == PLAYER_REF_ID && !game.register_reference(*id, *id, 0, Vec3::new(0.0, 0.0, 0.0)) {
                return Err("GameState reference capacity exhausted while seeding PlayerRef".to_owned());
            }
        }
        if !game.register_quest_definition(quest.quest_id,
            &(0..quest.stage_count()).map(|i| quest.stage_at(i).unwrap_or(0)).collect::<Vec<_>>(),
            &(0..quest.objective_count()).map(|i| quest.objective_at(i).unwrap_or(0)).collect::<Vec<_>>())
        { return Err("quest definition exceeds GameState stage/objective capacity".to_owned()); }
        if !game.set_quest_processing_delay(quest.quest_id, f64::from(quest.processing_delay)) {
            return Err(format!("invalid QUST processing delay for {:08X}", quest.quest_id));
        }
        for index in 0..pack.global_count() {
            let (form_id, value) = pack.global_at(index).ok_or_else(|| "invalid QPK1 global entry".to_owned())?;
            game.globals[index] = GlobalValue { form_id, value, used: true };
        }
        for index in 0..pack.named_global_count() {
            let (form_id, editor_id) = pack.global_editor_id_at(index).ok_or_else(|| format!("invalid QPK1 named global entry {index}"))?;
            game.bind_clock_global(form_id, editor_id);
        }
        if quest.start_game_enabled {
            let Some(state) = game.quests.get_or_create(quest.quest_id) else {
                return Err("QuestLog capacity exhausted while activating start-enabled quest".to_owned());
            };
            state.active = true;
        }

        game.set_stage_runner(&stage_runner);
        let mut registry = CommandRegistry::new();
        register_script_commands(game.command_table(), &mut registry)
            .map_err(|e| format!("registering CT1 script commands: {e:?}"))?;
        let mut unimplemented_step_counts = [0u64; COMMAND_SLOTS * 2];
        let mut vm_error_counts = FixedErrorCounts::new();
        let mut param_error_counts = BTreeMap::<String, u64>::new();
        let mut host_rejected_counts = BTreeMap::<String, u64>::new();
        let mut frame_vm = ScriptVm::new();
        if let Some(script) = quest_script.as_ref() {
            let mut locals = ScriptLocals::from_definitions(&script.locals).map_err(|e| format!("creating quest script locals: {e:?}"))?;
            let program = ScriptProgram { form_id: quest.quest_id, code: script.code, references: &script.references };
            for _frame in 0..steps {
                report.steps += 1;
                counters.clear_step();
                game.last_param_error = None;
                game.last_host_rejection = None;
                game.set_active_event(0, None);
                game.last_param_error = None;
                game.last_host_rejection = None;
                let result = {
                    let mut counted = CountingHost { inner: game.as_mut(), counters: &counters, fixed_delta_opcode };
                    frame_vm.run(&program, &mut locals, &mut counted, &mut registry)
                };
                drain_transient_queues(&mut game);
                if result.is_ok() { report.clean_steps += 1; }
                else if let Err(error) = &result {
                    let mut debug_name = FixedText::new();
                    let _ = write!(&mut debug_name, "{:?}", error);
                    let kind = error_variant_name(debug_name.as_str());
                    vm_error_counts.add(kind);
                    accumulate_execution_error_details(kind, table, game.as_ref(), &counters, &mut param_error_counts, &mut host_rejected_counts);
                    if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] quest {:08X}: {error:?} param={:?} host={:?}", quest.quest_id, game.last_param_error, game.last_host_rejection); }
                    if report.first_error.is_none() { report.first_error = Some(format!("{error:?}")); }
                }
                accumulate_unimplemented(&counters, &mut unimplemented_step_counts);
            }
        }

        let mut stage_vm = ScriptVm::new();
        let mut stage_locals = ScriptLocals::new();
        for stage_index in 0..quest.stage_count() {
            let stage = quest.stage_at(stage_index).ok_or_else(|| "invalid QPK1 quest stage".to_owned())?;
            report.steps += 1;
            counters.clear_step();
            game.last_param_error = None;
            game.last_host_rejection = None;
            let (code, references) = build_set_stage_program(quest.quest_id, stage);
            let program = ScriptProgram { form_id: quest.quest_id, code: &code, references: &references };
            let result = {
                let mut counted = CountingHost { inner: game.as_mut(), counters: &counters, fixed_delta_opcode };
                stage_vm.run(&program, &mut stage_locals, &mut counted, &mut registry)
            };
            drain_transient_queues(&mut game);
            if result.is_ok() { report.clean_steps += 1; }
            else if let Err(error) = &result {
                let mut debug_name = FixedText::new();
                let _ = write!(&mut debug_name, "{:?}", error);
                let kind = error_variant_name(debug_name.as_str());
                vm_error_counts.add(kind);
                accumulate_execution_error_details(kind, table, game.as_ref(), &counters, &mut param_error_counts, &mut host_rejected_counts);
                if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] quest {:08X} stage step: {error:?} param={:?} host={:?} failing={:?}", quest.quest_id, game.last_param_error, game.last_host_rejection, counters.last_failure.get()); }
                if report.first_error.is_none() { report.first_error = Some(format!("{error:?}")); }
            }
            accumulate_unimplemented(&counters, &mut unimplemented_step_counts);
        }

        for index in 0..COMMAND_SLOTS {
            for (expression, slot) in [(false, index * 2), (true, index * 2 + 1)] {
                let count = unimplemented_step_counts[slot];
                if count != 0 {
                    let opcode = FIRST_COMMAND_OPCODE + index as u16;
                    let name = table.lookup(opcode).map(|cmd| cmd.name.to_owned()).unwrap_or_else(|| "<not-in-CT1>".to_owned());
                    report.unimplemented.push(UnimplementedOpcode { expression, opcode, name, steps: count, quests: 1 });
                }
            }
        }
        for entry in &vm_error_counts.entries[..vm_error_counts.len] {
            if entry.used {
                report.vm_errors.push(ErrorCount { kind: entry.name.as_str().to_owned(), steps: entry.steps, quests: 1 });
            }
        }
        for (kind, steps) in param_error_counts {
            report.param_errors.push(ErrorCount { kind, steps, quests: 1 });
        }
        for (kind, steps) in host_rejected_counts {
            report.host_rejected.push(ErrorCount { kind, steps, quests: 1 });
        }
        let _ = faction_rejections;
        Ok(())
    })();

    if let Err(error) = setup {
        report.setup_error = Some(error.clone());
        report.first_error = Some(format!("setup: {error}"));
        report.steps = 0;
        report.clean_steps = 0;
        report.unimplemented.clear();
        report.vm_errors.clear();
        report.param_errors.clear();
        report.host_rejected.clear();
    }
    report
}

fn build_set_stage_program(quest_id: u32, stage: u16) -> (Vec<u8>, [ScriptReference; 1]) {
    let mut payload = Vec::with_capacity(10);
    payload.extend_from_slice(&2u16.to_le_bytes());
    payload.push(b'r');
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.push(b'n');
    payload.extend_from_slice(&i32::from(stage).to_le_bytes());
    let mut code = Vec::with_capacity(payload.len() + 4);
    code.extend_from_slice(&0x1039u16.to_le_bytes());
    code.extend_from_slice(&(payload.len() as i16).to_le_bytes());
    code.extend_from_slice(&payload);
    (code, [ScriptReference::from_scro(quest_id)])
}

fn aggregate_report(aggregate: &mut Aggregate, report: &QuestReport) {
    for row in &report.unimplemented {
        let entry = aggregate.opcodes.entry((row.expression, row.opcode)).or_default();
        entry.steps += row.steps;
        entry.quests += 1;
    }
    merge_error_map(&mut aggregate.vm_errors, &report.vm_errors);
    merge_error_map(&mut aggregate.param_errors, &report.param_errors);
    merge_error_map(&mut aggregate.host_rejected, &report.host_rejected);
}

fn sorted_errors(map: &BTreeMap<String, Ranked>) -> Vec<FailureRank> {
    let mut rows: Vec<_> = map.iter().map(|(key, value)| FailureRank { label: key.clone(), steps: value.steps, quests: value.quests }).collect();
    rows.sort_by(|a, b| b.steps.cmp(&a.steps).then_with(|| a.label.cmp(&b.label)));
    rows
}

/// Run one packed quest with a fresh GameState. Pack parsing is zero-copy;
/// runtime form/faction state is initialized for this quest only.
pub fn run_quest<'p, 'ct1>(pack: &Qpack<'p>, quest_index: usize, table: CommandTable<'ct1>, steps: u32) -> QuestReport {
    let Some(quest) = pack.quest(quest_index) else {
        return QuestReport {
            quest_index,
            quest_id: 0,
            editor_id: "<invalid-quest-index>".to_owned(),
            steps: 0,
            clean_steps: 0,
            first_error: Some("invalid QPK1 quest index".to_owned()),
            setup_error: Some("invalid QPK1 quest index".to_owned()),
            unimplemented: Vec::new(), vm_errors: Vec::new(), param_errors: Vec::new(), host_rejected: Vec::new(),
        };
    };
    let (base_factions, rejected) = load_base_factions(pack);
    // c-291: report a world-table load failure instead of running on an empty world.
    let base_world = load_world_state(pack).unwrap_or_else(|error| { eprintln!("questrun: world table not loaded: {error}"); WorldState::default() });
    run_quest_with_factions(pack, quest_index, quest, table, steps, &base_factions, &base_world, rejected)
}

/// c-118 (GPT 39-A): the game-wide reference + quest registry, built once per run.
fn load_world_state(pack: &Qpack<'_>) -> Result<WorldState, String> {
    let mut refs = Vec::with_capacity(pack.world_ref_count());
    for index in 0..pack.world_ref_count() {
        refs.push(pack.world_ref_at(index).ok_or_else(|| format!("invalid world reference row {index}"))?);
    }
    let mut cells = Vec::with_capacity(pack.world_cell_count());
    for index in 0..pack.world_cell_count() {
        let (id, worldspace, flags, name) = pack.world_cell_at(index).ok_or_else(|| format!("invalid world cell row {index}"))?;
        cells.push(WorldCellEntry::new(id, worldspace, flags & 1 != 0, flags & 2 != 0, name.to_owned())
            .ok_or_else(|| format!("invalid CELL FormID {id:08X}"))?);
    }
    let mut quests = Vec::with_capacity(pack.quest_count());
    for index in 0..pack.quest_count() {
        let quest = pack.quest(index).ok_or_else(|| format!("invalid QUST row {index}"))?;
        let stages: Vec<u16> = (0..quest.stage_count()).filter_map(|i| quest.stage_at(i)).collect();
        let objectives: Vec<u32> = (0..quest.objective_count()).filter_map(|i| quest.objective_at(i)).collect();
        quests.push(WorldQuestEntry::new(quest.quest_id, quest.start_game_enabled, &stages, &objectives)
            .ok_or_else(|| format!("invalid WorldQuestEntry {:08X}", quest.quest_id))?);
    }
    let refs = WorldRefs::new(refs, cells).map_err(|e| e.to_string())?;
    let quests = WorldQuests::new(quests).map_err(|e| e.to_string())?;
    Ok(WorldState::new(refs, quests))
}

/// Run every quest sequentially. The base faction table is built once, then
/// cloned into each fresh heap-allocated GameState; CT1 and QPK are shared.
pub fn run_all<'p, 'ct1>(pack: &Qpack<'p>, table: CommandTable<'ct1>, steps: u32) -> AllReport {
    run_all_with_limit(pack, table, steps, None)
}

/// Same runner with an optional prefix limit for quick PC diagnostics.
pub fn run_all_with_limit<'p, 'ct1>(
    pack: &Qpack<'p>,
    table: CommandTable<'ct1>,
    steps: u32,
    limit: Option<usize>,
) -> AllReport {
    let quest_count = limit.unwrap_or(pack.quest_count()).min(pack.quest_count());
    let (base_factions, faction_rejections) = load_base_factions(pack);
    let (base_world, world_error) = match load_world_state(pack) { Ok(w) => (w, None), Err(e) => (WorldState::default(), Some(e)) };
    let mut aggregate = Aggregate::default();
    let mut out = String::new();
    let mut total_steps = 0u64;
    let mut clean_steps = 0u64;
    let mut quests_all_steps_clean = 0usize;

    for index in 0..quest_count {
        let report = match pack.quest(index) {
            Some(quest) => run_quest_with_factions(pack, index, quest, table, steps, &base_factions, &base_world, faction_rejections),
            None => continue,
        };
        let _ = writeln!(out, "{}", report.summary_line());
        total_steps += report.steps;
        clean_steps += report.clean_steps;
        if report.clean_steps == report.steps && report.setup_error.is_none() { quests_all_steps_clean += 1; }
        aggregate_report(&mut aggregate, &report);
    }

    let clean_percent = if total_steps == 0 { 100.0 } else { clean_steps as f64 * 100.0 / total_steps as f64 };
    let totals_line = format!("totals quests={} quests_all_steps_clean={} steps={} clean_steps={} clean_percent={:.2}%",
        quest_count, quests_all_steps_clean, total_steps, clean_steps, clean_percent);
    let _ = writeln!(out, "{totals_line}");
    let _ = writeln!(out, "world_refs={} world_cells={} world_error={:?}", pack.world_ref_count(), pack.world_cell_count(), world_error);
    let _ = writeln!(out, "factions={} relations={} npc_memberships={} faction_capacity_rejections={}",
        pack.faction_count(), base_factions.relation_count(), base_factions.rank_entry_count(), faction_rejections);

    let mut ranked_failures = Vec::new();
    let _ = writeln!(out, "\nranked_unimplemented_statement_expression_opcodes (steps desc):");
    let mut opcodes: Vec<_> = aggregate.opcodes.iter().map(|(key, value)| (*key, value.steps, value.quests)).collect();
    opcodes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if opcodes.is_empty() { let _ = writeln!(out, "  <none>"); }
    for ((expression, opcode), count, quests) in opcodes {
        let name = table.lookup(opcode).map(|cmd| cmd.name).unwrap_or("<not-in-CT1>");
        let kind = if expression { "expression" } else { "statement" };
        let label = format!("{kind} 0x{opcode:04X} {name}");
        let _ = writeln!(out, "  {label} steps={count} quests={quests}");
        ranked_failures.push(FailureRank { label, steps: count, quests });
    }
    for (heading, map) in [
        ("ranked_VmError_kinds", &aggregate.vm_errors),
        ("ranked_ParamError_kinds", &aggregate.param_errors),
        ("ranked_HostRejected_sites", &aggregate.host_rejected),
    ] {
        let _ = writeln!(out, "\n{heading} (steps desc):");
        let rows = sorted_errors(map);
        if rows.is_empty() { let _ = writeln!(out, "  <none>"); }
        for row in rows {
            let _ = writeln!(out, "  {} steps={} quests={}", row.label, row.steps, row.quests);
            ranked_failures.push(FailureRank { label: format!("{heading} {}", row.label), steps: row.steps, quests: row.quests });
        }
    }
    ranked_failures.sort_by(|a, b| b.steps.cmp(&a.steps).then_with(|| a.label.cmp(&b.label)));
    let top_failures = ranked_failures.into_iter().take(10).collect();
    let _ = writeln!(out, "\nclock_note: GetSecondsPassed is pinned to 1/60s when used; other world/game clocks are not advanced.");
    let _ = writeln!(out, "counting_note: opcode/error counts are deduplicated per execution step; quests are distinct QUST FormIDs.");
    AllReport { quest_count, quests_all_steps_clean, steps: total_steps,
        clean_steps, clean_percent, totals_line, top_failures, output: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_ct1() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"CT1\0");
        push_u16(&mut bytes, crate::params::CT1_VERSION);
        push_u16(&mut bytes, 0); // commands
        push_u32(&mut bytes, 0); // params
        push_u32(&mut bytes, 0); // strings
        bytes
    }
    fn diagnostic_ct1() -> Vec<u8> {
        let strings = b"DoThing\0Do\0Quest\0";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"CT1\0");
        push_u16(&mut bytes, crate::params::CT1_VERSION);
        push_u16(&mut bytes, 1); // command count
        push_u32(&mut bytes, 1); // parameter count
        push_u32(&mut bytes, strings.len() as u32);
        push_u32(&mut bytes, 0x1234); // opcode
        push_u32(&mut bytes, 0); // long name: DoThing
        push_u32(&mut bytes, 8); // short name: Do
        push_u16(&mut bytes, 0); // no reference
        push_u16(&mut bytes, 1); // one parameter
        push_u32(&mut bytes, 0); // first parameter
        bytes.push(0); // statement command
        bytes.push(0); // default parser
        push_u16(&mut bytes, 0); // reserved
        push_u32(&mut bytes, 0); // flags
        push_u32(&mut bytes, 11); // parameter type name: Quest
        push_u32(&mut bytes, 0x07); // ParamInfo type id
        push_u32(&mut bytes, 0); // required
        bytes.extend_from_slice(strings);
        bytes
    }
    #[test]
    fn ranked_diagnostics_keep_command_reason_variant_and_parameter_type() {
        let bytes = diagnostic_ct1();
        let table = CommandTable::parse(&bytes).unwrap();
        let missing = param_error_label(
            table,
            0x1234,
            ParamError::MissingRequiredParameter { index: 0 },
        );
        assert_eq!(
            missing,
            "DoThing 0x1234: MissingRequiredParameter param_type=Quest/0x07",
        );
        let rejected = param_error_label(
            table,
            0x1234,
            ParamError::ReferenceRejected { type_id: 0x07, index: 1 },
        );
        assert_eq!(
            rejected,
            "DoThing 0x1234: ReferenceRejected param_type=Quest/0x07",
        );
        assert_eq!(
            host_rejection_label(0x1234, "DoThing", "quest stage was not registered"),
            "DoThing 0x1234: quest stage was not registered",
        );
    }
    #[test]
    fn execution_error_details_keep_param_error_variant_and_report_accessor_failures() {
        let bytes = diagnostic_ct1();
        let table = CommandTable::parse(&bytes).unwrap();
        let mut evaluator = crate::operands::ScriptOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_REF_ID, &mut evaluator);
        game.last_param_error = Some((
            0x1234,
            ParamError::ReferenceRejected { type_id: 0x07, index: 1 },
        ));
        let counters = FixedCounters::new();
        counters.record_failure(0x1234, VmError::InvalidCommandParameter);
        let mut param_errors = BTreeMap::new();
        let mut host_rejected = BTreeMap::new();
        accumulate_execution_error_details(
            "InvalidCommandParameter", table, &game, &counters,
            &mut param_errors, &mut host_rejected,
        );
        assert!(param_errors.keys().any(|label| {
            label.contains("ReferenceRejected") && label.contains("Quest(0x07)")
        }));
        game.last_param_error = None;
        counters.clear_step();
        counters.record_failure(0x1234, VmError::InvalidCommandParameter);
        accumulate_execution_error_details(
            "InvalidCommandParameter", table, &game, &counters,
            &mut param_errors, &mut host_rejected,
        );
        assert!(param_errors.keys().any(|label| label.contains("host accessor/numeric guard")));
    }
    #[test]
    fn roundtrips_and_runs_one_synthetic_quest() {
        let mut writer = QpackWriter::new();
        let mut quest = QpackQuest::new(0x0100_0001, "SyntheticQuest");
        let mut script = QpackScript::new(0x0100_0002, vec![0; 20], vec![0x11, 0, 0, 0]); // END
        script.references.push(QpackReference { form_id: Some(0x0100_0001), variable_id: None });
        let mut slsd = vec![0u8; 0x18];
        slsd[0..4].copy_from_slice(&7u32.to_le_bytes());
        slsd[8..16].copy_from_slice(&2.5f64.to_le_bytes());
        script.locals.push(QpackLocal::new(slsd, b"fValue\0".to_vec()));
        quest.quest_script = Some(script);
        writer.add_quest(quest).unwrap();
        writer.add_form_metadata(FormMetadata::new(PLAYER_REF_ID, 0x3b)).unwrap();
        writer.add_form_metadata(FormMetadata::new(0x0100_0001, 0x47)).unwrap();
        writer.add_global(0x0100_0003, 1.25).unwrap();
        writer.add_fact_xnam(0x0010_4c6e, &[
            0xf6, 0xb3, 0x10, 0x00, 0, 0, 0, 0, 2, 0, 0, 0,
        ]).unwrap();
        writer.add_npc_snam(0x0010_4e84, &[
            0x6e, 0x4c, 0x10, 0x00, 0, 0x4f, 0x44, 0x4c,
        ]).unwrap();
        let bytes = writer.finish().unwrap();
        let pack = Qpack::parse(&bytes).unwrap();
        assert_eq!(pack.quest_count(), 1);
        assert_eq!(pack.global_at(0), Some((0x0100_0003, 1.25)));
        assert_eq!(pack.fact_entry_count(), 1);
        assert_eq!(pack.npc_entry_count(), 1);
        assert_eq!(pack.faction_count(), 1);
        let table_bytes = tiny_ct1();
        let table = CommandTable::parse(&table_bytes).unwrap();
        let report = run_quest(&pack, 0, table, 1);
        assert_eq!(report.steps, 1);
        assert_eq!(report.clean_steps, 1);
        assert_eq!(report.first_error, None);
        assert_eq!(report.editor_id, "SyntheticQuest");
    }

    #[test]
    fn info_begin_end_scripts_round_trip_and_qpk_v2_remains_readable() {
        let info_id = 0x0100_1234;
        let mut writer = QpackWriter::new();
        let mut begin = QpackScript::new(info_id, vec![1, 2, 3], vec![0x11, 0, 0, 0]);
        begin.references.push(QpackReference { form_id: Some(0x0100_5678), variable_id: None });
        let mut slsd = vec![0u8; 0x18];
        slsd[0..4].copy_from_slice(&9u32.to_le_bytes());
        begin.locals.push(QpackLocal::new(slsd, b"fCounter\0".to_vec()));
        let end = QpackScript::new(info_id, vec![4, 5], vec![0x1e, 0, 0, 0]);
        writer.add_info(info_id, 0x0100_2222, 0x0100_3333, Some(begin), Some(end)).unwrap();
        let bytes = writer.finish().unwrap();
        assert_eq!(read_u16(&bytes, 4), Some(4));
        let pack = Qpack::parse(&bytes).unwrap();
        assert_eq!(pack.version(), QPK_VERSION);
        assert_eq!(pack.info_count(), 1);
        let info = pack.info_scripts(info_id).unwrap();
        assert_eq!(info.info_id, info_id);
        assert_eq!(info.dial_id, 0x0100_2222);
        assert_eq!(info.quest_id, 0x0100_3333);
        let begin = info.begin_script().unwrap();
        assert_eq!(begin.schr(), [1, 2, 3]);
        assert_eq!(begin.code(), [0x11, 0, 0, 0]);
        assert_eq!(begin.reference_at(0), Some(ScriptReference::from_scro(0x0100_5678)));
        assert_eq!(begin.local_count(), 1);
        assert_eq!(info.end_script().unwrap().code(), [0x1e, 0, 0, 0]);
        assert!(pack.info_scripts(0x0100_9999).is_none());
        let mut v3_info_writer = QpackWriter::new();
        v3_info_writer.add_info(0x0100_8888, 0x0100_2222, 0x0100_3333,
            Some(QpackScript::new(0x0100_8888, vec![1], vec![0x11, 0, 0, 0])), None).unwrap();
        let v3_info_bytes = v3_info_writer.finish_v3().unwrap();
        let v3_info = Qpack::parse(&v3_info_bytes).unwrap();
        assert_eq!(v3_info.version(), QPK_VERSION_V3);
        assert_eq!(v3_info.info_count(), 1);
        // Convert a v3 pack with a real QUST row back to the byte-exact v2 layout.
        let mut legacy_writer = QpackWriter::new();
        legacy_writer.add_quest(QpackQuest::new(0x0100_0001, "LegacyQuest")).unwrap();
        let v3 = legacy_writer.finish_v3().unwrap();
        let mut v2 = v3[..QPK_V2_HEADER_SIZE].to_vec();
        v2[4..6].copy_from_slice(&QPK_VERSION_V2.to_le_bytes());
        v2[6..8].copy_from_slice(&(QPK_V2_HEADER_SIZE as u16).to_le_bytes());
        for at in [36usize, 40, 44, 48, 52, 56, 60, 64] {
            let old = read_u32(&v2, at).unwrap();
            v2[at..at + 4].copy_from_slice(&old.saturating_sub(8).to_le_bytes());
        }
        let old_len = read_u32(&v2, 68).unwrap();
        v2[68..72].copy_from_slice(&old_len.saturating_sub(8).to_le_bytes());
        let mut legacy_tail = v3[QPK_V3_HEADER_SIZE..].to_vec();
        let old_quest_blob_at = read_u32(&legacy_tail, 4).unwrap();
        legacy_tail[4..8].copy_from_slice(&old_quest_blob_at.saturating_sub(8).to_le_bytes());
        v2.extend_from_slice(&legacy_tail);
        let legacy = Qpack::parse(&v2).unwrap();
        assert_eq!(legacy.info_count(), 0);
        assert_eq!(legacy.quest_count(), 1);
        assert_eq!(legacy.quest(0).unwrap().editor_id, "LegacyQuest");
    }

    #[test]
    fn rejects_corrupt_section_offsets_and_script_references() {
        let mut writer = QpackWriter::new();
        writer.add_quest(QpackQuest::new(1, "Q")).unwrap();
        let mut bytes = writer.finish().unwrap();
        bytes[36..40].copy_from_slice(&0u32.to_le_bytes()); // v2: quest_index_at offset
        assert!(matches!(Qpack::parse(&bytes), Err(QpackError::BadHeader)));
    }
    #[test]
    fn quest_processing_delay_round_trips_and_legacy_blob_defaults_to_five_seconds() {
        let mut writer = QpackWriter::new();
        let mut quest = QpackQuest::new(0x0100_0001, "DelayedQuest");
        quest.processing_delay = 7.25;
        writer.add_quest(quest).unwrap();
        let bytes = writer.finish().unwrap();
        let pack = Qpack::parse(&bytes).unwrap();
        assert_eq!(pack.quest(0).unwrap().processing_delay, 7.25);

        // Remove the optional four-byte suffix to model a pre-change QPK v3
        // quest blob. It must remain valid and receive the five-second default.
        let mut legacy = bytes;
        let index_at = read_u32(&legacy, 36).unwrap() as usize;
        let row_at = index_at;
        let blob_at = read_u32(&legacy, row_at + 4).unwrap() as usize;
        let blob_len = read_u32(&legacy, row_at + 8).unwrap() as usize;
        legacy.drain(blob_at + blob_len - 4..blob_at + blob_len);
        legacy[row_at + 8..row_at + 12].copy_from_slice(&((blob_len - 4) as u32).to_le_bytes());
        let total_len = read_u32(&legacy, 68).unwrap() as usize;
        legacy[68..72].copy_from_slice(&((total_len - 4) as u32).to_le_bytes());
        assert_eq!(Qpack::parse(&legacy).unwrap().quest(0).unwrap().processing_delay, 5.0);
    }

    #[test]
    fn installed_qpack_runtime_runs_an_active_quest_on_its_tick_interval() {
        let quest_id = 0x0100_0001;
        let mut quest = QpackQuest::new(quest_id, "TickQuest");
        quest.start_game_enabled = true;
        quest.processing_delay = 0.25;
        quest.quest_script = Some(QpackScript::new(0x0100_0002, Vec::new(), vec![0x11, 0, 0, 0]));
        let mut writer = QpackWriter::new();
        writer.add_quest(quest).unwrap();
        let bytes = writer.finish().unwrap();
        let pack = Qpack::parse(&bytes).unwrap();

        let ct1 = tiny_ct1();
        let game_table = CommandTable::parse(&ct1).unwrap();
        let runner_table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = crate::operands::ScriptOperandEvaluator;
        let mut game = GameState::with_capacity(
            game_table,
            PLAYER_REF_ID,
            &mut evaluator,
            crate::host::GameCapacity::whole_game(),
        );
        install_quest_runtime(&mut game, &pack, &runner_table).unwrap();
        assert!(game.quests.get(quest_id).unwrap().active);
        game.tick(0.24).unwrap();
        game.tick(0.02).unwrap();
    }
    #[test]
    fn sav7_round_trips_quest_globals_and_persistent_quest_locals() {
        let quest_id = 0x0100_0001;
        let global_id = 0x0100_0010;
        let local_id = 17u32;

        // Hand-build a full SLSD/SCVR pair; the local's initial value is 1.25.
        let mut slsd = vec![0u8; 0x18];
        slsd[0..4].copy_from_slice(&local_id.to_le_bytes());
        slsd[8..16].copy_from_slice(&1.25f64.to_le_bytes());
        let mut script = QpackScript::new(0x0100_0002, Vec::new(), vec![0x11, 0, 0, 0]);
        script.locals.push(QpackLocal::new(slsd, b"fCounter\0".to_vec()));

        let mut quest = QpackQuest::new(quest_id, "SaveRoundTripQuest");
        quest.start_game_enabled = true;
        quest.stages = vec![10, 20];
        quest.objectives = vec![100, 200];
        quest.quest_script = Some(script);
        let mut writer = QpackWriter::new();
        writer.add_quest(quest).unwrap();
        writer.add_global(global_id, 3.0).unwrap();
        let qpk_bytes = writer.finish().unwrap();
        let pack = Qpack::parse(&qpk_bytes).unwrap();
        let ct1 = tiny_ct1();

        let source_game_table = CommandTable::parse(&ct1).unwrap();
        let source_runner_table = CommandTable::parse(&ct1).unwrap();
        let mut source_eval = crate::operands::ScriptOperandEvaluator;
        let mut source = GameState::with_capacity(
            source_game_table, PLAYER_REF_ID, &mut source_eval,
            crate::host::GameCapacity::whole_game(),
        );
        install_quest_runtime(&mut source, &pack, &source_runner_table).unwrap();
        {
            let state = source.quests.get_or_create(quest_id).unwrap();
            state.set_stage(10);
            state.set_stage(20);
            state.completed = true;
            state.set_objective_displayed(100, true);
            state.set_objective_completed(200, true);
            state.set_var(3, 3.5);
        }
        source.quests.active_quest = quest_id;
        source.globals.iter_mut().find(|row| row.form_id == global_id).unwrap().value = 42.25;
        source.restore_quest_script_locals(&[]).unwrap();
        assert_eq!(source.save_quest_script_locals(), vec![(quest_id, local_id, 1.25)]);
        source.restore_quest_script_locals(&[(quest_id, local_id, 91.75)]).unwrap();

        let save_bytes = crate::save::save(&source, &crate::save::SaveExtra::default());
        assert_eq!(u16::from_le_bytes([save_bytes[4], save_bytes[5]]), 7);

        let target_game_table = CommandTable::parse(&ct1).unwrap();
        let target_runner_table = CommandTable::parse(&ct1).unwrap();
        let mut target_eval = crate::operands::ScriptOperandEvaluator;
        let mut target = GameState::with_capacity(
            target_game_table, PLAYER_REF_ID, &mut target_eval,
            crate::host::GameCapacity::whole_game(),
        );
        install_quest_runtime(&mut target, &pack, &target_runner_table).unwrap();
        crate::save::load(&save_bytes, &mut target).unwrap();

        assert_eq!(target.quests.active_quest, quest_id);
        let loaded = target.quests.get(quest_id).unwrap();
        assert!(loaded.active);
        assert!(loaded.completed);
        assert_eq!(loaded.current_stage, 20);
        assert_eq!(&loaded.reached_stages[..loaded.reached_stage_count], &[10, 20]);
        assert_eq!(loaded.objective_count, 2);
        assert_eq!(loaded.objectives[0].objective_id, 100);
        assert!(loaded.objectives[0].displayed);
        assert!(!loaded.objectives[0].completed);
        assert_eq!(loaded.objectives[1].objective_id, 200);
        assert!(loaded.objectives[1].displayed);
        assert!(loaded.objectives[1].completed);
        assert_eq!(loaded.get_var(3), 3.5);
        assert_eq!(target.globals.iter().find(|row| row.form_id == global_id).unwrap().value, 42.25);
        assert_eq!(target.save_quest_script_locals(), vec![(quest_id, local_id, 91.75)]);
    }
    fn tiny_gms1() -> Vec<u8> {
        // Hand-built GMS1 records: f32, i32, and string, sorted by EDID.
        let entries = [
            ("fReputationBumpMinor", 2u8, 0.25f32.to_bits()),
            ("iGameDay", 3u8, 4u32),
            ("sAccept", 1u8, 0u32),
        ];
        let mut records = Vec::new();
        let mut pool = Vec::new();
        for (name, kind, value_a) in entries {
            let name_at = u32_len(pool.len()).unwrap();
            pool.extend_from_slice(name.as_bytes());
            let name_len = u32_len(name.len()).unwrap();
            let (value_a, value_b) = if kind == 1 {
                let offset = u32_len(pool.len()).unwrap();
                pool.extend_from_slice(b"Accept");
                (offset, 6u32)
            } else {
                (value_a, 0u32)
            };
            push_u32(&mut records, name_at);
            push_u32(&mut records, name_len);
            records.push(kind);
            records.extend_from_slice(&[0, 0, 0]);
            push_u32(&mut records, value_a);
            push_u32(&mut records, value_b);
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"GMS1");
        push_u16(&mut bytes, 1);
        push_u16(&mut bytes, GMS1_ENTRY_SIZE as u16);
        push_u32(&mut bytes, entries.len() as u32);
        push_u32(&mut bytes, pool.len() as u32);
        bytes.extend_from_slice(&records);
        bytes.extend_from_slice(&pool);
        bytes
    }

    #[test]
    fn qpk_v4_round_trips_named_globals_repu_and_gmst() {
        let mut writer = QpackWriter::new();
        writer.add_global(0x0100_0010, 8.0).unwrap();
        writer.add_global_editor_id(0x0100_0010, "GameHour").unwrap();
        writer.add_reputation(0x0100_0020, "RepGood", 0.75).unwrap();
        let gmst = tiny_gms1();
        writer.set_gmst_blob(&gmst).unwrap();

        let bytes = writer.finish().unwrap();
        let pack = Qpack::parse(&bytes).unwrap();
        assert_eq!(pack.version(), QPK_VERSION);
        assert_eq!(pack.global_editor_id_at(0), Some((0x0100_0010, "GameHour")));
        assert_eq!(pack.global_by_editor_id("gamehour"), Some((0x0100_0010, 8.0)));
        let reputation = pack.reputation_by_form_id(0x0100_0020).unwrap();
        assert_eq!(reputation.editor_id, "RepGood");
        assert_eq!(reputation.data, 0.75);
        assert_eq!(pack.reputation_by_editor_id("repgood").unwrap().form_id, 0x0100_0020);
        assert_eq!(pack.gmst_string("SACCEPT"), Some("Accept"));
        assert_eq!(pack.gmst_f32("freputationbumpminor"), Some(0.25));
        assert_eq!(pack.gmst_i32("IGAMEDAY"), Some(4));
        assert_eq!(pack.gmst_f32("fMissing"), None);
    }
    #[test]
    fn qpk_v5_round_trips_messages_quest_names_and_objective_text() {
        let mut writer = QpackWriter::new();
        writer.add_quest(QpackQuest::new(0x0100_0001, "TextQuest")).unwrap();
        let info_id = 0x0100_0003;
        writer.add_info(
            info_id,
            0x0100_0004,
            0x0100_0001,
            Some(QpackScript::new(info_id, vec![1], vec![0x11, 0, 0, 0])),
            Some(QpackScript::new(info_id, vec![2], vec![0x11, 0, 0, 0])),
        ).unwrap();
        writer.add_global(0x0100_0010, 8.0).unwrap();
        writer.add_global_editor_id(0x0100_0010, "GameHour").unwrap();
        writer.add_reputation(0x0100_0020, "RepGood", 0.75).unwrap();
        writer.set_gmst_blob(&tiny_gms1()).unwrap();
        writer.add_message(0x0100_0102, "Second", "Text two", 2, 8, "Interface\\Icons\\two.dds").unwrap();
        writer.add_message(0x0100_0101, "First", "Text one", 1, 5, "").unwrap();
        assert_eq!(writer.add_message(0x0100_0101, "Duplicate", "", 0, 0, ""), Err(QpackError::DuplicateMessage(0x0100_0101)));
        writer.set_quest_name(0x0100_0001, "A quest").unwrap();
        writer.set_quest_name(0x0100_0001, "The final quest name").unwrap();
        writer.add_objective_text(0x0100_0001, 20, "Second objective").unwrap();
        writer.add_objective_text(0x0100_0001, 10, "First objective").unwrap();
        writer.add_objective_text(0x0100_0001, 10, "First objective final").unwrap();
        let bytes = writer.finish().unwrap();
        assert_eq!(read_u16(&bytes, 4), Some(QPK_VERSION_V5));
        let pack = Qpack::parse(&bytes).unwrap();
        assert_eq!(pack.message_count(), 2);
        assert_eq!(pack.quest_name_count(), 1);
        assert_eq!(pack.objective_text_count(), 2);
        let info = pack.info_scripts(info_id).unwrap();
        assert_eq!(info.begin_script().unwrap().form_id, info_id);
        assert_eq!(info.end_script().unwrap().form_id, info_id);
        let first = pack.message(0x0100_0101).unwrap();
        assert_eq!(first.title, "First");
        assert_eq!(first.text, "Text one");
        assert_eq!(first.flags, 1);
        assert_eq!(first.display_time, 5);
        assert_eq!(first.icon_path, "");
        let second = pack.message(0x0100_0102).unwrap();
        assert_eq!(second.icon_path, "Interface\\Icons\\two.dds");
        assert_eq!(pack.quest_name(0x0100_0001), Some("The final quest name"));
        assert_eq!(pack.objective_text(0x0100_0001, 10), Some("First objective final"));
        assert_eq!(pack.objective_text(0x0100_0001, 20), Some("Second objective"));
        assert_eq!(pack.message(0x0100_9999), None);
        assert_eq!(pack.gmst_string("SACCEPT"), Some("Accept"));
        assert_eq!(pack.global_editor_id_at(0), Some((0x0100_0010, "GameHour")));
    }
    #[test]
    fn qpk_v6_round_trips_actor_base_levels_after_realistic_v5_sections() {
        let mut writer = QpackWriter::new();
        writer.add_quest(QpackQuest::new(0x0100_0001, "TextQuest")).unwrap();
        let info_id = 0x0100_0003;
        writer.add_info(
            info_id,
            0x0100_0004,
            0x0100_0001,
            Some(QpackScript::new(info_id, vec![1], vec![0x11, 0, 0, 0])),
            Some(QpackScript::new(info_id, vec![2], vec![0x11, 0, 0, 0])),
        ).unwrap();
        writer.add_global(0x0100_0010, 8.0).unwrap();
        writer.add_global_editor_id(0x0100_0010, "GameHour").unwrap();
        writer.add_reputation(0x0100_0020, "RepGood", 0.75).unwrap();
        writer.set_gmst_blob(&tiny_gms1()).unwrap();
        writer.add_message(0x0100_0102, "Second", "Text two", 2, 8, "Interface\\Icons\\two.dds").unwrap();
        writer.add_message(0x0100_0101, "First", "Text one", 1, 5, "").unwrap();
        writer.set_quest_name(0x0100_0001, "The final quest name").unwrap();
        writer.add_objective_text(0x0100_0001, 10, "First objective").unwrap();
        // Deliberately insert out of order; finish must sort by FormID.
        writer.add_actor_base_level(0x0100_3333, 18).unwrap();
        writer.add_actor_base_level(0x0100_0007, 7).unwrap();

        let bytes = writer.finish().unwrap();
        assert_eq!(read_u16(&bytes, 4), Some(QPK_VERSION_V6));
        let pack = Qpack::parse(&bytes).unwrap();
        assert_eq!(pack.actor_base_level_count(), 2);
        assert_eq!(pack.actor_base_level(0x0100_0007), Some(7));
        assert_eq!(pack.actor_base_level(0x0100_3333), Some(18));
        assert_eq!(pack.actor_base_level(0x0100_9999), None);
        assert_eq!(pack.message_count(), 2);
        assert_eq!(pack.quest_name(0x0100_0001), Some("The final quest name"));
        assert_eq!(pack.objective_text(0x0100_0001, 10), Some("First objective"));
        assert!(pack.info_scripts(info_id).unwrap().begin_script().is_some());

        // The trailer's reserved pad bytes are part of the v6 validation.
        let mut corrupt = bytes;
        let table_at = read_u32(&corrupt, corrupt.len() - 4).unwrap() as usize;
        corrupt[table_at + 6] = 1;
        assert!(matches!(Qpack::parse(&corrupt), Err(QpackError::BadHeader)));
    }
    #[test]
    fn qpk_v4_has_no_v5_text_tables_and_truncated_v5_tables_are_rejected() {
        let mut legacy_writer = QpackWriter::new();
        legacy_writer.add_quest(QpackQuest::new(0x0100_0001, "LegacyQuest")).unwrap();
        let legacy_bytes = legacy_writer.finish().unwrap();
        assert_eq!(read_u16(&legacy_bytes, 4), Some(4));
        let legacy = Qpack::parse(&legacy_bytes).unwrap();
        assert_eq!(legacy.message(0x0100_0002), None);
        assert_eq!(legacy.quest_name(0x0100_0001), None);
        assert_eq!(legacy.objective_text(0x0100_0001, 1), None);

        let mut writer = QpackWriter::new();
        writer.add_quest(QpackQuest::new(0x0100_0001, "TruncatedQuest")).unwrap();
        writer.add_message(0x0100_0101, "Title", "Body", 0, 6, "").unwrap();
        writer.set_quest_name(0x0100_0001, "Quest").unwrap();
        writer.add_objective_text(0x0100_0001, 1, "Objective").unwrap();
        let mut bytes = writer.finish().unwrap();
        assert_eq!(read_u16(&bytes, 4), Some(QPK_VERSION_V5));
        let objectives_at = read_u32(&bytes, 128).unwrap() as usize;
        let objective_count = read_u32(&bytes, 124).unwrap() as usize;
        let cut_at = objectives_at + objective_count * OBJECTIVE_TEXT_SIZE - 1;
        bytes.remove(cut_at);
        for at in [64usize, 100] {
            let old = read_u32(&bytes, at).unwrap();
            write_u32(&mut bytes, at, old - 1).unwrap();
        }
        let truncated_len = bytes.len() as u32;
        write_u32(&mut bytes, 68, truncated_len).unwrap();
        assert!(Qpack::parse(&bytes).is_err());
    }

}
/// One borrowed REPU row from the v4 pack.
#[derive(Debug, Clone, Copy)]
pub struct QpackReputationView<'a> {
    pub form_id: u32,
    pub editor_id: &'a str,
    pub data: f32,
}

/// c-209: real-data gate for what the Vita does at start (install the whole QPK runtime + derive the Player's
/// actor values). Run: FNV_BAKE=<logs/bake dir> cargo test -p game real_qpack -- --ignored --nocapture
#[cfg(test)]
mod real_data_install {
    #[test]
    #[ignore]
    fn real_qpack_installs_like_the_vita() {
        let Ok(dir) = std::env::var("FNV_BAKE") else { return };
        let dir = std::path::Path::new(&dir);
        let qpk = std::fs::read(dir.join("quests.qpk")).unwrap();
        let ct1 = std::fs::read(dir.join("cmdtable.ct1")).unwrap();
        let pack = super::Qpack::parse(&qpk).unwrap();
        let table = crate::params::CommandTable::parse(&ct1).unwrap();
        let runner = crate::params::CommandTable::parse(&ct1).unwrap();
        let mut evaluator = crate::operands::ScriptOperandEvaluator;
        let mut game = crate::host::GameState::with_capacity(table, 0x14, &mut evaluator, crate::host::GameCapacity::whole_game());
        super::install_quest_runtime(&mut game, &pack, &runner).expect("install_quest_runtime on the real QPK");
        // Per-tick cost over 20 s; backlog spreading must keep the frame cheap
        // without letting any active timed quest script exceed delay + 1 s.
        let (mut worst, mut total, mut slow) = (0u128, 0u128, 0u32);
        let mut active_since = vec![None; pack.quest_count()];
        for tick in 0..600 {
            let t = std::time::Instant::now();
            game.tick(1.0 / 30.0).expect("quest runtime tick");
            let us = t.elapsed().as_micros();
            worst = worst.max(us);
            total += us;
            if us > 4000 { slow += 1; }
            let now = (tick + 1) as f64 / 30.0;
            for quest_index in 0..pack.quest_count() {
                let quest = pack.quest(quest_index).unwrap();
                if quest.quest_script().is_none() {
                    active_since[quest_index] = None;
                    continue;
                }
                let active = game.quest(quest.quest_id).map(|state| state.active).unwrap_or(false);
                if !active {
                    active_since[quest_index] = None;
                    continue;
                }
                let started = *active_since[quest_index].get_or_insert(now);
                let (elapsed, delay) = game.quest_script_timing(quest.quest_id).expect("registered quest timer");
                if now - started >= delay + 1.0 {
                    assert!(elapsed <= delay + 1.0,
                        "quest {:08X} overdue: elapsed {:.3}s, delay {:.3}s", quest.quest_id, elapsed, delay);
                }
            }
        }
        println!("real QPK: {} quests installed; 600 ticks: total {} ms, worst {} us, {} ticks > 4 ms", pack.quest_count(), total / 1000, worst, slow);
        assert!(worst <= 2_000, "quest tick exceeded 2 ms: worst={worst} us");
        drop(game); // emits the opt-in top-10 quest-script and registry profile
    }
}
