//! Versioned, compact save files for fnv-vita.
//!
//! This is an engine-owned format, not a Bethesda .fos file. Defaults remain in
//! QPK/ESM; only world/reference overlays and quest runtime state are recorded.
//! Global values and script-variable slots are written in full because the
//! current GameState does not retain their authored baseline values.
//! v1 stores flat actor values. v2 retains that payload and appends, per
//! reference, a sparse `u16` layer count followed by `{u16 index, f32 base,
//! f32 permanent, f32 temporary, f32 damage}` rows. Rows are omitted when
//! all modifier layers are zero and the base equals the flat saved value;
//! unlisted values rebuild as base-only. v1 also rebuilds base-only layers.
//! v3 appends a bounded table of per-container, per-CNTO remaining counts.
//! v4 appends the rolled contents of containers that have been opened.
//! v5 appends the sorted runtime world-effect ledger, including door state.
//! v6 appends pending player skill/perk points, level-up events and the skill half-unit remainder.
//! v7 appends sorted retained timed-QUST locals as (quest FormID, local ID, f64) rows.
use crate::reputation::MAX_REPUTATIONS;
use crate::actor_values::{ActorValueLayers, ACTOR_VALUE_COUNT};
use crate::containers::{ContainerRollState, ContainerTakeState, MAX_CONTAINER_ROLLS, MAX_CONTAINER_ROLL_ITEMS, MAX_CONTAINER_TAKES};
use crate::factions::FactionTable;
use crate::host::{
    GameReferenceState, GameState, GlobalValue, ScriptVariable, Vec3, MAX_ACTOR_VALUES,
};
use crate::inventory::{Inventory, InvSlot, MAX_INV_SLOTS, MAX_PICKED_REFS};
use crate::quests::{
    QuestLog, QuestState, MAX_OBJECTIVES_PER_QUEST,
    MAX_STAGES_PER_QUEST,
};
use crate::world::{WorldCommandState, WorldState, WORLD_COMMAND_LEDGER_CAPACITY};
use core::fmt;
const MAGIC: &[u8; 4] = b"SAV1";
const LEGACY_MAGIC: &[u8; 8] = b"FNVSV001";
const VERSION: u16 = 7;
const REPUTATION_SAVE_MAGIC: [u8; 4] = *b"RPU1";
const REPUTATION_SAVE_FOOTER: [u8; 4] = *b"RPEX";
const REPUTATION_SAVE_FOOTER_LEN: usize = 12;
const REPUTATION_SAVE_ROW_LEN: usize = 12;
const MAX_HEADER_STRING: usize = 4096;
const MAX_QUEST_ROWS: usize = 4096;
const MAX_WORLD_QUEST_ROWS: usize = 4096;
const MAX_WORLD_REF_ROWS: usize = 65_536;
const MAX_REFERENCE_ROWS: usize = 16_384;
const MAX_GLOBAL_ROWS: usize = 65_536;
const MAX_SCRIPT_VARIABLE_ROWS: usize = 65_536;
const MAX_FACTION_ROWS: usize = 65_536;
const MAX_STOPPED_QUESTS: usize = 65_536;
const MAX_CLOCK_ROWS: usize = 65_536;
const MAX_QUEST_SCRIPT_LOCAL_ROWS: usize =
    crate::host::GameCapacity::whole_game().quest_runtimes * crate::vm::MAX_SCRIPT_LOCALS;
/// Data shown in a save list and the scene/player transform that lives outside
/// the script host. Position is also applied to `GameState` when loading.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveExtra {
    pub player_position: Vec3,
    pub player_rotation: Vec3,
    pub current_cell_name: String,
    pub game_days: u32,
    pub game_hours: f32,
    pub player_name: String,
    pub player_level: u32,
    pub play_time_seconds: u64,
    pub container_takes: ContainerTakeState,
    pub container_rolls: ContainerRollState,
}
impl Default for SaveExtra {
    fn default() -> Self {
        Self {
            player_position: Vec3::new(0.0, 0.0, 0.0),
            player_rotation: Vec3::new(0.0, 0.0, 0.0),
            current_cell_name: String::new(),
            game_days: 0,
            game_hours: 0.0,
            player_name: String::new(),
            player_level: 1,
            play_time_seconds: 0,
            container_takes: ContainerTakeState::new(),
            container_rolls: ContainerRollState::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveError {
    Truncated,
    BadMagic,
    VersionMismatch(u16),
    ChecksumMismatch,
    InvalidData,
    Capacity,
    MissingWorldReference(u32),
    MissingWorldQuest(u32),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("save file is truncated"),
            Self::BadMagic => f.write_str("save file has an invalid magic value"),
            Self::VersionMismatch(version) => write!(f, "unsupported save version {version}"),
            Self::ChecksumMismatch => f.write_str("save file checksum does not match"),
            Self::InvalidData => f.write_str("save file contains invalid data"),
            Self::Capacity => f.write_str("save data exceeds a runtime table capacity"),
            Self::MissingWorldReference(id) => write!(f, "save references unknown world FormID {id:#010x}"),
            Self::MissingWorldQuest(id) => write!(f, "save references unknown quest FormID {id:#010x}"),
        }
    }
}

impl std::error::Error for SaveError {}

#[derive(Debug)]
struct ReferenceSave {
    form_id: u32,
    base_form_id: u32,
    disabled: bool,
    dead: bool,
    cell_id: u32,
    position: Vec3,
    slots: Vec<InvSlot>,
    picked_refs: Vec<u32>,
    actor_values: Vec<(u16, f32)>,
    actor_value_layers: ActorValueLayers,
}

#[derive(Debug)]
struct WorldReferenceSave {
    form_id: u32,
    cell_id: u32,
    worldspace_id: u32,
    position: [f32; 3],
    disabled: bool,
    dead: bool,
}

#[derive(Debug)]
struct WorldQuestSave {
    quest_id: u32,
    current_stage: u16,
    running: bool,
    completed: bool,
    reached_stages: Vec<u16>,
    objectives: Vec<(u32, bool, bool)>,
}

#[derive(Debug)]
struct ParsedSave {
    extra: SaveExtra,
    player_cell_id: u32,
    engine_seconds: f64,
    player_xp: i64,
    pending_skill_points: u32,
    pending_perk_points: u32,
    pending_level_up_events: u32,
    skill_point_half_remainder: bool,
    active_quest: u32,
    quests: Vec<QuestState>,
    globals: Vec<GlobalValue>,
    script_variables: Vec<ScriptVariable>,
    quest_script_locals: Vec<(u32, u32, f64)>,
    faction_ranks: Vec<(u32, u32, i32)>,
    world_references: Vec<WorldReferenceSave>,
    references: Vec<ReferenceSave>,
    world_quests: Vec<WorldQuestSave>,
    stopped_quests: Vec<u32>,
    runtime_clocks: Vec<(u32, f64, f64)>,
    world_effects: Option<Vec<WorldCommandState>>,
}
/// Encode the currently tracked runtime state. The output vector is replaced.
pub fn write_save(game: &GameState<'_, '_>, extra: &SaveExtra, out: &mut Vec<u8>) {
    write_save_version(game, extra, out, VERSION);
}
fn write_save_version(
    game: &GameState<'_, '_>,
    extra: &SaveExtra,
    out: &mut Vec<u8>,
    version: u16,
) {
    out.clear();
    out.extend_from_slice(MAGIC);
    put_u16(out, version);
    put_u16(out, 0); // reserved flags
    put_u32(out, game.player_cell_id);
    put_vec3(out, extra.player_position);
    put_vec3(out, extra.player_rotation);
    put_u32(out, extra.game_days);
    put_f32(out, extra.game_hours);
    put_f64(out, game.save_game_time_seconds());
    put_u64(out, extra.play_time_seconds);
    put_u32(out, extra.player_level);
    put_i64(out, game.player_xp);
    put_u32(out, game.quests.active_quest);
    put_string(out, &extra.player_name);
    put_string(out, &extra.current_cell_name);

    // QuestLog contains only runtime-created/changed rows.
    put_u32(out, game.quests.count as u32);
    for quest in &game.quests.quests[..game.quests.count] {
        put_u32(out, quest.quest_id);
        put_u8(out, (quest.active as u8) | ((quest.completed as u8) << 1));
        put_u16(out, quest.current_stage);
        put_u16(out, quest.reached_stage_count as u16);
        for stage in &quest.reached_stages[..quest.reached_stage_count] {
            put_u16(out, *stage);
        }
        put_u16(out, quest.objective_count as u16);
        for objective in &quest.objectives[..quest.objective_count] {
            put_u32(out, objective.objective_id);
            put_u8(out, (objective.displayed as u8) | ((objective.completed as u8) << 1));
        }
        for value in quest.vars {
            put_f32(out, value);
        }
    }

    // GlobalValue has no authored-value baseline, so all occupied rows are saved.
    put_u32(out, game.globals.iter().filter(|value| value.used).count() as u32);
    for value in game.globals.iter().filter(|value| value.used) {
        put_u32(out, value.form_id);
        put_f64(out, value.value);
    }

    // These are runtime variable values stored by GameState, not the opaque
    // ScriptLocals owned by an external StageScriptRunner.
    put_u32(out, game.script_variables.iter().filter(|value| value.used).count() as u32);
    for value in game.script_variables.iter().filter(|value| value.used) {
        put_u32(out, value.form_id);
        put_u32(out, value.variable_id);
        put_f64(out, value.value);
    }

    let faction_rows: Vec<(u32, u32, i32)> = game.factions.runtime_rank_overrides().collect();
    put_u32(out, faction_rows.len() as u32);
    for (actor_id, faction_id, rank) in faction_rows {
        put_u32(out, actor_id);
        put_u32(out, faction_id);
        put_i32(out, rank);
    }

    let world_ref_rows: Vec<WorldReferenceSave> = game.world.refs.entries().iter().filter_map(|authored| {
        let form_id = authored.form_id();
        let current = game.world.refs.get(form_id)?;
        let position = current.position();
        let base_position = authored.position();
        let changed = current.is_disabled() != authored.initially_disabled()
            || current.is_dead() != authored.initially_dead()
            || current.cell_id() != authored.cell_id()
            || current.worldspace_id() != authored.worldspace_id()
            || position != base_position;
        changed.then_some(WorldReferenceSave {
            form_id,
            cell_id: current.cell_id(),
            worldspace_id: current.worldspace_id(),
            position,
            disabled: current.is_disabled(),
            dead: current.is_dead(),
        })
    }).collect();
    put_u32(out, world_ref_rows.len() as u32);
    for row in world_ref_rows {
        put_u32(out, row.form_id);
        put_u32(out, row.cell_id);
        put_u32(out, row.worldspace_id);
        for value in row.position { put_f32(out, value); }
        put_u8(out, (row.disabled as u8) | ((row.dead as u8) << 1));
    }

    let reference_rows: Vec<ReferenceSave> = game.references[..game.reference_count].iter().filter_map(|reference| {
        let authored = game.world.refs.authored_entry(reference.form_id);
        let default_disabled = authored.map(|value| value.initially_disabled()).unwrap_or(false);
        let default_dead = authored.map(|value| value.initially_dead()).unwrap_or(false);
        let default_cell = authored.map(|value| value.cell_id()).unwrap_or(0);
        let default_pos = authored.map(|value| value.position()).unwrap_or([0.0; 3]);
        let default_base = authored.map(|value| value.base_form_id()).unwrap_or(reference.form_id);
        let has_inventory = reference.inventory.slot_count != 0 || reference.inventory.picked_count != 0;
        let has_actor_layers = (0..ACTOR_VALUE_COUNT).any(|index| {
            actor_value_layer_needs_save(
                &reference.actor_value_layers, index, reference.actor_values[index],
            )
        });
        let has_actor_values = reference.actor_values.iter().any(|value| *value != 0.0)
            || has_actor_layers;
        let has_local_state = reference.disabled != default_disabled
            || reference.dead != default_dead
            || reference.cell_id != default_cell
            || [reference.position.x, reference.position.y, reference.position.z] != default_pos
            || reference.base_form_id != default_base;
        if !has_inventory && !has_actor_values && !has_local_state { return None; }
        let slots = reference.inventory.slots[..reference.inventory.slot_count].to_vec();
        let picked_refs = reference.inventory.picked_refs[..reference.inventory.picked_count].to_vec();
        let actor_values = reference.actor_values.iter().enumerate()
            .filter_map(|(index, value)| (*value != 0.0).then_some((index as u16, *value)))
            .collect();
        Some(ReferenceSave {
            form_id: reference.form_id,
            base_form_id: reference.base_form_id,
            disabled: reference.disabled,
            dead: reference.dead,
            cell_id: reference.cell_id,
            position: reference.position,
            slots,
            picked_refs,
            actor_values,
            actor_value_layers: reference.actor_value_layers,
        })
    }).collect();
    put_u32(out, reference_rows.len() as u32);
    for row in reference_rows {
        put_u32(out, row.form_id);
        put_u32(out, row.base_form_id);
        put_u8(out, (row.disabled as u8) | ((row.dead as u8) << 1));
        put_u32(out, row.cell_id);
        put_vec3(out, row.position);
        put_u16(out, row.slots.len() as u16);
        for slot in row.slots {
            put_u32(out, slot.item_id);
            put_i32(out, slot.count);
            put_f32(out, slot.unit_weight);
            put_i32(out, slot.unit_value);
        }
        put_u16(out, row.picked_refs.len() as u16);
        for id in row.picked_refs { put_u32(out, id); }
        put_u16(out, row.actor_values.len() as u16);
        for (index, value) in &row.actor_values {
            put_u16(out, *index);
            put_f32(out, *value);
        }
        if version >= 2 {
            let (base, permanent, temporary, damage) = row.actor_value_layers.layer_arrays();
            let needs_save = |index: usize| {
                let flat_value = row.actor_values.iter()
                    .find(|(saved_index, _)| usize::from(*saved_index) == index)
                    .map(|(_, value)| *value)
                    .unwrap_or(0.0);
                actor_value_layer_needs_save(&row.actor_value_layers, index, flat_value)
            };
            let layer_count = (0..ACTOR_VALUE_COUNT).filter(|index| needs_save(*index)).count();
            put_u16(out, layer_count as u16);
            for index in 0..ACTOR_VALUE_COUNT {
                if needs_save(index) {
                    put_u16(out, index as u16);
                    put_f32(out, base[index]);
                    put_f32(out, permanent[index]);
                    put_f32(out, temporary[index]);
                    put_f32(out, damage[index]);
                }
            }
        }
    }

    let world_quest_rows: Vec<WorldQuestSave> = game.world.quests.entries().iter().filter_map(|quest| {
        let reached_stages: Vec<u16> = quest.stage_states()
            .filter_map(|(stage, done)| done.then_some(stage)).collect();
        let objectives: Vec<(u32, bool, bool)> = quest.objective_states()
            .filter_map(|(id, displayed, completed)| (displayed || completed).then_some((id, displayed, completed)))
            .collect();
        let changed = quest.current_stage() != 0
            || quest.is_completed()
            || quest.is_running() != quest.initially_running()
            || !reached_stages.is_empty()
            || !objectives.is_empty();
        changed.then_some(WorldQuestSave {
            quest_id: quest.quest_id(),
            current_stage: quest.current_stage(),
            running: quest.is_running(),
            completed: quest.is_completed(),
            reached_stages,
            objectives,
        })
    }).collect();
    put_u32(out, world_quest_rows.len() as u32);
    for row in world_quest_rows {
        put_u32(out, row.quest_id);
        put_u16(out, row.current_stage);
        put_u8(out, (row.running as u8) | ((row.completed as u8) << 1));
        put_u16(out, row.reached_stages.len() as u16);
        for stage in row.reached_stages { put_u16(out, stage); }
        put_u16(out, row.objectives.len() as u16);
        for (id, displayed, completed) in row.objectives {
            put_u32(out, id);
            put_u8(out, (displayed as u8) | ((completed as u8) << 1));
        }
    }

    let stopped = game.save_stopped_quest_ids();
    put_u32(out, stopped.len() as u32);
    for quest_id in stopped { put_u32(out, *quest_id); }

    let clocks: Vec<(u32, f64, f64)> = game.save_quest_runtime_clocks()
        .filter(|(_, delay, last)| *delay != 5.0 || *last != 0.0)
        .collect();
    put_u32(out, clocks.len() as u32);
    for (quest_id, delay, last) in clocks {
        put_u32(out, quest_id);
        put_f64(out, delay);
        put_f64(out, last);
    }
    if version >= 3 {
        let rows = extra.container_takes.entries();
        put_u32(out, rows.len() as u32);
        for row in rows {
            put_u32(out, row.container_ref_id);
            put_u16(out, row.item_index);
            put_u16(out, 0);
            put_i32(out, row.remaining_count);
        }
    }
    if version >= 4 {
        let rows = extra.container_rolls.entries();
        put_u32(out, rows.len() as u32);
        for row in rows {
            put_u32(out, row.container_ref_id);
            put_u16(out, row.item_count);
            put_u16(out, 0);
            for item in extra.container_rolls.items(row) {
                put_u32(out, item.item_id);
                put_i32(out, item.count);
            }
        }
    }
    if version >= 5 {
        let rows = game.world.effects.entries();
        put_u32(out, rows.len() as u32);
        for row in rows {
            put_u16(out, row.kind);
            put_u16(out, 0);
            put_u32(out, row.form_id);
            put_i32(out, row.value);
            put_i32(out, row.aux1);
            put_i32(out, row.aux2);
        }
    }
    if version >= 6 {
        put_u32(out, game.pending_skill_points);
        put_u32(out, game.pending_perk_points);
        put_u32(out, game.pending_level_up_events);
        put_u32(out, if game.skill_point_half_remainder { 1 } else { 0 });
    }
    if version >= 7 {
        let mut rows = game.save_quest_script_locals();
        rows.sort_unstable_by_key(|row| (row.0, row.1));
        put_u32(out, rows.len() as u32);
        for (quest_id, local_id, value) in rows {
            put_u32(out, quest_id);
            put_u32(out, local_id);
            put_f64(out, value);
        }
    }
    let checksum = crc32(out);
    put_u32(out, checksum);
}
/// Parse, validate and stage the entire file before mutating `game` or `extra`.
pub fn read_save(
    bytes: &[u8],
    game: &mut GameState<'_, '_>,
    extra: &mut SaveExtra,
) -> Result<(), SaveError> {
    if bytes.len() < MAGIC.len() + 2 + 4 {
        return Err(SaveError::Truncated);
    }
    let header_len = if bytes.starts_with(MAGIC) {
        MAGIC.len()
    } else if bytes.starts_with(LEGACY_MAGIC) {
        LEGACY_MAGIC.len()
    } else {
        return Err(SaveError::BadMagic);
    };
    if bytes.len() < header_len + 2 + 4 {
        return Err(SaveError::Truncated);
    }
    let data_len = bytes.len().checked_sub(4).ok_or(SaveError::Truncated)?;
    let expected_checksum = u32::from_le_bytes(bytes[data_len..].try_into().map_err(|_| SaveError::Truncated)?);
    if crc32(&bytes[..data_len]) != expected_checksum {
        return Err(SaveError::ChecksumMismatch);
    }
    let mut cursor = Cursor::new(&bytes[..data_len]);
    cursor.take(header_len)?;
    let version = cursor.u16()?;
    if !(1..=VERSION).contains(&version) {
        return Err(SaveError::VersionMismatch(version));
    }
    if cursor.u16()? != 0 { return Err(SaveError::InvalidData); }
    let player_cell_id = cursor.u32()?;
    let player_position = cursor.vec3()?;
    let player_rotation = cursor.vec3()?;
    let game_days = cursor.u32()?;
    let game_hours = cursor.f32()?;
    let engine_seconds = cursor.f64()?;
    let play_time_seconds = cursor.u64()?;
    let player_level = cursor.u32()?;
    let player_xp = cursor.i64()?;
    let active_quest = cursor.u32()?;
    if !finite_vec3(player_position) || !finite_vec3(player_rotation)
        || !game_hours.is_finite() || !(0.0..24.0).contains(&game_hours)
        || !engine_seconds.is_finite() || engine_seconds < 0.0
    {
        return Err(SaveError::InvalidData);
    }
    let player_name = cursor.string(MAX_HEADER_STRING)?;
    let current_cell_name = cursor.string(MAX_HEADER_STRING)?;
    let mut save_extra = SaveExtra {
        player_position,
        player_rotation,
        current_cell_name,
        game_days,
        game_hours,
        player_name,
        player_level,
        play_time_seconds,
        container_takes: ContainerTakeState::new(),
        container_rolls: ContainerRollState::new(),
    };
    let quest_count = cursor.count(MAX_QUEST_ROWS)?;
    let mut quests = Vec::with_capacity(quest_count);
    for _ in 0..quest_count {
        let quest_id = cursor.u32()?;
        let flags = cursor.u8()?;
        let current_stage = cursor.u16()?;
        let reached_count = cursor.u16()? as usize;
        if quest_id == 0 || flags & !0x03 != 0 || reached_count > MAX_STAGES_PER_QUEST {
            return Err(SaveError::InvalidData);
        }
        let mut state = QuestState::new(quest_id);
        state.active = flags & 1 != 0;
        state.completed = flags & 2 != 0;
        state.current_stage = current_stage;
        state.reached_stage_count = reached_count;
        for index in 0..reached_count {
            let stage = cursor.u16()?;
            if state.reached_stages[..index].contains(&stage) { return Err(SaveError::InvalidData); }
            state.reached_stages[index] = stage;
        }
        let objective_count = cursor.u16()? as usize;
        if objective_count > MAX_OBJECTIVES_PER_QUEST { return Err(SaveError::InvalidData); }
        state.objective_count = objective_count;
        for index in 0..objective_count {
            let objective_id = cursor.u32()?;
            let objective_flags = cursor.u8()?;
            if objective_flags & !0x03 != 0
                || state.objectives[..index].iter().any(|row| row.objective_id == objective_id)
            {
                return Err(SaveError::InvalidData);
            }
            state.objectives[index].objective_id = objective_id;
            state.objectives[index].displayed = objective_flags & 1 != 0;
            state.objectives[index].completed = objective_flags & 2 != 0;
        }
        for value in &mut state.vars { *value = cursor.f32()?; }
        if quests.iter().any(|row: &QuestState| row.quest_id == quest_id) {
            return Err(SaveError::InvalidData);
        }
        quests.push(state);
    }

    let global_count = cursor.count(MAX_GLOBAL_ROWS)?;
    let mut globals = Vec::with_capacity(global_count);
    for _ in 0..global_count {
        let row = GlobalValue { form_id: cursor.u32()?, value: cursor.f64()?, used: true };
        if row.form_id == 0 || globals.iter().any(|other: &GlobalValue| other.form_id == row.form_id) {
            return Err(SaveError::InvalidData);
        }
        globals.push(row);
    }

    let variable_count = cursor.count(MAX_SCRIPT_VARIABLE_ROWS)?;
    let mut script_variables = Vec::with_capacity(variable_count);
    for _ in 0..variable_count {
        let row = ScriptVariable {
            form_id: cursor.u32()?,
            variable_id: cursor.u32()?,
            value: cursor.f64()?,
            used: true,
        };
        if row.form_id == 0 || script_variables.iter().any(|other: &ScriptVariable| {
            other.form_id == row.form_id && other.variable_id == row.variable_id
        }) {
            return Err(SaveError::InvalidData);
        }
        script_variables.push(row);
    }

    let faction_count = cursor.count(MAX_FACTION_ROWS)?;
    let mut faction_ranks = Vec::with_capacity(faction_count);
    for _ in 0..faction_count {
        let row = (cursor.u32()?, cursor.u32()?, cursor.i32()?);
        if row.0 == 0 || row.1 == 0 || faction_ranks.contains(&row) {
            return Err(SaveError::InvalidData);
        }
        faction_ranks.push(row);
    }

    let world_ref_count = cursor.count(MAX_WORLD_REF_ROWS)?;
    let mut world_references = Vec::with_capacity(world_ref_count);
    for _ in 0..world_ref_count {
        let form_id = cursor.u32()?;
        let cell_id = cursor.u32()?;
        let worldspace_id = cursor.u32()?;
        let position = [cursor.f32()?, cursor.f32()?, cursor.f32()?];
        let flags = cursor.u8()?;
        if form_id == 0 || flags & !0x03 != 0 || position.iter().any(|value| !value.is_finite())
            || world_references.iter().any(|row: &WorldReferenceSave| row.form_id == form_id)
        {
            return Err(SaveError::InvalidData);
        }
        world_references.push(WorldReferenceSave {
            form_id,
            cell_id,
            worldspace_id,
            position,
            disabled: flags & 1 != 0,
            dead: flags & 2 != 0,
        });
    }

    let reference_count = cursor.count(MAX_REFERENCE_ROWS)?;
    let mut references = Vec::with_capacity(reference_count);
    for _ in 0..reference_count {
        let form_id = cursor.u32()?;
        let base_form_id = cursor.u32()?;
        let flags = cursor.u8()?;
        let cell_id = cursor.u32()?;
        let position = cursor.vec3()?;
        if form_id == 0 || base_form_id == 0 || flags & !0x03 != 0 || !finite_vec3(position)
            || references.iter().any(|row: &ReferenceSave| row.form_id == form_id)
        {
            return Err(SaveError::InvalidData);
        }
        let slot_count = cursor.u16()? as usize;
        if slot_count > MAX_INV_SLOTS { return Err(SaveError::InvalidData); }
        let mut slots = Vec::with_capacity(slot_count);
        for _ in 0..slot_count {
            let slot = InvSlot {
                item_id: cursor.u32()?,
                count: cursor.i32()?,
                unit_weight: cursor.f32()?,
                unit_value: cursor.i32()?,
            };
            if slot.item_id == 0 || slot.count <= 0 || !slot.unit_weight.is_finite()
                || slots.iter().any(|other: &InvSlot| other.item_id == slot.item_id)
            {
                return Err(SaveError::InvalidData);
            }
            slots.push(slot);
        }
        let picked_count = cursor.u16()? as usize;
        if picked_count > MAX_PICKED_REFS { return Err(SaveError::InvalidData); }
        let mut picked_refs = Vec::with_capacity(picked_count);
        for _ in 0..picked_count {
            let id = cursor.u32()?;
            if id == 0 || picked_refs.contains(&id) { return Err(SaveError::InvalidData); }
            picked_refs.push(id);
        }
        let actor_value_count = cursor.u16()? as usize;
        if actor_value_count > MAX_ACTOR_VALUES { return Err(SaveError::InvalidData); }
        let mut actor_values = Vec::with_capacity(actor_value_count);
        for _ in 0..actor_value_count {
            let index = cursor.u16()?;
            let value = cursor.f32()?;
            if usize::from(index) >= MAX_ACTOR_VALUES || !value.is_finite()
                || actor_values.iter().any(|(other, _): &(u16, f32)| *other == index)
            {
                return Err(SaveError::InvalidData);
            }
            actor_values.push((index, value));
        }
        let mut layer_base = [0.0; ACTOR_VALUE_COUNT];
        for (index, value) in &actor_values {
            let index = usize::from(*index);
            if index < ACTOR_VALUE_COUNT { layer_base[index] = *value; }
        }
        let actor_value_layers = if version >= 2 {
            let layer_count = cursor.u16()? as usize;
            if layer_count > ACTOR_VALUE_COUNT { return Err(SaveError::InvalidData); }
            let mut permanent = [0.0; ACTOR_VALUE_COUNT];
            let mut temporary = [0.0; ACTOR_VALUE_COUNT];
            let mut damage = [0.0; ACTOR_VALUE_COUNT];
            let mut seen = [false; ACTOR_VALUE_COUNT];
            for _ in 0..layer_count {
                let index = cursor.u16()? as usize;
                let base_value = cursor.f32()?;
                let permanent_value = cursor.f32()?;
                let temporary_value = cursor.f32()?;
                let damage_value = cursor.f32()?;
                if index >= ACTOR_VALUE_COUNT || seen[index] {
                    return Err(SaveError::InvalidData);
                }
                seen[index] = true;
                layer_base[index] = base_value;
                permanent[index] = permanent_value;
                temporary[index] = temporary_value;
                damage[index] = damage_value;
            }
            ActorValueLayers::from_layer_arrays(layer_base, permanent, temporary, damage)
                .ok_or(SaveError::InvalidData)?
        } else {
            ActorValueLayers::from_base_values(&layer_base)
        };
        references.push(ReferenceSave {
            form_id,
            base_form_id,
            disabled: flags & 1 != 0,
            dead: flags & 2 != 0,
            cell_id,
            position,
            slots,
            picked_refs,
            actor_values,
            actor_value_layers,
        });
    }
    let world_quest_count = cursor.count(MAX_WORLD_QUEST_ROWS)?;
    let mut world_quests = Vec::with_capacity(world_quest_count);
    for _ in 0..world_quest_count {
        let quest_id = cursor.u32()?;
        let current_stage = cursor.u16()?;
        let flags = cursor.u8()?;
        if quest_id == 0 || flags & !0x03 != 0
            || world_quests.iter().any(|row: &WorldQuestSave| row.quest_id == quest_id)
        {
            return Err(SaveError::InvalidData);
        }
        let stage_count = cursor.u16()? as usize;
        if stage_count > 256 { return Err(SaveError::InvalidData); }
        let mut reached_stages = Vec::with_capacity(stage_count);
        for _ in 0..stage_count {
            let stage = cursor.u16()?;
            if reached_stages.contains(&stage) { return Err(SaveError::InvalidData); }
            reached_stages.push(stage);
        }
        let objective_count = cursor.u16()? as usize;
        if objective_count > MAX_OBJECTIVES_PER_QUEST { return Err(SaveError::InvalidData); }
        let mut objectives = Vec::with_capacity(objective_count);
        for _ in 0..objective_count {
            let id = cursor.u32()?;
            let objective_flags = cursor.u8()?;
            if objective_flags & !0x03 != 0 || objectives.iter().any(|row: &(u32, bool, bool)| row.0 == id) {
                return Err(SaveError::InvalidData);
            }
            objectives.push((id, objective_flags & 1 != 0, objective_flags & 2 != 0));
        }
        world_quests.push(WorldQuestSave {
            quest_id,
            current_stage,
            running: flags & 1 != 0,
            completed: flags & 2 != 0,
            reached_stages,
            objectives,
        });
    }

    let stopped_count = cursor.count(MAX_STOPPED_QUESTS)?;
    let mut stopped_quests = Vec::with_capacity(stopped_count);
    for _ in 0..stopped_count {
        let id = cursor.u32()?;
        if id == 0 || stopped_quests.last().map_or(false, |previous| *previous >= id) {
            return Err(SaveError::InvalidData);
        }
        stopped_quests.push(id);
    }

    let clock_count = cursor.count(MAX_CLOCK_ROWS)?;
    let mut runtime_clocks = Vec::with_capacity(clock_count);
    for _ in 0..clock_count {
        let row = (cursor.u32()?, cursor.f64()?, cursor.f64()?);
        if row.0 == 0 || !row.2.is_finite() || row.2 < 0.0
            || runtime_clocks.iter().any(|other: &(u32, f64, f64)| other.0 == row.0)
        {
            return Err(SaveError::InvalidData);
        }
        runtime_clocks.push(row);
    }
    if version >= 3 {
        let take_count = cursor.count(MAX_CONTAINER_TAKES)?;
        for _ in 0..take_count {
            let container_ref_id = cursor.u32()?;
            let item_index = cursor.u16()?;
            if cursor.u16()? != 0 { return Err(SaveError::InvalidData); }
            let remaining_count = cursor.i32()?;
            if remaining_count < 0
                || save_extra.container_takes.entries().iter().any(|row|
                    row.container_ref_id == container_ref_id && row.item_index == item_index)
                || !save_extra.container_takes.set_remaining_count(container_ref_id, item_index, remaining_count)
            {
                return Err(SaveError::InvalidData);
            }
        }
    }
    if version >= 4 {
        let roll_count = cursor.count(MAX_CONTAINER_ROLLS)?;
        for _ in 0..roll_count {
            let container_ref_id = cursor.u32()?;
            let item_count = usize::from(cursor.u16()?);
            if cursor.u16()? != 0 || container_ref_id == 0 || item_count > MAX_CONTAINER_ROLL_ITEMS {
                return Err(SaveError::InvalidData);
            }
            let mut rows = Vec::with_capacity(item_count);
            for _ in 0..item_count {
                let item_id = cursor.u32()?;
                let count = cursor.i32()?;
                if item_id == 0 || count <= 0 || rows.iter().any(|row: &(u32, i32)| row.0 == item_id) {
                    return Err(SaveError::InvalidData);
                }
                rows.push((item_id, count));
            }
            if !save_extra.container_rolls.set_roll(container_ref_id, &rows) {
                return Err(SaveError::InvalidData);
            }
        }
    }
    let world_effects = if version >= 5 {
        let count = cursor.count(WORLD_COMMAND_LEDGER_CAPACITY)?;
        let mut rows = Vec::with_capacity(count);
        let mut previous_key = None;
        for _ in 0..count {
            let kind = cursor.u16()?;
            if cursor.u16()? != 0 { return Err(SaveError::InvalidData); }
            let form_id = cursor.u32()?;
            let row = WorldCommandState {
                kind,
                form_id,
                value: cursor.i32()?,
                aux1: cursor.i32()?,
                aux2: cursor.i32()?,
            };
            let key = (row.kind, row.form_id);
            if previous_key.map_or(false, |previous| previous >= key) {
                return Err(SaveError::InvalidData);
            }
            previous_key = Some(key);
            rows.push(row);
        }
        Some(rows)
    } else {
        None
    };
    let (pending_skill_points, pending_perk_points, pending_level_up_events, skill_point_half_remainder) =
        if version >= 6 {
            let skill_points = cursor.u32()?;
            let perk_points = cursor.u32()?;
            let level_up_events = cursor.u32()?;
            let half_remainder = cursor.u32()?;
            if half_remainder > 1 { return Err(SaveError::InvalidData); }
            (skill_points, perk_points, level_up_events, half_remainder != 0)
        } else {
            (0, 0, 0, false)
        };
    let quest_script_locals = if version >= 7 {
        let count = cursor.count(MAX_QUEST_SCRIPT_LOCAL_ROWS)?;
        let mut rows = Vec::with_capacity(count);
        let mut previous_key = None;
        for _ in 0..count {
            let quest_id = cursor.u32()?;
            let local_id = cursor.u32()?;
            let value = cursor.f64()?;
            let key = (quest_id, local_id);
            if quest_id == 0 || previous_key.map_or(false, |previous| previous >= key) {
                return Err(SaveError::InvalidData);
            }
            previous_key = Some(key);
            rows.push((quest_id, local_id, value));
        }
        rows
    } else {
        Vec::new()
    };
    if !cursor.is_empty() { return Err(SaveError::InvalidData); }
    let parsed = ParsedSave {
        extra: save_extra,
        player_cell_id,
        engine_seconds,
        player_xp,
        pending_skill_points,
        pending_perk_points,
        pending_level_up_events,
        skill_point_half_remainder,
        active_quest,
        quests,
        globals,
        script_variables,
        quest_script_locals,
        faction_ranks,
        world_references,
        references,
        world_quests,
        stopped_quests,
        runtime_clocks,
        world_effects,
    };

    // Stage every subsystem in temporary values. Any failure below leaves the
    // live GameState and caller's SaveExtra untouched.
    let mut quest_log = QuestLog::with_capacity(game.quests.quests.len());
    quest_log.active_quest = parsed.active_quest;
    for state in &parsed.quests {
        let Some(slot) = quest_log.get_or_create(state.quest_id) else { return Err(SaveError::Capacity); };
        *slot = *state;
    }

    let mut globals = vec![GlobalValue::default(); game.globals.len()];
    for row in &parsed.globals {
        let index = globals.iter().position(|entry| !entry.used).ok_or(SaveError::Capacity)?;
        globals[index] = *row;
    }
    let mut script_variables = vec![ScriptVariable::default(); game.script_variables.len()];
    for row in &parsed.script_variables {
        let index = script_variables.iter().position(|entry| !entry.used).ok_or(SaveError::Capacity)?;
        script_variables[index] = *row;
    }
    let mut world: WorldState = game.world.fresh_save_clone();
    for row in &parsed.world_references {
        // c-198: copy the flag out so the immutable borrow ends before the setters
        let Some(is_actor) = world.refs.authored_entry(row.form_id).map(|authored| authored.is_actor()) else {
            return Err(SaveError::MissingWorldReference(row.form_id));
        };
        if row.dead && !is_actor { return Err(SaveError::InvalidData); }
        if !world.refs.set_disabled(row.form_id, row.disabled)
            || (is_actor && !world.refs.set_dead(row.form_id, row.dead))
            || !world.refs.set_position(row.form_id, row.position)
            || !world.refs.set_parent(row.form_id, row.cell_id, row.worldspace_id)
        {
            return Err(SaveError::Capacity);
        }
    }
    for row in &parsed.world_quests {
        let Some(quest) = world.quests.get_mut(row.quest_id) else {
            return Err(SaveError::MissingWorldQuest(row.quest_id));
        };
        let stages: Vec<(u16, bool)> = row.reached_stages.iter().map(|stage| (*stage, true)).collect();
        if !quest.restore_runtime_state(
            row.current_stage,
            row.running,
            row.completed,
            &stages,
            &row.objectives,
        ) {
            return Err(SaveError::InvalidData);
        }
    }
    if let Some(rows) = parsed.world_effects.as_deref() {
        if !world.effects.restore_entries(rows) {
            return Err(SaveError::Capacity);
        }
    } else if !world.effects.restore_entries(&[]) {
        return Err(SaveError::Capacity);
    }
    let mut references: Vec<GameReferenceState> = game.references.iter()
        .map(|reference| reset_reference(reference, &world))
        .collect();
    let mut reference_count = game.reference_count;
    for row in &parsed.references {
        insert_reference(&mut references, &mut reference_count, row)?;
    }
    let mut factions: FactionTable = game.factions.clone();
    factions.clear_runtime_rank_overrides();
    for (actor_id, faction_id, rank) in &parsed.faction_ranks {
        let base_form = references[..reference_count].binary_search_by_key(actor_id, |row| row.form_id)
            .ok().map(|index| references[index].base_form_id)
            .or_else(|| world.refs.get(*actor_id).map(|row| row.base_form_id()))
            .unwrap_or(*actor_id);
        if !factions.set_actor_faction_rank(base_form, *actor_id, *faction_id, *rank) {
            return Err(SaveError::Capacity);
        }
    }

    // These host accessors preflight their complete batches before changing any
    // clock/stop-list values. All later assignments are infallible moves.
    if !game.can_restore_timing(&parsed.stopped_quests, &parsed.runtime_clocks, parsed.engine_seconds) {
        return Err(SaveError::InvalidData);
    }
    game.restore_quest_script_locals(&parsed.quest_script_locals)
        .map_err(|_| SaveError::InvalidData)?;
    // Commit.
    game.quests = quest_log;
    game.globals = globals;
    game.script_variables = script_variables;
    game.world = world;
    game.references = references;
    game.reference_count = reference_count;
    game.factions = factions;
    game.player_xp = parsed.player_xp;
    game.pending_skill_points = parsed.pending_skill_points;
    game.pending_perk_points = parsed.pending_perk_points;
    game.pending_level_up_events = parsed.pending_level_up_events;
    game.skill_point_half_remainder = parsed.skill_point_half_remainder;
    game.set_player_location(parsed.player_cell_id, parsed.extra.player_position);
    game.restore_timing(&parsed.stopped_quests, &parsed.runtime_clocks, parsed.engine_seconds);
    *extra = parsed.extra;
    Ok(())
}

pub fn save(game: &GameState<'_, '_>, extra: &SaveExtra) -> Vec<u8> {
    save_with_reputation(game, extra)
}

pub fn load(bytes: &[u8], game: &mut GameState<'_, '_>) -> Result<SaveExtra, SaveError> {
    load_with_reputation(bytes, game)
}

/// Append a separately checksummed reputation section after the normal SAV
/// payload. The footer stores the base and extension lengths, allowing the v7
/// payload and its checksum to remain byte-for-byte unchanged.
fn append_reputation_extension(game: &GameState<'_, '_>, out: &mut Vec<u8>) {
    let base_len = out.len();
    let rows = game.reputation.save_rows();
    debug_assert!(rows.len() <= MAX_REPUTATIONS);

    let mut extension = Vec::with_capacity(12 + rows.len() * REPUTATION_SAVE_ROW_LEN);
    extension.extend_from_slice(&REPUTATION_SAVE_MAGIC);
    put_u32(&mut extension, rows.len() as u32);
    for (form_id, fame, infamy) in rows {
        debug_assert_ne!(form_id, 0);
        debug_assert!(fame.is_finite() && infamy.is_finite());
        put_u32(&mut extension, form_id);
        put_f32(&mut extension, fame);
        put_f32(&mut extension, infamy);
    }
    let extension_checksum = crc32(&extension);
    put_u32(&mut extension, extension_checksum);

    let extension_len = extension.len();
    out.extend_from_slice(&extension);
    put_u32(out, base_len as u32);
    put_u32(out, extension_len as u32);
    out.extend_from_slice(&REPUTATION_SAVE_FOOTER);
}

/// Separate the base SAV payload from the optional reputation extension.
/// Files without the RPEX footer are legacy saves and return `None` for rows.
fn split_reputation_extension(
    bytes: &[u8],
) -> Result<(&[u8], Option<Vec<(u32, f32, f32)>>), SaveError> {
    if bytes.len() < REPUTATION_SAVE_FOOTER_LEN
        || bytes.get(bytes.len() - 4..) != Some(&REPUTATION_SAVE_FOOTER[..])
    {
        return Ok((bytes, None));
    }

    let footer_start = bytes.len() - REPUTATION_SAVE_FOOTER_LEN;
    let base_len = u32::from_le_bytes(
        bytes[footer_start..footer_start + 4]
            .try_into()
            .map_err(|_| SaveError::Truncated)?,
    ) as usize;
    let extension_len = u32::from_le_bytes(
        bytes[footer_start + 4..footer_start + 8]
            .try_into()
            .map_err(|_| SaveError::Truncated)?,
    ) as usize;
    if base_len == 0
        || extension_len < 12
        || base_len.checked_add(extension_len) != Some(footer_start)
    {
        return Err(SaveError::InvalidData);
    }

    let extension = bytes
        .get(base_len..footer_start)
        .ok_or(SaveError::InvalidData)?;
    if extension.get(..4) != Some(&REPUTATION_SAVE_MAGIC[..]) {
        return Err(SaveError::InvalidData);
    }
    let payload_len = extension_len.checked_sub(4).ok_or(SaveError::InvalidData)?;
    let expected_checksum = u32::from_le_bytes(
        extension[payload_len..]
            .try_into()
            .map_err(|_| SaveError::Truncated)?,
    );
    if crc32(&extension[..payload_len]) != expected_checksum {
        return Err(SaveError::ChecksumMismatch);
    }

    let mut cursor = Cursor::new(&extension[..payload_len]);
    if cursor.take(4)? != &REPUTATION_SAVE_MAGIC[..] {
        return Err(SaveError::InvalidData);
    }
    let count = cursor.count(MAX_REPUTATIONS)?;
    let expected_payload_len = 8usize
        .checked_add(count.checked_mul(REPUTATION_SAVE_ROW_LEN).ok_or(SaveError::InvalidData)?)
        .ok_or(SaveError::InvalidData)?;
    if payload_len != expected_payload_len {
        return Err(SaveError::InvalidData);
    }

    let mut rows = Vec::with_capacity(count);
    let mut previous_form_id = 0u32;
    for _ in 0..count {
        let form_id = cursor.u32()?;
        let fame = cursor.f32()?;
        let infamy = cursor.f32()?;
        if form_id == 0
            || form_id <= previous_form_id
            || !fame.is_finite()
            || !infamy.is_finite()
        {
            return Err(SaveError::InvalidData);
        }
        previous_form_id = form_id;
        rows.push((form_id, fame, infamy));
    }
    if !cursor.is_empty() {
        return Err(SaveError::InvalidData);
    }

    Ok((
        bytes.get(..base_len).ok_or(SaveError::InvalidData)?,
        Some(rows),
    ))
}

/// Encode a complete engine snapshot, including reputation, without changing
/// the existing version-7 SAV payload.
pub fn save_with_reputation(game: &GameState<'_, '_>, extra: &SaveExtra) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_save(game, extra, &mut bytes);
    append_reputation_extension(game, &mut bytes);
    bytes
}

/// Restore the base engine snapshot and its optional reputation section.
/// Legacy SAV files without an RPU1 section start with neutral reputation.
pub fn load_with_reputation(
    bytes: &[u8],
    game: &mut GameState<'_, '_>,
) -> Result<SaveExtra, SaveError> {
    let (base_bytes, saved_rows) = split_reputation_extension(bytes)?;

    // Validate the entire reputation snapshot against the currently installed
    // REPU table before read_save mutates any other part of the destination.
    let mut restored_reputation = game.reputation.clone();
    match saved_rows.as_deref() {
        Some(rows) => {
            if !restored_reputation.restore_rows(rows) {
                return Err(SaveError::InvalidData);
            }
        }
        None => {
            if !restored_reputation.restore_rows(&[]) {
                return Err(SaveError::InvalidData);
            }
        }
    }

    let mut extra = SaveExtra::default();
    read_save(base_bytes, game, &mut extra)?;
    game.reputation = restored_reputation;
    Ok(extra)
}

fn reset_reference(source: &GameReferenceState, world: &WorldState) -> GameReferenceState {
    if source.form_id == 0 {
        return GameReferenceState::empty();
    }
    let mut reference = GameReferenceState::empty();
    reference.form_id = source.form_id;
    if let Some(authored) = world.refs.authored_entry(source.form_id) {
        reference.base_form_id = authored.base_form_id();
        reference.disabled = authored.initially_disabled();
        reference.dead = authored.initially_dead();
        reference.cell_id = authored.cell_id();
        let position = authored.position();
        reference.position = Vec3::new(position[0], position[1], position[2]);
    } else {
        // Non-world references keep their registered base identity; their
        // mutable transform and inventory are restored only from the save row.
        reference.base_form_id = source.base_form_id;
    }
    // Keep record-derived actor bases but discard all destination-only AV mods.
    let (base, _, _, _) = source.actor_value_layers.layer_arrays();
    reference.actor_value_layers = ActorValueLayers::from_base_values(base);
    for (index, value) in base.iter().copied().enumerate() {
        reference.actor_values[index] = value;
    }
    reference
}
fn insert_reference(
    references: &mut [GameReferenceState],
    count: &mut usize,
    row: &ReferenceSave,
) -> Result<(), SaveError> {
    let index = match references[..*count].binary_search_by_key(&row.form_id, |reference| reference.form_id) {
        Ok(index) => index,
        Err(index) => {
            if *count >= references.len() { return Err(SaveError::Capacity); }
            references[index..=*count].rotate_right(1);
            *count += 1;
            index
        }
    };
    let reference = &mut references[index];
    reference.form_id = row.form_id;
    reference.base_form_id = row.base_form_id;
    reference.disabled = row.disabled;
    reference.dead = row.dead;
    reference.cell_id = row.cell_id;
    reference.position = row.position;
    reference.inventory = Inventory::new();
    reference.inventory.slot_count = row.slots.len();
    reference.inventory.slots[..row.slots.len()].copy_from_slice(&row.slots);
    reference.inventory.picked_count = row.picked_refs.len();
    reference.inventory.picked_refs[..row.picked_refs.len()].copy_from_slice(&row.picked_refs);
    reference.actor_values = [0.0; MAX_ACTOR_VALUES];
    for (index, value) in &row.actor_values {
        reference.actor_values[usize::from(*index)] = *value;
    }
    reference.actor_value_layers = row.actor_value_layers;
    Ok(())
}
fn actor_value_layer_needs_save(layers: &ActorValueLayers, index: usize, flat_value: f32) -> bool {
    let (base, permanent, temporary, damage) = layers.layer_arrays();
    permanent[index] != 0.0
        || temporary[index] != 0.0
        || damage[index] != 0.0
        || base[index] != flat_value
}
fn finite_vec3(value: Vec3) -> bool {
    value.x.is_finite() && value.y.is_finite() && value.z.is_finite()
}

fn put_string(out: &mut Vec<u8>, value: &str) {
    put_u32(out, value.len() as u32);
    out.extend_from_slice(value.as_bytes());
}
fn put_vec3(out: &mut Vec<u8>, value: Vec3) {
    put_f32(out, value.x);
    put_f32(out, value.y);
    put_f32(out, value.z);
}
fn put_u8(out: &mut Vec<u8>, value: u8) { out.push(value); }
fn put_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_u64(out: &mut Vec<u8>, value: u64) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_i32(out: &mut Vec<u8>, value: i32) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_i64(out: &mut Vec<u8>, value: i64) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_f32(out: &mut Vec<u8>, value: f32) { put_u32(out, value.to_bits()); }
fn put_f64(out: &mut Vec<u8>, value: f64) { put_u64(out, value.to_bits()); }

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}
impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self { Self { bytes, offset: 0 } }
    fn take(&mut self, count: usize) -> Result<&'a [u8], SaveError> {
        let end = self.offset.checked_add(count).ok_or(SaveError::InvalidData)?;
        let slice = self.bytes.get(self.offset..end).ok_or(SaveError::Truncated)?;
        self.offset = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8, SaveError> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> Result<u16, SaveError> { Ok(u16::from_le_bytes(self.take(2)?.try_into().map_err(|_| SaveError::Truncated)?)) }
    fn u32(&mut self) -> Result<u32, SaveError> { Ok(u32::from_le_bytes(self.take(4)?.try_into().map_err(|_| SaveError::Truncated)?)) }
    fn u64(&mut self) -> Result<u64, SaveError> { Ok(u64::from_le_bytes(self.take(8)?.try_into().map_err(|_| SaveError::Truncated)?)) }
    fn i32(&mut self) -> Result<i32, SaveError> { Ok(i32::from_le_bytes(self.take(4)?.try_into().map_err(|_| SaveError::Truncated)?)) }
    fn i64(&mut self) -> Result<i64, SaveError> { Ok(i64::from_le_bytes(self.take(8)?.try_into().map_err(|_| SaveError::Truncated)?)) }
    fn f32(&mut self) -> Result<f32, SaveError> { Ok(f32::from_bits(self.u32()?)) }
    fn f64(&mut self) -> Result<f64, SaveError> { Ok(f64::from_bits(self.u64()?)) }
    fn vec3(&mut self) -> Result<Vec3, SaveError> { Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?)) }
    fn count(&mut self, maximum: usize) -> Result<usize, SaveError> {
        let count = self.u32()? as usize;
        if count > maximum { return Err(SaveError::InvalidData); }
        Ok(count)
    }
    fn string(&mut self, maximum: usize) -> Result<String, SaveError> {
        let len = self.u32()? as usize;
        if len > maximum { return Err(SaveError::InvalidData); }
        let bytes = self.take(len)?;
        let value = core::str::from_utf8(bytes).map_err(|_| SaveError::InvalidData)?;
        Ok(value.to_owned())
    }
    fn is_empty(&self) -> bool { self.offset == self.bytes.len() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor_values::{AV_FIRST_SPECIAL, AV_HEALTH};
    use crate::params::{CommandTable, ImmediateOperandEvaluator};
    use crate::world::{
        world_effect, WorldQuestEntry, WorldQuests, WorldRefEntry, WorldRefKind, WorldRefs,
    };
    const PLAYER_ID: u32 = 0x14;
    const REF_ID: u32 = 0x0100_1000;
    const ACTOR_ID: u32 = 0x0100_1001;
    const QUEST_ID: u32 = 0x0100_2000;
    const GLOBAL_ID: u32 = 0x0100_3000;
    const SCRIPT_REF_ID: u32 = 0x0100_4000;
    const FACTION_ID: u32 = 0x0100_5000;

    fn empty_ct1() -> Vec<u8> {
        let mut bytes = b"CT1\0".to_vec();
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes
    }

    fn make_game<'ct1, 'hooks>(
        ct1: &'ct1 [u8],
        evaluator: &'hooks mut ImmediateOperandEvaluator,
    ) -> GameState<'ct1, 'hooks> {
        let table = CommandTable::parse(ct1).unwrap();
        GameState::new(table, PLAYER_ID, evaluator)
    }

    fn install_base_world(game: &mut GameState<'_, '_>) {
        let reference = WorldRefEntry::from_record(
            REF_ID, 0x0100_1100, 10, 20, [1.0, 2.0, 3.0], 0,
            WorldRefKind::Reference, false,
        ).unwrap();
        let actor = WorldRefEntry::from_record(
            ACTOR_ID, 0x0100_1200, 10, 20, [4.0, 5.0, 6.0], 0,
            WorldRefKind::PlacedNpc, false,
        ).unwrap();
        game.world.refs = WorldRefs::new(vec![reference, actor], Vec::new()).unwrap();
        let world_quest = WorldQuestEntry::new(QUEST_ID, false, &[10, 20], &[100, 200]).unwrap();
        game.world.quests = WorldQuests::new(vec![world_quest]).unwrap();
    }

    fn patch_checksum(bytes: &mut [u8]) {
        let split = bytes.len() - 4;
        let checksum = crc32(&bytes[..split]);
        bytes[split..].copy_from_slice(&checksum.to_le_bytes());
    }
    #[test]
    fn loading_replaces_destination_only_runtime_state() {
        let ct1 = empty_ct1();
        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        let bytes = { let mut out = Vec::new(); write_save(&source, &SaveExtra::default(), &mut out); out }; // c-322: base SAV only (read_save below); save() adds the RPU1 trailer

        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        assert!(target.register_reference(PLAYER_ID, PLAYER_ID, 10, Vec3::new(7.0, 8.0, 9.0)));
        assert!(target.register_reference(ACTOR_ID, 0x0100_1200, 10, Vec3::new(4.0, 5.0, 6.0)));
        assert!(target.reference_mut(ACTOR_ID).unwrap().inventory.add_item(0x0100_9009, 1, 1.0, 1));
        let mut base_values = [0.0; ACTOR_VALUE_COUNT];
        base_values[AV_FIRST_SPECIAL] = 5.0;
        assert!(target.install_actor_base_values(ACTOR_ID, 0x0100_1200, &base_values));
        {
            let actor = target.reference_mut(ACTOR_ID).unwrap();
            assert!(actor.actor_value_layers.mod_actor_value(AV_FIRST_SPECIAL, 2.5));
            actor.actor_values[AV_FIRST_SPECIAL] = actor.actor_value_layers.current_value(AV_FIRST_SPECIAL).unwrap();
        }
        assert!(target.world.refs.set_disabled(REF_ID, true));
        assert!(target.world.refs.set_position(REF_ID, [9.0, 8.0, 7.0]));
        assert!(target.world.quests.set_stage(QUEST_ID, 10));
        assert!(target.world.quests.set_objective_displayed(QUEST_ID, 100, true));
        assert!(target.world.effects.set(world_effect::UNLOCKED, REF_ID, 1, 75, 0x1234));
        target.globals[0] = GlobalValue { form_id: GLOBAL_ID, value: 99.0, used: true };
        target.script_variables[0] = ScriptVariable {
            form_id: SCRIPT_REF_ID, variable_id: 7, value: 99.0, used: true,
        };
        assert!(target.factions.set_actor_faction_rank(0x0100_1200, ACTOR_ID, FACTION_ID, 3));
        target.quests.active_quest = QUEST_ID;
        target.quests.get_or_create(QUEST_ID).unwrap().set_stage(10);
        assert!(target.register_quest_definition(QUEST_ID, &[10, 20], &[100, 200])); // c-251: timers need a registered quest
        target.tick(90.0).unwrap();
        assert_eq!(target.begin_script_run(QUEST_ID), 90.0);
        assert!(target.set_quest_processing_delay(QUEST_ID, 2.5));

        let mut extra = SaveExtra::default();
        read_save(&bytes, &mut target, &mut extra).unwrap();

        let reference = target.world.refs.get(REF_ID).unwrap();
        assert!(!reference.is_disabled());
        assert_eq!(reference.position(), [1.0, 2.0, 3.0]);
        let quest = target.world.quests.get(QUEST_ID).unwrap();
        assert_eq!(quest.current_stage(), 0);
        assert!(!quest.is_running() && !quest.is_completed());
        assert!(!quest.stage_done(10));
        assert!(!quest.objective_displayed(100) && !quest.objective_completed(100));
        assert!(target.world.effects.is_empty());
        assert!(target.globals.iter().all(|row| !row.used));
        assert!(target.script_variables.iter().all(|row| !row.used));
        let actor = target.reference(ACTOR_ID).unwrap();
        assert_eq!(actor.inventory.slot_count, 0);
        assert_eq!(actor.actor_values[AV_FIRST_SPECIAL], 5.0);
        assert_eq!(actor.actor_value_layers.permanent_modifier(AV_FIRST_SPECIAL), Some(0.0));
        assert_eq!(target.factions.get_actor_faction_rank(ACTOR_ID, 0x0100_1200, FACTION_ID), -1);
        assert!(target.quests.get(QUEST_ID).is_none());
        assert_eq!(target.quests.active_quest, 0);
        assert_eq!(target.save_game_time_seconds(), 0.0);
        assert!(target.save_quest_runtime_clocks().all(|(_, delay, last)| delay == 5.0 && last == 0.0)); // c-251: authored quests stay registered; load resets their timers
    }
    #[test]
    fn save_round_trip_restores_quests_globals_inventory_and_world_ledger() {
        let ct1 = empty_ct1();
        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        source.register_reference(PLAYER_ID, PLAYER_ID, 10, Vec3::new(7.0, 8.0, 9.0));
        assert!(source.register_quest_definition(QUEST_ID, &[10, 20], &[100, 200]));
        source.register_reference(REF_ID, 0x0100_1100, 10, Vec3::new(1.0, 2.0, 3.0));
        source.register_reference(ACTOR_ID, 0x0100_1200, 10, Vec3::new(4.0, 5.0, 6.0));
        {
            let player = source.reference_mut(PLAYER_ID).unwrap();
            assert!(player.inventory.add_item(0x0100_9000, 3, 1.25, 50));
            assert!(player.inventory.mark_ref_picked_up(0x0100_9001));
        }
        {
            let container = source.reference_mut(REF_ID).unwrap();
            assert!(container.inventory.add_item(0x0100_9002, 2, 0.5, 12));
        }
        source.world.refs.set_disabled(REF_ID, true);
        source.world.refs.set_position(REF_ID, [11.0, 12.0, 13.0]);
        source.world.refs.set_parent(REF_ID, 30, 40);
        source.world.refs.set_dead(ACTOR_ID, true);
        source.world.quests.set_stage(QUEST_ID, 10);
        source.world.quests.set_stage(QUEST_ID, 20);
        source.world.quests.set_objective_displayed(QUEST_ID, 100, true);
        source.world.quests.set_objective_completed(QUEST_ID, 100, true);
        assert!(source.world.effects.set(world_effect::UNLOCKED, REF_ID, 0, 75, 0x1234));
        assert!(source.world.effects.set(7, REF_ID, 1, 0, 0)); // host EFFECT_OPEN_STATE
        let state = source.quests.get_or_create(QUEST_ID).unwrap();
        state.set_stage(10);
        state.set_stage(20);
        state.completed = true;
        state.set_objective_displayed(100, true);
        state.set_objective_completed(100, true);
        state.set_var(2, 3.5);
        source.quests.active_quest = QUEST_ID;
        source.globals[0] = GlobalValue { form_id: GLOBAL_ID, value: 42.25, used: true };
        source.script_variables[0] = ScriptVariable {
            form_id: SCRIPT_REF_ID, variable_id: 7, value: 9.5, used: true,
        };
        assert!(source.factions.set_actor_faction_rank(0x0100_1200, ACTOR_ID, FACTION_ID, -1));
        source.player_xp = 1234;
        source.pending_skill_points = 29;
        source.pending_perk_points = 1;
        source.pending_level_up_events = 1;
        source.skill_point_half_remainder = true;
        source.tick(12.5).unwrap();
        assert_eq!(source.begin_script_run(QUEST_ID), 12.5);
        assert!(source.set_quest_processing_delay(QUEST_ID, 2.5));
        let mut container_takes = ContainerTakeState::new();
        let mut container_rolls = ContainerRollState::new();
        assert!(container_rolls.set_roll(0x0100_7001, &[(0x0100_9003, 2)]));
        assert!(container_takes.set_remaining_count(0x0100_7000, 2, 1));
        let extra = SaveExtra {
            player_position: Vec3::new(7.0, 8.0, 9.0),
            player_rotation: Vec3::new(0.1, 0.2, 0.3),
            current_cell_name: "GoodspringsSchoolhouse".to_owned(),
            game_days: 4,
            game_hours: 12.5,
            player_name: "Courier".to_owned(),
            player_level: 6,
            play_time_seconds: 3600,
            container_takes,
            container_rolls,
        };
        let bytes = save(&source, &extra);
        assert_eq!(&bytes[..4], b"SAV1");
        assert_eq!(u16::from_le_bytes(bytes[4..6].try_into().unwrap()), VERSION);
        assert!(bytes.len() < 16_384);
        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        assert!(target.register_quest_definition(QUEST_ID, &[10, 20], &[100, 200]));
        let loaded_extra = load(&bytes, &mut target).unwrap();
        assert_eq!(loaded_extra, extra);
        assert_eq!(loaded_extra.container_takes.remaining_count(0x0100_7000, 2, 9), 1);
        assert_eq!(loaded_extra.container_rolls.items_for(0x0100_7001).unwrap()[0].count, 2);
        assert_eq!(target.player_cell_id, 10);
        assert_eq!(target.player_position, extra.player_position);
        assert_eq!(target.player_xp, 1234);
        assert_eq!(target.pending_skill_points, 29);
        assert_eq!(target.pending_perk_points, 1);
        assert_eq!(target.pending_level_up_events, 1);
        assert!(target.skill_point_half_remainder);
        assert_eq!(target.save_game_time_seconds(), 12.5);
        assert_eq!(
            target.save_quest_runtime_clocks().collect::<Vec<_>>(),
            vec![(QUEST_ID, 2.5, 12.5)],
        );
        let reencoded = save(&target, &loaded_extra);
        assert_eq!(bytes, reencoded);
        let quest = target.quests.get(QUEST_ID).unwrap();
        assert_eq!(quest.current_stage, 20);
        assert!(quest.completed && quest.stage_reached(10) && quest.stage_reached(20));
        assert!(quest.objectives[0].displayed && quest.objectives[0].completed);
        assert_eq!(quest.get_var(2), 3.5);
        assert_eq!(target.globals.iter().find(|row| row.used && row.form_id == GLOBAL_ID).unwrap().value, 42.25);
        assert_eq!(target.script_variables.iter().find(|row| row.used && row.form_id == SCRIPT_REF_ID).unwrap().value, 9.5);
        let player = target.reference(PLAYER_ID).unwrap();
        assert_eq!(player.inventory.count_of(0x0100_9000), 3);
        assert!(player.inventory.is_ref_picked_up(0x0100_9001));
        assert_eq!(target.reference(REF_ID).unwrap().inventory.count_of(0x0100_9002), 2);
        let moved = target.world.refs.get(REF_ID).unwrap();
        assert!(moved.is_disabled());
        assert_eq!(moved.position(), [11.0, 12.0, 13.0]);
        assert_eq!(moved.cell_id(), 30);
        assert_eq!(moved.worldspace_id(), 40);
        assert!(target.world.refs.get(ACTOR_ID).unwrap().is_dead());
        assert_eq!(target.factions.get_actor_faction_rank(ACTOR_ID, 0x0100_1200, FACTION_ID), -1);
        let world_quest = target.world.quests.get(QUEST_ID).unwrap();
        assert_eq!(world_quest.current_stage(), 20);
        assert!(world_quest.stage_done(10) && world_quest.stage_done(20));
        assert!(world_quest.objective_displayed(100) && world_quest.objective_completed(100));
        let lock = target.world.effects.get(world_effect::UNLOCKED, REF_ID).unwrap();
        assert_eq!((lock.value, lock.aux1, lock.aux2), (0, 75, 0x1234));
        let open = target.world.effects.get(7, REF_ID).unwrap();
        assert_eq!(open.value, 1);
    }

    #[test]
    fn corrupt_or_truncated_save_does_not_mutate_game_or_extra() {
        let ct1 = empty_ct1();
        let mut eval = ImmediateOperandEvaluator;
        let mut game = make_game(&ct1, &mut eval);
        install_base_world(&mut game);
        game.register_reference(PLAYER_ID, PLAYER_ID, 1, Vec3::new(1.0, 2.0, 3.0));
        let extra = SaveExtra::default();
        let mut valid = Vec::new();
        write_save(&game, &extra, &mut valid);
        let mut before = Vec::new();
        write_save(&game, &extra, &mut before);

        let mut truncated = valid.clone();
        truncated.pop();
        let mut out_extra = SaveExtra { player_name: "unchanged".to_owned(), ..SaveExtra::default() };
        let old_extra = out_extra.clone();
        assert!(read_save(&truncated, &mut game, &mut out_extra).is_err());
        let mut after = Vec::new();
        write_save(&game, &extra, &mut after);
        assert_eq!(before, after);
        assert_eq!(out_extra, old_extra);

        let mut corrupt = valid;
        let edit_at = 30.min(corrupt.len() - 5);
        corrupt[edit_at] ^= 0x40;
        assert!(read_save(&corrupt, &mut game, &mut out_extra).is_err());
        let mut after_corrupt = Vec::new();
        write_save(&game, &extra, &mut after_corrupt);
        assert_eq!(before, after_corrupt);
        assert_eq!(out_extra, old_extra);
    }

    #[test]
    fn version_mismatch_does_not_mutate_game_or_extra() {
        let ct1 = empty_ct1();
        let mut eval = ImmediateOperandEvaluator;
        let mut game = make_game(&ct1, &mut eval);
        install_base_world(&mut game);
        let original_extra = SaveExtra::default();
        let mut bytes = Vec::new();
        write_save(&game, &original_extra, &mut bytes);
        bytes[4..6].copy_from_slice(&99u16.to_le_bytes());
        patch_checksum(&mut bytes);
        let mut before = Vec::new();
        write_save(&game, &original_extra, &mut before);
        let mut output_extra = SaveExtra { player_name: "do not overwrite".to_owned(), ..SaveExtra::default() };
        let prior_extra = output_extra.clone();
        assert_eq!(read_save(&bytes, &mut game, &mut output_extra), Err(SaveError::VersionMismatch(99)));
        let mut after = Vec::new();
        write_save(&game, &original_extra, &mut after);
        assert_eq!(before, after);
        assert_eq!(output_extra, prior_extra);
    }
    #[test]
    fn version_three_saves_still_load_without_container_rolls() {
        let ct1 = empty_ct1();
        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        let extra = SaveExtra::default();
        let mut bytes = Vec::new();
        write_save_version(&source, &extra, &mut bytes, 3);
        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        let mut loaded = SaveExtra::default();
        read_save(&bytes, &mut target, &mut loaded).unwrap();
        assert!(loaded.container_rolls.entries().is_empty());
    }
    #[test]
    fn legacy_fnvsv001_v4_saves_still_load() {
        let ct1 = empty_ct1();
        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        let extra = SaveExtra::default();
        let mut sav1 = Vec::new();
        write_save_version(&source, &extra, &mut sav1, 4);
        let mut legacy = Vec::with_capacity(sav1.len() + 4);
        legacy.extend_from_slice(LEGACY_MAGIC);
        legacy.extend_from_slice(&sav1[MAGIC.len()..sav1.len() - 4]);
        let checksum = crc32(&legacy);
        put_u32(&mut legacy, checksum);

        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        assert!(target.world.effects.set(world_effect::UNLOCKED, REF_ID, 1, 75, 0x1234));
        let mut loaded = SaveExtra::default();
        read_save(&legacy, &mut target, &mut loaded).unwrap();
        assert_eq!(loaded, extra);
        assert!(target.world.effects.get(world_effect::UNLOCKED, REF_ID).is_none());
    }
    fn install_actor_value_base(game: &mut GameState<'_, '_>) {
        game.register_reference(PLAYER_ID, PLAYER_ID, 10, Vec3::new(7.0, 8.0, 9.0));
        let mut values = [0.0; ACTOR_VALUE_COUNT];
        values[AV_FIRST_SPECIAL] = 5.0;
        values[AV_HEALTH] = 100.0;
        assert!(game.install_actor_base_values(PLAYER_ID, PLAYER_ID, &values));
    }

    fn apply_actor_value_changes(game: &mut GameState<'_, '_>) {
        let actor = game.reference_mut(PLAYER_ID).unwrap();
        assert!(actor.actor_value_layers.mod_actor_value(AV_FIRST_SPECIAL, 2.5));
        assert!(actor.actor_value_layers.damage_actor_value(AV_HEALTH, 30.0));
        actor.actor_values[AV_FIRST_SPECIAL] = actor.actor_value_layers
            .current_value(AV_FIRST_SPECIAL).unwrap();
        actor.actor_values[AV_HEALTH] = actor.actor_value_layers
            .current_value(AV_HEALTH).unwrap();
    }

    #[test]
    fn version_two_round_trips_every_actor_value_layer() {
        let ct1 = empty_ct1();
        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        install_actor_value_base(&mut source);
        apply_actor_value_changes(&mut source);
        let expected_layers = source.reference(PLAYER_ID).unwrap().actor_value_layers;
        let extra = SaveExtra::default();
        let mut bytes = Vec::new();
        write_save(&source, &extra, &mut bytes);
        assert_eq!(u16::from_le_bytes(bytes[4..6].try_into().unwrap()), VERSION); // v5: world-effect ledger follows container rolls
        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        install_actor_value_base(&mut target);
        let mut loaded_extra = SaveExtra::default();
        read_save(&bytes, &mut target, &mut loaded_extra).unwrap();

        let loaded = target.reference(PLAYER_ID).unwrap();
        assert_eq!(loaded.actor_value_layers, expected_layers);
        assert_eq!(loaded.actor_value_layers.current_value(AV_HEALTH), Some(70.0));
        assert_eq!(loaded.actor_value_layers.current_value(AV_FIRST_SPECIAL), Some(7.5));
        assert_eq!(loaded.actor_values[AV_HEALTH], 70.0);
        assert_eq!(loaded.actor_values[AV_FIRST_SPECIAL], 7.5);
        assert_eq!(loaded.actor_value_layers.permanent_modifier(AV_FIRST_SPECIAL), Some(2.5));
        assert_eq!(loaded.actor_value_layers.damage_modifier(AV_HEALTH), Some(-30.0));
    }

    #[test]
    fn version_one_flat_values_still_load_as_base_only_layers() {
        let ct1 = empty_ct1();
        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        install_actor_value_base(&mut source);
        apply_actor_value_changes(&mut source);
        let extra = SaveExtra::default();
        let mut bytes = Vec::new();
        write_save_version(&source, &extra, &mut bytes, 1);
        assert_eq!(u16::from_le_bytes(bytes[4..6].try_into().unwrap()), 1);
        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        install_actor_value_base(&mut target);
        let mut loaded_extra = SaveExtra::default();
        read_save(&bytes, &mut target, &mut loaded_extra).unwrap();
        let loaded = target.reference(PLAYER_ID).unwrap();
        assert_eq!(loaded.actor_value_layers.current_value(AV_HEALTH), Some(70.0));
        assert_eq!(loaded.actor_value_layers.current_value(AV_FIRST_SPECIAL), Some(7.5));
        assert_eq!(loaded.actor_value_layers.permanent_modifier(AV_FIRST_SPECIAL), Some(0.0));
        assert_eq!(loaded.actor_value_layers.damage_modifier(AV_HEALTH), Some(0.0));
    }

    #[test]
    fn truncated_version_two_save_returns_error_without_mutation() {
        let ct1 = empty_ct1();
        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        install_actor_value_base(&mut source);
        apply_actor_value_changes(&mut source);
        let mut bytes = Vec::new();
        write_save(&source, &SaveExtra::default(), &mut bytes);
        let mut truncated = bytes[..bytes.len() - 7].to_vec();
        truncated.extend_from_slice(&0u32.to_le_bytes());
        patch_checksum(&mut truncated);

        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        install_actor_value_base(&mut target);
        let mut extra = SaveExtra { player_name: "unchanged".to_owned(), ..SaveExtra::default() };
        let old_extra = extra.clone();
        assert_eq!(read_save(&truncated, &mut target, &mut extra), Err(SaveError::Truncated));
        assert_eq!(extra, old_extra);
        assert_eq!(target.reference(PLAYER_ID).unwrap().actor_value_layers.current_value(AV_HEALTH), Some(100.0));
    }
    #[test]
    fn reputation_extension_round_trips_rows_and_resets_unlisted_reputations() {
        let ct1 = empty_ct1();
        let reputation_id = 0x0100_6000;
        let destination_only_id = 0x0100_6001;

        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        assert!(source.reputation.add_record(reputation_id, 100.0));
        assert!(source.reputation.set_reputation(reputation_id, 1, 72.5));
        assert!(source.reputation.set_reputation(reputation_id, 0, 3.25));
        let bytes = save(&source, &SaveExtra::default());

        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        assert!(target.reputation.add_record(reputation_id, 100.0));
        assert!(target.reputation.add_record(destination_only_id, 50.0));
        assert!(target.reputation.set_reputation(reputation_id, 1, 9.0));
        assert!(target.reputation.set_reputation(destination_only_id, 1, 8.0));

        load(&bytes, &mut target).unwrap();
        assert_eq!(target.reputation.fame(reputation_id), Some(72.5));
        assert_eq!(target.reputation.infamy(reputation_id), Some(3.25));
        assert_eq!(target.reputation.fame(destination_only_id), Some(0.0));
        assert_eq!(target.reputation.infamy(destination_only_id), Some(0.0));
    }

    #[test]
    fn reputation_extension_checksum_failure_does_not_mutate_reputation() {
        let ct1 = empty_ct1();
        let reputation_id = 0x0100_6000;

        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        assert!(source.reputation.add_record(reputation_id, 100.0));
        assert!(source.reputation.set_reputation(reputation_id, 1, 42.0));
        let mut bytes = save(&source, &SaveExtra::default());
        let corrupted_checksum_byte = bytes.len() - REPUTATION_SAVE_FOOTER_LEN - 1;
        bytes[corrupted_checksum_byte] ^= 0x80;

        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        assert!(target.reputation.add_record(reputation_id, 100.0));
        assert!(target.reputation.set_reputation(reputation_id, 1, 7.0));

        assert_eq!(load(&bytes, &mut target), Err(SaveError::ChecksumMismatch));
        assert_eq!(target.reputation.fame(reputation_id), Some(7.0));
    }

    #[test]
    fn legacy_save_without_reputation_extension_loads_neutral_reputation() {
        let ct1 = empty_ct1();
        let reputation_id = 0x0100_6000;

        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
        assert!(source.reputation.add_record(reputation_id, 100.0));
        assert!(source.reputation.set_reputation(reputation_id, 1, 20.0));
        let mut legacy_bytes = Vec::new();
        write_save(&source, &SaveExtra::default(), &mut legacy_bytes);

        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        assert!(target.reputation.add_record(reputation_id, 100.0));
        assert!(target.reputation.set_reputation(reputation_id, 1, 99.0));

        load(&legacy_bytes, &mut target).unwrap();
        assert_eq!(target.reputation.fame(reputation_id), Some(0.0));
        assert_eq!(target.reputation.infamy(reputation_id), Some(0.0));
    }

    #[test]
    fn furniture_state_survives_save_round_trip() {
        let ct1 = empty_ct1();
        let mut eval_a = ImmediateOperandEvaluator;
        let mut source = make_game(&ct1, &mut eval_a);
        install_base_world(&mut source);
    
        let state = crate::host::FurnitureState {
            sitting_state: 4,
            marker_id: 20,
            furniture_ref_id: 0xf100_5555,
            furniture_obj_id: 0xe200_6666,
        };
        assert!(source.set_furniture_state(ACTOR_ID, state));
    
        let extra = SaveExtra::default();
        let mut bytes = Vec::new();
        write_save(&source, &extra, &mut bytes);
    
        let mut eval_b = ImmediateOperandEvaluator;
        let mut target = make_game(&ct1, &mut eval_b);
        install_base_world(&mut target);
        let loaded_extra = load(&bytes, &mut target).unwrap();
    
        assert_eq!(loaded_extra, extra);
        assert_eq!(target.furniture_state(ACTOR_ID), state);
        let mut reencoded = Vec::new();
        write_save(&target, &loaded_extra, &mut reencoded);
        assert_eq!(bytes, reencoded);
    }
}
/// Version of the payload schema used by the first v3 chunk definitions.
pub const SAVE_V3_CHUNK_VERSION_1: u16 = 1;

pub const SAVE_V3_TAG_PLYR: [u8; 4] = *b"PLYR";
pub const SAVE_V3_TAG_QST: [u8; 4] = *b"QST ";
pub const SAVE_V3_TAG_GLOB: [u8; 4] = *b"GLOB";
pub const SAVE_V3_TAG_TIME: [u8; 4] = *b"TIME";
pub const SAVE_V3_TAG_REPU: [u8; 4] = *b"RPU1";
pub const SAVE_V3_TAG_FURN: [u8; 4] = *b"FURN";

const SAVE_V3_CHUNK_HEADER_LEN: usize = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveV3ChunkError {
    TruncatedHeader,
    TruncatedPayload,
    PayloadTooLarge,
    LengthOverflow,
}

/// A borrowed chunk. Unknown tags and versions are retained by the framing
/// reader so the caller can skip them without understanding their payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveV3Chunk<'a> {
    pub tag: [u8; 4],
    pub version: u16,
    pub payload: &'a [u8],
}

/// Writes the concatenated v3 chunk stream. The outer save header and checksum
/// remain the responsibility of the existing save envelope code.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SaveV3ChunkWriter {
    bytes: Vec<u8>,
}

impl SaveV3ChunkWriter {
    pub fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    /// Appends one chunk. `length` counts payload bytes only.
    pub fn push_chunk(
        &mut self,
        tag: [u8; 4],
        version: u16,
        payload: &[u8],
    ) -> Result<(), SaveV3ChunkError> {
        let payload_len = u32::try_from(payload.len())
            .map_err(|_| SaveV3ChunkError::PayloadTooLarge)?;

        self.bytes.extend_from_slice(&tag);
        self.bytes.extend_from_slice(&payload_len.to_le_bytes());
        self.bytes.extend_from_slice(&version.to_le_bytes());
        self.bytes.extend_from_slice(payload);
        Ok(())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Iterates a v3 chunk stream. Advancing past a chunk consumes its complete
/// payload, so callers may ignore unrecognised tags or unsupported versions.
#[derive(Clone, Copy, Debug)]
pub struct SaveV3ChunkReader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> SaveV3ChunkReader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn next_chunk(&mut self) -> Result<Option<SaveV3Chunk<'a>>, SaveV3ChunkError> {
        if self.offset == self.bytes.len() {
            return Ok(None);
        }

        let remaining = self.bytes.len().saturating_sub(self.offset);
        if remaining < SAVE_V3_CHUNK_HEADER_LEN {
            return Err(SaveV3ChunkError::TruncatedHeader);
        }

        let header_end = self
            .offset
            .checked_add(SAVE_V3_CHUNK_HEADER_LEN)
            .ok_or(SaveV3ChunkError::LengthOverflow)?;
        let header = &self.bytes[self.offset..header_end];

        let mut tag = [0u8; 4];
        tag.copy_from_slice(&header[0..4]);
        let payload_len = u32::from_le_bytes([
            header[4], header[5], header[6], header[7],
        ]) as usize;
        let version = u16::from_le_bytes([header[8], header[9]]);

        let payload_end = header_end
            .checked_add(payload_len)
            .ok_or(SaveV3ChunkError::LengthOverflow)?;
        if payload_end > self.bytes.len() {
            return Err(SaveV3ChunkError::TruncatedPayload);
        }

        let payload = &self.bytes[header_end..payload_end];
        self.offset = payload_end;
        Ok(Some(SaveV3Chunk {
            tag,
            version,
            payload,
        }))
    }
}

#[cfg(test)]
mod save_v3_chunk_codec_tests {
    use super::{
        SaveV3ChunkError, SaveV3ChunkReader, SaveV3ChunkWriter,
        SAVE_V3_CHUNK_VERSION_1, SAVE_V3_TAG_FURN, SAVE_V3_TAG_GLOB,
        SAVE_V3_TAG_PLYR, SAVE_V3_TAG_QST, SAVE_V3_TAG_REPU, SAVE_V3_TAG_TIME,
    };

    #[test]
    fn writer_reader_round_trip_known_and_unknown_chunks() {
        let mut writer = SaveV3ChunkWriter::new();
        writer
            .push_chunk(SAVE_V3_TAG_PLYR, SAVE_V3_CHUNK_VERSION_1, b"player")
            .unwrap();
        writer
            .push_chunk(SAVE_V3_TAG_QST, SAVE_V3_CHUNK_VERSION_1, b"quest-state")
            .unwrap();
        writer
            .push_chunk(SAVE_V3_TAG_GLOB, SAVE_V3_CHUNK_VERSION_1, b"globals")
            .unwrap();
        writer
            .push_chunk(SAVE_V3_TAG_TIME, SAVE_V3_CHUNK_VERSION_1, b"time")
            .unwrap();
        writer
            .push_chunk(SAVE_V3_TAG_REPU, SAVE_V3_CHUNK_VERSION_1, b"reputation")
            .unwrap();
        writer
            .push_chunk(SAVE_V3_TAG_FURN, SAVE_V3_CHUNK_VERSION_1, b"")
            .unwrap();
        writer
            .push_chunk(*b"XTRA", 77, b"future payload")
            .unwrap();

        let bytes = writer.into_bytes();
        let mut reader = SaveV3ChunkReader::new(&bytes);
        let mut seen = Vec::new();
        while let Some(chunk) = reader.next_chunk().unwrap() {
            seen.push((chunk.tag, chunk.version, chunk.payload.to_vec()));
        }

        assert_eq!(seen.len(), 7);
        assert_eq!(seen[0], (SAVE_V3_TAG_PLYR, 1, b"player".to_vec()));
        assert_eq!(seen[1], (SAVE_V3_TAG_QST, 1, b"quest-state".to_vec()));
        assert_eq!(seen[2], (SAVE_V3_TAG_GLOB, 1, b"globals".to_vec()));
        assert_eq!(seen[3], (SAVE_V3_TAG_TIME, 1, b"time".to_vec()));
        assert_eq!(seen[4], (SAVE_V3_TAG_REPU, 1, b"reputation".to_vec()));
        assert_eq!(seen[5], (SAVE_V3_TAG_FURN, 1, Vec::new()));
        assert_eq!(seen[6], (*b"XTRA", 77, b"future payload".to_vec()));
        assert_eq!(reader.offset(), bytes.len());
        assert!(reader.next_chunk().unwrap().is_none());
    }

    #[test]
    fn hand_built_empty_chunk_has_tag_length_version_order() {
        let bytes = [b'T', b'E', b'S', b'T', 0, 0, 0, 0, 3, 0];
        let mut reader = SaveV3ChunkReader::new(&bytes);
        let chunk = reader.next_chunk().unwrap().unwrap();

        assert_eq!(chunk.tag, *b"TEST");
        assert_eq!(chunk.version, 3);
        assert!(chunk.payload.is_empty());
        assert_eq!(reader.offset(), bytes.len());
    }

    #[test]
    fn rejects_partial_chunk_header() {
        let bytes = [b'P', b'L', b'Y', b'R', 0, 0, 0];
        let mut reader = SaveV3ChunkReader::new(&bytes);
        assert_eq!(
            reader.next_chunk(),
            Err(SaveV3ChunkError::TruncatedHeader)
        );
    }

    #[test]
    fn rejects_payload_length_past_end_without_advancing() {
        let bytes = [b'P', b'L', b'Y', b'R', 4, 0, 0, 0, 1, 0, b'x'];
        let mut reader = SaveV3ChunkReader::new(&bytes);
        assert_eq!(
            reader.next_chunk(),
            Err(SaveV3ChunkError::TruncatedPayload)
        );
        assert_eq!(reader.offset(), 0);
    }
}
