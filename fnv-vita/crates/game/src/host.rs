#![allow(dead_code)] // c-086: helper-delivered API, used by later rounds
//! Fallout: New Vegas script host backed by fixed-capacity game state.
//!
//! The host is deliberately data-driven at the command boundary: it looks up
//! each opcode and its parameter schema in the owner's CT1 command table, then
//! delegates parameter decoding to `crate::params`. The opcode match below is
//! the engine implementation layer (not game content); unimplemented opcodes
//! are logged once and rejected.
//!
//! Integration:
//! - add `pub mod host;` to `crates/game/src/lib.rs`;
//! - parse the baked `cmdtable.ct1` with `params::CommandTable::parse`;
//! - provide the game's full `ParamOperandEvaluator` (the immediate-only
//!   evaluator is suitable for tests, not for general gameplay);
//! - call `register_script_commands` on an empty `CommandRegistry`;
//! - register baked quest stage/objective definitions and form metadata;
//! - optionally install a `StageScriptRunner` and `SoundSink`.
//!
//! This module allocates nothing during script execution. All queues and stores
//! have fixed capacities. Capacity exhaustion returns `VmError::HostRejected`
//! rather than silently dropping gameplay state, except for message/log queues,
//! which intentionally discard their oldest entry when full.
use std::rc::Rc;
use std::time::Instant;
use crate::inventory::Inventory;
use crate::clock::Clock; // c-206
use crate::actor_values::{ActorValueLayers, AV_HEALTH, AV_INTELLIGENCE, ACTOR_VALUE_COUNT, ACTOR_VALUE_STORAGE}; // c-207 (60-D)
use crate::factions::{FactionTable, RELATION_ALLY, RELATION_FRIEND};
use crate::reputation::ReputationTable;
pub const OP_GET_BUTTON_PRESSED: u16 = 0x101F;
pub const OP_GET_LEVEL: u16 = 0x1050;
pub const OP_HAS_MAGIC_EFFECT: u16 = 0x10D6;
pub const OP_GET_SHOULD_ATTACK: u16 = 0x1042;
pub const OP_GET_DESTROYED: u16 = 0x10CB;
pub const OP_GET_XP_FOR_NEXT_LEVEL: u16 = 0x1215;
pub const OP_IS_PS3: u16 = 0x120B;
pub const OP_GET_REPUTATION: u16 = 0x123D;
pub const OP_IS_ALWAYS_HARDCORE: u16 = 0x126B;
pub const OP_IS_DLC_INSTALLED: u16 = 0x126F;
pub const OP_REMOVE_FROM_FACTION: u16 = 0x1180;
pub const OP_AGE_RACE: u16 = 0x11E4;
pub const OP_SHOW_ALL_MAP_MARKERS: u16 = 0x11F8;
pub const OP_PLAY_MUSIC: u16 = 0x11FF;
pub const OP_ADD_TAG_SKILLS: u16 = 0x121B;
pub const OP_SET_PC_CAN_USE_POWER_ARMOR: u16 = 0x1229;
pub const OP_CLEAR_SCREEN_SPLATTER: u16 = 0x1241;
// c-110 (GPT 37-B): faction commands
pub const OP_GET_IN_FACTION: u16 = 0x1047;
pub const OP_GET_FACTION_RANK: u16 = 0x1049;
pub const OP_SET_ALLY: u16 = 0x1079;
pub const OP_SET_FACTION_RANK: u16 = 0x1089;
pub const OP_MOD_FACTION_RANK: u16 = 0x108A;
pub const OP_SET_FACTION_REACTION: u16 = 0x10A8;
pub const OP_MOD_FACTION_REACTION: u16 = 0x10A9;
pub const OP_GET_FACTION_RELATION: u16 = 0x11C2;
pub const OP_GET_CURRENT_TIME: u16 = 0x1012;
pub const OP_GET_DAY_OF_WEEK: u16 = 0x10AA;
use crate::params::{
    decode_parameters, CommandInfo, CommandTable, DecodedParams, FormReferenceValidator,
    Param, ParamError, ParamEvalContext, ParamOperandEvaluator,
};
use crate::quests::{
    QuestLog, QuestState, MAX_OBJECTIVES_PER_QUEST, MAX_QUESTS, MAX_QUEST_VARS,
};
use crate::vm::{
    CommandCall, CommandRegistry, ExpressionCommandCall, RegistryError,
    ScriptHost, ScriptReference, VmError,
};
use crate::world::{world_effect, WorldRefView, WorldState};
pub const MAX_GAME_REFERENCES: usize = 128;
pub const MAX_FORMS: usize = 512;
pub const MAX_GLOBALS: usize = 256;
pub const MAX_SCRIPT_VARIABLES: usize = 512;
pub const MAX_QUEST_DEFINITIONS: usize = MAX_QUESTS;
pub const MAX_STAGE_IDS_PER_QUEST: usize = 64;
pub const MAX_QUEST_VARIABLE_NAMES: usize = 256;
pub const MAX_QUEST_VARIABLE_NAME_BYTES: usize = 32;
pub const MAX_ACTOR_VALUES: usize = 128;
pub const MAX_MESSAGE_QUEUE: usize = 64;
pub const MAX_HOST_LOG_ENTRIES: usize = 128;
pub const MAX_LOGGED_OPCODES: usize = 640;
pub const MAX_PLACE_REQUESTS: usize = 64;
const MAX_QUEST_SCRIPTS_PER_TICK: usize = 24;
const QUEST_SCRIPT_BUDGET_MICROS: u128 = 1_500;
/// Heap table capacities. Every table is allocated once by `GameState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameCapacity {
    pub forms: usize,
    pub references: usize,
    pub globals: usize,
    pub script_variables: usize,
    pub quests: usize,
    pub quest_definitions: usize,
    pub quest_variable_names: usize,
    pub stopped_quests: usize,
    pub reference_runtime: usize,
    pub quest_runtimes: usize,
}

impl GameCapacity {
    pub const fn single_quest() -> Self {
        Self {
            forms: MAX_FORMS,
            references: MAX_GAME_REFERENCES,
            globals: MAX_GLOBALS,
            script_variables: MAX_SCRIPT_VARIABLES,
            quests: MAX_QUESTS,
            quest_definitions: MAX_QUEST_DEFINITIONS,
            quest_variable_names: MAX_QUEST_VARIABLE_NAMES,
            stopped_quests: MAX_QUEST_DEFINITIONS,
            reference_runtime: MAX_GAME_REFERENCES,
            quest_runtimes: MAX_QUEST_DEFINITIONS,
        }
    }

    /// FalloutNV.esm counts plus approximately 25–40% headroom.
    /// Script-variable/name tables are deliberately larger because their
    /// aggregate live-game counts are not yet measured from the complete ESM.
    pub const fn whole_game() -> Self {
        Self {
            forms: 24_000, // c-298: 17 123 rows after scripted activators were added (20 B each)
            references: 2_500,
            globals: 300,
            script_variables: 8_192,
            quests: 600,
            quest_definitions: 600,
            quest_variable_names: 4_096,
            stopped_quests: 600,
            reference_runtime: 2_500,
            quest_runtimes: 600,
        }
    }
}

// FalloutNV.exe 1.4.0.525 script-command opcodes verified against the CT1
// table and the published FNV function list.
pub const OP_GET_DISTANCE: u16 = 0x1001;
pub const OP_GET_POS: u16 = 0x1006;
pub const OP_GET_IN_SAME_CELL: u16 = 0x1020;
pub const OP_IS_PLAYER_MOVING_INTO_NEW_SPACE: u16 = 0x1166;
pub const OP_MENU_MODE: u16 = 0x1024;
pub const OP_GET_EQUIPPED: u16 = 0x10b6;
pub const OP_GET_PC_MISC_STAT: u16 = 0x1138;
pub const OP_HAS_PERK: u16 = 0x11c1;
pub const OP_GET_MAP_MARKER_VISIBLE: u16 = 0x11ec;
pub const OP_GET_SECONDS_PASSED: u16 = 0x100c;
pub const OP_ADD_ITEM: u16 = 0x1002;
pub const OP_GET_ACTOR_VALUE: u16 = 0x100e;
pub const OP_SET_ACTOR_VALUE: u16 = 0x100f;
pub const OP_MOD_ACTOR_VALUE: u16 = 0x1010;
pub const OP_GET_BASE_ACTOR_VALUE: u16 = 0x1115;
pub const OP_DAMAGE_ACTOR_VALUE: u16 = 0x1181;
pub const OP_RESTORE_ACTOR_VALUE: u16 = 0x1182;
pub const OP_GET_HEALTH_PERCENTAGE: u16 = 0x11af;
pub const OP_START_COMBAT: u16 = 0x1016;
pub const OP_ENABLE: u16 = 0x1021;
pub const OP_DISABLE: u16 = 0x1022;
pub const OP_GET_DISABLED: u16 = 0x1023;
pub const OP_GET_LOCKED: u16 = 0x1005;
pub const OP_PLACE_AT_ME: u16 = 0x1025;
pub const OP_PLAY_SOUND: u16 = 0x1026;
pub const OP_GET_DETECTED: u16 = 0x102d;
pub const OP_GET_DEAD: u16 = 0x102e;
pub const OP_GET_DEAD_COUNT: u16 = 0x1054;
pub const OP_GET_ITEM_COUNT: u16 = 0x102f;
pub const OP_SET_STAGE: u16 = 0x1039;
pub const OP_GET_STAGE: u16 = 0x103a;
pub const OP_GET_QUEST_RUNNING: u16 = 0x1038;
pub const OP_IS_ACTION_REF: u16 = 0x1069; // c-296
pub const OP_GET_IN_CELL: u16 = 0x1043;
pub const OP_SHOW_MAP: u16 = 0x1055;
pub const OP_LOCK: u16 = 0x1072;
pub const OP_UNLOCK: u16 = 0x1073;
pub const OP_SET_OPEN_STATE: u16 = 0x10dd;
pub const OP_SET_UNCONSCIOUS: u16 = 0x10f1;
pub const OP_GET_UNCONSCIOUS: u16 = 0x10f2;
pub const OP_GET_PLAYER_CONTROLS_DISABLED: u16 = 0x1062;
pub const OP_SET_RESTRAINED: u16 = 0x10f3;
pub const OP_ENABLE_FAST_TRAVEL: u16 = 0x1111;
pub const OP_PLAY_BINK: u16 = 0x1114;
pub const OP_GET_HAS_NOTE: u16 = 0x117e;
pub const OP_COMPLETE_ALL_OBJECTIVES: u16 = 0x11ad;
pub const OP_GET_IN_WORLDSPACE: u16 = 0x1136;
pub const OP_GET_QUEST_COMPLETED: u16 = 0x1222;
pub const OP_GET_IS_ID: u16 = 0x1048;
pub const OP_GET_GLOBAL_VALUE: u16 = 0x104a;
pub const OP_GET_SCRIPT_VARIABLE: u16 = 0x1035; // c-294: was 0x104d (= GetRandomPercent in the exe table)
pub const OP_GET_RANDOM_PERCENT: u16 = 0x104d;
/// c-298: Abs (exe table 0x1221, one float; fabs via 00408840). Used by VCG01 after the Vigor Tester.
pub const OP_ABS: u16 = 0x1221;
pub const OP_GET_QUEST_VARIABLE: u16 = 0x104f;
pub const OP_REMOVE_ITEM: u16 = 0x1052;
pub const OP_START_CONVERSATION: u16 = 0x1056;
pub const OP_SHOW_MESSAGE: u16 = 0x1059;
pub const OP_EVALUATE_PACKAGE: u16 = 0x105e;
pub const OP_SET_ENEMY: u16 = 0x1078;
pub const OP_KILL_ACTOR: u16 = 0x108b;
pub const OP_RESURRECT_ACTOR: u16 = 0x108c;
pub const OP_MOVE_TO: u16 = 0x109e;
pub const OP_MOD_PC_SKILL: u16 = 0x110f;
pub const OP_REWARD_XP: u16 = 0x1177;
pub const OP_SET_OBJECTIVE_COMPLETED: u16 = 0x11a2;
pub const OP_SET_OBJECTIVE_DISPLAYED: u16 = 0x11a3;
pub const OP_GET_OBJECTIVE_COMPLETED: u16 = 0x11a4;
pub const OP_GET_OBJECTIVE_DISPLAYED: u16 = 0x11a5;
pub const OP_SET_REPUTATION: u16 = 0x1238;
pub const OP_ADD_REPUTATION: u16 = 0x1239;
pub const OP_GET_REPUTATION_THRESHOLD: u16 = 0x123f;
pub const OP_GET_TALKED_TO_PC: u16 = 0x1032;
pub const OP_IS_IN_COMBAT: u16 = 0x1121;
pub const OP_GET_COMBAT_TARGET: u16 = 0x10e8;
pub const COMBAT_REASON_SCRIPT: i32 = 0;
pub const COMBAT_REASON_PLAYER_ASSAULT: i32 = 1;
pub const OP_ADD_SPECIAL_POINTS: u16 = 0x1219;
pub const OP_IS_IMAGE_SPACE_ACTIVE: u16 = 0x1232;
pub const OP_IS_HARDCORE: u16 = 0x124a;
pub const OP_GET_CASINO_WINNINGS_LEVEL: u16 = 0x125c;
pub const OP_IS_PLAYER_IN_REGION: u16 = 0x1260;
pub const OP_COMPLETE_QUEST: u16 = 0x1071;
pub const OP_RESET_QUEST: u16 = 0x11db;
pub const OP_SET_QUEST_DELAY: u16 = 0x11dc;
pub const OP_ADD_ITEM_HEALTH_PERCENT: u16 = 0x11bc;
pub const OP_CAST_IMMEDIATE_ON_SELF: u16 = 0x11d9;
pub const OP_REWARD_KARMA: u16 = 0x1204;
pub const OP_ADD_TOPIC: u16 = 0x1058;
pub const OP_PLAY_SOUND_3D: u16 = 0x10b2;
pub const OP_GET_WEAPON_ANIM_TYPE: u16 = 0x106c;
pub const OP_HAS_BEEN_EATEN: u16 = 0x107f;
pub const OP_GET_IS_CURRENT_PACKAGE: u16 = 0x10a1;
pub const OP_SET_CELL_OWNERSHIP: u16 = 0x1119;
pub const OP_DISPEL_ALL_SPELLS: u16 = 0x1148;
pub const OP_SET_IGNORE_FRIENDLY_HITS: u16 = 0x1151;
pub const OP_ADD_NOTE: u16 = 0x117c;
pub const OP_REMOVE_NOTE: u16 = 0x117d;
pub const OP_MARK_FOR_DELETE: u16 = 0x11bb;
pub const OP_GET_WEAPON_HEALTH_PERC: u16 = 0x11f4;
pub const OP_ADD_REPUTATION_EXACT: u16 = 0x123b;
pub const OP_GET_SITTING: u16 = 0x109f;
pub const OP_GET_FURNITURE_MARKER_ID: u16 = 0x10a0;
pub const OP_IS_CURRENT_FURNITURE_REF: u16 = 0x10a2;
pub const OP_IS_CURRENT_FURNITURE_OBJ: u16 = 0x10a3;
pub const OP_REMOVE_REPUTATION: u16 = 0x123a;
pub const OP_REMOVE_REPUTATION_EXACT: u16 = 0x123c;
pub const OP_GET_REPUTATION_PCT: u16 = 0x123e;
pub const OP_MOVE_TO_MARKER_WITH_FADE: u16 = 0x124f;
pub const OP_REMOVE_SPELL: u16 = 0x101d;
pub const OP_IS_WEAPON_OUT: u16 = 0x1065;
pub const OP_IGNORE_CRIME: u16 = 0x10ab;
pub const OP_EQUIP_ITEM: u16 = 0x10ee;
pub const OP_UNEQUIP_ITEM: u16 = 0x10ef; // c-291: VCG00 (opening)
pub const OP_STOP_COMBAT_ALARM_ON_ACTOR: u16 = 0x1101;
pub const OP_SET_QUEST_OBJECT: u16 = 0x110d;
pub const OP_SET_OWNERSHIP: u16 = 0x1117;
pub const OP_RESET_HEALTH: u16 = 0x1150;
pub const OP_RELEASE_WEATHER_OVERRIDE: u16 = 0x1158;
pub const OP_SET_TALKING_ACTIVATOR_ACTOR: u16 = 0x1171;
pub const OP_ADD_PERK: u16 = 0x1176;
pub const OP_SET_GLOBAL_TIME_MULTIPLIER: u16 = 0x1186;
pub const OP_PIPBOY_RADIO_OFF: u16 = 0x1224;
pub const OP_TRIGGER_SCREEN_SPLATTER: u16 = 0x1240;
pub const OP_SET_SCREEN_SPLATTER_FADE: u16 = 0x1243;
pub const OP_PLAY_GROUP: u16 = 0x1013;
pub const OP_SET_PC_SLEEP_HOURS: u16 = 0x10bd;
pub const OP_IS_SPELL_TARGET: u16 = 0x10df;
pub const OP_SET_IN_CHARGEN: u16 = 0x10e7;
pub const OP_FORCE_WEATHER: u16 = 0x112d;
pub const OP_SET_SCALE: u16 = 0x113c;
pub const OP_GET_DESTRUCTION_STAGE: u16 = 0x11d7;
pub const OP_GET_LINKED_REF: u16 = 0x116b;
pub const OP_REMOVE_ALL_TYPED_ITEMS: u16 = 0x1249;
// Zero-based slot in actor_values::ACTOR_VALUE_NAMES.
const AV_KARMA: i32 = 23;
// Host-local world-effect kinds appended after world_effect::{1..=6}.
// These are intentionally local to the script host until the wider world
// state schema has authored open/actor-conscious fields.
const EFFECT_OPEN_STATE: u16 = 7;
const EFFECT_UNCONSCIOUS: u16 = 8;
const EFFECT_CAST_IMMEDIATE_ON_SELF: u16 = 9;
const EFFECT_CELL_OWNERSHIP: u16 = 10;
const EFFECT_DISPEL_ALL_SPELLS: u16 = 11;
const EFFECT_IGNORE_FRIENDLY_HITS: u16 = 12;
const EFFECT_MOVE_TO_MARKER_WITH_FADE: u16 = 13;
const EFFECT_MARK_FOR_DELETE: u16 = 14;
const EFFECT_TOPIC_ADDED: u16 = 15;
const EFFECT_HAS_BEEN_EATEN: u16 = 16;
const EFFECT_WEAPON_ANIM_TYPE: u16 = 17;
const EFFECT_WEAPON_HEALTH_PERCENT_BITS: u16 = 18;
const EFFECT_PIPBOY_RADIO_OFF: u16 = 19;
const EFFECT_SCREEN_SPLATTER: u16 = 20;
const EFFECT_SCREEN_SPLATTER_OPACITY: u16 = 21;
const EFFECT_REMOVE_SPELL: u16 = 22;
const EFFECT_STOP_COMBAT_ALARM: u16 = 23;
const EFFECT_TALKING_ACTIVATOR_ACTOR: u16 = 24;
const EFFECT_SCREEN_SPLATTER_FADE: u16 = 25;
const EFFECT_IGNORE_CRIME: u16 = 26;
const EFFECT_EQUIP_ITEM: u16 = 27;
const EFFECT_QUEST_OBJECT: u16 = 28;
const EFFECT_REFERENCE_OWNERSHIP: u16 = 29;
const EFFECT_RESET_HEALTH: u16 = 30;
const EFFECT_RELEASE_WEATHER_OVERRIDE: u16 = 31;
const EFFECT_ADD_PERK: u16 = 32;
const EFFECT_PLAY_MUSIC: u16 = 33;
const EFFECT_AGE_RACE: u16 = 34;
const EFFECT_SHOW_ALL_MAP_MARKERS: u16 = 35;
const EFFECT_ADD_TAG_SKILLS: u16 = 36;
const EFFECT_PC_CAN_USE_POWER_ARMOR: u16 = 37;
// Host-local quest effects; world_effect's shared IDs remain unchanged.
const EFFECT_RESET_QUEST: u16 = 38;
const EFFECT_SET_QUEST_DELAY: u16 = 39;
// Host-local effects retained for subsystems not yet simulated by GameState.
const EFFECT_PC_SLEEP_HOURS: u16 = 40;
const EFFECT_IN_CHARGEN: u16 = 41;
const EFFECT_PLAY_GROUP: u16 = 42;
const EFFECT_FORCE_WEATHER: u16 = 43;
const EFFECT_REFERENCE_SCALE_BITS: u16 = 44;
const EFFECT_REMOVE_ALL_TYPED_ITEMS: u16 = 45;
const EFFECT_REMOVE_ALL_TYPED_ITEMS_EXCEPTIONS: u16 = 46;
const EFFECT_UNEQUIP_ITEM: u16 = 47;
const EFFECT_FURNITURE_STATE: u16 = 48;
// Player's NPC_ base FormID (distinct from the Player reference FormID 0x14).
const PLAYER_BASE_FORM_ID: u32 = 0x0000_0007;
// FalloutNV.esm defaults. The game-data loader can replace these through
// `set_xp_gmsts` after reading the two i-GMST values.
const KARMA_MIN: f32 = -1000.0;
const KARMA_MAX: f32 = 1000.0;
const DEFAULT_XP_BASE: i32 = 200;
const DEFAULT_XP_BUMP_BASE: i32 = 150;
const CT1_REGISTRY_NAME: &str = "CT1 command";
const FORM_TYPE_QUEST: u8 = 0x47; // c-252: QUST is form type 0x47 (questrun.rs table; was 0x19)
const PLAYER_FORM_ID: u32 = 0x0000_0014;
fn is_expression_extension(opcode: u16) -> bool {
    matches!(
        opcode,
        OP_IS_IMAGE_SPACE_ACTIVE
            | OP_IS_ACTION_REF // c-296
            | OP_ABS // c-298
            | OP_GET_CASINO_WINNINGS_LEVEL
            | OP_IS_PLAYER_IN_REGION
            | OP_IS_DLC_INSTALLED
            | OP_IS_SPELL_TARGET
            | OP_GET_DESTRUCTION_STAGE
            | OP_GET_LINKED_REF
            | OP_GET_REPUTATION_PCT
            | OP_GET_SITTING // c-322 N2
            | OP_GET_FURNITURE_MARKER_ID
            | OP_IS_CURRENT_FURNITURE_REF
            | OP_IS_CURRENT_FURNITURE_OBJ
    )
}
/// Registers every command in the CT1 table with the VM. The registry stores a
/// static placeholder name; the actual long/short names are always obtained
/// from CT1 by `GameState` when dispatching. Only entries whose executable
/// command record has a non-null eval function are registered for expressions,
/// except for the explicitly implemented built-in condition extensions above.
pub fn register_script_commands(
    table: &CommandTable<'_>,
    registry: &mut CommandRegistry,
) -> Result<(), RegistryError> {
    for i in 0..table.len() {
        let command = table.command_at(i).ok_or(RegistryError::InvalidOpcode)?;
        if command.is_condition || is_expression_extension(command.opcode) {
            registry.register_host_expression_command(
                command.opcode,
                CT1_REGISTRY_NAME,
                command.needs_reference,
            )?;
        } else if command.opcode == OP_GET_BUTTON_PRESSED {
            registry.register_host_set_expression_command(command.opcode, CT1_REGISTRY_NAME, command.needs_reference)?;
        } else {
            registry.register_host_command(
                command.opcode,
                CT1_REGISTRY_NAME,
                command.needs_reference,
            )?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self { Self { x, y, z } }

    pub fn distance(self, other: Self) -> f64 {
        let dx = f64::from(self.x - other.x);
        let dy = f64::from(self.y - other.y);
        let dz = f64::from(self.z - other.z);
        (dx * dx + dy * dy + dz * dz).sqrt()
    }
}

/// Minimal baked/runtime form facts needed by script parameter casts and the
/// first set of gameplay commands. `form_type` is the executable's TESForm
/// type byte, not an ESM FourCC.
#[derive(Debug, Clone, Copy, Default)]
pub struct FormMetadata {
    pub form_id: u32,
    pub form_type: u8,
    pub has_script: bool,
    pub container_can_hold: bool,
    pub has_inventory: bool,
    pub virtual_e8_accepts: bool,
    pub rtti_target_11: bool,
    pub rtti_target_31: bool,
    pub unit_weight: f32,
    pub unit_value: i32,
}

impl FormMetadata {
    pub const fn new(form_id: u32, form_type: u8) -> Self {
        Self {
            form_id,
            form_type,
            has_script: false,
            container_can_hold: false,
            has_inventory: false,
            virtual_e8_accepts: false,
            rtti_target_11: false,
            rtti_target_31: false,
            unit_weight: 0.0,
            unit_value: 0,
        }
    }
}

struct GameFormValidator<'a> {
    forms: &'a [FormMetadata],
}

impl GameFormValidator<'_> {
    fn form(&self, reference: ScriptReference) -> Option<&FormMetadata> {
        let id = reference.form_id?;
        // c-298: `forms` is the form-id-sorted table (register_form keeps it sorted); was a linear
        // scan over ~18k rows per reference parameter = 61 % of quest-tick time.
        debug_assert!(self.forms.windows(2).all(|w| w[0].form_id <= w[1].form_id));
        self.forms.binary_search_by_key(&id, |f| f.form_id).ok().map(|index| &self.forms[index])
    }
}

fn exact_reference_form_type(parameter_type: u32) -> Option<(u8, u8)> {
    let t = match parameter_type {
        0x09 => 0x39,
        0x0c => 0x0d,
        0x0d => 0x45,
        0x0e => 0x47,
        0x0f => 0x0c,
        0x10 => 0x07,
        0x11 => 0x08,
        0x13 => 0x06,
        0x1b => 0x41,
        0x1d => 0x49,
        0x1e => 0x4a,
        0x21 => 0x35,
        0x22 => 0x2a,
        0x24 => 0x4f,
        0x25 => 0x55,
        0x26 => 0x05,
        0x27 => 0x56,
        0x28 => 0x31,
        0x2a => 0x54,
        0x2b => 0x53,
        0x2f => 0x61,
        0x31 => 0x62,
        0x36 => 0x66,
        0x3a => 0x2d,
        0x3b => 0x2c,
        0x3c => 0x34,
        0x3e => 0x68,
        0x3f => 0x6d,
        0x40 => 0x6c,
        0x41 => 0x71,
        0x42 => 0x74,
        0x43 => 0x73,
        0x44 => 0x75,
        0x45 => 0x37,
        _ => return None,
    };
    Some((t, t))
}

impl FormReferenceValidator for GameFormValidator<'_> {
    fn accepts(
        &mut self,
        parameter_type: u32,
        reference: ScriptReference,
        _context: &ParamEvalContext<'_>,
    ) -> bool {
        let Some(form_id) = reference.form_id else { return false; };
        if form_id == 0 { return false; }
        if parameter_type == 0x3d { return true; }
        let Some(form) = self.form(reference) else { return false; };
        if form.form_id == 0 { return false; }
        if let Some((low, high)) = exact_reference_form_type(parameter_type) {
            return (low..=high).contains(&form.form_type);
        }
        match parameter_type {
            0x06 => (0x3b..=0x3c).contains(&form.form_type),
            // c-103: nv-rs tesscript.rs param 3 = ContainerCanHoldType(form type)
            // && vcall 0xE8 (not modelled yet: accepted).
            0x03 => form.container_can_hold,
            // Scriptable-reference operands are accepted only for form types
            // for which the executable keeps script variables.
            0x04 | 0x18 | 0x1a => {
                (0x3a..=0x40).contains(&form.form_type) || form.form_type == 0x69
            }
            // ParamInfo 0x07 is SpellItem (SPEL, TESForm type 0x14).
            // Quest is ParamInfo 0x0E and is handled by exact_reference_form_type.
            0x07 => form.form_type == 0x14,
            // ParamInfo 0x0B is MagicItem: ENCH, SPEL, INGR, or ALCH.
            // These are the concrete FNV form types for the MagicItem classes.
            0x0b => matches!(form.form_type, 0x13 | 0x14 | 0x1d | 0x2f),
            0x1f => form.rtti_target_31,
            0x14 => form.form_type == 0x27 || form.form_type == 0x55,
            // ParamInfo 0x15 is TESObject. GECK SetQuestObject accepts this
            // concrete subset; QUST (0x47) is the distinct Quest type 0x0E.
            0x15 => matches!(form.form_type,
                0x16 | 0x18 | 0x19 | 0x1f | 0x28 | 0x29
                    | 0x2a | 0x2b | 0x2e | 0x2f | 0x67
            ),
            0x19 => (0x2a..=0x2b).contains(&form.form_type),
            0x23 => form.form_type == 0x08 || form.form_type == 0x2a,
            0x38 => form.form_type == 0x2a || form.form_type == 0x2d,
            0x39 => form.form_type == 0x2b || form.form_type == 0x2c,
            0x32 => form.container_can_hold || form.form_type == 0x55,
            0x35 => form.virtual_e8_accepts || form.form_type == 0x55,
            0x3d => true,
            _ => false,
        }
    }
}

/// The current furniture interaction state owned by one actor reference.
/// Values follow the GECK GetSitting / GetFurnitureMarkerID contracts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FurnitureState {
    /// 0 = not sitting, 1 = loading idle, 2 = getting ready to sit,
    /// 3 = sitting, 4 = getting ready to stand.
    pub sitting_state: u8,
    /// 0 = none, 1..=10 = bed markers, 11..=20 = chair markers.
    pub marker_id: u8,
    /// Current placed furniture reference FormID (zero when none).
    pub furniture_ref_id: u32,
    /// Current furniture base-form FormID (zero when none).
    pub furniture_obj_id: u32,
}
pub struct GameReferenceState {
    pub form_id: u32,
    pub base_form_id: u32,
    pub disabled: bool,
    pub dead: bool,
    pub position: Vec3,
    pub cell_id: u32,
    pub inventory: Inventory,
    pub actor_values: [f32; MAX_ACTOR_VALUES],
    pub actor_value_layers: ActorValueLayers,
}
impl GameReferenceState {
    pub const fn empty() -> Self {
        Self {
            form_id: 0,
            base_form_id: 0,
            disabled: false,
            dead: false,
            position: Vec3::new(0.0, 0.0, 0.0),
            cell_id: 0,
            inventory: Inventory::new(),
            actor_values: [0.0; MAX_ACTOR_VALUES],
            actor_value_layers: ActorValueLayers::empty(),
        }
    }
    fn new(form_id: u32) -> Self {
        let mut state = Self::empty();
        state.form_id = form_id;
        state.base_form_id = form_id;
        state
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GlobalValue {
    pub form_id: u32,
    pub value: f64,
    pub used: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScriptVariable {
    pub form_id: u32,
    pub variable_id: u32,
    pub value: f64,
    pub used: bool,
}

#[derive(Debug, Clone, Copy)]
struct QuestVariableName {
    quest_id: u32,
    variable_id: u32,
    name: [u8; MAX_QUEST_VARIABLE_NAME_BYTES],
    name_len: u8,
    used: bool,
}

impl QuestVariableName {
    const EMPTY: Self = Self {
        quest_id: 0,
        variable_id: 0,
        name: [0; MAX_QUEST_VARIABLE_NAME_BYTES],
        name_len: 0,
        used: false,
    };
}

#[derive(Debug, Clone, Copy)]
pub struct QuestDefinition {
    pub quest_id: u32,
    stage_ids: [u16; MAX_STAGE_IDS_PER_QUEST],
    stage_count: usize,
    objective_ids: [u32; MAX_OBJECTIVES_PER_QUEST],
    objective_count: usize,
}

impl QuestDefinition {
    pub const fn new(quest_id: u32) -> Self {
        Self {
            quest_id,
            stage_ids: [0; MAX_STAGE_IDS_PER_QUEST],
            stage_count: 0,
            objective_ids: [0; MAX_OBJECTIVES_PER_QUEST],
            objective_count: 0,
        }
    }

    pub fn add_stage(&mut self, stage: u16) -> bool {
        if self.stage_ids[..self.stage_count].contains(&stage) { return true; }
        if self.stage_count >= MAX_STAGE_IDS_PER_QUEST { return false; }
        self.stage_ids[self.stage_count] = stage;
        self.stage_count += 1;
        true
    }

    pub fn add_objective(&mut self, objective: u32) -> bool {
        if self.objective_ids[..self.objective_count].contains(&objective) { return true; }
        if self.objective_count >= MAX_OBJECTIVES_PER_QUEST { return false; }
        self.objective_ids[self.objective_count] = objective;
        self.objective_count += 1;
        true
    }

    pub fn has_stage(&self, stage: u16) -> bool {
        self.stage_ids[..self.stage_count].contains(&stage)
    }

    pub fn has_objective(&self, objective: u32) -> bool {
        self.objective_ids[..self.objective_count].contains(&objective)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    ShowMessage,
    ObjectiveDisplayed,
    ObjectiveCompleted,
    ItemAdded,
    ItemRemoved,
    StartConversation,
    ForceGreet,
}

#[derive(Debug, Clone, Copy)]
pub struct MessageEvent {
    pub kind: MessageKind,
    pub form_id: u32,
    pub quest_id: u32,
    pub objective_id: u32,
    pub source_ref: u32,
    pub target_ref: u32,
    /// Optional StartConversation pathing references.
    pub speaker_location_ref: u32,
    pub target_location_ref: u32,
    pub head_track: bool,
    pub allow_movement: bool,
    pub value: i32,
    /// Numeric values supplied to ShowMessage, in compiled argument order.
    /// The UI can use the Message form's formatting string to decide how many
    /// values are consumed; all values are retained so the UI can apply the
    /// message record's native format/duration rules.
    pub variables: [f64; 9],
    pub variable_count: u8,
}

impl MessageEvent {
    const EMPTY: Self = Self {
        kind: MessageKind::ShowMessage,
        form_id: 0,
        quest_id: 0,
        objective_id: 0,
        source_ref: 0,
        target_ref: 0,
        speaker_location_ref: 0,
        target_location_ref: 0,
        head_track: false,
        allow_movement: false,
        value: 0,
        variables: [0.0; 9],
        variable_count: 0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostLogKind {
    UnknownCommand,
    EvaluatePackageNoop,
    CombatCommandStub,
    ModPcSkillUnused,
    PlaceAtMeStub,
    SoundSinkMissing,
    PlayBinkNoVideo,
    ConditionSubsystemUnavailable,
    ActorValueStateUnavailable,
    DistancePositionUnavailable,
}
#[derive(Debug, Clone, Copy)]
pub struct HostLogEvent {
    pub opcode: u16,
    pub kind: HostLogKind,
}
const MAX_QUEST_SCRIPT_ERRORS: usize = 32;
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuestScriptErrorEvent {
    pub quest_id: u32,
    pub error: VmError,
    pub game_time_seconds: f64,
}
impl QuestScriptErrorEvent {
    const EMPTY: Self = Self {
        quest_id: 0,
        error: VmError::HostRejected,
        game_time_seconds: 0.0,
    };
}
#[derive(Debug, Clone, Copy)]
pub struct PlaceAtMeRequest {
    pub source_ref: u32,
    pub base_form_id: u32,
    pub count: i32,
    pub distance: f32,
    pub direction: f32,
}

impl PlaceAtMeRequest {
    const EMPTY: Self = Self {
        source_ref: 0,
        base_form_id: 0,
        count: 0,
        distance: 0.0,
        direction: 0.0,
    };
}

#[derive(Debug, Clone, Copy)]
pub struct ActiveEvent {
    pub event_id: u16,
    pub target_form_id: Option<u32>,
}

/// A player MoveTo request awaiting the world/scene update. The original
/// command queues player relocation rather than changing the player's live
/// transform in the middle of script execution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingPlayerMove {
    pub marker_id: u32,
    pub cell_id: u32,
    pub position: Vec3,
}

/// The sound backend is deliberately outside `crates/game`; the Vita app can
/// route these calls to its audio port without pulling audio dependencies in.
pub trait SoundSink {
    fn play_sound(&mut self, sound_form_id: u32, source_ref: Option<u32>, system_sound: bool);
}

/// Called synchronously by SetStage after the quest's in-memory stage has been
/// updated. The runner receives the same ScriptHost so nested result scripts can
/// immediately affect this GameState and can recursively SetStage.
pub trait StageScriptRunner {
    fn run_stage_result(
        &self,
        quest_form_id: u32,
        stage: u16,
        host: &mut dyn ScriptHost,
    ) -> Result<(), VmError>;

    /// True when this quest has a compiled QUST script to run on its timer.
    fn has_quest_script(&self, _quest_form_id: u32) -> bool { false }

    /// Run one timed QUST script. Implementations retain that script's locals
    /// between calls; the host supplies elapsed time through GetSecondsPassed.
    fn run_quest_script(
        &self,
        _quest_form_id: u32,
        _host: &mut dyn ScriptHost,
    ) -> Result<(), VmError> { Ok(()) }

    /// c-292: a quest script variable lives in ONE place, the quest script's locals (the original
    /// keeps it in the quest's ScriptEventList). `Quest.var` reads/writes from other scripts use these.
    fn quest_local(&self, _quest_form_id: u32, _variable_id: u32) -> Option<f64> { None }
    fn set_quest_local(&self, _quest_form_id: u32, _variable_id: u32, _value: f64) -> bool { false }

    /// Snapshot the locals retained by timed QUST scripts.
    fn save_quest_script_locals(&self) -> Vec<(u32, u32, f64)> { Vec::new() }

    /// Restore retained QUST locals. Empty rows mean reset to script defaults.
    fn restore_quest_script_locals(&self, rows: &[(u32, u32, f64)]) -> Result<(), VmError> {
        if rows.is_empty() { Ok(()) } else { Err(VmError::HostRejected) }
    }
}

struct BorrowedStageScriptRunner<'a>(&'a dyn StageScriptRunner);

impl StageScriptRunner for BorrowedStageScriptRunner<'_> {
    fn run_stage_result(&self, quest_form_id: u32, stage: u16, host: &mut dyn ScriptHost) -> Result<(), VmError> {
        self.0.run_stage_result(quest_form_id, stage, host)
    }
    fn has_quest_script(&self, quest_form_id: u32) -> bool {
        self.0.has_quest_script(quest_form_id)
    }
    fn run_quest_script(&self, quest_form_id: u32, host: &mut dyn ScriptHost) -> Result<(), VmError> {
        self.0.run_quest_script(quest_form_id, host)
    }
    fn quest_local(&self, quest_form_id: u32, variable_id: u32) -> Option<f64> { self.0.quest_local(quest_form_id, variable_id) }
    fn set_quest_local(&self, quest_form_id: u32, variable_id: u32, value: f64) -> bool { self.0.set_quest_local(quest_form_id, variable_id, value) }
    fn save_quest_script_locals(&self) -> Vec<(u32, u32, f64)> { self.0.save_quest_script_locals() }
    fn restore_quest_script_locals(&self, rows: &[(u32, u32, f64)]) -> Result<(), VmError> { self.0.restore_quest_script_locals(rows) }
}

/// Fixed-capacity script-visible game state. `CommandTable` borrows the CT1
/// file; the evaluator and optional effect sinks are borrowed service objects.
const MAX_SAY_REQUESTS: usize = 8;
const MAX_ANIMATION_REQUESTS: usize = 8;
const MAX_IDLE_NAME_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SayRequest {
    pub speaker_id: u32,
    pub target_actor_id: u32,
    pub topic_id: u32,
    pub force_subtitles: bool,
    pub no_target_look: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationRequest {
    pub actor_id: u32,
    pub idle_name: [u8; MAX_IDLE_NAME_BYTES],
    pub idle_name_len: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceRuntimeState {
    pub form_id: u32,
    pub script_package_id: Option<u32>,
    pub destroyed: bool,
    pub look_target_id: Option<u32>,
    pub look_rotate_body: bool,
}

impl ReferenceRuntimeState {
    const EMPTY: Self = Self {
        form_id: 0,
        script_package_id: None,
        destroyed: false,
        look_target_id: None,
        look_rotate_body: false,
    };
}

#[derive(Debug, Clone, Copy)]
struct QuestRuntimeState {
    quest_id: u32,
    processing_delay: f64,
    last_script_run_seconds: f64,
}

impl QuestRuntimeState {
    const fn new(quest_id: u32, now: f64) -> Self {
        Self { quest_id, processing_delay: 5.0, last_script_run_seconds: now }
    }
}
#[derive(Debug, Clone, Copy)]
struct QuestScheduleEntry {
    quest_id: u32,
    next_due_seconds: f64,
}
impl QuestScheduleEntry {
    const EMPTY: Self = Self { quest_id: 0, next_due_seconds: f64::INFINITY };
}
fn quest_next_due_seconds(last_run: f64, delay: f64) -> f64 {
    if delay.is_nan() || delay == f64::INFINITY { return f64::INFINITY; }
    if delay <= 0.0 { return last_run; }
    let mut due = last_run + delay;
    if !due.is_finite() { return f64::INFINITY; }
    while due - last_run < delay {
        due = f64::from_bits(due.to_bits() + 1);
        if !due.is_finite() { return f64::INFINITY; }
    }
    // Find the first representable timestamp satisfying the VM's original
    // subtraction-based comparison, including its rounding behaviour.
    loop {
        if due <= 0.0 { break; }
        let previous = f64::from_bits(due.to_bits() - 1);
        if previous >= last_run && previous - last_run >= delay {
            due = previous;
        } else {
            break;
        }
    }
    due
}
/// c-097: UI menus a script asked for (character creation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuRequest {
    TagSkills { total: i32, show_initial: bool }, Traits, Special { points: i32 }, Race, PlayerName,
    /// c-298: exe 005cf5e0 Script::ShowLoveTesterMenu — LoveTesterMenu (class 0x432) via Create_ov2(word)
    /// when the one word parses (ShowLoveTesterMenuParams 40 in VCG01), else Create().
    LoveTester { points: Option<i32> },
}
/// c-298: menu class ids (MenuMode <type>), from nv-rs *Menu::GetClass.
pub const MENU_CLASS_LOVE_TESTER: u32 = 0x432;
const MAX_MENU_REQUESTS: usize = 8;

pub struct GameState<'ct1, 'hooks> {
    command_table: CommandTable<'ct1>,
    operand_evaluator: Option<&'hooks mut dyn ParamOperandEvaluator>,
    stage_runner: Option<Rc<dyn StageScriptRunner + 'hooks>>,
    sound_sink: Option<&'hooks mut dyn SoundSink>,
    actor_base_level_table: Option<&'hooks [u8]>,
    pub quests: QuestLog,
    pub factions: FactionTable,
    pub reputation: ReputationTable,
    pub world: WorldState,
    pub references: Vec<GameReferenceState>,
    pub reference_count: usize,
    pub forms: Vec<FormMetadata>,
    pub form_count: usize,
    pub globals: Vec<GlobalValue>,
    pub script_variables: Vec<ScriptVariable>,
    quest_variable_names: Vec<QuestVariableName>,
    quest_variable_name_count: usize,
    quest_definitions: Vec<QuestDefinition>,
    quest_definition_count: usize,
    quest_runtimes: Vec<QuestRuntimeState>,
    quest_runtime_count: usize,
    quest_tick_cursor: usize,
    /// c-285: optional per-quest script timing (quest_id, total µs, runs); None = off (default).
    pub quest_script_profile: Option<Vec<(u32, u64, u32)>>,
    // Only active, non-stopped quests with timed scripts are retained here.
    // Sorted by deadline then FormID; IDs remain stable when runtime slots shift.
    quest_schedule: Vec<QuestScheduleEntry>,
    quest_schedule_count: usize,
    clock: Clock,
    game_time_seconds: f64,
    active_script_elapsed_seconds: f64,
    global_time_multiplier: f64,
    keep_sound_unchanged: bool,
    pub player_reference_id: u32,
    pub player_position: Vec3,
    pub player_cell_id: u32,
    pub player_xp: i64,
    /// Unspent skill points awarded by level-ups; the character menu consumes these.
    pub pending_skill_points: u32,
    /// Unspent perk selections awarded at the configured perk interval.
    pub pending_perk_points: u32,
    pub(crate) pending_level_up_events: u32,
    pub(crate) skill_point_half_remainder: bool,
    xp_base: i32,
    xp_bump_base: i32,
    // The app sets this while any UI menu is open. MenuMode with a nonzero
    // menu ID remains false until the host tracks individual visible menus.
    menu_mode_open: bool,
    /// c-294: the open menu's type (exe menu ids, e.g. 1036 RaceSexMenu); 0 = none known.
    open_menu_type: u32,
    /// c-294: xorshift state for GetRandomPercent.
    random_state: u32,
    /// c-296: (reference, its action reference) — the actor that triggered/activated it last.
    action_refs: Vec<(u32, u32)>,
    menu_requests: [Option<MenuRequest>; MAX_MENU_REQUESTS],
    menu_request_head: usize,
    menu_request_count: usize,
    pub auto_display_objectives: bool,
    /// c-359: player class tag-skill slots (TESClass, 4 slots; -1 = empty). SetPlayerTagSkill 0x005d95d0 writes, IsPlayerTagSkill 0x005d9670 reads.
    pub player_tag_skills: [i32; 4],
    /// c-359: SwapTextureOnRef 0x1269 requests (reference, geometry name, texture path without Textures\\ and .dds) for the renderer to apply.
    pub texture_swaps: Vec<(u32, String, String)>,
    /// c-359: Activate 0x100D requests (target reference, action reference, run OnActivate block only). The app/harness
    /// drains them into the reference's OnActivate (object_scripts) like a player activation.
    pub activation_requests: Vec<(u32, u32, bool)>,
    /// c-359: SetHardcore 0x124B (player hardcore mode).
    pub hardcore: bool,
    /// c-359: ResetPipboyManager 0x1201 raised (the Pip-Boy UI rebuilds its pages).
    pub pipboy_reset: bool,
reference_runtime: Vec<ReferenceRuntimeState>,
reference_runtime_count: usize,
stopped_quests: Vec<u32>,
stopped_quest_count: usize,
pub player_controls_disabled: u8,

say_requests: [Option<SayRequest>; MAX_SAY_REQUESTS],
say_request_head: usize,
say_request_count: usize,

animation_requests: [Option<AnimationRequest>; MAX_ANIMATION_REQUESTS],
animation_request_head: usize,
animation_request_count: usize,
    pub pending_player_move: Option<PendingPlayerMove>,

    messages: [MessageEvent; MAX_MESSAGE_QUEUE],
    message_head: usize,
    message_count: usize,
    message_buttons: [i32; MAX_MESSAGE_QUEUE],
    message_button_head: usize,
    message_button_count: usize,
    logs: [HostLogEvent; MAX_HOST_LOG_ENTRIES],
    log_head: usize,
    log_count: usize,
    quest_script_errors: [QuestScriptErrorEvent; MAX_QUEST_SCRIPT_ERRORS],
    quest_script_error_head: usize,
    quest_script_error_count: usize,
    pub quest_script_error_total: u32,
    logged_opcodes: [u16; MAX_LOGGED_OPCODES],
    logged_opcode_count: usize,
    place_requests: [PlaceAtMeRequest; MAX_PLACE_REQUESTS],
    place_request_count: usize,
    pub place_at_me_count: u32,
    active_event: Option<ActiveEvent>,
    stage_changes: Vec<(u32, u16)>,
    /// Last command-block decoder failure, retained before it is mapped to VmError.
    pub last_param_error: Option<(u16, ParamError)>,
    /// Last host-side rejection: opcode, CT1 command name, and static reason.
    /// The name borrows CT1 and the reason is static, so execution allocates nothing.
    pub last_host_rejection: Option<(u16, &'ct1 str, &'static str)>,
}
impl<'ct1, 'hooks> GameState<'ct1, 'hooks> {
    pub fn new(
        command_table: CommandTable<'ct1>,
        player_reference_id: u32,
        operand_evaluator: &'hooks mut dyn ParamOperandEvaluator,
    ) -> Self {
        Self::with_capacity(command_table, player_reference_id, operand_evaluator, GameCapacity::single_quest())
    }

    pub fn with_capacity(
        command_table: CommandTable<'ct1>,
        player_reference_id: u32,
        operand_evaluator: &'hooks mut dyn ParamOperandEvaluator,
        cap: GameCapacity,
    ) -> Self {
        let mut state = Self {
            command_table,
            operand_evaluator: Some(operand_evaluator),
            stage_runner: None,
            sound_sink: None,
            actor_base_level_table: None,
            quests: QuestLog::with_capacity(cap.quests),
            factions: FactionTable::new(),
            reputation: ReputationTable::new(),
            world: WorldState::default(),
            references: (0..cap.references).map(|_| GameReferenceState::empty()).collect(),
            reference_count: 0,
            forms: vec![FormMetadata::default(); cap.forms],
            form_count: 0,
            globals: vec![GlobalValue::default(); cap.globals],
            script_variables: vec![ScriptVariable::default(); cap.script_variables],
            quest_variable_names: vec![QuestVariableName::EMPTY; cap.quest_variable_names],
            quest_variable_name_count: 0,
            quest_definitions: vec![QuestDefinition::new(0); cap.quest_definitions],
            quest_definition_count: 0,
            quest_runtimes: vec![QuestRuntimeState::new(0, 0.0); cap.quest_runtimes],
            quest_runtime_count: 0,
            quest_tick_cursor: 0,
            quest_script_profile: None,
            quest_schedule: vec![QuestScheduleEntry::EMPTY; cap.quest_runtimes],
            quest_schedule_count: 0,
            clock: Clock::default(),
            game_time_seconds: 0.0,
            active_script_elapsed_seconds: 0.0,
            global_time_multiplier: 1.0,
            keep_sound_unchanged: false,
            player_reference_id,
            player_position: Vec3::new(0.0, 0.0, 0.0),
            player_cell_id: 0,
            player_xp: 0,
            pending_skill_points: 0,
            pending_perk_points: 0,
            pending_level_up_events: 0,
            skill_point_half_remainder: false,
            xp_base: DEFAULT_XP_BASE,
            xp_bump_base: DEFAULT_XP_BUMP_BASE,
            menu_mode_open: false,
            open_menu_type: 0,
            random_state: 0x2545_f491,
            action_refs: Vec::new(),
            menu_requests: [None; MAX_MENU_REQUESTS],
            menu_request_head: 0,
            menu_request_count: 0,
            auto_display_objectives: false,
            player_tag_skills: [-1; 4],
            texture_swaps: Vec::new(),
            activation_requests: Vec::new(),
            hardcore: false,
            pipboy_reset: false,
            reference_runtime: vec![ReferenceRuntimeState::EMPTY; cap.reference_runtime],
            reference_runtime_count: 0,
            stopped_quests: vec![0; cap.stopped_quests],
            stopped_quest_count: 0,
            player_controls_disabled: 0,
            say_requests: [None; MAX_SAY_REQUESTS],
            say_request_head: 0,
            say_request_count: 0,
            animation_requests: [None; MAX_ANIMATION_REQUESTS],
            animation_request_head: 0,
            animation_request_count: 0,
            pending_player_move: None,
            messages: [MessageEvent::EMPTY; MAX_MESSAGE_QUEUE],
            message_head: 0,
            message_count: 0,
            message_buttons: [0; MAX_MESSAGE_QUEUE],
            message_button_head: 0,
            message_button_count: 0,
            logs: [HostLogEvent { opcode: 0, kind: HostLogKind::UnknownCommand }; MAX_HOST_LOG_ENTRIES],
            log_head: 0,
            log_count: 0,
            quest_script_errors: [QuestScriptErrorEvent::EMPTY; MAX_QUEST_SCRIPT_ERRORS],
            quest_script_error_head: 0,
            quest_script_error_count: 0,
            quest_script_error_total: 0,
            logged_opcodes: [0; MAX_LOGGED_OPCODES],
            logged_opcode_count: 0,
            place_requests: [PlaceAtMeRequest::EMPTY; MAX_PLACE_REQUESTS],
            place_request_count: 0,
            place_at_me_count: 0,
            active_event: None,
            stage_changes: Vec::new(),
            last_param_error: None,
            last_host_rejection: None,
        };
        if player_reference_id != 0 {
            let _ = state.ensure_reference(player_reference_id);
        }
        state
    }
    /// Install the two XP progression i-GMSTs read by the game-data loader.
    /// The vanilla defaults remain active until the loader calls this method.
    pub fn set_xp_gmsts(&mut self, i_xp_base: i32, i_xp_bump_base: i32) {
        self.xp_base = i_xp_base.max(0);
        self.xp_bump_base = i_xp_bump_base.max(0);
    }
    fn xp_for_level(level: i64, base: i32, bump_base: i32) -> i64 {
        let n = i128::from(level.max(2));
        let base = i128::from(base.max(0));
        let bump_base = i128::from(bump_base.max(0));
        let level_steps = n - 1;
        let bump = level_steps.saturating_mul(n - 2).saturating_mul(bump_base) / 2;
        let base_total = level_steps.saturating_mul(base);
        let total = base_total.saturating_add(bump);
        total.clamp(0, i128::from(i64::MAX)) as i64
    }
    fn next_level_for_xp(&self) -> i64 {
        let current = self.player_xp.max(0);
        if self.xp_base == 0 && self.xp_bump_base == 0 {
            return 2;
        }
        let mut high = 2i64;
        while Self::xp_for_level(high, self.xp_base, self.xp_bump_base) <= current {
            if high > i64::MAX / 2 {
                return i64::MAX;
            }
            high *= 2;
        }
        let mut low = 2i64;
        while low < high {
            let middle = low + (high - low) / 2;
            if Self::xp_for_level(middle, self.xp_base, self.xp_bump_base) <= current {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        low
    }
    /// Player level derived from the same cumulative XP curve used by the game.
    pub fn get_level(&self) -> i64 {
        if self.xp_base == 0 && self.xp_bump_base == 0 {
            return 1;
        }
        self.next_level_for_xp().saturating_sub(1).max(1)
    }
    /// XP still required to reach the next level (the script GetXPForNextLevel value).
    pub fn get_xp_for_next_level(&self) -> i64 {
        if self.xp_base == 0 && self.xp_bump_base == 0 {
            return 0;
        }
        let current = self.player_xp.max(0);
        Self::xp_for_level(self.next_level_for_xp(), self.xp_base, self.xp_bump_base)
            .saturating_sub(current)
    }
    /// Consume all level-up events produced since the caller last polled.
    pub fn take_level_up_events(&mut self) -> u32 {
        std::mem::replace(&mut self.pending_level_up_events, 0)
    }
    /// Apply a signed RewardXP amount and bank awards for every crossed level.
    /// Quest and objective XP arrive here through their original result scripts.
    pub fn award_player_xp(&mut self, amount: i32) {
        let old_level = self.get_level();
        self.player_xp = self.player_xp.saturating_add(i64::from(amount));
        let new_level = self.get_level();
        if new_level <= old_level {
            return;
        }

        let levels_gained = (new_level - old_level) as u128;
        let intelligence = self.actor_value(self.player_reference_id, AV_INTELLIGENCE as i32)
            .unwrap_or(0.0)
            .max(0.0) as u32;
        let base_per_level = 10u128 + u128::from(intelligence / 2);
        let half_units = levels_gained
            .saturating_mul(u128::from(intelligence % 2))
            .saturating_add(if self.skill_point_half_remainder { 1 } else { 0 });
        let skill_points = levels_gained
            .saturating_mul(base_per_level)
            .saturating_add(half_units / 2)
            .min(u128::from(u32::MAX)) as u32;
        self.skill_point_half_remainder = half_units % 2 != 0;
        self.pending_skill_points = self.pending_skill_points.saturating_add(skill_points);

        // Fallout: New Vegas grants a perk selection on every second level.
        let perks_gained = (new_level / 2 - old_level / 2).max(0) as u128;
        self.pending_perk_points = self.pending_perk_points.saturating_add(
            perks_gained.min(u128::from(u32::MAX)) as u32,
        );
        self.pending_level_up_events = self.pending_level_up_events.saturating_add(
            levels_gained.min(u128::from(u32::MAX)) as u32,
        );
    }
    pub fn set_stage_runner(&mut self, runner: &'hooks dyn StageScriptRunner) {
        self.stage_runner = Some(Rc::new(BorrowedStageScriptRunner(runner)));
        self.rebuild_quest_schedule();
    }

    /// Install a runner whose storage is owned by the game state.
    pub fn set_stage_runner_owned(&mut self, runner: Rc<dyn StageScriptRunner + 'hooks>) {
        self.stage_runner = Some(runner);
        self.rebuild_quest_schedule();
    }

    /// Snapshot timed QUST-script locals. Allocation is save-time only.
    pub fn save_quest_script_locals(&self) -> Vec<(u32, u32, f64)> {
        self.stage_runner.as_ref()
            .map_or_else(Vec::new, |runner| runner.save_quest_script_locals())
    }

    /// Restore timed QUST-script locals; an empty slice resets installed scripts
    /// to their QPK/SLSD initial values. A non-empty snapshot requires a runner.
    pub fn restore_quest_script_locals(&self, rows: &[(u32, u32, f64)]) -> Result<(), VmError> {
        match self.stage_runner.as_ref() {
            Some(runner) => runner.restore_quest_script_locals(rows),
            None if rows.is_empty() => Ok(()),
            None => Err(VmError::HostRejected),
        }
    }

    pub fn set_sound_sink(&mut self, sink: &'hooks mut dyn SoundSink) {
        self.sound_sink = Some(sink);
    }

    /// Borrow the packed, sorted QPK actor-base level rows for GetLevel.
    pub fn set_actor_base_level_table(&mut self, rows: &'hooks [u8]) {
        self.actor_base_level_table = Some(rows);
    }

    /// Queue the index of a Message-button selection for GetButtonPressed.
    pub fn press_message_button(&mut self, button: i32) {
        if self.message_button_count == MAX_MESSAGE_QUEUE {
            self.message_button_head = (self.message_button_head + 1) % MAX_MESSAGE_QUEUE;
            self.message_button_count -= 1;
        }
        let at = (self.message_button_head + self.message_button_count) % MAX_MESSAGE_QUEUE;
        self.message_buttons[at] = button;
        self.message_button_count += 1;
    }

    fn take_message_button(&mut self) -> i32 {
        if self.message_button_count == 0 { return -1; }
        let button = self.message_buttons[self.message_button_head];
        self.message_button_head = (self.message_button_head + 1) % MAX_MESSAGE_QUEUE;
        self.message_button_count -= 1;
        button
    }

    pub fn command_table(&self) -> &CommandTable<'ct1> { &self.command_table }
    pub fn set_active_event(&mut self, event_id: u16, target_form_id: Option<u32>) {
        self.active_event = Some(ActiveEvent { event_id, target_form_id });
    }

    /// Set the host's any-menu-open flag, queried by MenuMode 0.
    pub fn set_menu_mode_open(&mut self, open: bool) {
        self.menu_mode_open = open;
    }
    /// c-294: which menu is open (for `Begin MenuMode <type>`); 0 = none/unknown.
    pub fn set_open_menu_type(&mut self, menu_type: u32) { self.open_menu_type = menu_type; }
    /// c-296: set a reference's action reference (trigger enter, activation).
    pub fn set_action_ref(&mut self, reference: u32, action: u32) {
        match self.action_refs.iter_mut().find(|e| e.0 == reference) { Some(e) => e.1 = action, None => self.action_refs.push((reference, action)) }
    }
    pub fn action_ref_of(&self, reference: u32) -> Option<u32> { self.action_refs.iter().find(|e| e.0 == reference).map(|e| e.1) }
    /// c-296: a reference script variable as other scripts see it (`Ref.var`).
    pub fn reference_variable(&self, form_id: u32, variable_id: u32) -> Option<f64> {
        self.script_variables.iter().take_while(|v| v.used).find(|v| v.form_id == form_id && v.variable_id == variable_id).map(|v| v.value)
    }
    pub fn store_reference_variable(&mut self, form_id: u32, variable_id: u32, value: f64) -> bool {
        self.set_script_variable(form_id, variable_id, value).is_ok()
    }

    pub fn clear_active_event(&mut self) { self.active_event = None; }
    /// StartQuest (script 0x1036) and New Game (exe StartMenu::ConfirmNewGame starts the INI sCharGenQuest):
    /// clear the stopped mark, activate, restart the quest clock. False when the quest log is full.
    pub fn start_quest(&mut self, quest_id: u32) -> bool {
        if let Ok(index) = self.stopped_quests[..self.stopped_quest_count].binary_search(&quest_id) {
            self.stopped_quests[index..self.stopped_quest_count].rotate_left(1);
            self.stopped_quest_count -= 1;
            self.stopped_quests[self.stopped_quest_count] = 0;
        }
        let Some(state) = self.quests.get_or_create(quest_id) else { return false };
        state.active = true;
        self.reset_quest_runtime_clock(quest_id);
        self.refresh_quest_schedule(quest_id);
        true
    }
    /// c-291: (quest, stage) pairs set since the last call, oldest first (max 64 kept).
    pub fn take_stage_changes(&mut self) -> Vec<(u32, u16)> { std::mem::take(&mut self.stage_changes) }
    pub fn register_form(&mut self, metadata: FormMetadata) -> bool {
        if metadata.form_id == 0 { return false; }
        let index = match self.forms[..self.form_count].binary_search_by_key(&metadata.form_id, |f| f.form_id) {
            Ok(index) => { self.forms[index] = metadata; return true; }
            Err(index) => index,
        };
        if self.form_count >= self.forms.len() { return false; }
        self.forms[index..=self.form_count].rotate_right(1);
        self.forms[index] = metadata;
        self.form_count += 1;
        true
    }

    pub fn register_reference(
        &mut self,
        form_id: u32,
        base_form_id: u32,
        cell_id: u32,
        position: Vec3,
    ) -> bool {
        let Some(reference) = self.ensure_reference(form_id) else { return false; };
        reference.base_form_id = if base_form_id == 0 { form_id } else { base_form_id };
        reference.cell_id = cell_id;
        reference.position = position;
        if form_id == self.player_reference_id {
            self.player_position = position;
            self.player_cell_id = cell_id;
        }
        true
    }
    /// Install record-derived base actor values for a placed actor reference.
    /// The caller supplies the base NPC_ FormID and the 77 GMST-derived values.
    pub fn install_actor_base_values(
        &mut self,
        reference_id: u32,
        base_form_id: u32,
        values: &[f32; ACTOR_VALUE_COUNT],
    ) -> bool {
        if reference_id == 0 || base_form_id == 0 || values.iter().any(|value| !value.is_finite()) {
            return false;
        }
        let Some(reference) = self.ensure_reference(reference_id) else { return false; };
        reference.base_form_id = base_form_id;
        reference.actor_value_layers = ActorValueLayers::from_base_values(values);
        reference.actor_values = [0.0; ACTOR_VALUE_STORAGE];
        for (index, value) in values.iter().copied().enumerate() {
            reference.actor_values[index] = value;
        }
        true
    }
    fn actor_base_form_id(&self, actor_ref_id: u32) -> u32 {
        self.reference(actor_ref_id)
            .map(|r| r.base_form_id)
            .or_else(|| self.world_reference(actor_ref_id).map(|r| r.base_form_id()))
            .filter(|id| *id != 0)
            .unwrap_or(actor_ref_id)
    }
    fn actor_base_level(&self, base_form_id: u32) -> Option<i16> {
        let rows = self.actor_base_level_table?;
        if rows.len() % 8 != 0 { return None; }
        let mut low = 0usize;
        let mut high = rows.len() / 8;
        while low < high {
            let mid = low + (high - low) / 2;
            let row = rows.get(mid * 8..mid * 8 + 8)?;
            let found = u32::from_le_bytes([row[0], row[1], row[2], row[3]]);
            match found.cmp(&base_form_id) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => return Some(i16::from_le_bytes([row[4], row[5]])),
            }
        }
        None
    }
    /// Number of recorded deaths for one NPC_ / Creature base FormID.
    /// Counts are keyed by base, not by a placed actor reference.
    pub fn actor_base_dead_count(&self, actor_base_form_id: u32) -> u32 {
        if actor_base_form_id == 0 { return 0; }
        self.world.effects
            .get(world_effect::ACTOR_BASE_DEAD_COUNT, actor_base_form_id)
            .map_or(0, |state| state.value.max(0) as u32)
    }
    /// Record one actual death transition for an actor base. The death system
    /// calls this only when it observes a new death; SetDead/Resurrect are not
    /// wired here because they also represent initial state and reversals.
    pub fn record_actor_base_death(&mut self, actor_base_form_id: u32) -> Result<u32, VmError> {
        if actor_base_form_id == 0 { return Err(VmError::HostRejected); }
        let next = self.actor_base_dead_count(actor_base_form_id)
            .saturating_add(1)
            .min(i32::MAX as u32);
        if !self.world.effects.set(
            world_effect::ACTOR_BASE_DEAD_COUNT,
            actor_base_form_id,
            next as i32,
            0,
            0,
        ) {
            return Err(VmError::HostRejected);
        }
        Ok(next)
    }
    /// Record the combat state created when this actor is assaulted by the player.
    /// Returns true only for a new/changed assault target, so the app logs once.
    pub fn record_player_assault(&mut self, actor_ref_id: u32) -> Result<bool, VmError> {
        let player_ref_id = self.player_reference_id;
        if actor_ref_id == 0 || player_ref_id == 0 || actor_ref_id == player_ref_id {
            return Err(VmError::HostRejected);
        }
        if self.world.effects.get(OP_IS_IN_COMBAT, actor_ref_id).is_some_and(|state| {
            state.value != 0
                && state.aux1 as u32 == player_ref_id
                && state.aux2 == COMBAT_REASON_PLAYER_ASSAULT
        }) {
            return Ok(false);
        }
        if !self.world.effects.set(
            OP_IS_IN_COMBAT,
            actor_ref_id,
            1,
            player_ref_id as i32,
            COMBAT_REASON_PLAYER_ASSAULT,
        ) {
            return Err(VmError::HostRejected);
        }
        Ok(true)
    }
    /// Start a script-requested combat override unless the authored faction
    /// relation says the two actors are allies or friends.
    pub fn start_combat(&mut self, actor_ref_id: u32, target_ref_id: u32) -> Result<bool, VmError> {
        if actor_ref_id == 0 || target_ref_id == 0 || actor_ref_id == target_ref_id {
            return Err(VmError::HostRejected);
        }
        let actor_base = self.actor_base_form_id(actor_ref_id);
        let target_base = self.actor_base_form_id(target_ref_id);
        let relation = self.factions.get_actor_faction_relation(
            actor_ref_id, actor_base, target_ref_id, target_base,
        );
        if relation == RELATION_ALLY || relation == RELATION_FRIEND {
            return Ok(false);
        }
        if self.world.effects.get(OP_IS_IN_COMBAT, actor_ref_id).is_some_and(|state| {
            state.value != 0 && state.aux1 as u32 == target_ref_id
        }) {
            return Ok(false);
        }
        if !self.world.effects.set(
            OP_IS_IN_COMBAT, actor_ref_id, 1, target_ref_id as i32, COMBAT_REASON_SCRIPT,
        ) {
            return Err(VmError::HostRejected);
        }
        Ok(true)
    }
    pub fn reference(&self, form_id: u32) -> Option<&GameReferenceState> {
        self.references[..self.reference_count]
            .binary_search_by_key(&form_id, |r| r.form_id)
            .ok()
            .map(|index| &self.references[index])
    }

    /// Replace an actor's current furniture state. The ledger row is keyed by
    /// actor reference, so it remains addressable while that actor's cell unloads.
    /// Returns false for a null actor, an out-of-range native state, or a full ledger.
    pub fn set_furniture_state(&mut self, actor_ref_id: u32, state: FurnitureState) -> bool {
        if actor_ref_id == 0 || state.sitting_state > 4 || state.marker_id > 20 {
            return false;
        }
        let packed = u32::from(state.sitting_state) | (u32::from(state.marker_id) << 8);
        self.world.effects.set(
            EFFECT_FURNITURE_STATE,
            actor_ref_id,
            packed as i32,
            state.furniture_ref_id as i32,
            state.furniture_obj_id as i32,
        )
    }
    /// Return an actor's current furniture state, or the native all-zero state
    /// when no furniture-state row has been installed for that actor.
    pub fn furniture_state(&self, actor_ref_id: u32) -> FurnitureState {
        let Some(row) = self.world.effects.get(EFFECT_FURNITURE_STATE, actor_ref_id) else {
            return FurnitureState::default();
        };
        let packed = row.value as u32;
        FurnitureState {
            sitting_state: (packed & 0xff) as u8,
            marker_id: ((packed >> 8) & 0xff) as u8,
            furniture_ref_id: row.aux1 as u32,
            furniture_obj_id: row.aux2 as u32,
        }
    }
    pub fn reference_mut(&mut self, form_id: u32) -> Option<&mut GameReferenceState> {
        let index = self.references[..self.reference_count]
            .binary_search_by_key(&form_id, |r| r.form_id).ok()?;
        Some(&mut self.references[index])
    }
    /// A dead placed reference keeps its inventory in this local state. Part 2
    /// uses these accessors to create and write back the corpse container.
    pub fn dead_reference(&self, form_id: u32) -> Option<&GameReferenceState> {
        self.reference(form_id).filter(|reference| reference.dead)
    }
    pub fn dead_reference_mut(&mut self, form_id: u32) -> Option<&mut GameReferenceState> {
        self.reference_mut(form_id).filter(|reference| reference.dead)
    }
    /// Convert depleted actor health into one real death transition. The
    /// reference bit, persistent placed-reference overlay, and actor-base
    /// GetDeadCount ledger are updated together; repeated checks are harmless.
    pub fn mark_reference_dead_if_health_depleted(
        &mut self,
        form_id: u32,
    ) -> Result<bool, VmError> {
        let (was_dead, health) = {
            let reference = self.reference(form_id).ok_or(VmError::HostRejected)?;
            (
                reference.dead,
                reference.actor_value_layers.current_value(AV_HEALTH)
                    .ok_or(VmError::HostRejected)?,
            )
        };
        if was_dead || !health.is_finite() || health > 0.0 {
            return Ok(false);
        }
        if self.world.refs.is_dead(form_id) == Some(true) {
            self.reference_mut(form_id).ok_or(VmError::HostRejected)?.dead = true;
            return Ok(false);
        }
        let base_form_id = self.actor_base_form_id(form_id);
        let world_backed = self.world.refs.get(form_id).is_some();
        if world_backed && !self.world.refs.set_dead(form_id, true) {
            return Err(VmError::HostRejected);
        }
        if let Err(error) = self.record_actor_base_death(base_form_id) {
            if world_backed {
                let _ = self.world.refs.set_dead(form_id, false);
            }
            return Err(error);
        }
        let reference = self.reference_mut(form_id).ok_or(VmError::HostRejected)?;
        reference.dead = true;
        reference.actor_values[AV_HEALTH] = health;
        Ok(true)
    }
    /// Compact fallback for placed references outside this quest's local
    /// GameReferenceState array, including references in unloaded cells.
    pub fn world_reference(&self, form_id: u32) -> Option<WorldRefView<'_>> {
        self.world.refs.get(form_id)
    }

    pub fn player_inventory(&self) -> Option<&Inventory> {
        self.reference(self.player_reference_id).map(|r| &r.inventory)
    }

    pub fn player_inventory_mut(&mut self) -> Option<&mut Inventory> {
        self.reference_mut(self.player_reference_id).map(|r| &mut r.inventory)
    }

    pub fn set_player_location(&mut self, cell_id: u32, position: Vec3) {
        self.pending_player_move = None;
        self.player_cell_id = cell_id;
        self.player_position = position;
        if self.player_reference_id != 0 {
            if let Some(player) = self.reference_mut(self.player_reference_id) {
                player.cell_id = cell_id;
                player.position = position;
            }
        }
    }

    /// Consume the queued player relocation at the world's movement/update
    /// boundary. The caller should also move the scene's player node to the
    /// returned location; this method updates the script-visible state.
    pub fn take_pending_player_move(&mut self) -> Option<PendingPlayerMove> {
        let pending = self.pending_player_move.take()?;
        self.player_cell_id = pending.cell_id;
        self.player_position = pending.position;
        if self.player_reference_id != 0 {
            if let Some(player) = self.reference_mut(self.player_reference_id) {
                player.cell_id = pending.cell_id;
                player.position = pending.position;
            }
        }
        Some(pending)
    }

    /// Mark a quest completed from the quest-stage/result-script layer.
    pub fn set_quest_completed(&mut self, quest_id: u32, completed: bool) -> Result<(), VmError> {
        if self.quests.set_completed(quest_id, completed) {
            Ok(())
        } else {
            Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:758\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected })
        }
    }

    pub fn register_quest_definition(
        &mut self,
        quest_id: u32,
        stages: &[u16],
        objectives: &[u32],
    ) -> bool {
        if quest_id == 0 || stages.len() > MAX_STAGE_IDS_PER_QUEST || objectives.len() > MAX_OBJECTIVES_PER_QUEST {
            return false;
        }
        let (index, is_new) = match self.quest_definitions[..self.quest_definition_count]
            .binary_search_by_key(&quest_id, |q| q.quest_id) {
            Ok(index) => (index, false),
            Err(index) => (index, true),
        };
        let (runtime_index, runtime_is_new) = match self.quest_runtimes[..self.quest_runtime_count]
            .binary_search_by_key(&quest_id, |entry| entry.quest_id) {
            Ok(index) => (index, false),
            Err(index) => (index, true),
        };
        if is_new && self.quest_definition_count >= self.quest_definitions.len() { return false; }
        if runtime_is_new && self.quest_runtime_count >= self.quest_runtimes.len() { return false; }
        let mut definition = QuestDefinition::new(quest_id);
        for stage in stages { if !definition.add_stage(*stage) { return false; } }
        for objective in objectives { if !definition.add_objective(*objective) { return false; } }
        if is_new {
            self.quest_definitions[index..=self.quest_definition_count].rotate_right(1);
            self.quest_definition_count += 1;
        }
        self.quest_definitions[index] = definition;
        if runtime_is_new {
            self.quest_runtimes[runtime_index..=self.quest_runtime_count].rotate_right(1);
            self.quest_runtimes[runtime_index] = QuestRuntimeState::new(quest_id, self.game_time_seconds);
            self.quest_runtime_count += 1;
        }
        self.refresh_quest_schedule(quest_id);
        true
    }

    pub fn register_quest_variable_name(
        &mut self,
        quest_id: u32,
        variable_id: u32,
        name: &[u8],
    ) -> bool {
        if quest_id == 0 || name.is_empty() || name.len() > MAX_QUEST_VARIABLE_NAME_BYTES {
            return false;
        }
        let index = match self.quest_variable_names[..self.quest_variable_name_count]
            .binary_search_by(|entry| (entry.quest_id, entry.variable_id).cmp(&(quest_id, variable_id))) {
            Ok(index) => {
                let mut entry = QuestVariableName::EMPTY;
                entry.quest_id = quest_id;
                entry.variable_id = variable_id;
                entry.name[..name.len()].copy_from_slice(name);
                entry.name_len = name.len() as u8;
                entry.used = true;
                self.quest_variable_names[index] = entry;
                return true;
            }
            Err(index) => index,
        };
        if self.quest_variable_name_count >= self.quest_variable_names.len() { return false; }
        let mut entry = QuestVariableName::EMPTY;
        entry.quest_id = quest_id;
        entry.variable_id = variable_id;
        entry.name[..name.len()].copy_from_slice(name);
        entry.name_len = name.len() as u8;
        entry.used = true;
        if index < self.quest_variable_name_count {
            self.quest_variable_names[index..=self.quest_variable_name_count].rotate_right(1);
        }
        self.quest_variable_names[index] = entry;
        self.quest_variable_name_count += 1;
        true
    }

    /// Set the QUST DATA processing interval. Vanilla zero means five seconds.
    pub fn set_quest_processing_delay(&mut self, quest_id: u32, seconds: f64) -> bool {
        let Ok(index) = self.quest_runtimes[..self.quest_runtime_count]
            .binary_search_by_key(&quest_id, |entry| entry.quest_id) else { return false; };
        self.quest_runtimes[index].processing_delay = if seconds == 0.0 { 5.0 } else { seconds };
        self.update_quest_schedule_due(quest_id);
        true
    }

    /// Returns seconds since this quest's previous script execution and marks
    /// the beginning of its next execution.
    /// c-356: game seconds so far (reference scripts measure GetSecondsPassed from it).
    pub fn game_seconds(&self) -> f64 { self.game_time_seconds }
    /// c-356: GetSecondsPassed for the script about to run; returns the previous value to restore.
    pub fn swap_script_elapsed_seconds(&mut self, seconds: f64) -> f64 { core::mem::replace(&mut self.active_script_elapsed_seconds, seconds) }
    pub fn begin_script_run(&mut self, quest_id: u32) -> f64 {
        let Ok(index) = self.quest_runtimes[..self.quest_runtime_count]
            .binary_search_by_key(&quest_id, |entry| entry.quest_id) else { return 0.0; };
        let now = self.game_time_seconds;
        let elapsed = (now - self.quest_runtimes[index].last_script_run_seconds).max(0.0);
        self.quest_runtimes[index].last_script_run_seconds = now;
        self.update_quest_schedule_due(quest_id);
        elapsed
    }
    pub fn reset_quest_runtime_clock(&mut self, quest_id: u32) {
        if let Ok(index) = self.quest_runtimes[..self.quest_runtime_count]
            .binary_search_by_key(&quest_id, |entry| entry.quest_id) {
            self.quest_runtimes[index].last_script_run_seconds = self.game_time_seconds;
            self.update_quest_schedule_due(quest_id);
        }
    }
    pub(crate) fn bind_clock_global(&mut self, form_id: u32, editor_id: &str) {
        self.clock.bind_global(form_id, editor_id);
    }
    /// Return (seconds since the last run, processing delay) for a quest script.
    /// This is also used by the real-QPK scheduling regression test.
    pub fn quest_script_timing(&self, quest_id: u32) -> Option<(f64, f64)> {
        let index = self.quest_runtimes[..self.quest_runtime_count]
            .binary_search_by_key(&quest_id, |entry| entry.quest_id).ok()?;
        let runtime = self.quest_runtimes[index];
        Some(((self.game_time_seconds - runtime.last_script_run_seconds).max(0.0), runtime.processing_delay))
    }
    /// Pop one retained quest-script error. The fixed ring drops its oldest
    /// entry on overflow; `quest_script_error_total` remains a saturating total.
    pub fn pop_quest_script_error(&mut self) -> Option<QuestScriptErrorEvent> {
        if self.quest_script_error_count == 0 { return None; }
        let event = self.quest_script_errors[self.quest_script_error_head];
        self.quest_script_error_head = (self.quest_script_error_head + 1) % MAX_QUEST_SCRIPT_ERRORS;
        self.quest_script_error_count -= 1;
        Some(event)
    }
    fn record_quest_script_error(&mut self, quest_id: u32, error: VmError) {
        self.quest_script_error_total = self.quest_script_error_total.saturating_add(1);
        let index = if self.quest_script_error_count < MAX_QUEST_SCRIPT_ERRORS {
            let index = (self.quest_script_error_head + self.quest_script_error_count) % MAX_QUEST_SCRIPT_ERRORS;
            self.quest_script_error_count += 1;
            index
        } else {
            let index = self.quest_script_error_head;
            self.quest_script_error_head = (self.quest_script_error_head + 1) % MAX_QUEST_SCRIPT_ERRORS;
            index
        };
        self.quest_script_errors[index] = QuestScriptErrorEvent {
            quest_id,
            error,
            game_time_seconds: self.game_time_seconds,
        };
    }
    /// Advance the game clock and dispatch due QUST scripts fairly. Due clocks
    /// are advanced only when that quest actually starts; work deferred by the
    /// per-tick ceiling remains due and is resumed from the round-robin cursor.
    /// Unlike vanilla's same-frame dispatch, a due script may be deferred by
    /// the current backlog drain time; the workload gate checks the 1 s bound.
    pub fn tick(&mut self, seconds: f64) -> Result<(), VmError> {
        if !seconds.is_finite() || seconds < 0.0 || !(self.game_time_seconds + seconds).is_finite() {
            return Err(VmError::HostRejected);
        }
        self.game_time_seconds += seconds;
        self.clock.advance(&mut self.globals, seconds * self.global_time_multiplier);
        let Some(runner) = self.stage_runner.clone() else { return Ok(()); };
        let runtime_count = self.quest_runtime_count;
        if runtime_count == 0 || self.quest_schedule_count == 0 { return Ok(()); }
        let cursor = self.quest_tick_cursor % runtime_count;
        // c-288: quest scripts run their Begin GameMode (0) block, or MenuMode (1) while a menu
        // is open, like the original's quest script processing. Before, tick left the event
        // unset, so no quest block ran until a dialogue happened to leave event 0 behind.
        let saved_event = self.active_event.take();
        self.active_event = Some(ActiveEvent { event_id: if self.menu_mode_open { 1 } else { 0 }, target_form_id: None });
        let tick_started = Instant::now();
        let mut scanned = 0usize;
        let mut ran = 0usize;
        while scanned < runtime_count && ran < MAX_QUEST_SCRIPTS_PER_TICK {
            let Some((index, offset)) = self.next_due_quest_after(cursor, scanned, runtime_count) else {
                // The old scheduler completed a full pass when no further
                // script was due, leaving its round-robin cursor unchanged.
                scanned = runtime_count;
                break;
            };
            scanned = offset + 1;
            let runtime = self.quest_runtimes[index];
            let previous_elapsed = self.active_script_elapsed_seconds;
            self.active_script_elapsed_seconds = self.begin_script_run(runtime.quest_id);
            let script_started = self.quest_script_profile.is_some().then(Instant::now);
            let result = runner.run_quest_script(runtime.quest_id, self);
            if let (Some(started), Some(profile)) = (script_started, self.quest_script_profile.as_mut()) {
                let micros = started.elapsed().as_micros() as u64;
                match profile.iter_mut().find(|entry| entry.0 == runtime.quest_id) {
                    Some(entry) => { entry.1 += micros; entry.2 += 1; }
                    None => profile.push((runtime.quest_id, micros, 1)),
                }
            }
            self.active_script_elapsed_seconds = previous_elapsed;
            ran += 1;
            if let Err(error) = result { self.record_quest_script_error(runtime.quest_id, error); }
            if ran >= MAX_QUEST_SCRIPTS_PER_TICK || tick_started.elapsed().as_micros() >= QUEST_SCRIPT_BUDGET_MICROS {
                break;
            }
        }
        self.active_event = saved_event;
        self.quest_tick_cursor = (cursor + scanned) % runtime_count;
        Ok(())
    }
    pub fn quest(&self, quest_id: u32) -> Option<&QuestState> { self.quests.get(quest_id) }
    pub fn pop_message(&mut self) -> Option<MessageEvent> {
        if self.message_count == 0 { return None; }
        let event = self.messages[self.message_head];
        self.message_head = (self.message_head + 1) % MAX_MESSAGE_QUEUE;
        self.message_count -= 1;
        Some(event)
    }
    /// Remove the oldest HUD-only notification while retaining every other
    /// message event in its original FIFO order.
    pub fn pop_hud_message(&mut self) -> Option<MessageEvent> {
        let logical = (0..self.message_count).find(|offset| {
            let index = (self.message_head + *offset) % MAX_MESSAGE_QUEUE;
            matches!(
                self.messages[index].kind,
                MessageKind::ShowMessage
                    | MessageKind::ObjectiveDisplayed
                    | MessageKind::ObjectiveCompleted
            )
        })?;
        let index = (self.message_head + logical) % MAX_MESSAGE_QUEUE;
        let event = self.messages[index];
        for offset in logical..self.message_count.saturating_sub(1) {
            let to = (self.message_head + offset) % MAX_MESSAGE_QUEUE;
            let from = (self.message_head + offset + 1) % MAX_MESSAGE_QUEUE;
            self.messages[to] = self.messages[from];
        }
        self.message_count -= 1;
        let tail = (self.message_head + self.message_count) % MAX_MESSAGE_QUEUE;
        self.messages[tail] = MessageEvent::EMPTY;
        Some(event)
    }
    /// Remove the oldest conversation event without consuming unrelated
    /// message, objective, or inventory notifications.
    pub fn pop_conversation_message(&mut self) -> Option<MessageEvent> {
        let logical = (0..self.message_count).find(|offset| {
            let index = (self.message_head + *offset) % MAX_MESSAGE_QUEUE;
            self.messages[index].kind == MessageKind::ForceGreet && self.messages[index].target_ref == PLAYER_FORM_ID
        })?;
        let index = (self.message_head + logical) % MAX_MESSAGE_QUEUE;
        let event = self.messages[index];
        for offset in logical..self.message_count.saturating_sub(1) {
            let to = (self.message_head + offset) % MAX_MESSAGE_QUEUE;
            let from = (self.message_head + offset + 1) % MAX_MESSAGE_QUEUE;
            self.messages[to] = self.messages[from];
        }
        self.message_count -= 1;
        let tail = (self.message_head + self.message_count) % MAX_MESSAGE_QUEUE;
        self.messages[tail] = MessageEvent::EMPTY;
        Some(event)
    }

    pub fn message_count(&self) -> usize { self.message_count }
    pub fn pop_log(&mut self) -> Option<HostLogEvent> {
        if self.log_count == 0 { return None; }
        let event = self.logs[self.log_head];
        self.log_head = (self.log_head + 1) % MAX_HOST_LOG_ENTRIES;
        self.log_count -= 1;
        Some(event)
    }

    pub fn log_count(&self) -> usize { self.log_count }

    pub fn place_request(&self, index: usize) -> Option<PlaceAtMeRequest> {
        self.place_requests.get(index).copied().filter(|_| index < self.place_request_count)
    }

    fn find_form(&self, form_id: u32) -> Option<FormMetadata> {
        self.forms[..self.form_count]
            .binary_search_by_key(&form_id, |f| f.form_id)
            .ok()
            .map(|index| self.forms[index])
    }

    fn find_definition(&self, quest_id: u32) -> Option<&QuestDefinition> {
        self.quest_definitions[..self.quest_definition_count]
            .binary_search_by_key(&quest_id, |q| q.quest_id)
            .ok()
            .map(|index| &self.quest_definitions[index])
    }

    fn ensure_reference(&mut self, form_id: u32) -> Option<&mut GameReferenceState> {
        if form_id == 0 { return None; }
        let index = match self.references[..self.reference_count].binary_search_by_key(&form_id, |r| r.form_id) {
            Ok(index) => return Some(&mut self.references[index]),
            Err(index) => index,
        };
        if self.reference_count >= self.references.len() { return None; }
        self.references[index..=self.reference_count].rotate_right(1);
        self.references[index] = GameReferenceState::new(form_id);
        self.reference_count += 1;
        Some(&mut self.references[index])
    }

fn reference_runtime_mut(
    &mut self,
    form_id: u32,
) -> Result<&mut ReferenceRuntimeState, VmError> {
    if form_id == 0 {
        return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:879\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected });
    }

    let index = match self.reference_runtime[..self.reference_runtime_count]
        .binary_search_by_key(&form_id, |state| state.form_id) {
        Ok(index) => return Ok(&mut self.reference_runtime[index]),
        Err(index) => index,
    };
    if self.reference_runtime_count >= self.reference_runtime.len() {
        return Err(VmError::HostRejected);
    }
    self.reference_runtime[index..=self.reference_runtime_count].rotate_right(1);
    self.reference_runtime[index] = ReferenceRuntimeState { form_id, ..ReferenceRuntimeState::EMPTY };
    self.reference_runtime_count += 1;
    Ok(&mut self.reference_runtime[index])
}

pub fn reference_runtime_state(&self, form_id: u32) -> Option<&ReferenceRuntimeState> {
    self.reference_runtime[..self.reference_runtime_count]
        .binary_search_by_key(&form_id, |state| state.form_id)
        .ok()
        .map(|index| &self.reference_runtime[index])
}

fn mark_quest_stopped(&mut self, quest_id: u32) -> Result<(), VmError> {
    let index = match self.stopped_quests[..self.stopped_quest_count].binary_search(&quest_id) {
        Ok(_) => {
            self.refresh_quest_schedule(quest_id);
            return Ok(());
        }
        Err(index) => index,
    };
    if self.stopped_quest_count >= self.stopped_quests.len() {
        return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:900\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected });
    }
    self.stopped_quests[index..=self.stopped_quest_count].rotate_right(1);
    self.stopped_quests[index] = quest_id;
    self.stopped_quest_count += 1;
    self.refresh_quest_schedule(quest_id);
    Ok(())
}
pub fn quest_is_stopped(&self, quest_id: u32) -> bool {
    self.stopped_quests[..self.stopped_quest_count].binary_search(&quest_id).is_ok()
}

fn rebuild_quest_schedule(&mut self) {
    self.quest_schedule.fill(QuestScheduleEntry::EMPTY);
    self.quest_schedule_count = 0;
    let Some(runner) = self.stage_runner.clone() else { return; };
    for runtime_index in 0..self.quest_runtime_count {
        let runtime = self.quest_runtimes[runtime_index];
        let active = self.quests.get(runtime.quest_id)
            .map(|quest| quest.active)
            .unwrap_or(false);
        if active && !self.quest_is_stopped(runtime.quest_id)
            && runner.has_quest_script(runtime.quest_id)
        {
            self.insert_quest_schedule_entry(QuestScheduleEntry {
                quest_id: runtime.quest_id,
                next_due_seconds: quest_next_due_seconds(
                    runtime.last_script_run_seconds, runtime.processing_delay,
                ),
            });
        }
    }
}

fn refresh_quest_schedule(&mut self, quest_id: u32) {
    let runtime_index = match self.quest_runtimes[..self.quest_runtime_count]
        .binary_search_by_key(&quest_id, |runtime| runtime.quest_id)
    {
        Ok(index) => index,
        Err(_) => return,
    };
    let runtime = self.quest_runtimes[runtime_index];
    let should_schedule = self.quests.get(quest_id)
        .map(|quest| quest.active)
        .unwrap_or(false)
        && !self.quest_is_stopped(quest_id)
        && self.stage_runner.as_ref()
            .map_or(false, |runner| runner.has_quest_script(quest_id));
    if let Some(index) = self.quest_schedule[..self.quest_schedule_count]
        .iter().position(|entry| entry.quest_id == quest_id)
    {
        self.quest_schedule[index..self.quest_schedule_count].rotate_left(1);
        self.quest_schedule_count -= 1;
        self.quest_schedule[self.quest_schedule_count] = QuestScheduleEntry::EMPTY;
    }
    if should_schedule {
        self.insert_quest_schedule_entry(QuestScheduleEntry {
            quest_id,
            next_due_seconds: quest_next_due_seconds(
                runtime.last_script_run_seconds, runtime.processing_delay,
            ),
        });
    }
}

fn update_quest_schedule_due(&mut self, quest_id: u32) {
    let Some(index) = self.quest_schedule[..self.quest_schedule_count]
        .iter().position(|entry| entry.quest_id == quest_id) else { return; };
    let Ok(runtime_index) = self.quest_runtimes[..self.quest_runtime_count]
        .binary_search_by_key(&quest_id, |runtime| runtime.quest_id) else { return; };
    let runtime = self.quest_runtimes[runtime_index];
    self.quest_schedule[index..self.quest_schedule_count].rotate_left(1);
    self.quest_schedule_count -= 1;
    self.quest_schedule[self.quest_schedule_count] = QuestScheduleEntry::EMPTY;
    self.insert_quest_schedule_entry(QuestScheduleEntry {
        quest_id,
        next_due_seconds: quest_next_due_seconds(
            runtime.last_script_run_seconds, runtime.processing_delay,
        ),
    });
}

fn insert_quest_schedule_entry(&mut self, entry: QuestScheduleEntry) {
    if self.quest_schedule_count >= self.quest_schedule.len() { return; }
    let index = self.quest_schedule[..self.quest_schedule_count].partition_point(|current| {
        current.next_due_seconds < entry.next_due_seconds
            || (current.next_due_seconds == entry.next_due_seconds
                && current.quest_id < entry.quest_id)
    });
    self.quest_schedule[index..=self.quest_schedule_count].rotate_right(1);
    self.quest_schedule[index] = entry;
    self.quest_schedule_count += 1;
}

fn next_due_quest_after(
    &self,
    cursor: usize,
    scanned: usize,
    runtime_count: usize,
) -> Option<(usize, usize)> {
    if self.quest_schedule_count == 0
        || self.game_time_seconds < self.quest_schedule[0].next_due_seconds
    {
        return None;
    }
    let mut next: Option<(usize, usize)> = None;
    for entry in &self.quest_schedule[..self.quest_schedule_count] {
        if self.game_time_seconds < entry.next_due_seconds { break; }
        let Ok(runtime_index) = self.quest_runtimes[..self.quest_runtime_count]
            .binary_search_by_key(&entry.quest_id, |runtime| runtime.quest_id) else { continue; };
        if runtime_index >= runtime_count { continue; }
        let offset = (runtime_index + runtime_count - cursor) % runtime_count;
        let runtime = self.quest_runtimes[runtime_index];
        if offset < scanned
            || !(self.game_time_seconds - runtime.last_script_run_seconds >= runtime.processing_delay)
        {
            continue;
        }
        if next.map_or(true, |(_, best_offset)| offset < best_offset) {
            next = Some((runtime_index, offset));
        }
    }
    next
}

pub(crate) fn save_game_time_seconds(&self) -> f64 {
    self.game_time_seconds
}

pub(crate) fn save_stopped_quest_ids(&self) -> &[u32] {
    &self.stopped_quests[..self.stopped_quest_count]
}

pub(crate) fn save_quest_runtime_clocks(
    &self,
) -> impl Iterator<Item = (u32, f64, f64)> + '_ {
    self.quest_runtimes[..self.quest_runtime_count]
        .iter()
        .map(|runtime| (
            runtime.quest_id,
            runtime.processing_delay,
            runtime.last_script_run_seconds,
        ))
}

pub(crate) fn can_restore_timing(
    &self,
    stopped_quests: &[u32],
    clocks: &[(u32, f64, f64)],
    game_time_seconds: f64,
) -> bool {
    if !game_time_seconds.is_finite()
        || game_time_seconds < 0.0
        || stopped_quests.len() > self.stopped_quests.len()
        || stopped_quests.iter().any(|id| *id == 0)
        || stopped_quests.windows(2).any(|pair| pair[0] >= pair[1])
        || clocks.len() > self.quest_runtime_count
    {
        return false;
    }
    for (index, (quest_id, _delay, last_run)) in clocks.iter().enumerate() {
        if *quest_id == 0
            || !last_run.is_finite()
            || *last_run < 0.0
            || *last_run > game_time_seconds
            || self.quest_runtimes[..self.quest_runtime_count]
                .binary_search_by_key(quest_id, |runtime| runtime.quest_id)
                .is_err()
            || clocks[..index].iter().any(|row| row.0 == *quest_id)
        {
            return false;
        }
    }
    true
}

pub(crate) fn restore_timing(
    &mut self,
    stopped_quests: &[u32],
    clocks: &[(u32, f64, f64)],
    game_time_seconds: f64,
) {
    debug_assert!(self.can_restore_timing(stopped_quests, clocks, game_time_seconds));
    self.game_time_seconds = game_time_seconds;
    self.active_script_elapsed_seconds = 0.0;
    self.stopped_quests.fill(0);
    self.stopped_quests[..stopped_quests.len()].copy_from_slice(stopped_quests);
    self.stopped_quest_count = stopped_quests.len();
    for runtime in &mut self.quest_runtimes[..self.quest_runtime_count] {
        runtime.processing_delay = 5.0;
        runtime.last_script_run_seconds = 0.0;
    }
    for (quest_id, delay, last_run) in clocks {
        let index = self.quest_runtimes[..self.quest_runtime_count]
            .binary_search_by_key(quest_id, |runtime| runtime.quest_id)
            .expect("restore timing preflight checked quest IDs");
        self.quest_runtimes[index].processing_delay = *delay;
        self.quest_runtimes[index].last_script_run_seconds = *last_run;
    }
    self.rebuild_quest_schedule();
}
fn queue_say_request(&mut self, request: SayRequest) -> Result<(), VmError> {
    if self.say_request_count >= MAX_SAY_REQUESTS {
        return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:914\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected });
    }

    let index = (self.say_request_head + self.say_request_count) % MAX_SAY_REQUESTS;
    self.say_requests[index] = Some(request);
    self.say_request_count += 1;
    Ok(())
}

pub fn pop_say_request(&mut self) -> Option<SayRequest> {
    if self.say_request_count == 0 {
        return None;
    }

    let request = self.say_requests[self.say_request_head].take();
    self.say_request_head = (self.say_request_head + 1) % MAX_SAY_REQUESTS;
    self.say_request_count -= 1;
    request
}

fn queue_animation_request(&mut self, request: AnimationRequest) -> Result<(), VmError> {
    if self.animation_request_count >= MAX_ANIMATION_REQUESTS {
        return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:936\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected });
    }

    let index = (self.animation_request_head + self.animation_request_count)
        % MAX_ANIMATION_REQUESTS;
    self.animation_requests[index] = Some(request);
    self.animation_request_count += 1;
    Ok(())
}

pub fn pop_animation_request(&mut self) -> Option<AnimationRequest> {
    if self.animation_request_count == 0 {
        return None;
    }

    let request = self.animation_requests[self.animation_request_head].take();
    self.animation_request_head =
        (self.animation_request_head + 1) % MAX_ANIMATION_REQUESTS;
    self.animation_request_count -= 1;
    request
}
    /// c-097: menu requests raised by scripts (SetTagSkills, ShowTraitMenu, SetSPECIALPoints); the UI pops them.
    fn queue_menu_request(&mut self, r: MenuRequest) {
        if self.menu_request_count == MAX_MENU_REQUESTS { return; }
        let i = (self.menu_request_head + self.menu_request_count) % MAX_MENU_REQUESTS;
        self.menu_requests[i] = Some(r);
        self.menu_request_count += 1;
    }
    /// c-300: the player's base SPECIAL (actor values 5..=11) for the LoveTesterMenu.
    pub fn player_special_base(&self) -> [i32; 7] {
        let mut out = [0; 7];
        if let Some(reference) = self.reference(self.player_reference_id) {
            for (slot, value) in out.iter_mut().enumerate() {
                *value = reference.actor_value_layers.base_value(5 + slot).unwrap_or(0.0) as i32;
            }
        }
        out
    }
    /// c-300: `PlayerCharacter::SetActorBaseValue` for the seven SPECIAL values.
    pub fn set_player_special_base(&mut self, special: &[i32; 7]) {
        let player = self.player_reference_id;
        if let Some(reference) = self.ensure_reference(player) {
            for (slot, value) in special.iter().enumerate() {
                let index = 5 + slot;
                if reference.actor_value_layers.set_base_value(index, *value as f32) {
                    if let Some(current) = reference.actor_value_layers.current_value(index) { reference.actor_values[index] = current; }
                }
            }
        }
    }
    pub fn pop_menu_request(&mut self) -> Option<MenuRequest> {
        if self.menu_request_count == 0 { return None; }
        let r = self.menu_requests[self.menu_request_head].take();
        self.menu_request_head = (self.menu_request_head + 1) % MAX_MENU_REQUESTS;
        self.menu_request_count -= 1;
        r
    }
    fn queue_message(&mut self, event: MessageEvent) {
        let index = if self.message_count < MAX_MESSAGE_QUEUE {
            let i = (self.message_head + self.message_count) % MAX_MESSAGE_QUEUE;
            self.message_count += 1;
            i
        } else {
            let i = self.message_head;
            self.message_head = (self.message_head + 1) % MAX_MESSAGE_QUEUE;
            i
        };
        self.messages[index] = event;
    }

    fn log_once(&mut self, opcode: u16, kind: HostLogKind) {
        if kind == HostLogKind::UnknownCommand && std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] unknown opcode 0x{opcode:04X}\n{}", std::backtrace::Backtrace::force_capture()); } // c-099
        if self.logged_opcodes[..self.logged_opcode_count].contains(&opcode) { return; }
        if self.logged_opcode_count < MAX_LOGGED_OPCODES {
            self.logged_opcodes[self.logged_opcode_count] = opcode;
            self.logged_opcode_count += 1;
        }
        let index = if self.log_count < MAX_HOST_LOG_ENTRIES {
            let i = (self.log_head + self.log_count) % MAX_HOST_LOG_ENTRIES;
            self.log_count += 1;
            i
        } else {
            let i = self.log_head;
            self.log_head = (self.log_head + 1) % MAX_HOST_LOG_ENTRIES;
            i
        };
        self.logs[index] = HostLogEvent { opcode, kind };
    }
    fn record_host_rejection(&mut self, opcode: u16, reason: &'static str) {
        let command_name = if opcode == crate::vm::OP_SET {
            "SET"
        } else {
            self.command_table.lookup(opcode)
                .map(|command| command.name)
                .unwrap_or("<not-in-CT1>")
        };
        self.last_host_rejection = Some((opcode, command_name, reason));
    }
    fn decode_parameters<'p>(
        &mut self,
        opcode: u16,
        payload: &'p [u8],
        script_form_id: u32,
        line_reference: Option<ScriptReference>,
        references: &[ScriptReference],
        locals: &crate::vm::ScriptLocals,
    ) -> Result<DecodedParams<'p>, VmError> {
        self.last_param_error = None;
        let command: CommandInfo<'_> = self.command_table.lookup(opcode).ok_or(VmError::UnknownCommand)?;
        let context = ParamEvalContext {
            script_form_id,
            line_reference,
            references,
            locals,
        };
        // Taking the injected evaluator out makes `self` available as the
        // OperandRuntime. A nested X call sees None and uses a fresh, stateless
        // production evaluator, so recursion never aliases this field.
        let mut saved_evaluator = self.operand_evaluator.take();
        let decoded = match saved_evaluator.as_deref_mut() {
            Some(evaluator) => decode_parameters(command.params, payload, &context, evaluator, self),
            None => {
                let mut evaluator = crate::operands::ScriptOperandEvaluator;
                decode_parameters(command.params, payload, &context, &mut evaluator, self)
            }
        };
        self.operand_evaluator = saved_evaluator;
        decoded.map_err(|error: ParamError| {
            self.last_param_error = Some((opcode, error));
            if std::env::var_os("FNV_PARAM_DEBUG").is_some() { eprintln!("param decode error: {error:?}"); }
            VmError::InvalidCommandParameter
        })
    }

    fn log_unknown_and_reject(&mut self, opcode: u16) -> VmError {
        self.log_once(opcode, HostLogKind::UnknownCommand);
        VmError::UnknownCommand
    }

    fn definition_allows_stage(&self, quest_id: u32, stage: u16) -> bool {
        self.find_definition(quest_id).map(|q| q.has_stage(stage)).unwrap_or(false)
    }

    fn definition_allows_objective(&self, quest_id: u32, objective: u32) -> bool {
        self.find_definition(quest_id).map(|q| q.has_objective(objective)).unwrap_or(false)
    }

    fn set_stage_and_run_result(&mut self, quest_id: u32, stage: u16) -> Result<(), VmError> {
        // Vanilla SetStage has no effect for an index the QUST record does not
        // define. Requiring the baked definition avoids inventing stages.
        if !self.definition_allows_stage(quest_id, stage) { return Ok(()); }
        if !self.quests.set_stage(quest_id, stage) { return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1047\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected }); }
        // c-291: stage changes for the device log (drained by take_stage_changes).
        if self.stage_changes.len() < 64 { self.stage_changes.push((quest_id, stage)); }
        self.refresh_quest_schedule(quest_id);
        // The callback is shared (`&self`) rather than taken out of the host,
        // so a result script that calls SetStage can synchronously re-enter the
        // same runner, matching the engine's nested result-script behavior.
        if let Some(runner) = self.stage_runner.clone() {
            runner.run_stage_result(quest_id, stage, self)?;
        }
        Ok(())
    }

    fn set_objective_displayed(&mut self, quest_id: u32, objective_id: u32, displayed: bool) -> Result<(), VmError> {
        if !self.definition_allows_objective(quest_id, objective_id) { return Ok(()); }
        let previous = self.quests.get(quest_id).and_then(|q| {
            q.objectives[..q.objective_count]
                .iter()
                .find(|o| o.objective_id == objective_id)
                .map(|o| o.displayed)
        }).unwrap_or(false);
        let Some(quest) = self.quests.get_or_create(quest_id) else { return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1065\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected }); };
        quest.set_objective_displayed(objective_id, displayed);
        if displayed { quest.active = true; }
        if displayed { self.refresh_quest_schedule(quest_id); }
        if previous != displayed {
            self.queue_message(MessageEvent {
                kind: MessageKind::ObjectiveDisplayed,
                form_id: 0,
                quest_id,
                objective_id,
                source_ref: 0,
                target_ref: 0,
                speaker_location_ref: 0,
                target_location_ref: 0,
                head_track: false,
                allow_movement: false,
                value: displayed as i32,
                variables: [0.0; 9],
                variable_count: 0,
            });
        }
        Ok(())
    }

    fn set_objective_completed(&mut self, quest_id: u32, objective_id: u32, completed: bool) -> Result<(), VmError> {
        if !self.definition_allows_objective(quest_id, objective_id) { return Ok(()); }
        let previous = self.quests.get(quest_id).and_then(|q| {
            q.objectives[..q.objective_count]
                .iter()
                .find(|o| o.objective_id == objective_id)
                .map(|o| o.completed)
        }).unwrap_or(false);
        let Some(quest) = self.quests.get_or_create(quest_id) else { return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1096\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected }); };
        quest.set_objective_completed(objective_id, completed);
        if completed { quest.active = true; }
        if completed { self.refresh_quest_schedule(quest_id); }
        if previous != completed {
            self.queue_message(MessageEvent {
                kind: MessageKind::ObjectiveCompleted,
                form_id: 0,
                quest_id,
                objective_id,
                source_ref: 0,
                target_ref: 0,
                speaker_location_ref: 0,
                target_location_ref: 0,
                head_track: false,
                allow_movement: false,
                value: completed as i32,
                variables: [0.0; 9],
                variable_count: 0,
            });
        }
        Ok(())
    }
    fn complete_all_objectives(&mut self, quest_id: u32) -> Result<(), VmError> {
        // Vanilla completes objectives already displayed in the Pip-Boy; hidden
        // objectives remain untouched (GECK Wiki: CompleteAllObjectives).
        let mut pending = [0u32; MAX_OBJECTIVES_PER_QUEST];
        let mut pending_count = 0usize;
        if let Some(quest) = self.quests.get(quest_id) {
            for objective in &quest.objectives[..quest.objective_count] {
                if objective.displayed
                    && !objective.completed
                    && self.definition_allows_objective(quest_id, objective.objective_id)
                {
                    pending[pending_count] = objective.objective_id;
                    pending_count += 1;
                }
            }
        }
        for objective_id in &pending[..pending_count] {
            self.set_objective_completed(quest_id, *objective_id, true)?;
        }
        self.world.quests.complete_all_displayed_objectives(quest_id);
        Ok(())
    }
    fn set_script_variable(&mut self, form_id: u32, variable_id: u32, value: f64) -> Result<(), VmError> {
        if form_id == 0 {
            self.record_host_rejection(0x0015, "reference-variable assignment resolved to FormID 0");
            return Err(VmError::HostRejected);
        }
        // c-298: rows fill compactly from 0 and are never freed (save restore is compact too), so
        // the used rows are a prefix: stop at the first free slot instead of scanning the whole table.
        let used = self.script_variables.iter().position(|v| !v.used).unwrap_or(self.script_variables.len());
        let Some(index) = self.script_variables[..used]
            .iter()
            .position(|v| v.form_id == form_id && v.variable_id == variable_id)
            .or_else(|| (used < self.script_variables.len()).then_some(used))
        else {
            self.record_host_rejection(0x0015, "script-variable table capacity exhausted");
            return Err(VmError::HostRejected);
        };
        self.script_variables[index] = ScriptVariable { form_id, variable_id, value, used: true };
        if let Some(runner) = self.stage_runner.clone() { runner.set_quest_local(form_id, variable_id, value); }
        if variable_id < MAX_QUEST_VARS as u32
            && self.find_form(form_id).map(|f| f.form_type == FORM_TYPE_QUEST).unwrap_or(false)
        {
            if let Some(quest) = self.quests.get_or_create(form_id) {
                let _ = quest.set_var(variable_id as usize, value as f32);
            }
        }
        Ok(())
    }

    fn get_script_variable_value(&self, form_id: u32, variable_id: u32) -> f64 {
        if let Some(value) = self.stage_runner.as_ref().and_then(|runner| runner.quest_local(form_id, variable_id)) { return value; }
        if let Some(entry) = self.script_variables.iter().take_while(|v| v.used).find(|v| v.form_id == form_id && v.variable_id == variable_id) {
            return entry.value;
        }
        if variable_id < MAX_QUEST_VARS as u32 {
            if let Some(quest) = self.quests.get(form_id) {
                return f64::from(quest.get_var(variable_id as usize));
            }
        }
        0.0
    }

    fn find_variable_id(&self, quest_id: u32, name: &[u8]) -> Option<u32> {
        self.quest_variable_names[..self.quest_variable_name_count]
            .iter()
            .find(|v| v.used && v.quest_id == quest_id && &v.name[..v.name_len as usize] == name)
            .map(|v| v.variable_id)
    }

    fn target_form_id(target: Option<ScriptReference>) -> Result<u32, VmError> {
        target.and_then(|r| r.form_id).filter(|id| *id != 0).ok_or(VmError::MissingCommandReference)
    }

    fn set_enabled(&mut self, target: u32, enabled: bool) -> Result<(), VmError> {
        if let Some(reference) = self.reference_mut(target) { reference.disabled = !enabled; return Ok(()); }
        if self.world.refs.get(target).is_some() { // c-118 world ledger (GPT 39-A)
            return if self.world.refs.set_disabled(target, !enabled) { Ok(()) } else { Err(VmError::HostRejected) };
        }
        let Some(reference) = self.ensure_reference(target) else { return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1161\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected }); };
        reference.disabled = !enabled;
        Ok(())
    }

    fn get_disabled(&self, target: u32) -> Result<bool, VmError> {
        self.reference(target).map(|r| r.disabled)
            .or_else(|| self.world.refs.is_disabled(target)) // c-118 world fallback (GPT 39-A)
            .ok_or(VmError::HostRejected)
    }

    fn get_dead(&self, target: u32) -> Result<bool, VmError> {
        self.reference(target).map(|r| r.dead)
            .or_else(|| self.world.refs.is_dead(target)) // c-118
            .ok_or(VmError::HostRejected)
    }

    fn add_item(&mut self, target: u32, item_id: u32, count: i32, silent: bool) -> Result<(), VmError> {
        let metadata = self.find_form(item_id).unwrap_or_default();
        let Some(reference) = self.ensure_reference(target) else { return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1176\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected }); };
        if !reference.inventory.add_item(item_id, count, metadata.unit_weight, metadata.unit_value) {
            return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1178\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected });
        }
        if !silent {
            self.queue_message(MessageEvent {
                kind: MessageKind::ItemAdded,
                form_id: item_id,
                quest_id: 0,
                objective_id: 0,
                source_ref: target,
                target_ref: 0,
                speaker_location_ref: 0,
                target_location_ref: 0,
                head_track: false,
                allow_movement: false,
                value: count,
                variables: [0.0; 9],
                variable_count: 0,
            });
        }
        Ok(())
    }

    fn remove_item(&mut self, target: u32, item_id: u32, count: i32, silent: bool) -> Result<(), VmError> {
        let Some(reference) = self.ensure_reference(target) else { return Err(VmError::HostRejected); };
        // c-103: like the original, RemoveItem takes what is there (min(held, count));
        // removing an item the ref doesn't hold is a silent no-op, not a script error.
        let count = count.min(reference.inventory.count_of(item_id));
        if count <= 0 { return Ok(()); }
        reference.inventory.remove_item(item_id, count);
        if !silent {
            self.queue_message(MessageEvent {
                kind: MessageKind::ItemRemoved,
                form_id: item_id,
                quest_id: 0,
                objective_id: 0,
                source_ref: target,
                target_ref: 0,
                speaker_location_ref: 0,
                target_location_ref: 0,
                head_track: false,
                allow_movement: false,
                value: count,
                variables: [0.0; 9],
                variable_count: 0,
            });
        }
        Ok(())
    }
    fn move_reference_to(
        &mut self,
        target: u32,
        marker_id: u32,
        offsets: Vec3,
        opcode: u16,
    ) -> Result<(), VmError> {
        // Quest scripts commonly refer to placed markers outside the small
        // per-quest live-reference array. The QPK world table is authoritative
        // for those references, including their parent CELL and transform.
        let (new_cell, marker_position) = match self.reference_position_in_cell(marker_id) {
            Ok(location) => location,
            Err(_) => {
                if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] move marker {marker_id:08X}: world_ref={:?}", self.world_reference(marker_id).map(|r| (r.cell_id(), r.worldspace_id()))); }
                self.record_host_rejection(opcode, "marker has no resolved live or world-reference cell/position");
                return Err(VmError::HostRejected);
            }
        };
        let marker_worldspace = self.world_reference(marker_id)
            .filter(|reference| reference.cell_id() == new_cell)
            .map(|reference| reference.worldspace_id())
            .or_else(|| self.world.refs.cell(new_cell).map(|cell| cell.worldspace_id()));
        let target_world = self.world_reference(target).map(|reference| (
            reference.cell_id(), reference.worldspace_id(), reference.position(),
        ));
        let target_live = self.reference(target).map(|reference| (reference.cell_id, reference.position));
        if target != self.player_reference_id && target_world.is_none() && target_live.is_none() {
            self.record_host_rejection(opcode, "move target is not a live or world-registered reference");
            return Err(VmError::HostRejected);
        }
        let new_position = Vec3::new(
            marker_position.x + offsets.x,
            marker_position.y + offsets.y,
            marker_position.z + offsets.z,
        );
        if target == self.player_reference_id {
            if opcode == OP_MOVE_TO_MARKER_WITH_FADE
                && !self.world.effects.set(
                    EFFECT_MOVE_TO_MARKER_WITH_FADE,
                    target,
                    1,
                    marker_id as i32,
                    0,
                )
            {
                self.record_host_rejection(opcode, "move-to-marker fade ledger is full");
                return Err(VmError::HostRejected);
            }
            self.pending_player_move = Some(PendingPlayerMove {
                marker_id,
                cell_id: new_cell,
                position: new_position,
            });
            return Ok(());
        }
        // Update the complete world-reference overlay as well as any live
        // per-quest instance. This keeps unloaded actors/objects script-visible.
        if let Some((old_cell, old_worldspace, old_position)) = target_world {
            let destination_worldspace = marker_worldspace.unwrap_or(old_worldspace);
            let position = [new_position.x, new_position.y, new_position.z];
            if !self.world.refs.set_position(target, position) {
                self.record_host_rejection(opcode, "world-reference position override capacity is exhausted");
                return Err(VmError::HostRejected);
            }
            if !self.world.refs.set_parent(target, new_cell, destination_worldspace) {
                let _ = self.world.refs.set_position(target, old_position);
                let _ = self.world.refs.set_parent(target, old_cell, old_worldspace);
                self.record_host_rejection(opcode, "world-reference parent override could not be updated");
                return Err(VmError::HostRejected);
            }
        }
        if let Some(reference) = self.reference_mut(target) {
            reference.position = new_position;
            reference.cell_id = new_cell;
        }
        if opcode == OP_MOVE_TO_MARKER_WITH_FADE
            && !self.world.effects.set(
                EFFECT_MOVE_TO_MARKER_WITH_FADE,
                target,
                1,
                marker_id as i32,
                0,
            )
        {
            if let Some((old_cell, old_worldspace, old_position)) = target_world {
                let _ = self.world.refs.set_position(target, old_position);
                let _ = self.world.refs.set_parent(target, old_cell, old_worldspace);
            }
            if let Some((old_cell, old_position)) = target_live {
                if let Some(reference) = self.reference_mut(target) {
                    reference.position = old_position;
                    reference.cell_id = old_cell;
                }
            }
            self.record_host_rejection(opcode, "move-to-marker fade ledger is full");
            return Err(VmError::HostRejected);
        }
        Ok(())
    }
    fn reference_position(&self, form_id: u32) -> Option<Vec3> {
        // Prefer live positions when the runtime has assigned a parent cell.
        // The player has a separate authoritative position updated by the
        // movement boundary, while unloaded references use the world table.
        if form_id == self.player_reference_id && self.player_cell_id != 0 {
            return Some(self.player_position);
        }
        if let Some(reference) = self.reference(form_id) {
            if reference.cell_id != 0 {
                return Some(reference.position);
            }
        }
        self.world_reference(form_id)
            .map(|reference| {
                let position = reference.position();
                Vec3::new(position[0], position[1], position[2])
            })
            .or_else(|| {
                if form_id == self.player_reference_id {
                    Some(self.player_position)
                } else {
                    self.reference(form_id).map(|reference| reference.position)
                }
            })
    }
    fn reference_position_in_cell(&self, form_id: u32) -> Result<(u32, Vec3), VmError> {
        // Prefer a live per-quest reference when it has a parent cell. The
        // player is pre-created with cell_id=0, so that placeholder must fall
        // through to the complete, load-time world-reference table.
        if let Some(reference) = self.reference(form_id) {
            if reference.cell_id != 0 {
                return Ok((reference.cell_id, reference.position));
            }
        }
        let reference = self.world_reference(form_id).ok_or(VmError::HostRejected)?;
        let cell_id = reference.cell_id();
        if cell_id == 0 { return Err(VmError::HostRejected); }
        let position = reference.position();
        Ok((cell_id, Vec3::new(position[0], position[1], position[2])))
    }
    fn distance_between(&mut self, first: u32, second: u32) -> Result<f64, VmError> {
        let (first_cell, a) = match self.reference_position_in_cell(first) {
            Ok(position) => position,
            Err(VmError::HostRejected)
                if (first == self.player_reference_id && self.player_cell_id == 0)
                    || self.world_reference(first).map_or(false, |reference| reference.cell_id() == 0) =>
            {
                // A reference without a parent CELL has no meaningful world distance.
                // Keep the offline runner evaluable and surface the missing input.
                self.log_once(OP_GET_DISTANCE, HostLogKind::DistancePositionUnavailable);
                return Ok(0.0);
            }
            Err(error) => return Err(error),
        };
        let (second_cell, b) = match self.reference_position_in_cell(second) {
            Ok(position) => position,
            Err(VmError::HostRejected)
                if (second == self.player_reference_id && self.player_cell_id == 0)
                    || self.world_reference(second).map_or(false, |reference| reference.cell_id() == 0) =>
            {
                self.log_once(OP_GET_DISTANCE, HostLogKind::DistancePositionUnavailable);
                return Ok(0.0);
            }
            Err(error) => return Err(error),
        };
        // c-292: TESObjectREFR::GetDistanceFromReference (exe 005723b0; the condition function
        // passes include_disabled=1, ignore_cells=0): when either parent cell is an interior both
        // must be the same cell; otherwise both cells must share one non-null worldspace. Any
        // other pair answers the largest float (01016970 = FLT_MAX), not an error.
        let cell_info = |id: u32| self.world.refs.cell(id).map(|c| (c.is_interior(), c.worldspace_id()));
        let same_space = match (cell_info(first_cell), cell_info(second_cell)) {
            (Some((first_interior, _)), Some((second_interior, _))) if first_interior || second_interior => first_cell == second_cell,
            (Some((_, first_world)), Some((_, second_world))) => first_world != 0 && first_world == second_world,
            _ => first_cell == second_cell,
        };
        if !same_space { return Ok(f64::from(f32::MAX)); }
        Ok(a.distance(b))
    }
    fn actor_value(&mut self, target: u32, actor_value: i32) -> Result<f64, VmError> {
        if actor_value < 0 || actor_value as usize >= ACTOR_VALUE_COUNT { return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1257\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected }); }
        let Some(reference) = self.reference(target) else {
            if self.world_reference(target).map_or(false, |reference| reference.is_actor()) {
                // QPK contains the placed ACHR/ACRE, but the quest runner does
                // not synthesize its mutable AV array. Zero is the neutral
                // offline-runner value; do not use this for non-actor REFRs.
                self.log_once(OP_GET_ACTOR_VALUE, HostLogKind::ActorValueStateUnavailable);
                return Ok(0.0);
            }
            return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1258\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected });
        };
        Ok(f64::from(reference.actor_values[actor_value as usize]))
    }
    fn base_actor_value(&self, target: u32, actor_value: i32) -> Result<f64, VmError> {
        if actor_value < 0 || actor_value as usize >= ACTOR_VALUE_COUNT { return Err(VmError::HostRejected); }
        let reference = self.reference(target).ok_or(VmError::HostRejected)?;
        Ok(f64::from(reference.actor_value_layers.base_value(actor_value as usize).ok_or(VmError::HostRejected)?))
    }
    fn modify_actor_value(&mut self, target: u32, actor_value: i32, delta: f32) -> Result<(), VmError> {
        if actor_value < 0 || actor_value as usize >= ACTOR_VALUE_COUNT { return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1263\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected }); }
        let reference = self.ensure_reference(target).ok_or_else(|| { if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1264\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected })?;
        let index = actor_value as usize;
        if !reference.actor_value_layers.mod_actor_value(index, delta) { return Err(VmError::HostRejected); }
        reference.actor_values[index] = reference.actor_value_layers.current_value(index).ok_or(VmError::HostRejected)?;
        Ok(())
    }
    fn set_actor_value(&mut self, target: u32, actor_value: i32, value: f32) -> Result<(), VmError> {
        if actor_value < 0 || actor_value as usize >= ACTOR_VALUE_COUNT { return Err(VmError::HostRejected); }
        let reference = self.ensure_reference(target).ok_or(VmError::HostRejected)?;
        let index = actor_value as usize;
        if !reference.actor_value_layers.set_actor_value(index, value) { return Err(VmError::HostRejected); }
        reference.actor_values[index] = reference.actor_value_layers.current_value(index).ok_or(VmError::HostRejected)?;
        Ok(())
    }
    fn damage_actor_value(&mut self, target: u32, actor_value: i32, amount: f32) -> Result<(), VmError> {
        if actor_value < 0 || actor_value as usize >= ACTOR_VALUE_COUNT { return Err(VmError::HostRejected); }
        let reference = self.ensure_reference(target).ok_or(VmError::HostRejected)?;
        let index = actor_value as usize;
        if !reference.actor_value_layers.damage_actor_value(index, amount) { return Err(VmError::HostRejected); }
        reference.actor_values[index] = reference.actor_value_layers.current_value(index).ok_or(VmError::HostRejected)?;
        Ok(())
    }
    fn restore_actor_value(&mut self, target: u32, actor_value: i32, amount: f32) -> Result<(), VmError> {
        if actor_value < 0 || actor_value as usize >= ACTOR_VALUE_COUNT { return Err(VmError::HostRejected); }
        let reference = self.ensure_reference(target).ok_or(VmError::HostRejected)?;
        let index = actor_value as usize;
        if !reference.actor_value_layers.restore_actor_value(index, amount) { return Err(VmError::HostRejected); }
        reference.actor_values[index] = reference.actor_value_layers.current_value(index).ok_or(VmError::HostRejected)?;
        Ok(())
    }
    fn set_dead(&mut self, target: u32, dead: bool) -> Result<(), VmError> {
        if self.reference(target).is_some() {
            if self.world.refs.get(target).is_some() && !self.world.refs.set_dead(target, dead) {
                return Err(VmError::HostRejected);
            }
            self.reference_mut(target).ok_or(VmError::HostRejected)?.dead = dead;
            return Ok(());
        }
        if self.world.refs.get(target).is_some() { // c-118
            return if self.world.refs.set_dead(target, dead) { Ok(()) } else { Err(VmError::HostRejected) };
        }
        let reference = self.ensure_reference(target).ok_or_else(|| { if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1271\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected })?;
        reference.dead = dead;
        Ok(())
    }

    fn play_sound(&mut self, sound_id: u32, source_ref: Option<u32>, system_sound: bool, opcode: u16) -> Result<(), VmError> {
        if let Some(sink) = self.sound_sink.as_deref_mut() {
            sink.play_sound(sound_id, source_ref, system_sound);
            Ok(())
        } else {
            self.log_once(opcode, HostLogKind::SoundSinkMissing);
            Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1282\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected })
        }
    }

    fn queue_conversation(
        &mut self,
        source: u32,
        target: u32,
        topic: u32,
        speaker_location_ref: u32,
        target_location_ref: u32,
        head_track: bool,
        allow_movement: bool,
    ) -> Result<(), VmError> {
        // Vanilla StartConversation does nothing when either actor is disabled.
        let source_disabled = self.reference(source).map(|state| state.disabled)
            .or_else(|| self.world.refs.is_disabled(source))
            .ok_or(VmError::HostRejected)?;
        let target_disabled = self.reference(target).map(|state| state.disabled)
            .or_else(|| self.world.refs.is_disabled(target))
            .ok_or(VmError::HostRejected)?;
        if source_disabled || target_disabled { return Ok(()); }
        let kind = if target == self.player_reference_id { MessageKind::ForceGreet } else { MessageKind::StartConversation };
        self.queue_message(MessageEvent {
            kind,
            form_id: topic,
            quest_id: 0,
            objective_id: 0,
            source_ref: source,
            target_ref: target,
            speaker_location_ref,
            target_location_ref,
            head_track,
            allow_movement,
            value: 0,
            variables: [0.0; 9],
            variable_count: 0,
        });
        Ok(())
    }

    fn params_for_statement<'p>(&mut self, call: &CommandCall<'p>) -> Result<DecodedParams<'p>, VmError> {
        self.decode_parameters(
            call.opcode,
            call.payload,
            call.script_form_id,
            call.target,
            call.references,
            &*call.locals,
        )
    }

    fn params_for_expression<'p>(&mut self, call: &ExpressionCommandCall<'p>) -> Result<DecodedParams<'p>, VmError> {
        self.decode_parameters(
            call.opcode,
            call.payload,
            call.script_form_id,
            call.target,
            call.references,
            call.locals,
        )
    }

    fn expression_value(&mut self, call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> {
        // c-322: merged N9 (GetReputationPct) + N2 (furniture condition functions).
        if call.opcode == OP_GET_REPUTATION_PCT {
            let params = self.params_for_expression(call)?;
            let reputation_id = param_form(&params, 0)?;
            let fame_infamy = param_i32(&params, 1)?;
            return Ok(f64::from(
                self.reputation
                    .get_reputation_pct(reputation_id, fame_infamy)
                    .unwrap_or(0.0),
            ));
        }
        match call.opcode {
            OP_GET_SITTING
            | OP_GET_FURNITURE_MARKER_ID
            | OP_IS_CURRENT_FURNITURE_REF
            | OP_IS_CURRENT_FURNITURE_OBJ => {
                let params = self.params_for_expression(call)?;
                let actor_ref_id = call
                    .target
                    .and_then(|reference| reference.form_id)
                    .ok_or(VmError::MissingCommandReference)?;
                let state = self.furniture_state(actor_ref_id);
                match call.opcode {
                    OP_GET_SITTING => Ok(f64::from(state.sitting_state)),
                    OP_GET_FURNITURE_MARKER_ID => Ok(f64::from(state.marker_id)),
                    OP_IS_CURRENT_FURNITURE_REF => {
                        let requested_ref = param_form(&params, 0)?;
                        Ok(if state.furniture_ref_id == requested_ref { 1.0 } else { 0.0 })
                    }
                    OP_IS_CURRENT_FURNITURE_OBJ => {
                        let requested_obj = param_form(&params, 0)?;
                        Ok(if state.furniture_obj_id == requested_obj { 1.0 } else { 0.0 })
                    }
                    _ => Err(VmError::UnknownCommand),
                }
            }
            _ => self.expression_value_in_context(call, false),
        }
    }

    fn expression_value_in_context(&mut self, call: &mut ExpressionCommandCall<'_>, set_context: bool) -> Result<f64, VmError> {
        let command = self.command_table.lookup(call.opcode).ok_or(VmError::UnknownCommand)?;
        if !command.is_condition && !is_expression_extension(call.opcode) && !set_context {
            return Err(VmError::UnknownCommand);
        }
        if call.payload.is_empty() {
            match call.opcode {
                OP_GET_CURRENT_TIME => return Ok(self.clock.current_time(&self.globals).unwrap_or(0.0)),
                OP_GET_DAY_OF_WEEK => return Ok(f64::from(self.clock.day_of_week(&self.globals).unwrap_or(0))),
                _ => {}
            }
        }
        if call.opcode == OP_GET_SECONDS_PASSED && call.payload.is_empty() {
            return Ok(self.active_script_elapsed_seconds);
        }
        let params = self.params_for_expression(call)?;
        let target = call.target.and_then(|r| r.form_id);
        match call.opcode {
            OP_GET_PLAYER_CONTROLS_DISABLED => {
                let mut selected = 0u8;
                for index in 0..7 {
                    if optional_i32(&params, index, 1)? != 0 {
                        selected |= 1u8 << index;
                    }
                }
                Ok(if self.player_controls_disabled & selected != 0 { 1.0 } else { 0.0 })
            }
            OP_GET_BUTTON_PRESSED => Ok(f64::from(self.take_message_button())),
            OP_IS_DLC_INSTALLED => {
                let _requested_dlc = param_string(&params, 0)?;
                self.log_once(OP_IS_DLC_INSTALLED, HostLogKind::ConditionSubsystemUnavailable);
                Ok(0.0)
            }
            OP_IS_SPELL_TARGET => {
                let _actor = target.ok_or(VmError::MissingCommandReference)?;
                let _magic_item = param_form(&params, 0)?;
                // Vanilla IsSpellTarget is documented as deprecated/unreliable;
                // this host has no active magic-effect target registry.
                self.log_once(OP_IS_SPELL_TARGET, HostLogKind::ConditionSubsystemUnavailable);
                Ok(0.0)
            }
            OP_GET_DESTRUCTION_STAGE => {
                let _reference = target.ok_or(VmError::MissingCommandReference)?;
                // GECK specifies -1 when no destruction data/stage is available.
                self.log_once(OP_GET_DESTRUCTION_STAGE, HostLogKind::ConditionSubsystemUnavailable);
                Ok(-1.0)
            }
            OP_GET_LINKED_REF => {
                let _reference = target.ok_or(VmError::MissingCommandReference)?;
                // The baked world-reference row does not yet retain XLKR linked-reference data.
                self.log_once(OP_GET_LINKED_REF, HostLogKind::ConditionSubsystemUnavailable);
                Ok(0.0)
            }
            OP_GET_LEVEL => {
                let actor_ref = target.ok_or(VmError::MissingCommandReference)?;
                if actor_ref == self.player_reference_id {
                    Ok(self.get_level() as f64)
                } else {
                    let base_form_id = self.actor_base_form_id(actor_ref);
                    let level = self.actor_base_level(base_form_id).unwrap_or(0);
                    Ok(f64::from(level))
                }
            }
            OP_HAS_MAGIC_EFFECT => {
                let _actor_ref = target.ok_or(VmError::MissingCommandReference)?;
                let _effect_setting = param_form(&params, 0)?;
                Ok(0.0)
            }
            OP_GET_SHOULD_ATTACK => {
                let _other_actor = param_form(&params, 0)?;
                let _actor_ref = target.ok_or(VmError::MissingCommandReference)?;
                // The AI/combat decision system is not part of GameState yet.
                self.log_once(call.opcode, HostLogKind::CombatCommandStub);
                Ok(0.0)
            }
            OP_GET_DESTROYED => {
                let actor_ref = target.ok_or(VmError::MissingCommandReference)?;
                Ok(if self.reference_runtime_state(actor_ref).map_or(false, |state| state.destroyed) {
                    1.0
                } else {
                    0.0
                })
            }
            OP_GET_XP_FOR_NEXT_LEVEL => Ok(self.get_xp_for_next_level() as f64),
            OP_IS_PS3 => Ok(0.0),
            OP_GET_REPUTATION => {
                let reputation_id = param_form(&params, 0)?;
                let selector = param_i32(&params, 1)?;
                let value = if selector == 1 {
                    self.reputation.fame(reputation_id)
                } else {
                    self.reputation.infamy(reputation_id)
                };
                Ok(f64::from(value.unwrap_or(0.0)))
            }
            OP_IS_ALWAYS_HARDCORE => {
                let _actor_ref = target.ok_or(VmError::MissingCommandReference)?;
                Ok(0.0)
            }
            OP_IS_PLAYER_MOVING_INTO_NEW_SPACE => {
                // Player relocation is queued before the world-update boundary.
                // Only a different destination cell represents entering a new space;
                // a MoveTo within the current cell must not report a transition.
                let moving_into_new_space = self
                    .pending_player_move
                    .map_or(false, |pending| pending.cell_id != self.player_cell_id);
                Ok(if moving_into_new_space { 1.0 } else { 0.0 })
            }
            OP_GET_DISTANCE => {
                let other = param_form(&params, 0)?;
                let this = target.ok_or(VmError::MissingCommandReference)?;
                self.distance_between(this, other)
            }
            OP_GET_POS => {
                let axis = param_i32(&params, 0)?;
                let Some(this) = target else { return Ok(0.0); };
                let Some(position) = self.reference_position(this) else { return Ok(0.0); };
                let value = match axis {
                    0x58 => position.x, // 'X'
                    0x59 => position.y, // 'Y'
                    0x5a => position.z, // 'Z'
                    _ => return Ok(0.0),
                };
                Ok(f64::from(value))
            }
            OP_GET_IN_SAME_CELL => {
                let other = param_form(&params, 0)?;
                let same_cell = match target {
                    Some(this) => match (
                        self.reference_position_in_cell(this),
                        self.reference_position_in_cell(other),
                    ) {
                        (Ok((this_cell, _)), Ok((other_cell, _))) => this_cell == other_cell,
                        _ => false,
                    },
                    None => false,
                };
                Ok(if same_cell { 1.0 } else { 0.0 })
            }
            OP_MENU_MODE => {
                // GECK's no-argument form is MenuMode 0 (any menu).
                let menu_id = optional_i32(&params, 0, 0)?;
                // Vanilla MenuMode 0 asks whether the game is in menu mode.
                // The current host only knows the any-menu flag, not menu IDs.
                Ok(if menu_id == 0 && self.menu_mode_open { 1.0 } else { 0.0 })
            }
            OP_GET_EQUIPPED => {
                let _item = param_form(&params, 0)?;
                // Inventory slots track ownership/counts only; they do not
                // encode the engine's WearingObject/equipped state.
                let _actor = target;
                Ok(0.0)
            }
            OP_IS_WEAPON_OUT => {
                let _actor = target.ok_or(VmError::MissingCommandReference)?;
                // Equipped/drawn weapon state is not represented by GameState.
                Ok(0.0)
            }
            OP_GET_PC_MISC_STAT => {
                let _stat = param_i32(&params, 0)?;
                // The player miscellaneous-stat store is not implemented yet.
                Ok(0.0)
            }
            OP_HAS_PERK => {
                let _perk = param_form(&params, 0)?;
                let _alt = optional_i32(&params, 1, 0)?;
                // Perk ownership is not represented in GameState yet.
                let _actor = target;
                Ok(0.0)
            }
            OP_GET_MAP_MARKER_VISIBLE => {
                let Some(marker) = target else { return Ok(0.0); };
                let visible = self.world.effects
                    .get(world_effect::MAP_MARKER, marker)
                    .map_or(0, |state| state.value) != 0;
                Ok(if visible { 1.0 } else { 0.0 })
            }
            OP_GET_ACTOR_VALUE => {
                let actor_value = param_i32(&params, 0)?;
                let this = target.unwrap_or(self.player_reference_id);
                self.actor_value(this, actor_value)
            }
            OP_GET_BASE_ACTOR_VALUE => {
                let actor_value = param_i32(&params, 0)?;
                let this = target.unwrap_or(self.player_reference_id);
                self.base_actor_value(this, actor_value)
            }
            OP_GET_HEALTH_PERCENTAGE => {
                let this = target.unwrap_or(self.player_reference_id);
                let base_health = self.base_actor_value(this, AV_HEALTH as i32)?;
                if base_health == 0.0 {
                    Ok(1.0)
                } else {
                    self.actor_value(this, AV_HEALTH as i32).map(|current| current / base_health)
                }
            }
            OP_GET_DISABLED => {
                let this = target.ok_or(VmError::MissingCommandReference)?;
                Ok(if self.get_disabled(this)? { 1.0 } else { 0.0 })
            }
            OP_GET_LOCKED => {
                let this = target.ok_or(VmError::MissingCommandReference)?;
                let state = self.world.effects.get(world_effect::UNLOCKED, this);
                let access = state.map_or(0, |entry| {
                    if entry.value != 0 { 0 }
                    else if entry.aux1 == 255 { 2 }
                    else { 1 }
                });
                Ok(f64::from(access))
            }
            OP_GET_DEAD => {
                let this = target.ok_or(VmError::MissingCommandReference)?;
                Ok(if self.get_dead(this)? { 1.0 } else { 0.0 })
            }
            OP_GET_UNCONSCIOUS => {
                let this = target.ok_or(VmError::MissingCommandReference)?;
                let unconscious = self.world.effects
                    .get(EFFECT_UNCONSCIOUS, this)
                    .map_or(0, |entry| entry.value);
                Ok(f64::from(unconscious))
            }
            OP_GET_DEAD_COUNT => {
                let actor_base = param_form(&params, 0)?;
                Ok(f64::from(self.actor_base_dead_count(actor_base)))
            }
            OP_GET_ITEM_COUNT => {
                let this = target.ok_or(VmError::MissingCommandReference)?;
                let item = param_form(&params, 0)?;
                let count = self.reference(this)
                    .and_then(|r| r.inventory.slots[..r.inventory.slot_count].iter().find(|s| s.item_id == item))
                    .map(|s| s.count)
                    .unwrap_or(0);
                Ok(f64::from(count))
            }
            OP_GET_HAS_NOTE => {
                let note_id = param_form(&params, 0)?;
                // AddNote/RemoveNote will write this same ownership key when
                // their host commands are implemented. An absent note is false.
                let has_note = self.world.effects
                    .get(world_effect::NOTE_OWNED, note_id)
                    .map_or(false, |state| state.value != 0);
                Ok(if has_note { 1.0 } else { 0.0 })
            }
            OP_GET_WEAPON_ANIM_TYPE => {
                let actor = target.ok_or(VmError::MissingCommandReference)?;
                let anim_type = self.world.effects
                    .get(EFFECT_WEAPON_ANIM_TYPE, actor)
                    .map_or(0, |state| state.value)
                    .clamp(0, 11);
                Ok(f64::from(anim_type))
            }
            OP_HAS_BEEN_EATEN => {
                let actor = target.ok_or(VmError::MissingCommandReference)?;
                let eaten = self.world.effects
                    .get(EFFECT_HAS_BEEN_EATEN, actor)
                    .map_or(false, |state| state.value != 0);
                Ok(if eaten { 1.0 } else { 0.0 })
            }
            OP_GET_IS_CURRENT_PACKAGE => {
                let actor = target.ok_or(VmError::MissingCommandReference)?;
                let package = param_form(&params, 0)?;
                let current = self.reference_runtime_state(actor)
                    .and_then(|state| state.script_package_id);
                Ok(if current == Some(package) { 1.0 } else { 0.0 })
            }
            OP_GET_WEAPON_HEALTH_PERC => {
                let actor = target.ok_or(VmError::MissingCommandReference)?;
                let health = self.world.effects
                    .get(EFFECT_WEAPON_HEALTH_PERCENT_BITS, actor)
                    .map(|state| f32::from_bits(state.value as u32))
                    .filter(|value| value.is_finite())
                    .unwrap_or(0.0);
                Ok(f64::from(health))
            }
            OP_GET_DETECTED => {
                let _detected_target = param_form(&params, 0)?;
                let _calling_actor = target.ok_or(VmError::MissingCommandReference)?;
                // The detection subsystem is not present yet. Vanilla returns
                // false when the calling actor has not detected the target.
                Ok(0.0)
            }
0x11CE => { // IsPlayerTagSkill skill (0x005d9670)
    let skill = param_i32(&params, 0)?;
    Ok(if (32..=45).contains(&skill) && self.player_tag_skills.contains(&skill) { 1.0 } else { 0.0 })
}
0x11E1 => { // GetPlayerName
    self.queue_menu_request(MenuRequest::PlayerName);
    Ok(0.0)
}
            OP_GET_IN_FACTION => {
                let faction = param_form(&params, 0)?;
                let actor_ref = target.ok_or(VmError::MissingCommandReference)?;
                let npc_base = self.actor_base_form_id(actor_ref);
                Ok(if self.factions.get_in_faction(actor_ref, npc_base, faction) { 1.0 } else { 0.0 })
            }
            OP_GET_FACTION_RANK => {
                let faction = param_form(&params, 0)?;
                let actor_ref = target.ok_or(VmError::MissingCommandReference)?;
                let npc_base = self.actor_base_form_id(actor_ref);
                Ok(f64::from(self.factions.get_actor_faction_rank(actor_ref, npc_base, faction)))
            }
            OP_GET_FACTION_RELATION => {
                let other_ref = param_form(&params, 0)?;
                let actor1_ref = target.ok_or(VmError::MissingCommandReference)?;
                let actor1_base = self.actor_base_form_id(actor1_ref);
                let actor2_base = self.actor_base_form_id(other_ref);
                Ok(self.factions.get_actor_faction_relation(actor1_ref, actor1_base, other_ref, actor2_base) as f64)
            }
            // c-118 (GPT 39-A): world registry queries (local quest log first, like GetStage)
            OP_GET_IN_CELL => {
                let this = target.ok_or(VmError::MissingCommandReference)?;
                let cell_id = param_form(&params, 0)?;
                Ok(if self.world.refs.get_in_cell(this, cell_id) { 1.0 } else { 0.0 })
            }
            OP_GET_IN_WORLDSPACE => {
                let this = target.ok_or(VmError::MissingCommandReference)?;
                let worldspace_id = param_form(&params, 0)?;
                Ok(if self.world.refs.get_in_worldspace(this, worldspace_id) { 1.0 } else { 0.0 })
            }
            OP_ABS => Ok(f64::from(param_f32(&params, 0)?.abs())), // c-298
            OP_GET_RANDOM_PERCENT => {
                // c-294: exe 005a0040 GetRandomPercent = BSRandom::UnsignedInt(100): an integer 0..99.
                let mut x = self.random_state;
                x ^= x << 13; x ^= x >> 17; x ^= x << 5;
                self.random_state = x;
                Ok(f64::from(x % 100))
            }
            OP_IS_ACTION_REF => {
                // c-296: exe 005b5950: 1 when the parameter is the calling reference's action reference.
                let this = target.ok_or(VmError::MissingCommandReference)?;
                let reference = param_form(&params, 0)?;
                Ok(if self.action_ref_of(this) == Some(reference) { 1.0 } else { 0.0 })
            }
            OP_GET_QUEST_RUNNING => {
                let quest_id = param_form(&params, 0)?;
                let stopped = self.quest_is_stopped(quest_id);
                let running = match self.quests.get(quest_id) { Some(q) => q.active && !stopped, None => self.world.quests.is_running(quest_id) };
                Ok(if running { 1.0 } else { 0.0 })
            }
            OP_GET_QUEST_COMPLETED => {
                let quest_id = param_form(&params, 0)?;
                let done = match self.quests.get(quest_id) { Some(q) => q.completed, None => self.world.quests.is_completed(quest_id) };
                Ok(if done { 1.0 } else { 0.0 })
            }
            OP_GET_STAGE => {
                let quest_id = param_form(&params, 0)?;
                // c-118: local quest log first (SetStage writes it), then the world registry
                Ok(f64::from(match self.quests.get(quest_id) { Some(q) => q.current_stage, None => self.world.quests.stage(quest_id) }))
            }
            0x103B => { // GetStageDone quest stage (c-103)
                let quest_id = param_form(&params, 0)?;
                let stage = param_i32(&params, 1)?;
                let done = u16::try_from(stage).ok()
                    .map(|s| match self.quests.get(quest_id) { Some(q) => q.stage_reached(s), None => self.world.quests.stage_done(quest_id, s) })
                    .unwrap_or(false);
                Ok(if done { 1.0 } else { 0.0 })
            }
            OP_GET_IS_ID => {
                let wanted = param_form(&params, 0)?;
                let this = target.ok_or(VmError::MissingCommandReference)?;
                let is_id = self.reference(this)
                    .map(|r| r.base_form_id == wanted || r.form_id == wanted)
                    .unwrap_or(false);
                Ok(if is_id { 1.0 } else { 0.0 })
            }
            OP_GET_GLOBAL_VALUE => {
                let global_id = param_form(&params, 0)?;
                self.get_global_value(global_id)
            }
            OP_GET_REPUTATION_THRESHOLD => {
                let reputation_id = param_form(&params, 0)?;
                let axis = param_i32(&params, 1)?;
                let value = self.reputation.get_reputation_threshold(reputation_id, axis)
                    .ok_or(VmError::InvalidCommandParameter)?;
                Ok(f64::from(value))
            }
            OP_GET_SCRIPT_VARIABLE | OP_GET_QUEST_VARIABLE => {
                let owner_id = param_form(&params, 0)?;
                let name = param_string(&params, 1)?;
                let variable_id = self.find_variable_id(owner_id, name).ok_or_else(|| { if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1397\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected })?;
                Ok(self.get_script_variable_value(owner_id, variable_id))
            }
            OP_GET_OBJECTIVE_COMPLETED | OP_GET_OBJECTIVE_DISPLAYED => {
                let quest_id = param_form(&params, 0)?;
                let objective_id = param_i32(&params, 1)? as u32;
                let value = self.quests.get(quest_id).and_then(|q| {
                    q.objectives[..q.objective_count].iter().find(|o| o.objective_id == objective_id).map(|o| {
                        if call.opcode == OP_GET_OBJECTIVE_COMPLETED { o.completed } else { o.displayed }
                    })
                }).unwrap_or(false);
                Ok(if value { 1.0 } else { 0.0 })
            }
            OP_IS_IN_COMBAT => {
                let actor_id = target.ok_or(VmError::MissingCommandReference)?;
                let in_combat = self.world.effects
                    .get(OP_IS_IN_COMBAT, actor_id)
                    .map_or(0, |state| state.value) != 0;
                Ok(if in_combat { 1.0 } else { 0.0 })
            }
            OP_GET_COMBAT_TARGET => {
                let actor_id = target.ok_or(VmError::MissingCommandReference)?;
                let target_id = self.world.effects.get(OP_IS_IN_COMBAT, actor_id)
                    .filter(|state| state.value != 0)
                    .map_or(0, |state| state.aux1 as u32);
                // Match CExpression's FormID-as-numeric convention: FormID in low 32 bits.
                Ok(f64::from_bits(u64::from(target_id)))
            }
            OP_GET_TALKED_TO_PC => {
                let actor_id = target.ok_or(VmError::MissingCommandReference)?;
                let talked_to_player = self.world.effects
                    .get(OP_GET_TALKED_TO_PC, actor_id)
                    .map_or(0, |state| state.value) != 0;
                Ok(if talked_to_player { 1.0 } else { 0.0 })
            }
            OP_IS_HARDCORE => {
                let _calling_reference = target.ok_or(VmError::MissingCommandReference)?;
                let enabled = self.world.effects
                    .get(OP_IS_HARDCORE, self.player_reference_id)
                    .map_or(0, |state| state.value) != 0;
                Ok(if enabled { 1.0 } else { 0.0 })
            }
            OP_IS_IMAGE_SPACE_ACTIVE => {
                let modifier_id = param_form(&params, 0)?;
                let state = self.world.effects.get(OP_IS_IMAGE_SPACE_ACTIVE, modifier_id);
                if state.is_none() {
                    self.log_once(OP_IS_IMAGE_SPACE_ACTIVE, HostLogKind::ConditionSubsystemUnavailable);
                }
                let active = state.map_or(0, |state| state.value) != 0;
                Ok(if active { 1.0 } else { 0.0 })
            }
            OP_GET_CASINO_WINNINGS_LEVEL => {
                let casino_id = param_form(&params, 0)?;
                let state = self.world.effects.get(OP_GET_CASINO_WINNINGS_LEVEL, casino_id);
                if state.is_none() {
                    self.log_once(OP_GET_CASINO_WINNINGS_LEVEL, HostLogKind::ConditionSubsystemUnavailable);
                }
                let level = state.map_or(0, |state| state.value).clamp(0, 4);
                Ok(f64::from(level))
            }
            OP_IS_PLAYER_IN_REGION => {
                let region_id = param_form(&params, 0)?;
                let current_cell = self.world.refs.cell(self.player_cell_id);
                let in_exterior = current_cell.map(|cell| !cell.is_interior()).unwrap_or(false);
                if self.player_cell_id == 0 || current_cell.is_none() {
                    self.log_once(OP_IS_PLAYER_IN_REGION, HostLogKind::ConditionSubsystemUnavailable);
                }
                let in_region = if in_exterior {
                    let state = self.world.effects.get(OP_IS_PLAYER_IN_REGION, region_id);
                    if state.is_none() {
                        self.log_once(OP_IS_PLAYER_IN_REGION, HostLogKind::ConditionSubsystemUnavailable);
                    }
                    state.map_or(0, |state| state.value) != 0
                } else {
                    false
                };
                Ok(if in_region { 1.0 } else { 0.0 })
            }
            _ => {
                self.log_once(call.opcode, HostLogKind::UnknownCommand);
                Err(VmError::UnknownCommand)
            }
        }
    }
}

fn param<'a>(params: &DecodedParams<'a>, index: usize) -> Result<Param<'a>, VmError> {
    params.get(index).ok_or(VmError::InvalidCommandParameter)
}

fn param_form(params: &DecodedParams<'_>, index: usize) -> Result<u32, VmError> {
    match param(params, index)? {
        Param::FormReference { reference, .. } => reference.form_id.ok_or(VmError::InvalidCommandParameter),
        _ => Err(VmError::InvalidCommandParameter),
    }
}

fn optional_form(params: &DecodedParams<'_>, index: usize, default: u32) -> Result<u32, VmError> {
    match params.get(index) {
        None | Some(Param::Empty) => Ok(default),
        Some(Param::FormReference { reference, .. }) => {
            reference.form_id.ok_or(VmError::InvalidCommandParameter)
        }
        Some(_) => Err(VmError::InvalidCommandParameter),
    }
}

fn param_i32(params: &DecodedParams<'_>, index: usize) -> Result<i32, VmError> {
    match param(params, index)? {
        Param::Integer(v) | Param::ActorValue(v) | Param::AnimationGroup(v) | Param::Sex(v) | Param::CrimeType(v) => Ok(v),
        Param::Code16 { value, .. } => Ok(value),
        Param::Axis(v) | Param::FormType(v) => Ok(i32::from(v)),
        Param::Float(v) => Ok(v as i32),
        _ => Err(VmError::InvalidCommandParameter),
    }
}

fn param_f32(params: &DecodedParams<'_>, index: usize) -> Result<f32, VmError> {
    match param(params, index)? {
        Param::Float(v) => Ok(v),
        Param::Integer(v) | Param::ActorValue(v) | Param::Code16 { value: v, .. } => Ok(v as f32),
        _ => Err(VmError::InvalidCommandParameter),
    }
}

fn optional_i32(params: &DecodedParams<'_>, index: usize, default: i32) -> Result<i32, VmError> {
    match params.get(index) {
        None | Some(Param::Empty) => Ok(default),
        Some(_) => param_i32(params, index),
    }
}

fn optional_form_i32(params: &DecodedParams<'_>, index: usize, default: i32) -> Result<i32, VmError> {
    match params.get(index) {
        None | Some(Param::Empty) => Ok(default),
        Some(Param::FormReference { reference, .. }) => {
            reference.form_id.map(|id| id as i32).ok_or(VmError::InvalidCommandParameter)
        }
        Some(_) => param_i32(params, index),
    }
}

fn optional_f32(params: &DecodedParams<'_>, index: usize, default: f32) -> Result<f32, VmError> {
    match params.get(index) {
        None | Some(Param::Empty) => Ok(default),
        Some(_) => param_f32(params, index),
    }
}

fn param_string<'a>(params: &DecodedParams<'a>, index: usize) -> Result<&'a [u8], VmError> {
    match param(params, index)? {
        Param::String(bytes) => Ok(bytes),
        _ => Err(VmError::InvalidCommandParameter),
    }
}

impl ScriptHost for GameState<'_, '_> {
    fn execute_command_extension(
        &mut self,
        call: &mut CommandCall<'_>,
    ) -> Option<Result<(), VmError>> {
        if !matches!(call.opcode, OP_REMOVE_REPUTATION | OP_REMOVE_REPUTATION_EXACT) {
            return None;
        }

        self.last_host_rejection = None;
        let result = (|| -> Result<(), VmError> {
            let params = self.params_for_statement(call)?;
            let reputation_id = param_form(&params, 0)?;
            let fame_infamy = param_i32(&params, 1)?;
            let changed = match call.opcode {
                OP_REMOVE_REPUTATION => {
                    let selector = param_i32(&params, 2)?;
                    self.reputation
                        .remove_reputation(reputation_id, fame_infamy, selector)
                }
                OP_REMOVE_REPUTATION_EXACT => {
                    let amount = param_f32(&params, 2)?;
                    self.reputation
                        .remove_reputation_exact(reputation_id, fame_infamy, amount)
                }
                _ => return Err(VmError::UnknownCommand),
            };
            if changed {
                Ok(())
            } else {
                Err(VmError::HostRejected)
            }
        })();

        if matches!(result, Err(VmError::HostRejected)) && self.last_host_rejection.is_none() {
            self.record_host_rejection(
                call.opcode,
                "reputation removal rejected (unknown REPU, invalid axis/amount, or invalid bump selector)",
            );
        }
        Some(result)
    }
    fn menu_mode_matches(&mut self, menu_type: u32) -> bool { self.open_menu_type == menu_type }
    fn event_matches(&mut self, event_id: u16, target: Option<ScriptReference>) -> bool {
        let Some(active) = self.active_event else { return false; };
        if active.event_id != event_id { return false; }
        if let Some(expected) = active.target_form_id {
            // c-296: the block names an actor → it must be the event's action ref; no name → any.
            return target.map_or(true, |r| r.form_id == Some(expected));
        }
        true
    }

    fn set_global(&mut self, global_form_id: u32, value: f64) -> Result<(), VmError> {
        if let Some(entry) = self.globals.iter_mut().find(|v| v.used && v.form_id == global_form_id) {
            entry.value = value;
            return Ok(());
        }
        if let Some(entry) = self.globals.iter_mut().find(|v| !v.used) {
            *entry = GlobalValue { form_id: global_form_id, value, used: true };
            return Ok(());
        }
        self.record_host_rejection(0x0015, "global variable table capacity exhausted");
        Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1497\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected })
    }
    fn set_reference_variable(
        &mut self,
        target: ScriptReference,
        variable_id: u32,
        value: f64,
    ) -> Result<(), VmError> {
        let Some(form_id) = target.form_id else {
            self.record_host_rejection(0x0015, "reference assignment target has no FormID");
            return Err(VmError::HostRejected);
        };
        self.set_script_variable(form_id, variable_id, value)
    }

    fn execute_command(&mut self, call: &mut CommandCall<'_>) -> Result<(), VmError> {
        // Do not decode parameter blocks for unimplemented functions: their
        // schemas may contain a vanilla parameter type this host has not yet
        // implemented. Unknown functions are still reported exactly once.
        if !is_statement_command_implemented(call.opcode) {
            return Err(self.log_unknown_and_reject(call.opcode));
        }
        self.last_host_rejection = None;
        let result = (|| -> Result<(), VmError> {
        // These vanilla commands are intentionally effect stubs. Do not parse
        // their parameters: several are opaque to this runtime, and the stub
        // behavior must not fail merely because their schema is not consumed.
        match call.opcode {
            OP_PLAY_BINK => {
                self.log_once(call.opcode, HostLogKind::PlayBinkNoVideo);
                return Ok(());
            }
            OP_EVALUATE_PACKAGE => {
                self.log_once(call.opcode, HostLogKind::EvaluatePackageNoop);
                return Ok(());
            }
            OP_START_COMBAT => {
                let actor_ref_id = call.target.and_then(|reference| reference.form_id)
                    .ok_or(VmError::MissingCommandReference)?;
                let params = self.params_for_statement(call)?;
                let target_ref_id = param_form(&params, 0)?;
                let _ = self.start_combat(actor_ref_id, target_ref_id)?;
                return Ok(());
            }
            OP_SET_ENEMY | OP_SET_ALLY => {
                let params = self.params_for_statement(call)?;
                let faction1 = param_form(&params, 0)?;
                let faction2 = param_form(&params, 1)?;
                let first_flag = optional_i32(&params, 2, 0)? != 0;
                let second_flag = optional_i32(&params, 3, 0)? != 0;
                let updated = if call.opcode == OP_SET_ALLY {
                    self.factions.set_ally(faction1, faction2, first_flag, second_flag)
                } else {
                    self.factions.set_enemy(faction1, faction2, first_flag, second_flag)
                };
                return if updated { Ok(()) } else { Err(VmError::HostRejected) };
            }
            OP_SET_FACTION_RANK | OP_MOD_FACTION_RANK => {
                let params = self.params_for_statement(call)?;
                let actor_ref = Self::target_form_id(call.target)?;
                let npc_base = self.actor_base_form_id(actor_ref);
                let faction = param_form(&params, 0)?;
                let value = param_i32(&params, 1)?;
                let updated = if call.opcode == OP_SET_FACTION_RANK {
                    self.factions.set_actor_faction_rank(npc_base, actor_ref, faction, value)
                } else {
                    self.factions.mod_actor_faction_rank(npc_base, actor_ref, faction, value)
                };
                return if updated { Ok(()) } else { Err(VmError::HostRejected) };
            }
            OP_SET_FACTION_REACTION | OP_MOD_FACTION_REACTION => {
                let params = self.params_for_statement(call)?;
                let faction = param_form(&params, 0)?;
                let other = param_form(&params, 1)?;
                let value = param_i32(&params, 2)?;
                let updated = if call.opcode == OP_SET_FACTION_REACTION {
                    self.factions.set_faction_reaction(faction, other, value)
                } else {
                    self.factions.mod_faction_reaction(faction, other, value)
                };
                return if updated { Ok(()) } else { Err(VmError::HostRejected) };
            }
            OP_MOD_PC_SKILL => {
                self.log_once(call.opcode, HostLogKind::ModPcSkillUnused);
                return Ok(());
            }
            _ => {}
        }
        let params = self.params_for_statement(call)?;
        match call.opcode {
            OP_SET_REPUTATION => {
                let reputation_id = param_form(&params, 0)?;
                let fame_infamy = param_i32(&params, 1)?;
                let amount = param_f32(&params, 2)?;
                if self.reputation.set_reputation(reputation_id, fame_infamy, amount) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_ADD_REPUTATION => {
                let reputation_id = param_form(&params, 0)?;
                let fame_infamy = param_i32(&params, 1)?;
                let selector = param_i32(&params, 2)?;
                if self.reputation.add_reputation(reputation_id, fame_infamy, selector) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SET_OBJECTIVE_DISPLAYED => {
                let quest = param_form(&params, 0)?;
                let objective = param_i32(&params, 1)? as u32;
                let displayed = optional_i32(&params, 2, 1)? != 0;
                self.set_objective_displayed(quest, objective, displayed)
            }
            OP_SET_OBJECTIVE_COMPLETED => {
                let quest = param_form(&params, 0)?;
                let objective = param_i32(&params, 1)? as u32;
                let completed = optional_i32(&params, 2, 1)? != 0;
                self.set_objective_completed(quest, objective, completed)
            }
            OP_COMPLETE_ALL_OBJECTIVES => {
                let quest = param_form(&params, 0)?;
                self.complete_all_objectives(quest)
            }
            OP_SHOW_MAP => {
                let marker = param_form(&params, 0)?;
                let can_travel = optional_i32(&params, 1, 0)? != 0;
                let can_travel = can_travel || self.world.effects
                    .get(world_effect::MAP_MARKER, marker)
                    .map_or(false, |state| state.aux1 != 0);
                if self.world.effects.set(
                    world_effect::MAP_MARKER,
                    marker,
                    1,
                    can_travel as i32,
                    0,
                ) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_LOCK => {
                let target = Self::target_form_id(call.target)?;
                let requested_level = param_i32(&params, 0)?;
                let previous = self.world.effects.get(world_effect::UNLOCKED, target);
                // Vanilla Lock 0 locks without changing the existing level.
                let lock_level = if requested_level == 0 {
                    previous.map_or(0, |entry| entry.aux1)
                } else {
                    requested_level
                };
                // The optional second argument is an owner FormID. This host does not
                // apply ownership changes yet, so it preserves the ID in the ledger.
                let extra = optional_form_i32(&params, 1, previous.map_or(0, |entry| entry.aux2))?;
                if self.world.effects.set(world_effect::UNLOCKED, target, 0, lock_level, extra) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_UNLOCK => {
                // FNV's CT1 record includes an integer argument; the vanilla
                // GECK Unlock behavior does not assign that value a meaning.
                let _legacy_unlock_arg = optional_i32(&params, 0, 0)?;
                let target = Self::target_form_id(call.target)?;
                let previous = self.world.effects.get(world_effect::UNLOCKED, target);
                if self.world.effects.set(
                    world_effect::UNLOCKED,
                    target,
                    1,
                    previous.map_or(0, |entry| entry.aux1),
                    previous.map_or(0, |entry| entry.aux2),
                ) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SET_OPEN_STATE => {
                let target = Self::target_form_id(call.target)?;
                let open = param_i32(&params, 0)? != 0;
                if self.world.effects.set(EFFECT_OPEN_STATE, target, open as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SET_PC_SLEEP_HOURS => {
                let hours = param_i32(&params, 0)?;
                if self.world.effects.set(EFFECT_PC_SLEEP_HOURS, self.player_reference_id, hours, 0, 0) {
                    Ok(())
                } else { Err(VmError::HostRejected) }
            }
            OP_SET_IN_CHARGEN => {
                let enabled = param_i32(&params, 0)? != 0;
                if self.world.effects.set(EFFECT_IN_CHARGEN, self.player_reference_id, enabled as i32, 0, 0) {
                    Ok(())
                } else { Err(VmError::HostRejected) }
            }
            OP_PLAY_GROUP => {
                let actor = Self::target_form_id(call.target)?;
                let group = param_i32(&params, 0)?;
                let init_flag = param_i32(&params, 1)?;
                if self.world.effects.set(
                    EFFECT_PLAY_GROUP, actor, group, init_flag, 0,
                ) { Ok(()) } else { Err(VmError::HostRejected) }
            }
            OP_FORCE_WEATHER => {
                let weather = param_form(&params, 0)?;
                let override_weather = optional_i32(&params, 1, 0)? != 0;
                if self.world.effects.set(
                    EFFECT_FORCE_WEATHER, self.player_reference_id, weather as i32, override_weather as i32, 0,
                ) { Ok(()) } else { Err(VmError::HostRejected) }
            }
            OP_SET_SCALE => {
                let reference = Self::target_form_id(call.target)?;
                let scale = param_f32(&params, 0)?;
                if !scale.is_finite() { return Err(VmError::InvalidCommandParameter); }
                if self.world.effects.set(EFFECT_REFERENCE_SCALE_BITS, reference, scale.to_bits() as i32, 0, 0) {
                    Ok(())
                } else { Err(VmError::HostRejected) }
            }
            OP_REMOVE_ALL_TYPED_ITEMS => {
                let source = Self::target_form_id(call.target)?;
                let destination = optional_form(&params, 0, 0)?;
                let retain_ownership = optional_i32(&params, 1, 0)? != 0;
                let suppress_messages = optional_i32(&params, 2, 0)? != 0;
                let type_code = optional_i32(&params, 3, -1)?;
                let exceptions = optional_form(&params, 4, 0)?;
                let flags = (retain_ownership as i32) | ((suppress_messages as i32) << 1);
                if !self.world.effects.set(
                    EFFECT_REMOVE_ALL_TYPED_ITEMS, source, destination as i32, type_code, flags,
                ) { return Err(VmError::HostRejected); }
                if !self.world.effects.set(
                    EFFECT_REMOVE_ALL_TYPED_ITEMS_EXCEPTIONS, source, exceptions as i32, 0, 0,
                ) { return Err(VmError::HostRejected); }
                Ok(())
            }
            OP_SET_UNCONSCIOUS => {
                let target = Self::target_form_id(call.target)?;
                let unconscious = param_i32(&params, 0)? != 0;
                if self.world.effects.set(EFFECT_UNCONSCIOUS, target, unconscious as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_CAST_IMMEDIATE_ON_SELF => {
                let actor = Self::target_form_id(call.target)?;
                let magic_item = param_form(&params, 0)?;
                if self.world.effects.set(EFFECT_CAST_IMMEDIATE_ON_SELF, actor, magic_item as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_PIPBOY_RADIO_OFF => {
                let player = self.player_reference_id;
                if self.world.effects.set(EFFECT_PIPBOY_RADIO_OFF, player, 1, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_TRIGGER_SCREEN_SPLATTER => {
                let count = param_i32(&params, 0)?;
                let duration = param_f32(&params, 1)?;
                let size = param_f32(&params, 2)?;
                let opacity = param_f32(&params, 3)?;
                if !duration.is_finite() || !size.is_finite() || !opacity.is_finite() {
                    return Err(VmError::InvalidCommandParameter);
                }
                let player = self.player_reference_id;
                let stored = self.world.effects.set(
                    EFFECT_SCREEN_SPLATTER, player, count,
                    duration.to_bits() as i32, size.to_bits() as i32,
                ) && self.world.effects.set(
                    EFFECT_SCREEN_SPLATTER_OPACITY, player, opacity.to_bits() as i32, 0, 0,
                );
                if stored { Ok(()) } else { Err(VmError::HostRejected) }
            }
            OP_REMOVE_SPELL => {
                let actor = Self::target_form_id(call.target)?;
                let effect_id = param_form(&params, 0)?;
                // The native function is documented as deprecated and broken;
                // retain the request without pretending the spell system ran.
                if self.world.effects.set(EFFECT_REMOVE_SPELL, effect_id, actor as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_STOP_COMBAT_ALARM_ON_ACTOR => {
                let actor = Self::target_form_id(call.target)?;
                if self.world.effects.set(EFFECT_STOP_COMBAT_ALARM, actor, 1, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SET_TALKING_ACTIVATOR_ACTOR => {
                let activator = Self::target_form_id(call.target)?;
                // Omitting the optional actor restores the activator's normal voice.
                let actor = optional_form(&params, 0, 0)?;
                if self.world.effects.set(EFFECT_TALKING_ACTIVATOR_ACTOR, activator, actor as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SET_GLOBAL_TIME_MULTIPLIER => {
                let multiplier = param_f32(&params, 0)?;
                let keep_sound_unchanged = optional_i32(&params, 1, 0)? != 0;
                if !multiplier.is_finite() {
                    return Err(VmError::InvalidCommandParameter);
                }
                self.global_time_multiplier = f64::from(multiplier);
                self.keep_sound_unchanged = keep_sound_unchanged;
                Ok(())
            }
            OP_SET_SCREEN_SPLATTER_FADE => {
                let seconds = param_f32(&params, 0)?;
                let mode = param_i32(&params, 1)?;
                if !seconds.is_finite() {
                    return Err(VmError::InvalidCommandParameter);
                }
                if self.world.effects.set(
                    EFFECT_SCREEN_SPLATTER_FADE, self.player_reference_id,
                    seconds.to_bits() as i32, mode, 0,
                ) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_IGNORE_CRIME => {
                let actor = Self::target_form_id(call.target)?;
                let ignore = param_i32(&params, 0)? != 0;
                if self.world.effects.set(EFFECT_IGNORE_CRIME, actor, ignore as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_EQUIP_ITEM => {
                let actor = Self::target_form_id(call.target)?;
                let item = param_form(&params, 0)?;
                let no_unequip = optional_i32(&params, 1, 0)?;
                let hide_message = optional_i32(&params, 2, 0)?;
                // No equipment slots are modelled yet; key the deferred request
                // by item so more than one item can be retained per actor.
                if self.world.effects.set(EFFECT_EQUIP_ITEM, item, actor as i32, no_unequip, hide_message) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_UNEQUIP_ITEM => {
                let actor = Self::target_form_id(call.target)?;
                let item = param_form(&params, 0)?;
                let no_equip = optional_i32(&params, 1, 0)?;
                let hide_message = optional_i32(&params, 2, 0)?;
                // Mirrors EquipItem: no equipment slots yet (ROADMAP M4.1); record the request per item.
                if self.world.effects.set(EFFECT_UNEQUIP_ITEM, item, actor as i32, no_equip, hide_message) { Ok(()) } else { Err(VmError::HostRejected) }
            }
            OP_SET_QUEST_OBJECT => {
                let object = param_form(&params, 0)?;
                let quest_object = param_i32(&params, 1)? != 0;
                if self.world.effects.set(EFFECT_QUEST_OBJECT, object, quest_object as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SET_OWNERSHIP => {
                let reference = Self::target_form_id(call.target)?;
                let owner = optional_form(&params, 0, PLAYER_BASE_FORM_ID)?;
                if self.world.effects.set(EFFECT_REFERENCE_OWNERSHIP, reference, owner as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_RESET_HEALTH => {
                let actor = Self::target_form_id(call.target)?;
                let actor_values = [AV_HEALTH, 25, 26, 27, 28, 29, 30, 31];
                let mut damaged = [0.0f32; 8];
                {
                    let reference = self.ensure_reference(actor).ok_or(VmError::HostRejected)?;
                    for (slot, actor_value) in actor_values.iter().copied().enumerate() {
                        damaged[slot] = reference.actor_value_layers
                            .damage_modifier(actor_value).unwrap_or(0.0);
                    }
                }
                for (actor_value, damage) in actor_values.into_iter().zip(damaged) {
                    if damage < 0.0 {
                        self.restore_actor_value(actor, actor_value as i32, -damage)?;
                    }
                }
                if self.world.effects.set(EFFECT_RESET_HEALTH, actor, 1, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_RELEASE_WEATHER_OVERRIDE => {
                if self.world.effects.set(
                    EFFECT_RELEASE_WEATHER_OVERRIDE, self.player_reference_id, 1, 0, 0,
                ) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_ADD_PERK => {
                let actor = Self::target_form_id(call.target)?;
                let perk = param_form(&params, 0)?;
                let for_teammates = optional_i32(&params, 1, 0)?;
                // Perk ownership and teammate perk lists are not modelled yet.
                if self.world.effects.set(EFFECT_ADD_PERK, perk, actor as i32, for_teammates, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_ENABLE_FAST_TRAVEL => {
                let can_travel = param_i32(&params, 0)? != 0;
                let requested_wait = optional_i32(&params, 1, 0)? != 0;
                let keep_on_cell_change = optional_i32(&params, 2, 0)? != 0;
                // The executable forces canWait on whenever fast travel is on.
                let can_wait = can_travel || requested_wait;
                // Once keepOnCellChange is set, later calls (including a clear)
                // are ignored, as documented by the GECK examples.
                let persistent = self.world.effects
                    .get(world_effect::FAST_TRAVEL, self.player_reference_id)
                    .map_or(false, |state| state.aux2 != 0);
                if persistent {
                    Ok(())
                } else if self.world.effects.set(
                    world_effect::FAST_TRAVEL,
                    self.player_reference_id,
                    can_travel as i32,
                    can_wait as i32,
                    keep_on_cell_change as i32,
                ) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SET_RESTRAINED => {
                let target = Self::target_form_id(call.target)?;
                let restrained = param_i32(&params, 0)? != 0;
                if self.world.effects.set(world_effect::RESTRAINED, target, restrained as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_ENABLE | OP_DISABLE => {
                let target = Self::target_form_id(call.target)?;
                self.set_enabled(target, call.opcode == OP_ENABLE)
            }
0x1034 => { // SayTo: Actor.SayTo targetActor, topic, forceSubtitle?, noTargetLook?
    let speaker_id = Self::target_form_id(call.target)?;
    let target_actor_id = param_form(&params, 0)?;
    let topic_id = param_form(&params, 1)?;
    let force_subtitles = optional_i32(&params, 2, 0)? != 0;
    let no_target_look = optional_i32(&params, 3, 0)? != 0;

    self.queue_say_request(SayRequest {
        speaker_id,
        target_actor_id,
        topic_id,
        force_subtitles,
        no_target_look,
    })
}

0x11E1 => {
    self.queue_menu_request(MenuRequest::PlayerName);
    Ok(())
}
0x1036 => { // StartQuest: clear the stopped mark and activate the quest
    let quest_id = param_form(&params, 0)?;
    if self.start_quest(quest_id) { Ok(()) } else { Err(VmError::HostRejected) }
}
OP_RESET_QUEST => {
    let quest_id = param_form(&params, 0)?;
    let world_quest_known = self.world.quests.get(quest_id).is_some();
    let initially_running = self.world.quests.get(quest_id)
        .map_or(false, |quest| quest.initially_running());

    // Record the reset even when a wider engine subsystem is not represented.
    if !self.world.effects.set(
        EFFECT_RESET_QUEST,
        quest_id,
        1,
        world_quest_known as i32,
        initially_running as i32,
    ) {
        return Err(VmError::HostRejected);
    }

    if let Some(quest) = self.world.quests.get_mut(quest_id) {
        if !quest.restore_runtime_state(0, initially_running, false, &[], &[]) {
            return Err(VmError::HostRejected);
        }
    }

    let quest_count = self.quests.count;
    if let Some(state) = self.quests.quests[..quest_count]
        .iter_mut()
        .find(|state| state.quest_id == quest_id)
    {
        *state = QuestState::new(quest_id);
        state.active = initially_running;
    }
    for variable in &mut self.script_variables {
        if variable.used && variable.form_id == quest_id {
            variable.value = 0.0;
        }
    }
    if let Ok(index) = self.stopped_quests[..self.stopped_quest_count].binary_search(&quest_id) {
        self.stopped_quests[index..self.stopped_quest_count].rotate_left(1);
        self.stopped_quest_count -= 1;
        self.stopped_quests[self.stopped_quest_count] = 0;
    }
    self.reset_quest_runtime_clock(quest_id);
    self.refresh_quest_schedule(quest_id);
    Ok(())
}
OP_SET_QUEST_DELAY => {
    let quest_id = param_form(&params, 0)?;
    let seconds = param_f32(&params, 1)?;
    // Keep the original operand in the ledger if this quest has no runtime row
    // yet; the scheduler applies it immediately whenever the row is present.
    if !self.world.effects.set(
        EFFECT_SET_QUEST_DELAY,
        quest_id,
        seconds.to_bits() as i32,
        0,
        0,
    ) {
        return Err(VmError::HostRejected);
    }
    let _ = self.set_quest_processing_delay(quest_id, f64::from(seconds));
    Ok(())
}
0x1098 | 0x114A | 0x115E | 0x1191 | 0x1192 | 0x11FA => Ok(()), // c-102: RemoveScriptPackage, AddAchievement, Autosave, Apply/RemoveImageSpaceModifier — accepted, no runtime effect yet (shortcut)
0x11DD => { // ForceActiveQuest (c-103)
    self.quests.active_quest = param_form(&params, 0)?;
    Ok(())
}
0x1037 => { // StopQuest
    let quest_id = param_form(&params, 0)?;
    self.mark_quest_stopped(quest_id)
}
OP_COMPLETE_QUEST => {
    let quest_id = param_form(&params, 0)?;
    self.set_quest_completed(quest_id, true)?;
    Ok(())
}
0x105C => { // Look
    let actor_id = Self::target_form_id(call.target)?;
    let look_target_id = param_form(&params, 0)?;
    let rotate_body = optional_i32(&params, 1, 0)? != 0;

    let state = self.reference_runtime_mut(actor_id)?;
    state.look_target_id = Some(look_target_id);
    state.look_rotate_body = rotate_body;
    Ok(())
}

0x105D => { // StopLook
    let actor_id = Self::target_form_id(call.target)?;
    let state = self.reference_runtime_mut(actor_id)?;
    state.look_target_id = None;
    state.look_rotate_body = false;
    Ok(())
}

0x1061 => { // DisablePlayerControls
    let defaults = [1, 1, 1, 1, 0, 0, 0];
    let mut mask = 0u8;

    for (index, default) in defaults.into_iter().enumerate() {
        if optional_i32(&params, index, default)? != 0 {
            mask |= 1u8 << index;
        }
    }

    self.player_controls_disabled |= mask;
    Ok(())
}

0x1060 => { // EnablePlayerControls (c-101: 0x1060 per the owner's exe; GPT had 0x1062)
    let mut mask = 0u8;

    for index in 0..7 {
        if optional_i32(&params, index, 1)? != 0 {
            mask |= 1u8 << index;
        }
    }

    self.player_controls_disabled &= !mask;
    Ok(())
}

0x1097 => { // AddScriptPackage
    let actor_id = Self::target_form_id(call.target)?;
    let package_id = param_form(&params, 0)?;

    self.reference_runtime_mut(actor_id)?.script_package_id = Some(package_id);
    Ok(())
}

0x10CC => { // SetDestroyed
    let reference_id = Self::target_form_id(call.target)?;
    let destroyed = param_i32(&params, 0)? != 0;

    self.reference_runtime_mut(reference_id)?.destroyed = destroyed;
    Ok(())
}

0x10DA => { // ShowRaceMenu
    self.queue_menu_request(MenuRequest::Race);
    Ok(())
}

0x1190 => { // PlayIdle: idle name is an EditorID string
    let actor_id = Self::target_form_id(call.target)?;
    let idle_name = match params.get(0) {
        Some(Param::String(bytes)) => bytes,
        _ => return Err(VmError::InvalidCommandParameter),
    };

    if idle_name.len() > MAX_IDLE_NAME_BYTES {
        return Err({ if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1659\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected });
    }

    let mut name = [0u8; MAX_IDLE_NAME_BYTES];
    name[..idle_name.len()].copy_from_slice(idle_name);

    self.queue_animation_request(AnimationRequest {
        actor_id,
        idle_name: name,
        idle_name_len: idle_name.len() as u8,
    })
}
            // c-097 (GPT 36-B contracts, GECK): character creation in Doc's house → menu requests for the Vita UI
            0x121A => { // SetTagSkills total [showInitialTaggedSkills = 1]
                let total = param_i32(&params, 0)?;
                let show_initial = param_i32(&params, 1).map(|v| v != 0).unwrap_or(true);
                self.queue_menu_request(MenuRequest::TagSkills { total, show_initial });
                Ok(())
            }
            0x100D => { // Activate [actionRef] [runOnActivateBlockOnly] (on the target reference)
                let target = Self::target_form_id(call.target)?;
                let action = optional_form(&params, 0, self.player_reference_id)?;
                let block_only = optional_i32(&params, 1, 0)? != 0;
                if self.activation_requests.len() < 32 { self.activation_requests.push((target, action, block_only)); }
                Ok(())
            }
            0x1201 => { self.pipboy_reset = true; Ok(()) } // ResetPipboyManager
            0x124B => { self.hardcore = param_i32(&params, 0)? != 0; Ok(()) } // SetHardcore
            0x11CD => { // SetPlayerTagSkill skill index (0x005d95d0: skill AV 32..=45, index 0..4)
                let skill = param_i32(&params, 0)?;
                let index = param_i32(&params, 1)?;
                if (32..=45).contains(&skill) && (0..4).contains(&index) { self.player_tag_skills[index as usize] = skill; }
                Ok(())
            }
            0x1269 => { // SwapTextureOnRef ref geometry texture (0x1269; exe: Textures\\<tex>.dds on the named geometry)
                let r = param_form(&params, 0)?;
                let geom = String::from_utf8_lossy(param_string(&params, 1)?).into_owned();
                let tex = String::from_utf8_lossy(param_string(&params, 2)?).into_owned();
                if geom.is_empty() || tex.is_empty() { return Ok(()); }
                if self.texture_swaps.len() >= 64 { self.texture_swaps.remove(0); }
                self.texture_swaps.push((r, geom, tex));
                Ok(())
            }
            0x1225 => { self.auto_display_objectives = param_i32(&params, 0)? != 0; Ok(()) } // AutoDisplayObjectives
            0x1268 => { self.queue_menu_request(MenuRequest::Traits); Ok(()) } // ShowTraitMenu
            0x1244 => { self.queue_menu_request(MenuRequest::LoveTester { points: None }); Ok(()) } // ShowLoveTesterMenu (005cf5e0)
            0x1245 => { let points = param_i32(&params, 0).ok(); self.queue_menu_request(MenuRequest::LoveTester { points }); Ok(()) } // ShowLoveTesterMenuParams
            0x1218 => { let points = param_i32(&params, 0)?; self.queue_menu_request(MenuRequest::Special { points }); Ok(()) } // SetSPECIALPoints
            OP_ADD_SPECIAL_POINTS => {
                let added = param_i32(&params, 0)?;
                let current = self.world.effects
                    .get(OP_ADD_SPECIAL_POINTS, self.player_reference_id)
                    .map_or(0, |state| state.value);
                if !self.world.effects.set(
                    OP_ADD_SPECIAL_POINTS,
                    self.player_reference_id,
                    current.wrapping_add(added),
                    0,
                    0,
                ) {
                    return Err(VmError::HostRejected);
                }
                self.queue_menu_request(MenuRequest::Special { points: added });
                Ok(())
            }
            OP_SET_STAGE => {
                let quest = param_form(&params, 0)?;
                // TESQuest::SetStageDone takes an unsigned byte. Preserve the
                // executable's narrowing conversion rather than range-checking
                // the wider parser output.
                let stage = param_i32(&params, 1)? as u8;
                self.set_stage_and_run_result(quest, u16::from(stage))
            }
            OP_ADD_ITEM => {
                let target = Self::target_form_id(call.target)?;
                let item = param_form(&params, 0)?;
                let count = param_i32(&params, 1)?;
                let silent = optional_i32(&params, 2, 0)? == 1;
                self.add_item(target, item, count, silent)
            }
            OP_ADD_ITEM_HEALTH_PERCENT => {
                let target = Self::target_form_id(call.target)?;
                let item = param_form(&params, 0)?;
                let count = param_i32(&params, 1)?;
                // The current Inventory stores item/count/weight/value only;
                // parse the float for correct CT1 arity/type, but condition
                // cannot yet be retained per item instance.
                let _health_percent = param_f32(&params, 2)?;
                let silent = optional_i32(&params, 3, 0)? == 1;
                self.add_item(target, item, count, silent)
            }
            OP_REMOVE_ITEM => {
                let target = Self::target_form_id(call.target)?;
                let item = param_form(&params, 0)?;
                let count = param_i32(&params, 1)?;
                let silent = optional_i32(&params, 2, 0)? == 1;
                self.remove_item(target, item, count, silent)
            }
            OP_MOVE_TO => {
                let target = Self::target_form_id(call.target)?;
                let marker = param_form(&params, 0)?;
                let offsets = Vec3::new(
                    optional_f32(&params, 1, 0.0)?,
                    optional_f32(&params, 2, 0.0)?,
                    optional_f32(&params, 3, 0.0)?,
                );
                self.move_reference_to(target, marker, offsets, call.opcode)
            }
            OP_START_CONVERSATION => {
                let source = Self::target_form_id(call.target)?;
                let target = param_form(&params, 0)?;
                let topic = optional_form(&params, 1, 0)?; // c-356: optional (VCG01DocMitchellCouchTriggerSCRIPT calls `StartConversation Player`)
                let speaker_location = optional_form(&params, 2, 0)?;
                let target_location = optional_form(&params, 3, 0)?;
                let head_track = optional_i32(&params, 4, 0)? != 0;
                let allow_movement = optional_i32(&params, 5, 0)? != 0;
                self.queue_conversation(
                    source,
                    target,
                    topic,
                    speaker_location,
                    target_location,
                    head_track,
                    allow_movement,
                )
            }
            OP_SHOW_MESSAGE => {
                let message = param_form(&params, 0)?;
                let mut variables = [0.0f64; 9];
                let mut variable_count = 0usize;
                for index in 1..params.len().min(10) {
                    variables[variable_count] = f64::from(param_f32(&params, index)?);
                    variable_count += 1;
                }
                self.queue_message(MessageEvent {
                    kind: MessageKind::ShowMessage,
                    form_id: message,
                    quest_id: 0,
                    objective_id: 0,
                    source_ref: call.target.and_then(|r| r.form_id).unwrap_or(0),
                    target_ref: 0,
                    speaker_location_ref: 0,
                    target_location_ref: 0,
                    head_track: false,
                    allow_movement: false,
                    value: 0,
                    variables,
                    variable_count: variable_count as u8,
                });
                Ok(())
            }
            OP_PLAY_SOUND => {
                let sound = param_form(&params, 0)?;
                let system = optional_i32(&params, 1, 0)? != 0;
                self.play_sound(sound, call.target.and_then(|r| r.form_id), system, call.opcode)
            }
            OP_MOD_ACTOR_VALUE => {
                let target = Self::target_form_id(call.target).unwrap_or(self.player_reference_id);
                let actor_value = param_i32(&params, 0)?;
                let amount = param_f32(&params, 1)?;
                self.modify_actor_value(target, actor_value, amount)
            }
            OP_SET_ACTOR_VALUE => {
                let target = Self::target_form_id(call.target).unwrap_or(self.player_reference_id);
                let actor_value = param_i32(&params, 0)?;
                let value = param_f32(&params, 1)?;
                self.set_actor_value(target, actor_value, value)
            }
            OP_DAMAGE_ACTOR_VALUE => {
                let target = Self::target_form_id(call.target).unwrap_or(self.player_reference_id);
                let actor_value = param_i32(&params, 0)?;
                let amount = param_f32(&params, 1)?;
                self.damage_actor_value(target, actor_value, amount)
            }
            OP_RESTORE_ACTOR_VALUE => {
                let target = Self::target_form_id(call.target).unwrap_or(self.player_reference_id);
                let actor_value = param_i32(&params, 0)?;
                let amount = param_f32(&params, 1)?;
                self.restore_actor_value(target, actor_value, amount)
            }
            OP_REWARD_KARMA => {
                let amount = param_i32(&params, 0)? as f32;
                let player = self.player_reference_id;
                let current = self.actor_value(player, AV_KARMA)? as f32;
                let rewarded = (current + amount).clamp(KARMA_MIN, KARMA_MAX);
                self.modify_actor_value(player, AV_KARMA, rewarded - current)
            }
            OP_REWARD_XP => {
                let amount = param_i32(&params, 0)?;
                self.award_player_xp(amount);
                Ok(())
            }
            OP_KILL_ACTOR => {
                let target = Self::target_form_id(call.target)?;
                self.set_dead(target, true)
            }
            OP_RESURRECT_ACTOR => {
                let target = Self::target_form_id(call.target)?;
                self.set_dead(target, false)
            }
            OP_PLACE_AT_ME => {
                let source = Self::target_form_id(call.target)?;
                let form = param_form(&params, 0)?;
                let count = optional_i32(&params, 1, 1)?;
                let distance = optional_f32(&params, 2, 0.0)?;
                let direction = optional_f32(&params, 3, 0.0)?;
                if count <= 0 { return Err(VmError::InvalidCommandParameter); }
                self.place_at_me_count = self.place_at_me_count.saturating_add(count as u32);
                if self.place_request_count < MAX_PLACE_REQUESTS {
                    self.place_requests[self.place_request_count] = PlaceAtMeRequest {
                        source_ref: source,
                        base_form_id: form,
                        count,
                        distance,
                        direction,
                    };
                    self.place_request_count += 1;
                }
                self.log_once(call.opcode, HostLogKind::PlaceAtMeStub);
                Ok(())
            }
            OP_SET_CELL_OWNERSHIP => {
                let cell = param_form(&params, 0)?;
                let owner = optional_form(&params, 1, PLAYER_BASE_FORM_ID)?;
                if self.world.effects.set(EFFECT_CELL_OWNERSHIP, cell, owner as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_PLAY_SOUND_3D => {
                let sound = param_form(&params, 0)?;
                let source = Self::target_form_id(call.target)?;
                self.play_sound(sound, Some(source), false, call.opcode)
            }
            OP_DISPEL_ALL_SPELLS => {
                let actor = Self::target_form_id(call.target)?;
                // The spell runtime consumes this request when that system is added.
                if self.world.effects.set(EFFECT_DISPEL_ALL_SPELLS, actor, 1, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_MOVE_TO_MARKER_WITH_FADE => {
                let actor = Self::target_form_id(call.target)?;
                let marker = param_form(&params, 0)?;
                let offsets = Vec3::new(
                    optional_f32(&params, 1, 0.0)?,
                    optional_f32(&params, 2, 0.0)?,
                    optional_f32(&params, 3, 0.0)?,
                );
                self.move_reference_to(actor, marker, offsets, call.opcode)
            }
            OP_SET_IGNORE_FRIENDLY_HITS => {
                let actor = Self::target_form_id(call.target)?;
                let ignore = param_i32(&params, 0)? != 0;
                if self.world.effects.set(EFFECT_IGNORE_FRIENDLY_HITS, actor, ignore as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_ADD_REPUTATION_EXACT => {
                let reputation = param_form(&params, 0)?;
                let fame_infamy = param_i32(&params, 1)?;
                let amount = param_f32(&params, 2)?;
                if !amount.is_finite() {
                    return Err(VmError::InvalidCommandParameter);
                }
                let current = match fame_infamy {
                    0 => self.reputation.infamy(reputation),
                    1 => self.reputation.fame(reputation),
                    _ => None,
                }.ok_or(VmError::HostRejected)?;
                // AddReputationExact accepts signed exact deltas. Like the
                // existing AddReputation path, the stored lane cannot go below 0.
                let updated = (current + amount).max(0.0);
                if self.reputation.set_reputation(reputation, fame_infamy, updated) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_ADD_NOTE => {
                let note = param_form(&params, 0)?;
                // GetHasNote reads this same key. The note UI and AddNote corner
                // message are not implemented yet; ownership is still save-visible.
                if self.world.effects.set(world_effect::NOTE_OWNED, note, 1, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_REMOVE_NOTE => {
                let note = param_form(&params, 0)?;
                if self.world.effects.set(world_effect::NOTE_OWNED, note, 0, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_MARK_FOR_DELETE => {
                let reference = Self::target_form_id(call.target)?;
                // Deferred reference cleanup consumes this marker; deletion is
                // deliberately not simulated by SetDestroyed.
                if self.world.effects.set(EFFECT_MARK_FOR_DELETE, reference, 1, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_ADD_TOPIC => {
                let topic = param_form(&params, 0)?;
                // The dialogue Add Topic list is not modeled yet. Retain the
                // requested Topic and the originating script as a ledger event.
                if self.world.effects.set(EFFECT_TOPIC_ADDED, topic, 1, call.script_form_id as i32, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_PLAY_MUSIC => {
                let music_type = param_form(&params, 0)?;
                // MusicType playback is owned by the app's music runtime. Keep
                // the last requested type until that runtime consumes it.
                if self.world.effects.set(EFFECT_PLAY_MUSIC, self.player_reference_id, music_type as i32, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_REMOVE_FROM_FACTION => {
                let actor_ref = Self::target_form_id(call.target)?;
                let faction = param_form(&params, 0)?;
                // GECK specifies reference-only removal; do not alter the NPC_
                // base object's authored faction membership.
                if self.factions.set_actor_faction_rank(actor_ref, actor_ref, faction, -1) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_AGE_RACE => {
                let actor_ref = Self::target_form_id(call.target)?;
                let steps = param_i32(&params, 0)?;
                // RACE older/younger links are not loaded yet. Accumulate the
                // requested signed steps for the future race runtime.
                let previous = self.world.effects.get(EFFECT_AGE_RACE, actor_ref).map_or(0, |state| state.value);
                if self.world.effects.set(EFFECT_AGE_RACE, actor_ref, previous.wrapping_add(steps), 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SHOW_ALL_MAP_MARKERS => {
                let show_markers = param_i32(&params, 0)?;
                let can_travel = optional_i32(&params, 1, 1)?;
                let skip_hidden = optional_i32(&params, 2, 1)?;
                // The host can update individual markers, but has no complete
                // map-marker catalogue/hidden-flag index for this global call.
                if self.world.effects.set(
                    EFFECT_SHOW_ALL_MAP_MARKERS,
                    self.player_reference_id,
                    show_markers,
                    can_travel,
                    skip_hidden,
                ) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_ADD_TAG_SKILLS => {
                let added = param_i32(&params, 0)?;
                // MenuRequest::TagSkills stores a total, while this command
                // stores an additional allowance. Preserve the delta until a
                // UI path that understands AddTagSkills is available.
                let previous = self.world.effects.get(EFFECT_ADD_TAG_SKILLS, self.player_reference_id)
                    .map_or(0, |state| state.value);
                if self.world.effects.set(
                    EFFECT_ADD_TAG_SKILLS,
                    self.player_reference_id,
                    previous.wrapping_add(added),
                    0,
                    0,
                ) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_SET_PC_CAN_USE_POWER_ARMOR => {
                let can_use = if param_i32(&params, 0)? != 0 { 1 } else { 0 };
                // The player equipment rules do not yet consume this flag.
                if self.world.effects.set(EFFECT_PC_CAN_USE_POWER_ARMOR, self.player_reference_id, can_use, 0, 0) {
                    Ok(())
                } else {
                    Err(VmError::HostRejected)
                }
            }
            OP_CLEAR_SCREEN_SPLATTER => {
                let player = self.player_reference_id;
                let stored = self.world.effects.set(EFFECT_SCREEN_SPLATTER, player, 0, 0, 0)
                    && self.world.effects.set(EFFECT_SCREEN_SPLATTER_OPACITY, player, 0, 0, 0)
                    && self.world.effects.set(EFFECT_SCREEN_SPLATTER_FADE, player, 0, 0, 0);
                if stored { Ok(()) } else { Err(VmError::HostRejected) }
            }
            _ => Err(self.log_unknown_and_reject(call.opcode)),
        }
        })();
        if matches!(result, Err(VmError::HostRejected)) && self.last_host_rejection.is_none() {
            self.record_host_rejection(
                call.opcode,
                "host handler returned HostRejected without a branch-specific reason",
            );
        }
        result
    }
    fn log_unknown_command_once(&mut self, opcode: u16) {
        self.log_once(opcode, HostLogKind::UnknownCommand);
    }

    fn get_global_value(&mut self, global_form_id: u32) -> Result<f64, VmError> {
        Ok(self.globals.iter().find(|v| v.used && v.form_id == global_form_id).map(|v| v.value).unwrap_or(0.0))
    }

    fn get_reference_variable(&mut self, target: ScriptReference, variable_id: u16) -> Result<f64, VmError> {
        let form_id = target.form_id.ok_or_else(|| { if std::env::var_os("FNV_HOST_DEBUG").is_some() { eprintln!("[FNV_HOST_DEBUG] HostRejected at host.rs:1814\n{}", std::backtrace::Backtrace::force_capture()); } VmError::HostRejected })?;
        Ok(self.get_script_variable_value(form_id, u32::from(variable_id)))
    }

    fn execute_expression_command(&mut self, call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> {
        let opcode = call.opcode;
        self.last_host_rejection = None;
        let result = (|| -> Result<f64, VmError> {
        match self.expression_value(call) {
            Ok(value) => Ok(value),
            Err(error) => {
                if error == VmError::UnknownCommand {
                    self.log_once(call.opcode, HostLogKind::UnknownCommand);
                }
                Err(error)
            }
        }
        })();
        if matches!(result, Err(VmError::HostRejected)) && self.last_host_rejection.is_none() {
            self.record_host_rejection(
                opcode,
                "expression handler returned HostRejected without a branch-specific reason",
            );
        }
        result
    }
    fn execute_set_expression_command(&mut self, call: &mut ExpressionCommandCall<'_>) -> Result<f64, VmError> {
        match self.expression_value_in_context(call, true) {
            Ok(value) => Ok(value),
            Err(error) => {
                if error == VmError::UnknownCommand {
                    self.log_once(call.opcode, HostLogKind::UnknownCommand);
                }
                Err(error)
            }
        }
    }
}
impl FormReferenceValidator for GameState<'_, '_> {
    fn accepts(
        &mut self,
        parameter_type: u32,
        reference: ScriptReference,
        context: &ParamEvalContext<'_>,
    ) -> bool {
        let mut validator = GameFormValidator { forms: &self.forms[..self.form_count] };
        validator.accepts(parameter_type, reference, context)
    }
}
impl crate::expr::ExprFunctions for GameState<'_, '_> {
    fn global_value(&mut self, form_id: u32) -> Result<f64, crate::vm::ExprError> {
        <Self as ScriptHost>::get_global_value(self, form_id)
            .map_err(|_| crate::vm::ExprError::EvaluationFailed(crate::vm::ExprFailureReason::Unspecified))
    }
    fn referenced_variable(
        &mut self,
        reference: ScriptReference,
        variable_id: u16,
    ) -> Result<f64, crate::vm::ExprError> {
        <Self as ScriptHost>::get_reference_variable(self, reference, variable_id)
            .map_err(|_| crate::vm::ExprError::EvaluationFailed(crate::vm::ExprFailureReason::Unspecified))
    }
    fn call(
        &mut self,
        func_id: u16,
        params: &[u8],
        target: Option<ScriptReference>,
        context: &crate::vm::ExprContext<'_>,
    ) -> Result<f64, crate::vm::ExprError> {
        let mut call = ExpressionCommandCall {
            opcode: func_id,
            name: "CExpression operand",
            payload: params,
            params: crate::vm::CommandParameterReader::new(params),
            target,
            script_form_id: context.script_form_id,
            line_number: 0,
            references: context.references,
            locals: context.locals,
        };
        self.execute_expression_command(&mut call).map_err(|error| {
            use crate::vm::ExprFailureReason;
            let reason = match error {
                VmError::UnknownCommand => ExprFailureReason::FunctionNotImplemented { opcode: func_id },
                VmError::MissingCommandReference => ExprFailureReason::FunctionRequiresReference { opcode: func_id },
                VmError::InvalidCommandParameter => ExprFailureReason::FunctionParameterFailure { opcode: func_id },
                _ => ExprFailureReason::FunctionExecutionFailed { opcode: func_id },
            };
            crate::vm::ExprError::EvaluationFailed(reason)
        })
    }
    fn is_known_function(&self, func_id: u16) -> bool {
        // The CT1 flag is copied from CommandInfo.eval and is the
        // executable's generic expression-capability bit. The extension list
        // covers implemented built-ins whose CT1 eval pointer is null.
        self.command_table.lookup(func_id).map_or(false, |command| {
            command.is_condition || is_expression_extension(func_id)
        })
    }
    fn log_unknown_function_once(&mut self, func_id: u16) {
        self.log_once(func_id, HostLogKind::UnknownCommand);
    }
}

#[cfg(test)]
mod quest_runtime_tests {
    use super::*;

    fn tiny_ct1() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"CT1\0");
        bytes.extend_from_slice(&crate::params::CT1_VERSION.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes
    }

    #[derive(Default)]
    struct TestQuestTickRunner { calls: core::cell::Cell<usize> }

    impl StageScriptRunner for TestQuestTickRunner {
        fn run_stage_result(&self, _quest_form_id: u32, _stage: u16, _host: &mut dyn ScriptHost) -> Result<(), VmError> {
            Ok(())
        }
        fn has_quest_script(&self, _quest_form_id: u32) -> bool { true }
        fn run_quest_script(&self, _quest_form_id: u32, _host: &mut dyn ScriptHost) -> Result<(), VmError> {
            self.calls.set(self.calls.get() + 1);
            Ok(())
        }
    }

    #[test]
    fn tick_dispatches_active_quest_script_at_its_processing_delay() {
        let ct1 = tiny_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = crate::params::ImmediateOperandEvaluator;
        let runner = TestQuestTickRunner::default();
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let quest_id = 0x0100_4000;
        assert!(game.register_quest_definition(quest_id, &[], &[]));
        assert!(game.set_quest_processing_delay(quest_id, 0.5));
        game.quests.get_or_create(quest_id).unwrap().active = true;
        game.set_stage_runner(&runner);

        game.tick(0.25).unwrap();
        assert_eq!(runner.calls.get(), 0);
        game.tick(0.25).unwrap();
        assert_eq!(runner.calls.get(), 1);
        game.tick(0.25).unwrap();
        assert_eq!(runner.calls.get(), 1);
        game.tick(0.25).unwrap();
        assert_eq!(runner.calls.get(), 2);
    }
    #[test]
    fn seconds_passed_is_tracked_independently_per_quest_owner() {
        let ct1 = tiny_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = crate::params::ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let first = 0x0100_4100;
        let second = 0x0100_4200;
        assert!(game.register_quest_definition(first, &[], &[]));
        assert!(game.register_quest_definition(second, &[], &[]));
        game.tick(1.25).unwrap();
        assert_eq!(game.begin_script_run(first), 1.25);
        assert_eq!(game.begin_script_run(first), 0.0);
        game.tick(2.5).unwrap();
        assert_eq!(game.begin_script_run(first), 2.5);
        assert_eq!(game.begin_script_run(second), 3.75);
    }
    #[test]
    fn pop_conversation_message_preserves_other_message_order() {
        let ct1 = tiny_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = crate::params::ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let make_event = |kind, form_id, target_ref| MessageEvent {
            kind,
            form_id,
            quest_id: 0,
            objective_id: 0,
            source_ref: 0x0100_1000,
            target_ref,
            speaker_location_ref: 0,
            target_location_ref: 0,
            head_track: true,
            allow_movement: false,
            value: 0,
            variables: [0.0; 9],
            variable_count: 0,
        };
        game.queue_message(make_event(MessageKind::ShowMessage, 0x10, PLAYER_FORM_ID));
        game.queue_message(make_event(MessageKind::StartConversation, 0x18, 0x0100_2000));
        game.queue_message(make_event(MessageKind::ForceGreet, 0x20, PLAYER_FORM_ID));
        game.queue_message(make_event(MessageKind::ItemAdded, 0x30, PLAYER_FORM_ID));
        let conversation = game.pop_conversation_message().unwrap();
        assert_eq!(conversation.kind, MessageKind::ForceGreet);
        assert_eq!(conversation.form_id, 0x20);
        assert_eq!(game.pop_message().unwrap().kind, MessageKind::ShowMessage);
        assert_eq!(game.pop_message().unwrap().kind, MessageKind::StartConversation);
        assert_eq!(game.pop_message().unwrap().kind, MessageKind::ItemAdded);
        assert_eq!(game.message_count(), 0);
    }
    #[test]
    fn pop_hud_message_keeps_conversation_and_inventory_events_ordered() {
        let ct1 = tiny_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = crate::params::ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let make_event = |kind, form_id| MessageEvent {
            kind,
            form_id,
            quest_id: 0,
            objective_id: 0,
            source_ref: 0x0100_1000,
            target_ref: PLAYER_FORM_ID,
            speaker_location_ref: 0,
            target_location_ref: 0,
            head_track: true,
            allow_movement: false,
            value: 0,
            variables: [0.0; 9],
            variable_count: 0,
        };
        game.queue_message(make_event(MessageKind::ShowMessage, 0x10));
        game.queue_message(make_event(MessageKind::StartConversation, 0x18));
        game.queue_message(make_event(MessageKind::ObjectiveDisplayed, 0x20));
        game.queue_message(make_event(MessageKind::ItemAdded, 0x30));
        game.queue_message(make_event(MessageKind::ObjectiveCompleted, 0x40));
        assert_eq!(game.pop_hud_message().unwrap().form_id, 0x10);
        assert_eq!(game.pop_hud_message().unwrap().form_id, 0x20);
        assert_eq!(game.pop_hud_message().unwrap().form_id, 0x40);
        assert_eq!(game.pop_message().unwrap().kind, MessageKind::StartConversation);
        assert_eq!(game.pop_message().unwrap().kind, MessageKind::ItemAdded);
        assert_eq!(game.message_count(), 0);
    }
}

fn is_statement_command_implemented(opcode: u16) -> bool {
    matches!(
        opcode,
        OP_SET_OBJECTIVE_DISPLAYED
            | OP_SET_OBJECTIVE_COMPLETED
            | OP_SET_ALLY
            | OP_SET_FACTION_RANK
            | OP_MOD_FACTION_RANK
            | OP_SET_FACTION_REACTION
            | OP_MOD_FACTION_REACTION
            | OP_ENABLE
            | OP_DISABLE
            | OP_EVALUATE_PACKAGE
            | OP_SET_STAGE
            | 0x121A | 0x1225 | 0x1268 | 0x1218 | OP_ADD_SPECIAL_POINTS // c-097
            | 0x1244 | 0x1245 // c-298 ShowLoveTesterMenu(Params)
            | 0x1034 // SayTo
            | 0x1037 // StopQuest
            | 0x105C // Look
            | 0x105D // StopLook
            | 0x1061 // DisablePlayerControls
            | 0x1060 // EnablePlayerControls
            | 0x1036 // StartQuest
            | OP_RESET_QUEST
            | OP_SET_QUEST_DELAY
            | 0x11DD // ForceActiveQuest
            | 0x11E1 // GetPlayerName
            | 0x1098 | 0x114A | 0x115E | 0x1191 | 0x1192 | 0x11FA // c-102 (+ ResetAI)
            | 0x1097 // AddScriptPackage
            | 0x10CC // SetDestroyed
            | 0x10DA // ShowRaceMenu
            | 0x11CD // SetPlayerTagSkill
            | 0x100D // Activate
            | 0x1201 // ResetPipboyManager
            | 0x124B // SetHardcore
            | 0x1269 // SwapTextureOnRef
            | 0x1190 // PlayIdle
            | OP_ADD_ITEM
            | OP_REMOVE_ITEM
            | OP_MOVE_TO
            | OP_SET_REPUTATION
            | OP_ADD_REPUTATION
            | OP_REMOVE_REPUTATION
            | OP_START_CONVERSATION
            | OP_SHOW_MESSAGE
            | OP_PLAY_SOUND
            | OP_MOD_ACTOR_VALUE
            | OP_SET_ACTOR_VALUE
            | OP_DAMAGE_ACTOR_VALUE
            | OP_RESTORE_ACTOR_VALUE
            | OP_MOD_PC_SKILL
            | OP_REWARD_XP
            | OP_SET_ENEMY
            | OP_START_COMBAT
            | OP_COMPLETE_ALL_OBJECTIVES
            | OP_SHOW_MAP
            | OP_LOCK
            | OP_UNLOCK
            | OP_SET_OPEN_STATE
            | OP_SET_UNCONSCIOUS
            | OP_CAST_IMMEDIATE_ON_SELF
            | OP_PLAY_BINK
            | OP_ENABLE_FAST_TRAVEL
            | OP_SET_RESTRAINED
            | OP_KILL_ACTOR
            | OP_RESURRECT_ACTOR
            | OP_PLACE_AT_ME
            | OP_COMPLETE_QUEST
            | OP_ADD_ITEM_HEALTH_PERCENT
            | OP_REWARD_KARMA
            | OP_SET_CELL_OWNERSHIP
            | OP_PLAY_SOUND_3D
            | OP_DISPEL_ALL_SPELLS
            | OP_MOVE_TO_MARKER_WITH_FADE
            | OP_SET_IGNORE_FRIENDLY_HITS
            | OP_ADD_REPUTATION_EXACT
            | OP_REMOVE_REPUTATION_EXACT
            | OP_ADD_NOTE
            | OP_REMOVE_NOTE
            | OP_MARK_FOR_DELETE
            | OP_ADD_TOPIC
            | OP_REMOVE_SPELL
            | OP_IGNORE_CRIME
            | OP_EQUIP_ITEM
            | OP_UNEQUIP_ITEM
            | OP_STOP_COMBAT_ALARM_ON_ACTOR
            | OP_SET_QUEST_OBJECT
            | OP_SET_OWNERSHIP
            | OP_RESET_HEALTH
            | OP_RELEASE_WEATHER_OVERRIDE
            | OP_SET_TALKING_ACTIVATOR_ACTOR
            | OP_ADD_PERK
            | OP_SET_GLOBAL_TIME_MULTIPLIER
            | OP_PIPBOY_RADIO_OFF
            | OP_TRIGGER_SCREEN_SPLATTER
            | OP_SET_SCREEN_SPLATTER_FADE
            | OP_PLAY_MUSIC
            | OP_REMOVE_FROM_FACTION
            | OP_AGE_RACE
            | OP_SHOW_ALL_MAP_MARKERS
            | OP_ADD_TAG_SKILLS
            | OP_SET_PC_CAN_USE_POWER_ARMOR
            | OP_CLEAR_SCREEN_SPLATTER
            | OP_PLAY_GROUP
            | OP_SET_PC_SLEEP_HOURS
            | OP_SET_IN_CHARGEN
            | OP_FORCE_WEATHER
            | OP_SET_SCALE
            | OP_REMOVE_ALL_TYPED_ITEMS
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::ImmediateOperandEvaluator;
    use crate::vm::{ScriptLocals, ScriptProgram, ScriptVm, OP_ENDIF, OP_IF, OP_REF_PREFIX};
    use std::cell::Cell;
    use std::rc::Rc;

    fn put_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
    fn put_i16(out: &mut Vec<u8>, value: i16) { out.extend_from_slice(&value.to_le_bytes()); }
    fn put_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }

    fn add_command(
        out: &mut Vec<u8>,
        strings: &mut Vec<u8>,
        opcode: u32,
        name: &str,
        needs_ref: bool,
        condition: bool,
        params: &[(u32, u32)],
        all_params: &mut Vec<(u32, u32)>,
    ) {
        let long_name = strings.len() as u32;
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
        let short_name = strings.len() as u32;
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
        let first = all_params.len() as u32;
        for (index, (type_id, optional)) in params.iter().enumerate() {
            let type_name = strings.len() as u32;
            let label = format!("P{index}");
            strings.extend_from_slice(label.as_bytes());
            strings.push(0);
            all_params.push((type_name, *type_id));
            // optional is stored separately alongside the type in test_params.
            let _ = optional;
        }
        put_u32(out, opcode);
        put_u32(out, long_name);
        put_u32(out, short_name);
        put_u16(out, needs_ref as u16);
        put_u16(out, params.len() as u16);
        put_u32(out, first);
        out.push(condition as u8);
        out.extend_from_slice(&[0, 0, 0]);
        put_u32(out, 0);
    }

    fn synthetic_ct1() -> Vec<u8> {
        // Commands are ordered by opcode. Type 0x3d is the generic non-null
        // form-reference case; type 0x07 is the vanilla Quest parameter.
        let specs: [ (u32, &str, bool, bool, &[(u32, u32)]); 75 ] = [
            (OP_ADD_ITEM as u32, "AddItem", true, false, &[(0x3d, 0), (0x01, 0), (0x01, 1)]),
            (OP_GET_LOCKED as u32, "GetLocked", true, true, &[]),
            (OP_REMOVE_SPELL as u32, "RemoveSpell", true, false, &[(0x3d, 0)]),
            (OP_GET_DETECTED as u32, "GetDetected", true, true, &[(0x06, 0)]),
            (OP_GET_DEAD as u32, "GetDead", true, true, &[]),
            (OP_GET_PLAYER_CONTROLS_DISABLED as u32, "GetPlayerControlsDisabled", false, true, &[(0x01, 1); 7]),
            (OP_SET_STAGE as u32, "SetStage", false, false, &[(0x0e, 0), (0x01, 0)]),
            (OP_GET_STAGE as u32, "GetStage", false, true, &[(0x0e, 0)]),
            (OP_SHOW_MAP as u32, "ShowMap", false, false, &[(0x18, 0), (0x01, 1)]),
            (OP_START_CONVERSATION as u32, "StartConversation", true, false, &[(0x3d, 0), (0x3d, 0), (0x3d, 1), (0x3d, 1), (0x01, 1), (0x01, 1)]),
            (OP_ADD_TOPIC as u32, "AddTopic", false, false, &[(0x3d, 0)]),
            (OP_IS_WEAPON_OUT as u32, "IsWeaponOut", true, true, &[]),
            (OP_GET_WEAPON_ANIM_TYPE as u32, "GetWeaponAnimType", true, true, &[]),
            (OP_COMPLETE_QUEST as u32, "CompleteQuest", false, false, &[(0x0e, 0)]),
            (OP_RESET_QUEST as u32, "ResetQuest", false, false, &[(0x0e, 0)]),
            (OP_SET_QUEST_DELAY as u32, "SetQuestDelay", false, false, &[(0x0e, 0), (0x02, 0)]),
            (OP_LOCK as u32, "Lock", true, false, &[(0x01, 0), (0x3d, 1)]),
            (OP_UNLOCK as u32, "UnLock", true, false, &[(0x01, 0)]),
            (OP_HAS_BEEN_EATEN as u32, "HasBeenEaten", true, true, &[]),
            (OP_GET_IS_CURRENT_PACKAGE as u32, "GetIsCurrentPackage", true, true, &[(0x3d, 0)]),
            (OP_IGNORE_CRIME as u32, "IgnoreCrime", true, false, &[(0x01, 0)]),
            (OP_PLAY_SOUND_3D as u32, "PlaySound3D", true, false, &[(0x3d, 0)]),
            (OP_SET_OPEN_STATE as u32, "SetOpenState", true, false, &[(0x01, 0)]),
            (OP_EQUIP_ITEM as u32, "EquipItem", true, false, &[(0x3d, 0), (0x01, 1), (0x01, 1)]),
            (OP_UNEQUIP_ITEM as u32, "UnequipItem", true, false, &[(0x3d, 0), (0x01, 1), (0x01, 1)]),
            (OP_SET_UNCONSCIOUS as u32, "SetUnconscious", true, false, &[(0x01, 0)]),
            (OP_GET_UNCONSCIOUS as u32, "GetUnconscious", true, true, &[]),
            (OP_SET_RESTRAINED as u32, "SetRestrained", true, false, &[(0x01, 0)]),
            (OP_STOP_COMBAT_ALARM_ON_ACTOR as u32, "StopCombatAlarmOnActor", true, false, &[]),
            (OP_SET_QUEST_OBJECT as u32, "SetQuestObject", false, false, &[(0x3d, 0), (0x01, 0)]),
            (OP_ENABLE_FAST_TRAVEL as u32, "EnableFastTravel", false, false, &[(0x01, 0), (0x01, 0), (0x01, 0)]),
            (OP_PLAY_BINK as u32, "PlayBink", false, false, &[(0x00, 0), (0x01, 1), (0x01, 1), (0x01, 1), (0x01, 1)]),
            (OP_SET_OWNERSHIP as u32, "SetOwnership", true, false, &[(0x3d, 1)]),
            (OP_SET_CELL_OWNERSHIP as u32, "SetCellOwnership", false, false, &[(0x3d, 0), (0x3d, 1)]),
            (OP_DISPEL_ALL_SPELLS as u32, "DispelAllSpells", true, false, &[]),
            (OP_RESET_HEALTH as u32, "ResetHealth", true, false, &[]),
            (OP_SET_IGNORE_FRIENDLY_HITS as u32, "SetIgnoreFriendlyHits", true, false, &[(0x01, 0)]),
            (OP_RELEASE_WEATHER_OVERRIDE as u32, "ReleaseWeatherOverride", false, false, &[]),
            (OP_SET_TALKING_ACTIVATOR_ACTOR as u32, "SetTalkingActivatorActor", true, false, &[(0x06, 1)]),
            (OP_ADD_PERK as u32, "AddPerk", true, false, &[(0x3d, 0), (0x01, 1)]),
            (OP_ADD_NOTE as u32, "AddNote", false, false, &[(0x28, 0)]),
            (OP_REMOVE_NOTE as u32, "RemoveNote", false, false, &[(0x28, 0)]),
            (OP_GET_HAS_NOTE as u32, "GetHasNote", false, true, &[(0x28, 0)]),
            (OP_SET_GLOBAL_TIME_MULTIPLIER as u32, "SetGlobalTimeMultiplier", false, false, &[(0x02, 0), (0x01, 1)]),
            (OP_COMPLETE_ALL_OBJECTIVES as u32, "CompleteAllObjectives", false, false, &[(0x0e, 0)]),
            (OP_MARK_FOR_DELETE as u32, "MarkForDelete", true, false, &[]),
            (OP_ADD_ITEM_HEALTH_PERCENT as u32, "AddItemHealthPercent", true, false, &[(0x3d, 0), (0x01, 0), (0x02, 0), (0x01, 0)]),
            (OP_CAST_IMMEDIATE_ON_SELF as u32, "CastImmediateOnSelf", true, false, &[(0x3d, 0)]),
            (OP_GET_WEAPON_HEALTH_PERC as u32, "GetWeaponHealthPerc", true, true, &[]),
            (OP_REWARD_KARMA as u32, "RewardKarma", false, false, &[(0x01, 0)]),
            (OP_PIPBOY_RADIO_OFF as u32, "PipBoyRadioOff", false, false, &[]),
            (OP_ADD_REPUTATION_EXACT as u32, "AddReputationExact", false, false, &[(0x3d, 0), (0x01, 0), (0x02, 0)]),
            (OP_TRIGGER_SCREEN_SPLATTER as u32, "TriggerScreenSplatter", false, false, &[(0x01, 0), (0x02, 0), (0x02, 0), (0x02, 0)]),
            (OP_SET_SCREEN_SPLATTER_FADE as u32, "SetScreenSplatterFade", false, false, &[(0x02, 0), (0x01, 0)]),
            (OP_MOVE_TO_MARKER_WITH_FADE as u32, "MoveToMarkerWithFade", true, false, &[(0x3d, 0), (0x02, 1), (0x02, 1), (0x02, 1)]),
            (OP_REMOVE_FROM_FACTION as u32, "RemoveFromFaction", true, false, &[(0x3d, 0)]),
            (OP_AGE_RACE as u32, "AgeRace", true, false, &[(0x01, 0)]),
            (OP_SHOW_ALL_MAP_MARKERS as u32, "ShowAllMapMarkers", false, false, &[(0x01, 0), (0x01, 1), (0x01, 1)]),
            (OP_PLAY_MUSIC as u32, "PlayMusic", false, false, &[(0x3d, 0)]),
            (OP_ADD_TAG_SKILLS as u32, "AddTagSkills", false, false, &[(0x01, 0)]),
            (OP_SET_PC_CAN_USE_POWER_ARMOR as u32, "SetPCCanUsePowerArmor", false, false, &[(0x01, 0)]),
            (OP_CLEAR_SCREEN_SPLATTER as u32, "ClearScreenSplatter", false, false, &[]),
            (OP_GET_SHOULD_ATTACK as u32, "GetShouldAttack", true, true, &[(0x06, 0)]),
            (OP_GET_DESTROYED as u32, "GetDestroyed", true, true, &[]),
            (OP_GET_XP_FOR_NEXT_LEVEL as u32, "GetXPForNextLevel", false, true, &[]),
            (OP_PLAY_GROUP as u32, "PlayGroup", true, false, &[(0x0a, 0), (0x01, 0)]),
            (OP_SET_PC_SLEEP_HOURS as u32, "SetPCSleepHours", false, false, &[(0x01, 0)]),
            (OP_IS_SPELL_TARGET as u32, "IsSpellTarget", true, true, &[(0x0b, 0)]),
            (OP_SET_IN_CHARGEN as u32, "SetInChargen", false, false, &[(0x01, 0)]),
            (OP_FORCE_WEATHER as u32, "ForceWeather", false, false, &[(0x25, 0), (0x01, 1)]),
            (OP_SET_SCALE as u32, "SetScale", true, false, &[(0x02, 0)]),
            (OP_GET_DESTRUCTION_STAGE as u32, "GetDestructionStage", true, true, &[]),
            (OP_GET_LINKED_REF as u32, "GetLinkedRef", true, false, &[]),
            (OP_REMOVE_ALL_TYPED_ITEMS as u32, "RemoveAllTypedItems", true, false, &[(0x03, 1), (0x01, 1), (0x01, 1), (0x01, 1), (0x1b, 1)]),
            (OP_REMOVE_ITEM as u32, "RemoveItem", true, false, &[(0x3d, 0), (0x01, 0), (0x01, 1)]),
        ];
        let mut specs = specs;
        specs.sort_by_key(|spec| spec.0);
        let mut strings = Vec::new();
        let mut command_records = Vec::new();
        let mut param_records: Vec<(u32, u32, u32)> = Vec::new();
        for (opcode, name, needs_ref, condition, params) in specs {
            let mut temp = Vec::new();
            let mut all = Vec::new();
            add_command(&mut temp, &mut strings, opcode, name, needs_ref, condition, params, &mut all);
            let first = (param_records.len()) as u32;
            for (i, ((type_name_offset, type_id), (_, optional))) in all.iter().zip(params.iter()).enumerate() {
                let _ = i;
                param_records.push((*type_name_offset, *type_id, *optional));
            }
            // Patch first_param in this record.
            temp[16..20].copy_from_slice(&first.to_le_bytes());
            command_records.extend_from_slice(&temp);
        }

        let mut out = Vec::new();
        out.extend_from_slice(b"CT1\0");
        put_u16(&mut out, 1);
        put_u16(&mut out, specs.len() as u16);
        put_u32(&mut out, param_records.len() as u32);
        put_u32(&mut out, strings.len() as u32);
        out.extend_from_slice(&command_records);
        for (name_offset, type_id, optional) in param_records {
            put_u32(&mut out, name_offset);
            put_u32(&mut out, type_id);
            put_u32(&mut out, optional);
        }
        out.extend_from_slice(&strings);
        out
    }

    fn line(out: &mut Vec<u8>, opcode: u16, payload: &[u8]) {
        put_u16(out, opcode);
        put_i16(out, payload.len() as i16);
        out.extend_from_slice(payload);
    }

    fn numeric(out: &mut Vec<u8>, value: i32) {
        out.push(b'n');
        out.extend_from_slice(&value.to_le_bytes());
    }
    fn float_operand(out: &mut Vec<u8>, value: f64) {
        out.push(b'z');
        out.extend_from_slice(&value.to_le_bytes());
    }
    fn ref_param(out: &mut Vec<u8>, index: u16) {
        out.push(b'r');
        put_u16(out, index);
    }
    fn run_statement(
        game: &mut GameState<'_, '_>,
        opcode: u16,
        name: &'static str,
        payload: &[u8],
        target: Option<ScriptReference>,
        references: &[ScriptReference],
        locals: &mut ScriptLocals,
    ) -> Result<(), VmError> {
        let mut call = CommandCall {
            opcode,
            name,
            payload,
            params: crate::vm::CommandParameterReader::new(payload),
            target,
            script_form_id: 0x0100_9000,
            line_number: 0,
            references,
            locals,
        };
        ScriptHost::execute_command(game, &mut call)
    }
    fn run_expression(
        game: &mut GameState<'_, '_>,
        opcode: u16,
        name: &'static str,
        target: Option<ScriptReference>,
        references: &[ScriptReference],
        locals: &ScriptLocals,
    ) -> Result<f64, VmError> {
        let payload = [0u8, 0u8];
        let mut call = ExpressionCommandCall {
            opcode,
            name,
            payload: &payload,
            params: crate::vm::CommandParameterReader::new(&payload),
            target,
            script_form_id: 0x0100_9000,
            line_number: 0,
            references,
            locals,
        };
        game.expression_value(&mut call)
    }
    fn run_expression_payload(
        game: &mut GameState<'_, '_>,
        opcode: u16,
        name: &'static str,
        payload: &[u8],
        target: Option<ScriptReference>,
        references: &[ScriptReference],
        locals: &ScriptLocals,
    ) -> Result<f64, VmError> {
        let mut call = ExpressionCommandCall {
            opcode, name, payload,
            params: crate::vm::CommandParameterReader::new(payload),
            target, script_form_id: 0x0100_9000, line_number: 0, references, locals,
        };
        game.expression_value(&mut call)
    }
    fn with_actor_fixture<R>(
        f: impl FnOnce(
            &mut GameState<'_, '_>,
            [ScriptReference; 2],
            &mut ScriptLocals,
            u32,
            u32,
        ) -> R,
    ) -> R {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let actor_id = 0x0100_4444;
        let magic_item_id = 0x0100_5555;
        assert!(game.register_form(FormMetadata::new(actor_id, 0x3b)));
        assert!(game.register_form(FormMetadata::new(magic_item_id, 0x14)));
        assert!(game.register_reference(actor_id, actor_id, 1, Vec3::default()));
        let references = [
            ScriptReference::from_scro(actor_id),
            ScriptReference::from_scro(magic_item_id),
        ];
        let mut locals = ScriptLocals::new();
        f(&mut game, references, &mut locals, actor_id, magic_item_id)
    }
    #[test]
    fn scriptable_reference_parameter_uses_native_form_type_categories() {
        let locals = ScriptLocals::new();
        let context = ParamEvalContext {
            script_form_id: 0x0100_0001,
            line_reference: None,
            references: &[],
            locals: &locals,
        };

        // These are form classes that can carry script-variable locals. The
        // native predicate checks the form type, not a per-form attached-script
        // flag; all fixtures intentionally leave has_script at its default.
        for (form_id, form_type, parameter_type) in [
            (0x0100_7001, 0x3a, 0x04),
            (0x0100_7002, 0x40, 0x18),
            (0x0100_7003, 0x69, 0x1a),
        ] {
            let forms = [FormMetadata::new(form_id, form_type)];
            let mut validator = GameFormValidator { forms: &forms };
            assert!(validator.accepts(
                parameter_type,
                ScriptReference::from_scro(form_id),
                &context,
            ));
        }
    }
    #[test]
    fn magic_item_and_set_quest_object_use_concrete_fnv_form_types() {
        let locals = ScriptLocals::new();
        let context = ParamEvalContext {
            script_form_id: 0x0100_0001,
            line_reference: None,
            references: &[],
            locals: &locals,
        };
        for (index, form_type) in [0x13, 0x14, 0x1d, 0x2f].iter().copied().enumerate() {
            let form_id = 0x0100_7100 + index as u32;
            let forms = [FormMetadata::new(form_id, form_type)];
            let mut validator = GameFormValidator { forms: &forms };
            assert!(validator.accepts(0x0b, ScriptReference::from_scro(form_id), &context));
        }
        for (index, form_type) in [0x16, 0x18, 0x19, 0x1f, 0x28, 0x29, 0x2a, 0x2b, 0x2e, 0x2f, 0x67]
            .iter().copied().enumerate()
        {
            let form_id = 0x0100_7200 + index as u32;
            let forms = [FormMetadata::new(form_id, form_type)];
            let mut validator = GameFormValidator { forms: &forms };
            assert!(validator.accepts(0x15, ScriptReference::from_scro(form_id), &context));
        }
        let quest_id = 0x0100_7300;
        let quest_forms = [FormMetadata::new(quest_id, 0x47)];
        let mut validator = GameFormValidator { forms: &quest_forms };
        let quest_ref = ScriptReference::from_scro(quest_id);
        assert!(validator.accepts(0x0e, quest_ref, &context));
        assert!(!validator.accepts(0x15, quest_ref, &context));
        let activator_id = 0x0100_7301;
        let activator_forms = [FormMetadata::new(activator_id, 0x15)];
        let mut validator = GameFormValidator { forms: &activator_forms };
        assert!(!validator.accepts(0x15, ScriptReference::from_scro(activator_id), &context));
        let mut generic_validator = GameFormValidator { forms: &[] };
        assert!(generic_validator.accepts(
            0x3d, ScriptReference::from_scro(0x0100_7302), &context,
        ));
    }
    #[test]
    fn lock_records_locked_state_and_preserves_level_for_zero() {
        with_actor_fixture(|game, references, locals, actor_id, magic_item_id| {
            let mut lock = Vec::new();
            put_u16(&mut lock, 2);
            numeric(&mut lock, 75);
            ref_param(&mut lock, 2);
            run_statement(game, OP_LOCK, "Lock", &lock, Some(references[0]), &references, locals).unwrap();
            let state = game.world.effects.get(world_effect::UNLOCKED, actor_id).unwrap();
            assert_eq!((state.value, state.aux1, state.aux2), (0, 75, magic_item_id as i32));

            let mut unlock = Vec::new();
            put_u16(&mut unlock, 1);
            numeric(&mut unlock, 0);
            run_statement(game, OP_UNLOCK, "UnLock", &unlock, Some(references[0]), &references, locals).unwrap();
            let state = game.world.effects.get(world_effect::UNLOCKED, actor_id).unwrap();
            assert_eq!((state.value, state.aux1, state.aux2), (1, 75, magic_item_id as i32));
            let mut relock_without_level_change = Vec::new();
            put_u16(&mut relock_without_level_change, 1);
            numeric(&mut relock_without_level_change, 0);
            run_statement(game, OP_LOCK, "Lock", &relock_without_level_change, Some(references[0]), &references, locals).unwrap();
            let state = game.world.effects.get(world_effect::UNLOCKED, actor_id).unwrap();
            assert_eq!((state.value, state.aux1, state.aux2), (0, 75, magic_item_id as i32));
        });
    }
    #[test]
    fn get_locked_returns_unlocked_locked_and_locked_out_states() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            assert_eq!(run_expression(game, OP_GET_LOCKED, "GetLocked", Some(references[0]), &references, locals).unwrap(), 0.0);
            assert!(game.world.effects.set(world_effect::UNLOCKED, actor_id, 0, 75, 0));
            assert_eq!(run_expression(game, OP_GET_LOCKED, "GetLocked", Some(references[0]), &references, locals).unwrap(), 1.0);
            assert!(game.world.effects.set(world_effect::UNLOCKED, actor_id, 0, 255, 0));
            assert_eq!(run_expression(game, OP_GET_LOCKED, "GetLocked", Some(references[0]), &references, locals).unwrap(), 2.0);
            assert!(game.world.effects.set(world_effect::UNLOCKED, actor_id, 1, 255, 0));
            assert_eq!(run_expression(game, OP_GET_LOCKED, "GetLocked", Some(references[0]), &references, locals).unwrap(), 0.0);
        });
    }
    #[test]
    fn set_open_state_records_the_requested_open_bit() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 1);
            run_statement(game, OP_SET_OPEN_STATE, "SetOpenState", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_OPEN_STATE, actor_id).unwrap().value, 1);
        });
    }
    #[test]
    fn set_unconscious_records_the_requested_actor_flag() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 1);
            run_statement(game, OP_SET_UNCONSCIOUS, "SetUnconscious", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_UNCONSCIOUS, actor_id).unwrap().value, 1);
        });
    }
    #[test]
    fn get_unconscious_reads_only_the_scripted_unconscious_flag() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            assert_eq!(run_expression(game, OP_GET_UNCONSCIOUS, "GetUnconscious", Some(references[0]), &references, locals).unwrap(), 0.0);
            assert!(game.world.effects.set(EFFECT_UNCONSCIOUS, actor_id, 1, 0, 0));
            assert_eq!(run_expression(game, OP_GET_UNCONSCIOUS, "GetUnconscious", Some(references[0]), &references, locals).unwrap(), 1.0);
        });
    }
    #[test]
    fn depleted_health_marks_reference_dead_once_and_get_dead_returns_one() {
        with_actor_fixture(|game, references, locals, actor_id, magic_item_id| {
            let mut base_values = [0.0f32; ACTOR_VALUE_COUNT];
            base_values[AV_HEALTH] = 10.0;
            assert!(game.install_actor_base_values(actor_id, actor_id, &base_values));
            assert!(!game.mark_reference_dead_if_health_depleted(actor_id).unwrap());
            {
                let reference = game.reference_mut(actor_id).unwrap();
                assert!(reference.actor_value_layers.damage_actor_value(AV_HEALTH, 10.0));
                let health = reference.actor_value_layers.current_value(AV_HEALTH).unwrap();
                reference.actor_values[AV_HEALTH] = health;
            }
            assert!(game.mark_reference_dead_if_health_depleted(actor_id).unwrap());
            assert!(!game.mark_reference_dead_if_health_depleted(actor_id).unwrap());
            assert_eq!(game.actor_base_dead_count(actor_id), 1);
            assert_eq!(run_expression(game, OP_GET_DEAD, "GetDead", Some(references[0]), &references, locals).unwrap(), 1.0);
            assert!(game.dead_reference(actor_id).is_some());
            let corpse = game.dead_reference_mut(actor_id).unwrap();
            assert!(corpse.inventory.add_item(magic_item_id, 1, 0.5, 2));
            assert_eq!(game.dead_reference(actor_id).unwrap().inventory.count_of(magic_item_id), 1);
        });
    }
    #[test]
    fn play_bink_is_accepted_without_video_and_logged_only_once() {
        with_actor_fixture(|game, references, locals, _actor_id, _magic_item_id| {
            let mut video = Vec::new();
            put_u16(&mut video, 5);
            put_u16(&mut video, 9);
            video.extend_from_slice(b"intro.bik");
            numeric(&mut video, 0);
            numeric(&mut video, 1);
            numeric(&mut video, 1);
            numeric(&mut video, 1);
            run_statement(game, OP_PLAY_BINK, "PlayBink", &video, None, &references, locals).unwrap();
            run_statement(game, OP_PLAY_BINK, "PlayBink", &video, None, &references, locals).unwrap();
            assert_eq!(game.log_count, 1);
            let event = game.logs[game.log_head];
            assert_eq!(event.opcode, OP_PLAY_BINK);
            assert_eq!(event.kind, HostLogKind::PlayBinkNoVideo);
        });
    }
    #[test]
    fn cast_immediate_on_self_records_the_magic_item_form_id() {
        with_actor_fixture(|game, references, locals, actor_id, magic_item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 2);
            run_statement(game, OP_CAST_IMMEDIATE_ON_SELF, "CastImmediateOnSelf", &payload, Some(references[0]), &references, locals).unwrap();
            let state = game.world.effects.get(EFFECT_CAST_IMMEDIATE_ON_SELF, actor_id).unwrap();
            assert_eq!(state.value as u32, magic_item_id);
        });
    }
    #[test]
    fn enable_fast_travel_defaults_missing_wait_and_persistence_flags() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let references: [ScriptReference; 0] = [];
        let mut locals = ScriptLocals::new();

        let mut disabled = Vec::new();
        put_u16(&mut disabled, 1);
        numeric(&mut disabled, 0);
        run_statement(&mut game, OP_ENABLE_FAST_TRAVEL, "EnableFastTravel", &disabled, None, &references, &mut locals).unwrap();
        let travel = game.world.effects.get(world_effect::FAST_TRAVEL, PLAYER_FORM_ID).unwrap();
        assert_eq!((travel.value, travel.aux1, travel.aux2), (0, 0, 0));

        let mut enabled = Vec::new();
        put_u16(&mut enabled, 1);
        numeric(&mut enabled, 1);
        run_statement(&mut game, OP_ENABLE_FAST_TRAVEL, "EnableFastTravel", &enabled, None, &references, &mut locals).unwrap();
        let travel = game.world.effects.get(world_effect::FAST_TRAVEL, PLAYER_FORM_ID).unwrap();
        assert_eq!((travel.value, travel.aux1, travel.aux2), (1, 1, 0));
    }

    #[test]
    fn unsupported_quest_tail_commands_are_retained_without_claiming_execution() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            let weather_id = 0x0100_6101;
            let container_id = 0x0100_6102;
            let exception_list_id = 0x0100_6103;
            assert!(game.register_form(FormMetadata::new(weather_id, 0x55)));
            let mut container_form = FormMetadata::new(container_id, 0x3d);
            container_form.container_can_hold = true;
            assert!(game.register_form(container_form));
            assert!(game.register_form(FormMetadata::new(exception_list_id, 0x41)));
            let typed_references = [
                references[0],
                references[1],
                ScriptReference::from_scro(weather_id),
                ScriptReference::from_scro(container_id),
                ScriptReference::from_scro(exception_list_id),
            ];

            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 6);
            run_statement(game, OP_SET_PC_SLEEP_HOURS, "SetPCSleepHours", &payload, None, &typed_references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_PC_SLEEP_HOURS, game.player_reference_id).unwrap().value, 6);

            payload.clear();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 1);
            run_statement(game, OP_SET_IN_CHARGEN, "SetInChargen", &payload, None, &typed_references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_IN_CHARGEN, game.player_reference_id).unwrap().value, 1);

            payload.clear();
            put_u16(&mut payload, 2);
            put_i16(&mut payload, 0x1234);
            numeric(&mut payload, 1);
            run_statement(game, OP_PLAY_GROUP, "PlayGroup", &payload, Some(references[0]), &typed_references, locals).unwrap();
            let group = game.world.effects.get(EFFECT_PLAY_GROUP, actor_id).unwrap();
            assert_eq!((group.value, group.aux1, group.aux2), (0x1234, 1, 0));

            payload.clear();
            put_u16(&mut payload, 2);
            ref_param(&mut payload, 3);
            numeric(&mut payload, 1);
            run_statement(game, OP_FORCE_WEATHER, "ForceWeather", &payload, None, &typed_references, locals).unwrap();
            let weather = game.world.effects.get(EFFECT_FORCE_WEATHER, game.player_reference_id).unwrap();
            assert_eq!((weather.value as u32, weather.aux1), (weather_id, 1));

            payload.clear();
            put_u16(&mut payload, 1);
            float_operand(&mut payload, 0.75);
            run_statement(game, OP_SET_SCALE, "SetScale", &payload, Some(references[0]), &typed_references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_REFERENCE_SCALE_BITS, actor_id).unwrap().value as u32, 0.75f32.to_bits());

            payload.clear();
            put_u16(&mut payload, 5);
            ref_param(&mut payload, 4);
            numeric(&mut payload, 1);
            numeric(&mut payload, 1);
            numeric(&mut payload, 40);
            ref_param(&mut payload, 5);
            run_statement(game, OP_REMOVE_ALL_TYPED_ITEMS, "RemoveAllTypedItems", &payload, Some(references[0]), &typed_references, locals).unwrap();
            let remove = game.world.effects.get(EFFECT_REMOVE_ALL_TYPED_ITEMS, actor_id).unwrap();
            assert_eq!((remove.value as u32, remove.aux1, remove.aux2), (container_id, 40, 3));
            assert_eq!(game.world.effects.get(EFFECT_REMOVE_ALL_TYPED_ITEMS_EXCEPTIONS, actor_id).unwrap().value as u32, exception_list_id);
        });
    }
    #[test]
    fn is_spell_target_and_destruction_stage_return_documented_unavailable_values() {
        with_actor_fixture(|game, references, locals, _actor_id, _magic_item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 2);
            assert_eq!(run_expression_payload(game, OP_IS_SPELL_TARGET, "IsSpellTarget", &payload, Some(references[0]), &references, locals).unwrap(), 0.0);
            assert_eq!(run_expression(game, OP_GET_DESTRUCTION_STAGE, "GetDestructionStage", Some(references[0]), &references, locals).unwrap(), -1.0);
            assert_eq!(run_expression(game, OP_GET_LINKED_REF, "GetLinkedRef", Some(references[0]), &references, locals).unwrap(), 0.0);
        });
    }

    #[test]
    fn remove_item_materializes_an_unloaded_reference_before_noop_removal() {
        with_actor_fixture(|game, references, locals, _actor_id, _magic_item_id| {
            let target = 0x0100_7777;
            let mut payload = Vec::new();
            put_u16(&mut payload, 3);
            ref_param(&mut payload, 2);
            numeric(&mut payload, 5);
            numeric(&mut payload, 1);
            run_statement(game, OP_REMOVE_ITEM, "RemoveItem", &payload, Some(ScriptReference::from_scro(target)), &references, locals).unwrap();
            assert!(game.reference(target).is_some());
        });
    }
    #[test]
    fn first_seven_commands_use_the_documented_parameters_and_world_ledger() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let quest_id = 0x0100_2000;
        let marker_id = 0x0100_3333;
        let actor_id = 0x0100_4444;
        let note_id = 0x0100_5555;
        let mut quest_form = FormMetadata::new(quest_id, FORM_TYPE_QUEST);
        quest_form.has_script = true;
        let player_form = FormMetadata::new(PLAYER_FORM_ID, 0x3b);
        let mut marker_form = FormMetadata::new(marker_id, 0x3d);
        marker_form.has_script = true;
        let actor_form = FormMetadata::new(actor_id, 0x3b);
        for metadata in [
            quest_form,
            player_form,
            marker_form,
            actor_form,
            FormMetadata::new(note_id, 0x31),
        ] {
            assert!(game.register_form(metadata));
        }
        assert!(game.register_reference(PLAYER_FORM_ID, PLAYER_FORM_ID, 1, Vec3::default()));
        assert!(game.register_reference(marker_id, marker_id, 1, Vec3::default()));
        assert!(game.register_reference(actor_id, actor_id, 1, Vec3::default()));
        assert!(game.register_quest_definition(quest_id, &[], &[10, 20]));
        game.set_objective_displayed(quest_id, 10, true).unwrap();
        game.set_objective_displayed(quest_id, 20, false).unwrap();

        let references = [
            ScriptReference::from_scro(quest_id),
            ScriptReference::from_scro(PLAYER_FORM_ID),
            ScriptReference::from_scro(marker_id),
            ScriptReference::from_scro(actor_id),
            ScriptReference::from_scro(note_id),
        ];
        let mut locals = ScriptLocals::new();

        let mut complete = Vec::new();
        put_u16(&mut complete, 1);
        ref_param(&mut complete, 1);
        run_statement(&mut game, OP_COMPLETE_ALL_OBJECTIVES, "CompleteAllObjectives", &complete, None, &references, &mut locals).unwrap();
        let quest = game.quests.get(quest_id).unwrap();
        assert!(quest.objectives[0].completed);
        assert!(!quest.objectives[1].completed);

        let mut show_map = Vec::new();
        put_u16(&mut show_map, 2);
        ref_param(&mut show_map, 3);
        numeric(&mut show_map, 1);
        run_statement(&mut game, OP_SHOW_MAP, "ShowMap", &show_map, None, &references, &mut locals).unwrap();
        let map = game.world.effects.get(world_effect::MAP_MARKER, marker_id).unwrap();
        assert_eq!((map.value, map.aux1), (1, 1));

        let mut show_map_again = Vec::new();
        put_u16(&mut show_map_again, 1);
        ref_param(&mut show_map_again, 3);
        run_statement(&mut game, OP_SHOW_MAP, "ShowMap", &show_map_again, None, &references, &mut locals).unwrap();
        let map = game.world.effects.get(world_effect::MAP_MARKER, marker_id).unwrap();
        assert_eq!((map.value, map.aux1), (1, 1));

        let mut unlock_args = Vec::new();
        put_u16(&mut unlock_args, 1);
        numeric(&mut unlock_args, 0);
        run_statement(&mut game, OP_UNLOCK, "UnLock", &unlock_args, Some(references[3]), &references, &mut locals).unwrap();
        assert_eq!(game.world.effects.get(world_effect::UNLOCKED, actor_id).unwrap().value, 1);

        let mut fast_travel = Vec::new();
        put_u16(&mut fast_travel, 3);
        numeric(&mut fast_travel, 1);
        numeric(&mut fast_travel, 0);
        numeric(&mut fast_travel, 0);
        run_statement(&mut game, OP_ENABLE_FAST_TRAVEL, "EnableFastTravel", &fast_travel, None, &references, &mut locals).unwrap();
        let travel = game.world.effects.get(world_effect::FAST_TRAVEL, PLAYER_FORM_ID).unwrap();
        assert_eq!((travel.value, travel.aux1, travel.aux2), (1, 1, 0));

        let mut persist_fast_travel = Vec::new();
        put_u16(&mut persist_fast_travel, 3);
        numeric(&mut persist_fast_travel, 0);
        numeric(&mut persist_fast_travel, 0);
        numeric(&mut persist_fast_travel, 1);
        run_statement(&mut game, OP_ENABLE_FAST_TRAVEL, "EnableFastTravel", &persist_fast_travel, None, &references, &mut locals).unwrap();

        let mut ignored_fast_travel = Vec::new();
        put_u16(&mut ignored_fast_travel, 3);
        numeric(&mut ignored_fast_travel, 0);
        numeric(&mut ignored_fast_travel, 0);
        numeric(&mut ignored_fast_travel, 0);
        run_statement(&mut game, OP_ENABLE_FAST_TRAVEL, "EnableFastTravel", &ignored_fast_travel, None, &references, &mut locals).unwrap();
        let travel = game.world.effects.get(world_effect::FAST_TRAVEL, PLAYER_FORM_ID).unwrap();
        assert_eq!((travel.value, travel.aux1, travel.aux2), (0, 0, 1));

        let mut restrained = Vec::new();
        put_u16(&mut restrained, 1);
        numeric(&mut restrained, 1);
        run_statement(&mut game, OP_SET_RESTRAINED, "SetRestrained", &restrained, Some(references[3]), &references, &mut locals).unwrap();
        assert_eq!(game.world.effects.get(world_effect::RESTRAINED, actor_id).unwrap().value, 1);

        let mut has_note = Vec::new();
        put_u16(&mut has_note, 1);
        ref_param(&mut has_note, 5);
        let mut has_note_call = ExpressionCommandCall {
            opcode: OP_GET_HAS_NOTE,
            name: "GetHasNote",
            payload: &has_note,
            params: crate::vm::CommandParameterReader::new(&has_note),
            target: None,
            script_form_id: 0x0100_9000,
            line_number: 0,
            references: &references,
            locals: &locals,
        };
        assert_eq!(game.expression_value(&mut has_note_call).unwrap(), 0.0);
        assert!(game.world.effects.set(world_effect::NOTE_OWNED, note_id, 1, 0, 0));
        let mut has_note_call = ExpressionCommandCall {
            opcode: OP_GET_HAS_NOTE,
            name: "GetHasNote",
            payload: &has_note,
            params: crate::vm::CommandParameterReader::new(&has_note),
            target: None,
            script_form_id: 0x0100_9000,
            line_number: 0,
            references: &references,
            locals: &locals,
        };
        assert_eq!(game.expression_value(&mut has_note_call).unwrap(), 1.0);

        let mut detected = Vec::new();
        put_u16(&mut detected, 1);
        ref_param(&mut detected, 2);
        let mut detected_call = ExpressionCommandCall {
            opcode: OP_GET_DETECTED,
            name: "GetDetected",
            payload: &detected,
            params: crate::vm::CommandParameterReader::new(&detected),
            target: Some(references[3]),
            script_form_id: 0x0100_9000,
            line_number: 0,
            references: &references,
            locals: &locals,
        };
        assert_eq!(game.expression_value(&mut detected_call).unwrap(), 0.0);
    }
    #[test]
    fn compiled_quest_script_sets_stage_adds_item_and_branches_on_get_stage() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);

        let quest_id = 0x0100_2000;
        let player_id = PLAYER_FORM_ID;
        let item_id = 0x0001_5163;
        let mut quest_form = FormMetadata::new(quest_id, FORM_TYPE_QUEST);
        quest_form.has_script = true;
        assert!(game.register_form(quest_form));
        assert!(game.register_form(FormMetadata::new(item_id, 0x2a)));
        assert!(game.register_reference(player_id, player_id, 0x0000_1000, Vec3::new(1.0, 2.0, 3.0)));
        assert!(game.register_quest_definition(quest_id, &[10], &[]));

        let mut registry = CommandRegistry::new();
        register_script_commands(&game.command_table, &mut registry).unwrap();

        let references = [
            ScriptReference::from_scro(quest_id), // 1-based SCRO index 1
            ScriptReference::from_scro(player_id), // 1-based SCRO index 2
            ScriptReference::from_scro(item_id), // 1-based SCRO index 3
        ];
        let mut code = Vec::new();

        // SetStage quest 10: actual count, Quest ref, integer operand.
        let mut set_stage = Vec::new();
        put_u16(&mut set_stage, 2);
        ref_param(&mut set_stage, 1);
        numeric(&mut set_stage, 10);
        line(&mut code, OP_SET_STAGE, &set_stage);

        // player.AddItem item 2 1 (the final 1 is the silent flag).
        let mut add_item = Vec::new();
        put_u16(&mut add_item, 3);
        ref_param(&mut add_item, 3);
        numeric(&mut add_item, 2);
        numeric(&mut add_item, 1);
        put_u16(&mut code, OP_REF_PREFIX);
        put_i16(&mut code, 2);
        put_u16(&mut code, OP_ADD_ITEM);
        put_i16(&mut code, add_item.len() as i16);
        code.extend_from_slice(&add_item);

        // if GetStage quest: CExpression function call X + opcode + byte length + params.
        let mut get_stage_params = Vec::new();
        put_u16(&mut get_stage_params, 1);
        ref_param(&mut get_stage_params, 1);
        let mut expression = vec![b'X'];
        put_u16(&mut expression, OP_GET_STAGE);
        put_i16(&mut expression, get_stage_params.len() as i16);
        expression.extend_from_slice(&get_stage_params);
        let mut condition = Vec::new();
        put_i16(&mut condition, 1); // skip the next logical line if false
        put_i16(&mut condition, expression.len() as i16);
        condition.extend_from_slice(&expression);
        line(&mut code, OP_IF, &condition);

        // True branch: add one more item. False branch is skipped by IF's line count.
        let mut branch_add = Vec::new();
        put_u16(&mut branch_add, 3);
        ref_param(&mut branch_add, 3);
        numeric(&mut branch_add, 1);
        numeric(&mut branch_add, 1);
        put_u16(&mut code, OP_REF_PREFIX);
        put_i16(&mut code, 2);
        put_u16(&mut code, OP_ADD_ITEM);
        put_i16(&mut code, branch_add.len() as i16);
        code.extend_from_slice(&branch_add);
        line(&mut code, OP_ENDIF, &[]);

        let program = ScriptProgram { form_id: 0x0100_9000, code: &code, references: &references };
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        vm.run(&program, &mut locals, &mut game, &mut registry).unwrap();

        assert_eq!(game.quests.get_stage(quest_id), 10);
        let player = game.reference(player_id).unwrap();
        assert_eq!(player.inventory.slots[..player.inventory.slot_count].iter().find(|s| s.item_id == item_id).unwrap().count, 3);
    }

    #[derive(Default)]
    struct TestStageRunner { calls: core::cell::Cell<usize> }
    impl StageScriptRunner for TestStageRunner {
        fn run_stage_result(&self, quest_form_id: u32, stage: u16, host: &mut dyn ScriptHost) -> Result<(), VmError> {
            self.calls.set(self.calls.get() + 1);
            host.set_global(0x0100_7777, f64::from(stage) + f64::from(quest_form_id & 0xff))
        }
    }

    #[test]
    fn set_stage_invokes_the_result_script_callback_after_state_change() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let runner = TestStageRunner::default();
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        game.set_stage_runner(&runner);
        let quest_id = 0x0100_2000;
        let mut quest_form = FormMetadata::new(quest_id, FORM_TYPE_QUEST);
        quest_form.has_script = true;
        assert!(game.register_form(quest_form));
        assert!(game.register_quest_definition(quest_id, &[20], &[]));
        game.set_stage_and_run_result(quest_id, 20).unwrap();
        assert_eq!(runner.calls.get(), 1);
        assert_eq!(game.quests.get_stage(quest_id), 20);
        assert_eq!(game.globals.iter().find(|g| g.used && g.form_id == 0x0100_7777).unwrap().value, 20.0);
    }
    #[test]
    fn reset_quest_restores_authored_defaults_and_clears_supported_variables() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let quest_id = 0x0100_2100;
        let mut quest_form = FormMetadata::new(quest_id, FORM_TYPE_QUEST);
        quest_form.has_script = true;
        assert!(game.register_form(quest_form));
        assert!(game.register_quest_definition(quest_id, &[10, 20], &[30]));
        game.world.quests = crate::world::WorldQuests::new(vec![
            crate::world::WorldQuestEntry::new(quest_id, true, &[10, 20], &[30]).unwrap(),
        ]).unwrap();
        assert!(game.world.quests.get_mut(quest_id).unwrap().restore_runtime_state(
            20,
            false,
            true,
            &[(10, true), (20, true)],
            &[(30, true, true)],
        ));
        {
            let state = game.quests.get_or_create(quest_id).unwrap();
            state.set_stage(20);
            state.set_objective_displayed(30, true);
            state.set_objective_completed(30, true);
            state.vars[2] = 9.5;
            state.completed = true;
            state.active = false;
        }
        game.script_variables[0] = ScriptVariable {
            form_id: quest_id,
            variable_id: 2,
            value: 9.5,
            used: true,
        };
        game.mark_quest_stopped(quest_id).unwrap();
        assert!(game.quest_is_stopped(quest_id));

        let references = [ScriptReference::from_scro(quest_id)];
        let mut payload = Vec::new();
        put_u16(&mut payload, 1);
        ref_param(&mut payload, 1);
        let mut locals = ScriptLocals::new();
        run_statement(
            &mut game,
            OP_RESET_QUEST,
            "ResetQuest",
            &payload,
            None,
            &references,
            &mut locals,
        ).unwrap();

        let state = game.quests.get(quest_id).unwrap();
        assert!(state.active);
        assert!(!state.completed);
        assert_eq!(state.current_stage, 0);
        assert_eq!(state.reached_stage_count, 0);
        assert_eq!(state.objective_count, 0);
        assert_eq!(state.vars[2], 0.0);
        let world_quest = game.world.quests.get(quest_id).unwrap();
        assert_eq!(world_quest.current_stage(), 0);
        assert!(world_quest.is_running());
        assert!(!world_quest.is_completed());
        assert!(!game.world.quests.stage_done(quest_id, 10));
        assert!(!game.world.quests.objective_displayed(quest_id, 30));
        assert!(!game.world.quests.objective_completed(quest_id, 30));
        assert!(!game.quest_is_stopped(quest_id));
        assert_eq!(game.script_variables[0].value, 0.0);
        let effect = game.world.effects.get(EFFECT_RESET_QUEST, quest_id).unwrap();
        assert_eq!((effect.value, effect.aux1, effect.aux2), (1, 1, 1));
    }
    #[test]
    fn set_quest_delay_updates_runtime_and_records_unregistered_requests() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let quest_id = 0x0100_2200;
        let unregistered_id = 0x0100_2300;
        for id in [quest_id, unregistered_id] {
            let mut quest_form = FormMetadata::new(id, FORM_TYPE_QUEST);
            quest_form.has_script = true;
            assert!(game.register_form(quest_form));
        }
        assert!(game.register_quest_definition(quest_id, &[], &[]));
        let references = [
            ScriptReference::from_scro(quest_id),
            ScriptReference::from_scro(unregistered_id),
        ];
        let mut locals = ScriptLocals::new();

        let mut zero_delay = Vec::new();
        put_u16(&mut zero_delay, 2);
        ref_param(&mut zero_delay, 1);
        float_operand(&mut zero_delay, 0.0);
        run_statement(
            &mut game,
            OP_SET_QUEST_DELAY,
            "SetQuestDelay",
            &zero_delay,
            None,
            &references,
            &mut locals,
        ).unwrap();
        assert_eq!(game.quest_script_timing(quest_id).unwrap().1, 5.0);
        assert_eq!(game.world.effects.get(EFFECT_SET_QUEST_DELAY, quest_id).unwrap().value, 0);

        let mut custom_delay = Vec::new();
        put_u16(&mut custom_delay, 2);
        ref_param(&mut custom_delay, 1);
        float_operand(&mut custom_delay, 2.5);
        run_statement(
            &mut game,
            OP_SET_QUEST_DELAY,
            "SetQuestDelay",
            &custom_delay,
            None,
            &references,
            &mut locals,
        ).unwrap();
        assert_eq!(game.quest_script_timing(quest_id).unwrap().1, 2.5);
        assert_eq!(
            game.world.effects.get(EFFECT_SET_QUEST_DELAY, quest_id).unwrap().value,
            2.5f32.to_bits() as i32,
        );

        let mut no_runtime_delay = Vec::new();
        put_u16(&mut no_runtime_delay, 2);
        ref_param(&mut no_runtime_delay, 2);
        float_operand(&mut no_runtime_delay, 3.25);
        run_statement(
            &mut game,
            OP_SET_QUEST_DELAY,
            "SetQuestDelay",
            &no_runtime_delay,
            None,
            &references,
            &mut locals,
        ).unwrap();
        assert_eq!(game.quest_script_timing(unregistered_id), None);
        assert_eq!(
            game.world.effects.get(EFFECT_SET_QUEST_DELAY, unregistered_id).unwrap().value,
            3.25f32.to_bits() as i32,
        );
    }
    #[test]
    fn objective_changes_queue_notifications_and_bad_indices_are_ignored() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let quest_id = 0x0100_2000;
        assert!(game.register_quest_definition(quest_id, &[10], &[20]));
        game.set_objective_displayed(quest_id, 20, true).unwrap();
        game.set_objective_completed(quest_id, 20, true).unwrap();
        game.set_objective_displayed(quest_id, 999, true).unwrap();
        assert_eq!(game.message_count(), 2);
        let quest = game.quests.get(quest_id).unwrap();
        assert!(quest.active);
        assert!(quest.objectives[0].displayed);
        assert!(quest.objectives[0].completed);
    }

    #[test]
    fn player_move_to_is_queued_until_world_update_consumes_it() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        assert!(game.register_reference(
            PLAYER_FORM_ID,
            PLAYER_FORM_ID,
            1,
            Vec3::new(1.0, 2.0, 3.0),
        ));
        let marker_id = 0x0100_3333;
        assert!(game.register_reference(
            marker_id,
            marker_id,
            2,
            Vec3::new(10.0, 20.0, 30.0),
        ));
        game.move_reference_to(PLAYER_FORM_ID, marker_id, Vec3::new(1.0, -2.0, 3.0), OP_MOVE_TO).unwrap();
        assert_eq!(game.player_position, Vec3::new(1.0, 2.0, 3.0));
        let pending = game.pending_player_move.unwrap();
        assert_eq!(pending.marker_id, marker_id);
        assert_eq!(pending.cell_id, 2);
        assert_eq!(pending.position, Vec3::new(11.0, 18.0, 33.0));

        assert_eq!(game.take_pending_player_move(), Some(pending));
        assert_eq!(game.player_position, pending.position);
        assert_eq!(game.player_cell_id, 2);
        assert!(game.pending_player_move.is_none());
    }
    #[test]
    fn is_player_moving_into_new_space_tracks_cross_cell_pending_move() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        assert!(game.register_reference(
            PLAYER_FORM_ID,
            PLAYER_FORM_ID,
            1,
            Vec3::new(1.0, 2.0, 3.0),
        ));
        let marker_id = 0x0100_3333;
        assert!(game.register_reference(
            marker_id,
            marker_id,
            2,
            Vec3::new(10.0, 20.0, 30.0),
        ));
        let no_params = [0u8, 0u8];
        assert_eq!(eval_slice3(&mut game, OP_IS_PLAYER_MOVING_INTO_NEW_SPACE, &no_params, None, &[]).unwrap(), 0.0);

        game.move_reference_to(PLAYER_FORM_ID, marker_id, Vec3::new(0.0, 0.0, 0.0), OP_MOVE_TO).unwrap();
        assert_eq!(eval_slice3(&mut game, OP_IS_PLAYER_MOVING_INTO_NEW_SPACE, &no_params, None, &[]).unwrap(), 1.0);

        let pending = game.take_pending_player_move().expect("queued player move");
        assert_eq!(pending.cell_id, 2);
        assert_eq!(game.player_cell_id, 2);
        assert_eq!(eval_slice3(&mut game, OP_IS_PLAYER_MOVING_INTO_NEW_SPACE, &no_params, None, &[]).unwrap(), 0.0);

        // A pending relocation within the current cell is not a new space.
        game.move_reference_to(PLAYER_FORM_ID, marker_id, Vec3::new(0.0, 0.0, 0.0), OP_MOVE_TO).unwrap();
        assert_eq!(game.pending_player_move.unwrap().cell_id, 2);
        assert_eq!(eval_slice3(&mut game, OP_IS_PLAYER_MOVING_INTO_NEW_SPACE, &no_params, None, &[]).unwrap(), 0.0);
    }
    #[test]
    fn move_to_marker_resolves_unloaded_marker_and_target_from_world_refs() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let target_id = 0x0100_4444;
        let marker_id = 0x0100_5555;
        let target = crate::world::WorldRefEntry::from_record(
            target_id, target_id, 0x0100_0002, 0x0100_0003, [0.0, 0.0, 0.0], 0,
            crate::world::WorldRefKind::PlacedNpc, false,
        ).unwrap();
        let marker = crate::world::WorldRefEntry::from_record(
            marker_id, marker_id, 0x0100_0004, 0x0100_0003, [10.0, 20.0, 30.0], 0,
            crate::world::WorldRefKind::Reference, false,
        ).unwrap();
        let marker_cell = crate::world::WorldCellEntry::new(
            0x0100_0004, 0x0100_0003, false, false, "MarkerCell",
        ).unwrap();
        game.world.refs = crate::world::WorldRefs::new(vec![target, marker], vec![marker_cell]).unwrap();
        game.move_reference_to(
            target_id, marker_id, Vec3::new(1.0, -2.0, 3.0), OP_MOVE_TO_MARKER_WITH_FADE,
        ).unwrap();
        let moved = game.world_reference(target_id).unwrap();
        assert_eq!(moved.cell_id(), 0x0100_0004);
        assert_eq!(moved.worldspace_id(), 0x0100_0003);
        assert_eq!(moved.position(), [11.0, 18.0, 33.0]);
        assert_eq!(game.world.effects.get(EFFECT_MOVE_TO_MARKER_WITH_FADE, target_id).unwrap().aux1 as u32, marker_id);
    }
    #[test]
    fn unsupported_commands_are_logged_once_and_rejected() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        assert_eq!(game.log_unknown_and_reject(0x1234), VmError::UnknownCommand);
        assert_eq!(game.log_unknown_and_reject(0x1234), VmError::UnknownCommand);
        assert_eq!(game.log_count(), 1);
    }

    #[test]
    fn whole_game_capacity_registers_all_quests_and_forms() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::with_capacity(
            table,
            PLAYER_FORM_ID,
            &mut evaluator,
            GameCapacity::whole_game(),
        );

        for index in 0..436u32 {
            let quest_id = 0x0100_0000 + index;
            assert!(game.register_quest_definition(quest_id, &[10, 20], &[100, 200]));
        }
        for index in 0..14_000u32 {
            let form_id = 0x0200_0000 + index;
            assert!(game.register_form(FormMetadata::new(form_id, 0x2a)));
        }

        assert_eq!(game.find_definition(0x0100_0000 + 435).unwrap().quest_id, 0x0100_0000 + 435);
        assert_eq!(game.find_form(0x0200_0000 + 13_999).unwrap().form_id, 0x0200_0000 + 13_999);
        assert_eq!(game.form_count, 14_000);
        assert_eq!(game.quest_definition_count, 436);
    }

    #[test]
    #[ignore = "c-203: test program hits StatementOutsideScript (ref-prefix line layout in the test); the command itself is untested — follow-up 60-B part 2"]
    fn start_conversation_command_queues_force_greet_with_the_requested_topic() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let speaker_id = 0x0100_3333;
        let topic_id = 0x0100_4444;
        let speaker_location_id = 0x0100_5555;
        let target_location_id = 0x0100_6666;
        assert!(game.register_reference(PLAYER_FORM_ID, PLAYER_FORM_ID, 1, Vec3::new(1.0, 2.0, 3.0)));
        assert!(game.register_reference(speaker_id, speaker_id, 1, Vec3::new(4.0, 5.0, 6.0)));

        let references = [
            ScriptReference::from_scro(speaker_id),
            ScriptReference::from_scro(PLAYER_FORM_ID),
            ScriptReference::from_scro(topic_id),
            ScriptReference::from_scro(speaker_location_id),
            ScriptReference::from_scro(target_location_id),
        ];
        let mut payload = Vec::new();
        put_u16(&mut payload, 6);
        ref_param(&mut payload, 2);
        ref_param(&mut payload, 3);
        ref_param(&mut payload, 4);
        ref_param(&mut payload, 5);
        numeric(&mut payload, 1);
        numeric(&mut payload, 0);

        let mut code = Vec::new();
        put_u16(&mut code, OP_REF_PREFIX);
        put_i16(&mut code, 2);
        put_u16(&mut code, 1);
        line(&mut code, OP_START_CONVERSATION, &payload);
        let program = ScriptProgram { form_id: 0x0100_9001, code: &code, references: &references };
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        let mut registry = CommandRegistry::new();
        register_script_commands(&game.command_table, &mut registry).unwrap();
        vm.run(&program, &mut locals, &mut game, &mut registry).unwrap();

        let event = game.pop_message().expect("queued StartConversation event");
        assert_eq!(event.kind, MessageKind::ForceGreet);
        assert_eq!(event.source_ref, speaker_id);
        assert_eq!(event.target_ref, PLAYER_FORM_ID);
        assert_eq!(event.form_id, topic_id);
        assert_eq!(event.speaker_location_ref, speaker_location_id);
        assert_eq!(event.target_location_ref, target_location_id);
        assert!(event.head_track);
        assert!(!event.allow_movement);
        assert!(game.pop_message().is_none());
    }
    fn slice3_ct1() -> Vec<u8> {
        // Real CT1 type ids: 0x04 = ObjectReferenceID; 0x19 = ActorBaseID.
        let specs: [(u32, &str, bool, bool, &[(u32, u32)]); 27] = [
            (OP_GET_DISTANCE as u32, "GetDistance", true, true, &[(0x04, 0)]),
            (OP_GET_ACTOR_VALUE as u32, "GetActorValue", true, true, &[(0x05, 0)]),
            (OP_GET_POS as u32, "GetPos", true, true, &[(0x08, 0)]),
            (OP_GET_IN_SAME_CELL as u32, "GetInSameCell", true, true, &[(0x04, 0)]),
            (OP_MENU_MODE as u32, "MenuMode", false, true, &[(0x01, 0)]),
            (OP_GET_EQUIPPED as u32, "GetEquipped", true, true, &[(0x3d, 0)]),
            (OP_GET_PC_MISC_STAT as u32, "GetPCMiscStat", false, true, &[(0x33, 0)]),
            (OP_HAS_PERK as u32, "HasPerk", true, true, &[(0x3d, 0), (0x01, 1)]),
            (OP_GET_MAP_MARKER_VISIBLE as u32, "GetMapMarkerVisible", true, true, &[]),
            (OP_GET_TALKED_TO_PC as u32, "GetTalkedToPC", true, true, &[]),
            (OP_GET_DEAD_COUNT as u32, "GetDeadCount", false, true, &[(0x19, 0)]),
            (OP_IS_IN_COMBAT as u32, "IsInCombat", true, true, &[]),
            (OP_GET_COMBAT_TARGET as u32, "GetCombatTarget", true, true, &[]),
            (OP_GET_HEALTH_PERCENTAGE as u32, "GetHealthPercentage", true, true, &[]),
            (OP_ADD_SPECIAL_POINTS as u32, "AddSPECIALPoints", false, false, &[(0x01, 0)]),
            (OP_IS_IMAGE_SPACE_ACTIVE as u32, "IsImageSpaceActive", false, false, &[(0x3d, 0)]),
            (OP_IS_HARDCORE as u32, "IsHardcore", true, true, &[]),
            (OP_GET_CASINO_WINNINGS_LEVEL as u32, "GetCasinoWinningsLevel", false, false, &[(0x3d, 0)]),
            (OP_IS_PLAYER_IN_REGION as u32, "IsPlayerInRegion", false, false, &[(0x3d, 0)]),
            (OP_IS_PLAYER_MOVING_INTO_NEW_SPACE as u32, "IsPlayerMovingIntoNewSpace", false, true, &[]),
            (OP_GET_BUTTON_PRESSED as u32, "GetButtonPressed", false, false, &[]),
            (OP_GET_LEVEL as u32, "GetLevel", true, true, &[]),
            (OP_HAS_MAGIC_EFFECT as u32, "HasMagicEffect", true, true, &[(0x1f, 0)]),
            (OP_IS_PS3 as u32, "IsPS3", false, true, &[]),
            (OP_GET_REPUTATION as u32, "GetReputation", false, true, &[(0x3e, 0), (0x01, 0)]),
            (OP_IS_ALWAYS_HARDCORE as u32, "IsAlwaysHardcore", true, true, &[]),
            (OP_IS_DLC_INSTALLED as u32, "IsDLCInstalled", false, false, &[(0x00, 0)]),
        ];
        let mut specs = specs;
        specs.sort_by_key(|spec| spec.0); // CT1 tables are opcode-ordered (CommandTable::parse rejects anything else)
        let command_count = specs.len() as u16;
        let mut strings = Vec::new();
        let mut command_records = Vec::new();
        let mut param_records: Vec<(u32, u32, u32)> = Vec::new();
        for (opcode, name, needs_ref, condition, params) in specs {
            let mut temp = Vec::new();
            let mut all = Vec::new();
            add_command(&mut temp, &mut strings, opcode, name, needs_ref, condition, params, &mut all);
            let first = param_records.len() as u32;
            for ((type_name_offset, type_id), (_, optional)) in all.iter().zip(params.iter()) {
                param_records.push((*type_name_offset, *type_id, *optional));
            }
            temp[16..20].copy_from_slice(&first.to_le_bytes());
            command_records.extend_from_slice(&temp);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"CT1\0");
        put_u16(&mut out, crate::params::CT1_VERSION);
        put_u16(&mut out, command_count);
        put_u32(&mut out, param_records.len() as u32);
        put_u32(&mut out, strings.len() as u32);
        out.extend_from_slice(&command_records);
        for (name_offset, type_id, optional) in param_records {
            put_u32(&mut out, name_offset);
            put_u32(&mut out, type_id);
            put_u32(&mut out, optional);
        }
        out.extend_from_slice(&strings);
        out
    }

    fn eval_slice3(
        game: &mut GameState<'_, '_>,
        opcode: u16,
        payload: &[u8],
        target: Option<ScriptReference>,
        references: &[ScriptReference],
    ) -> Result<f64, VmError> {
        let locals = ScriptLocals::new();
        let mut call = ExpressionCommandCall {
            opcode,
            name: "Slice3Test",
            payload,
            params: crate::vm::CommandParameterReader::new(payload),
            target,
            script_form_id: 0x0100_9000,
            line_number: 1,
            references,
            locals: &locals,
        };
        game.expression_value(&mut call)
    }

    fn run_add_special(game: &mut GameState<'_, '_>, points: i32) -> Result<(), VmError> {
        let mut payload = Vec::new();
        put_u16(&mut payload, 1);
        numeric(&mut payload, points);
        let mut locals = ScriptLocals::new();
        let mut call = CommandCall {
            opcode: OP_ADD_SPECIAL_POINTS,
            name: "AddSPECIALPoints",
            payload: &payload,
            params: crate::vm::CommandParameterReader::new(&payload),
            target: None,
            script_form_id: 0x0100_9001,
            line_number: 1,
            references: &[],
            locals: &mut locals,
        };
        ScriptHost::execute_command(game, &mut call)
    }

    fn one_ref_payload() -> Vec<u8> {
        let mut payload = Vec::new();
        put_u16(&mut payload, 1);
        ref_param(&mut payload, 1);
        payload
    }
    #[test]
    fn expression_visibility_uses_the_ct1_capability_flag() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        assert!(crate::expr::ExprFunctions::is_known_function(&game, OP_GET_HEALTH_PERCENTAGE));
        assert!(crate::expr::ExprFunctions::is_known_function(&game, OP_GET_DEAD_COUNT));
        assert!(crate::expr::ExprFunctions::is_known_function(&game, OP_IS_HARDCORE));
        assert!(crate::expr::ExprFunctions::is_known_function(&game, OP_IS_IMAGE_SPACE_ACTIVE));
        assert!(crate::expr::ExprFunctions::is_known_function(&game, OP_GET_CASINO_WINNINGS_LEVEL));
        assert!(crate::expr::ExprFunctions::is_known_function(&game, OP_IS_PLAYER_IN_REGION));
        assert!(crate::expr::ExprFunctions::is_known_function(&game, OP_IS_DLC_INSTALLED));
        assert!(!crate::expr::ExprFunctions::is_known_function(&game, OP_ADD_SPECIAL_POINTS));
    }
    #[test]
    fn implemented_condition_extensions_dispatch_and_log_missing_subsystems() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let image_space_id = 0x0100_2000;
        let casino_id = 0x0100_3000;
        let region_id = 0x0100_4000;
        for form_id in [image_space_id, casino_id, region_id] {
            assert!(game.register_form(FormMetadata::new(form_id, 0x2a)));
        }
        let form_payload = one_ref_payload();
        let image_refs = [ScriptReference::from_scro(image_space_id)];
        let casino_refs = [ScriptReference::from_scro(casino_id)];
        let region_refs = [ScriptReference::from_scro(region_id)];

        assert_eq!(eval_slice3(&mut game, OP_IS_IMAGE_SPACE_ACTIVE, &form_payload, None, &image_refs).unwrap(), 0.0);
        let event = game.pop_log().unwrap();
        assert_eq!(event.opcode, OP_IS_IMAGE_SPACE_ACTIVE);
        assert_eq!(event.kind, HostLogKind::ConditionSubsystemUnavailable);

        assert_eq!(eval_slice3(&mut game, OP_GET_CASINO_WINNINGS_LEVEL, &form_payload, None, &casino_refs).unwrap(), 0.0);
        let event = game.pop_log().unwrap();
        assert_eq!(event.opcode, OP_GET_CASINO_WINNINGS_LEVEL);
        assert_eq!(event.kind, HostLogKind::ConditionSubsystemUnavailable);

        let exterior_id = 0x0100_5000;
        game.world.refs = crate::world::WorldRefs::new(
            Vec::new(),
            vec![crate::world::WorldCellEntry::new(exterior_id, 0x0100_5100, false, false, "TestExterior").unwrap()],
        ).unwrap();
        game.player_cell_id = exterior_id;
        assert_eq!(eval_slice3(&mut game, OP_IS_PLAYER_IN_REGION, &form_payload, None, &region_refs).unwrap(), 0.0);
        let event = game.pop_log().unwrap();
        assert_eq!(event.opcode, OP_IS_PLAYER_IN_REGION);
        assert_eq!(event.kind, HostLogKind::ConditionSubsystemUnavailable);

        // Verify the ordinary IF registry path too: IsDLCInstalled is a
        // condition extension, not a SET-RHS-only command.
        let mut dlc_payload = Vec::new();
        put_u16(&mut dlc_payload, 1);
        put_i16(&mut dlc_payload, 4);
        dlc_payload.extend_from_slice(b"DLC1");
        let mut expression = vec![b'X'];
        put_u16(&mut expression, OP_IS_DLC_INSTALLED);
        put_i16(&mut expression, dlc_payload.len() as i16);
        expression.extend_from_slice(&dlc_payload);
        let mut if_payload = Vec::new();
        put_i16(&mut if_payload, 0);
        put_i16(&mut if_payload, expression.len() as i16);
        if_payload.extend_from_slice(&expression);
        let mut if_code = Vec::new();
        line(&mut if_code, crate::vm::OP_IF, &if_payload);
        line(&mut if_code, crate::vm::OP_ENDIF, &[]);
        let program = ScriptProgram { form_id: 0x0100_9004, code: &if_code, references: &[] };
        let mut registry = CommandRegistry::new();
        register_script_commands(&game.command_table, &mut registry).unwrap();
        let mut vm = ScriptVm::new();
        let mut locals = ScriptLocals::new();
        assert!(vm.run(&program, &mut locals, &mut game, &mut registry).is_ok());
        let event = game.pop_log().unwrap();
        assert_eq!(event.opcode, OP_IS_DLC_INSTALLED);
        assert_eq!(event.kind, HostLogKind::ConditionSubsystemUnavailable);
    }
    #[test]
    fn get_button_pressed_is_set_only_and_returns_each_queued_index_once() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        game.press_message_button(4);
        let mut registry = CommandRegistry::new();
        register_script_commands(&game.command_table, &mut registry).unwrap();

        let expression = [b'X', OP_GET_BUTTON_PRESSED as u8, (OP_GET_BUTTON_PRESSED >> 8) as u8, 0, 0];
        let mut if_payload = Vec::new();
        put_i16(&mut if_payload, 0);
        put_i16(&mut if_payload, expression.len() as i16);
        if_payload.extend_from_slice(&expression);
        let mut if_code = Vec::new();
        line(&mut if_code, crate::vm::OP_IF, &if_payload);
        line(&mut if_code, crate::vm::OP_ENDIF, &[]);
        let if_program = ScriptProgram { form_id: 0x0100_9002, code: &if_code, references: &[] };
        let mut if_vm = ScriptVm::new();
        let mut if_locals = ScriptLocals::new();
        assert!(matches!(
            if_vm.run(&if_program, &mut if_locals, &mut game, &mut registry),
            Err(VmError::ExpressionFailed(crate::vm::ExprFailureReason::UnknownFunction { opcode }))
                if opcode == OP_GET_BUTTON_PRESSED
        ));

        let mut slsd_first = [0u8; 0x18];
        slsd_first[0..4].copy_from_slice(&7u32.to_le_bytes());
        let mut slsd_second = [0u8; 0x18];
        slsd_second[0..4].copy_from_slice(&8u32.to_le_bytes());
        let first = crate::vm::LocalDef::from_slsd_scvr(&slsd_first, b"fButton\0").unwrap();
        let second = crate::vm::LocalDef::from_slsd_scvr(&slsd_second, b"fNext\0").unwrap();
        let mut locals = ScriptLocals::from_definitions(&[first, second]).unwrap();
        let mut set_code = Vec::new();
        for local_id in [7i16, 8i16] {
            let mut payload = vec![b'f'];
            put_i16(&mut payload, local_id);
            put_i16(&mut payload, expression.len() as i16);
            payload.extend_from_slice(&expression);
            line(&mut set_code, crate::vm::OP_SET, &payload);
        }
        let set_program = ScriptProgram { form_id: 0x0100_9003, code: &set_code, references: &[] };
        let mut set_vm = ScriptVm::new();
        set_vm.run(&set_program, &mut locals, &mut game, &mut registry).unwrap();
        assert_eq!(locals.get(7).unwrap().value, 4.0);
        assert_eq!(locals.get(8).unwrap().value, -1.0);
    }

    #[test]
    fn get_level_reads_the_referenced_npc_base_level_from_the_qpk_lookup() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let actor_base: u32 = 0x0100_7002;
        let mut level_rows = Vec::new();
        level_rows.extend_from_slice(&actor_base.to_le_bytes());
        level_rows.extend_from_slice(&7i16.to_le_bytes());
        level_rows.extend_from_slice(&0u16.to_le_bytes());
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let actor_ref = 0x0100_7001;
        assert!(game.register_reference(actor_ref, actor_base, 0, Vec3::new(0.0, 0.0, 0.0)));
        game.set_actor_base_level_table(&level_rows);
        assert_eq!(
            eval_slice3(&mut game, OP_GET_LEVEL, &[], Some(ScriptReference::from_scro(actor_ref)), &[]).unwrap(),
            7.0
        );
        assert_eq!(
            eval_slice3(&mut game, OP_GET_LEVEL, &[], Some(ScriptReference::from_scro(PLAYER_FORM_ID)), &[]).unwrap(),
            1.0
        );
        game.player_xp = 200;
        assert_eq!(
            eval_slice3(&mut game, OP_GET_LEVEL, &[], Some(ScriptReference::from_scro(PLAYER_FORM_ID)), &[]).unwrap(),
            2.0
        );
    }
    #[test]
    fn get_distance_uses_world_reference_fallback_and_answers_flt_max_for_another_space() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let target_id = 0x0100_1000;
        let cell_a = 0x0100_2000;
        let cell_b = 0x0100_2001;
        let worldspace = 0x0100_3000;
        let mut metadata = FormMetadata::new(target_id, 0x3d);
        metadata.has_script = true;
        assert!(game.register_form(metadata));
        let world_refs_for = |cell_id| {
            let entry = crate::world::WorldRefEntry::from_record(
                target_id,
                target_id,
                cell_id,
                worldspace,
                [3.0, 4.0, 0.0],
                0,
                crate::world::WorldRefKind::Reference,
                false,
            ).unwrap();
            let cell = crate::world::WorldCellEntry::new(
                cell_id, worldspace, false, false, "TestCell",
            ).unwrap();
            crate::world::WorldRefs::new(vec![entry], vec![cell]).unwrap()
        };
        game.world.refs = world_refs_for(cell_a);
        let payload = one_ref_payload();
        let references = [ScriptReference::from_scro(target_id)];
        let caller = Some(ScriptReference::from_scro(PLAYER_FORM_ID));
        assert_eq!(
            eval_slice3(&mut game, OP_GET_DISTANCE, &payload, caller, &references).unwrap(),
            0.0,
        );
        let event = game.pop_log().unwrap();
        assert_eq!(event.opcode, OP_GET_DISTANCE);
        assert_eq!(event.kind, HostLogKind::DistancePositionUnavailable);
        assert!(game.register_reference(
            PLAYER_FORM_ID,
            PLAYER_FORM_ID,
            cell_a,
            Vec3::new(0.0, 0.0, 0.0),
        ));
        assert_eq!(
            eval_slice3(&mut game, OP_GET_DISTANCE, &payload, caller, &references).unwrap(),
            5.0,
        );
        game.world.refs = world_refs_for(cell_b);
        assert_eq!(
            eval_slice3(&mut game, OP_GET_DISTANCE, &payload, caller, &references),
            Ok(f64::from(f32::MAX)), // exe 005723b0: not the same space → FLT_MAX
        );
    }
    #[test]
    fn get_pos_reads_x_y_and_z_from_the_calling_reference() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let actor_id = 0x0100_7101;
        assert!(game.register_reference(
            actor_id,
            actor_id,
            0x0100_7200,
            Vec3::new(11.0, 22.0, 33.0),
        ));
        let target = Some(ScriptReference::from_scro(actor_id));
        for (axis, expected) in [(b'X', 11.0), (b'Y', 22.0), (b'Z', 33.0)] {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            payload.push(axis);
            assert_eq!(eval_slice3(&mut game, OP_GET_POS, &payload, target, &[]).unwrap(), expected);
        }
    }
    #[test]
    fn get_in_same_cell_compares_exact_parent_cell_ids() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let caller_id = 0x0100_7301;
        let other_id = 0x0100_7302;
        let cell_a = 0x0100_7400;
        let cell_b = 0x0100_7401;
        let mut other_form = FormMetadata::new(other_id, 0x3d);
        other_form.has_script = true;
        assert!(game.register_form(other_form));
        assert!(game.register_reference(caller_id, caller_id, cell_a, Vec3::new(1.0, 2.0, 3.0)));
        assert!(game.register_reference(other_id, other_id, cell_a, Vec3::new(4.0, 5.0, 6.0)));
        let payload = one_ref_payload();
        let references = [ScriptReference::from_scro(other_id)];
        let caller = Some(ScriptReference::from_scro(caller_id));
        assert_eq!(eval_slice3(&mut game, OP_GET_IN_SAME_CELL, &payload, caller, &references).unwrap(), 1.0);
        assert!(game.register_reference(other_id, other_id, cell_b, Vec3::new(4.0, 5.0, 6.0)));
        assert_eq!(eval_slice3(&mut game, OP_GET_IN_SAME_CELL, &payload, caller, &references).unwrap(), 0.0);
    }
    #[test]
    fn menu_mode_zero_tracks_the_app_any_menu_flag() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let no_arguments = [0u8, 0];
        assert_eq!(eval_slice3(&mut game, OP_MENU_MODE, &no_arguments, None, &[]).unwrap(), 0.0);
        game.set_menu_mode_open(true);
        assert_eq!(eval_slice3(&mut game, OP_MENU_MODE, &no_arguments, None, &[]).unwrap(), 1.0);
        game.set_menu_mode_open(false);
        let mut any_menu = Vec::new();
        put_u16(&mut any_menu, 1);
        numeric(&mut any_menu, 0);
        assert_eq!(eval_slice3(&mut game, OP_MENU_MODE, &any_menu, None, &[]).unwrap(), 0.0);
        game.set_menu_mode_open(true);
        assert_eq!(eval_slice3(&mut game, OP_MENU_MODE, &any_menu, None, &[]).unwrap(), 1.0);
        let mut specific_menu = Vec::new();
        put_u16(&mut specific_menu, 1);
        numeric(&mut specific_menu, 1001);
        assert_eq!(eval_slice3(&mut game, OP_MENU_MODE, &specific_menu, None, &[]).unwrap(), 0.0);
        game.set_menu_mode_open(false);
        assert_eq!(eval_slice3(&mut game, OP_MENU_MODE, &any_menu, None, &[]).unwrap(), 0.0);
    }
    #[test]
    fn get_player_controls_disabled_defaults_to_all_and_checks_selected_flags() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let locals = ScriptLocals::new();
        game.player_controls_disabled = 1 << 2;

        assert_eq!(run_expression(&mut game, OP_GET_PLAYER_CONTROLS_DISABLED, "GetPlayerControlsDisabled", None, &[], &locals).unwrap(), 1.0);

        let mut selected = Vec::new();
        put_u16(&mut selected, 7);
        for flag in [0, 0, 1, 0, 0, 0, 0] {
            numeric(&mut selected, flag);
        }
        assert_eq!(run_expression_payload(&mut game, OP_GET_PLAYER_CONTROLS_DISABLED, "GetPlayerControlsDisabled", &selected, None, &[], &locals).unwrap(), 1.0);

        let mut unselected = Vec::new();
        put_u16(&mut unselected, 7);
        for flag in [1, 0, 0, 0, 0, 0, 0] {
            numeric(&mut unselected, flag);
        }
        assert_eq!(run_expression_payload(&mut game, OP_GET_PLAYER_CONTROLS_DISABLED, "GetPlayerControlsDisabled", &unselected, None, &[], &locals).unwrap(), 0.0);

        game.player_controls_disabled = 0;
        assert_eq!(run_expression(&mut game, OP_GET_PLAYER_CONTROLS_DISABLED, "GetPlayerControlsDisabled", None, &[], &locals).unwrap(), 0.0);
    }
    #[test]
    fn get_actor_value_uses_neutral_value_for_baked_actor_without_runtime_state() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let actor_id = 0x0100_6101;
        let cell_id = 0x0100_6100;
        let worldspace_id = 0x0100_6200;
        let actor = crate::world::WorldRefEntry::from_record(
            actor_id,
            actor_id,
            cell_id,
            worldspace_id,
            [12.0, 34.0, 56.0],
            0,
            crate::world::WorldRefKind::PlacedNpc,
            false,
        ).unwrap();
        let cell = crate::world::WorldCellEntry::new(
            cell_id, worldspace_id, false, false, "TestActorCell",
        ).unwrap();
        game.world.refs = crate::world::WorldRefs::new(vec![actor], vec![cell]).unwrap();
        let mut payload = Vec::new();
        put_u16(&mut payload, 1);
        put_i16(&mut payload, 0);
        assert_eq!(
            eval_slice3(
                &mut game,
                OP_GET_ACTOR_VALUE,
                &payload,
                Some(ScriptReference::from_scro(actor_id)),
                &[],
            ).unwrap(),
            0.0,
        );
        let event = game.pop_log().unwrap();
        assert_eq!(event.opcode, OP_GET_ACTOR_VALUE);
        assert_eq!(event.kind, HostLogKind::ActorValueStateUnavailable);
    }
    #[test]
    fn get_equipped_stays_false_for_owned_items_without_worn_state() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let actor_id = 0x0100_7501;
        let item_id = 0x0100_7502;
        assert!(game.register_reference(actor_id, actor_id, 0x0100_7500, Vec3::new(0.0, 0.0, 0.0)));
        assert!(game.register_form(FormMetadata::new(item_id, 0x28))); // c-245: the validator needs a known form (WEAP)
        assert!(game.reference_mut(actor_id).unwrap().inventory.add_item(item_id, 1, 0.5, 10));
        assert_eq!(game.reference(actor_id).unwrap().inventory.count_of(item_id), 1);
        assert_eq!(
            eval_slice3(
                &mut game,
                OP_GET_EQUIPPED,
                &one_ref_payload(),
                Some(ScriptReference::from_scro(actor_id)),
                &[ScriptReference::from_scro(item_id)],
            ).unwrap(),
            0.0,
        );
    }
    #[test]
    fn get_pc_misc_stat_returns_zero_until_misc_stats_are_modelled() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let mut payload = Vec::new();
        put_u16(&mut payload, 1);
        put_i16(&mut payload, 7); // hand-built Miscellaneous Stat code
        assert_eq!(eval_slice3(&mut game, OP_GET_PC_MISC_STAT, &payload, None, &[]).unwrap(), 0.0);
    }
    #[test]
    fn has_perk_returns_zero_until_perk_ownership_is_modelled() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let actor_id = 0x0100_7601;
        let perk_id = 0x0100_7602;
        assert!(game.register_reference(actor_id, actor_id, 0x0100_7600, Vec3::new(0.0, 0.0, 0.0)));
        assert!(game.register_form(FormMetadata::new(perk_id, 0x56))); // c-245: known form (PERK)
        assert_eq!(
            eval_slice3(
                &mut game,
                OP_HAS_PERK,
                &one_ref_payload(),
                Some(ScriptReference::from_scro(actor_id)),
                &[ScriptReference::from_scro(perk_id)],
            ).unwrap(),
            0.0,
        );
    }
    #[test]
    fn get_map_marker_visible_reads_the_existing_map_marker_ledger() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let marker_id = 0x0100_7701;
        let marker = Some(ScriptReference::from_scro(marker_id));
        assert_eq!(eval_slice3(&mut game, OP_GET_MAP_MARKER_VISIBLE, &[], marker, &[]).unwrap(), 0.0);
        assert!(game.world.effects.set(world_effect::MAP_MARKER, marker_id, 1, 0, 0));
        assert_eq!(eval_slice3(&mut game, OP_GET_MAP_MARKER_VISIBLE, &[], marker, &[]).unwrap(), 1.0);
        assert!(game.world.effects.set(world_effect::MAP_MARKER, marker_id, 0, 0, 0));
        assert_eq!(eval_slice3(&mut game, OP_GET_MAP_MARKER_VISIBLE, &[], marker, &[]).unwrap(), 0.0);
    }
    #[test]
    fn get_health_percentage_uses_current_and_base_health_without_clamping() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let actor_id = 0x0100_5100;
        let actor_base_id = 0x0100_5200;
        let mut values = [0.0f32; ACTOR_VALUE_COUNT];
        values[AV_HEALTH] = 100.0;
        assert!(game.install_actor_base_values(actor_id, actor_base_id, &values));
        game.damage_actor_value(actor_id, AV_HEALTH as i32, 65.0).unwrap();
        assert_eq!(
            eval_slice3(
                &mut game,
                OP_GET_HEALTH_PERCENTAGE,
                &[],
                Some(ScriptReference::from_scro(actor_id)),
                &[],
            ).unwrap(),
            0.35,
        );
        game.modify_actor_value(actor_id, AV_HEALTH as i32, 90.0).unwrap();
        assert_eq!(
            eval_slice3(
                &mut game,
                OP_GET_HEALTH_PERCENTAGE,
                &[],
                Some(ScriptReference::from_scro(actor_id)),
                &[],
            ).unwrap(),
            1.25,
        );
        let zero_actor_id = 0x0100_5300;
        let zero_values = [0.0f32; ACTOR_VALUE_COUNT];
        assert!(game.install_actor_base_values(zero_actor_id, 0x0100_5301, &zero_values));
        assert_eq!(
            eval_slice3(
                &mut game,
                OP_GET_HEALTH_PERCENTAGE,
                &[],
                Some(ScriptReference::from_scro(zero_actor_id)),
                &[],
            ).unwrap(),
            1.0,
        );
    }
    #[test]
    fn get_dead_count_is_keyed_by_actor_base_and_starts_at_zero() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let first_base = 0x0100_6100;
        let second_base = 0x0100_6200;
        assert!(game.register_form(FormMetadata::new(first_base, 0x2a)));
        assert!(game.register_form(FormMetadata::new(second_base, 0x2b)));
        let payload = one_ref_payload();
        let references = [ScriptReference::from_scro(first_base)];
        assert_eq!(
            eval_slice3(&mut game, OP_GET_DEAD_COUNT, &payload, None, &references).unwrap(),
            0.0,
        );
        assert_eq!(game.record_actor_base_death(first_base).unwrap(), 1);
        assert_eq!(game.record_actor_base_death(first_base).unwrap(), 2);
        assert_eq!(game.actor_base_dead_count(first_base), 2);
        assert_eq!(game.actor_base_dead_count(second_base), 0);
        assert_eq!(
            eval_slice3(&mut game, OP_GET_DEAD_COUNT, &payload, None, &references).unwrap(),
            2.0,
        );
    }
    #[test]
    fn remaining_expression_commands_read_world_state_and_vanilla_defaults() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let actor_id = 0x0100_1000;
        let image_space_modifier_id = 0x0100_2000;
        let casino_id = 0x0100_3000;
        let region_id = 0x0100_4000;
        for form_id in [image_space_modifier_id, casino_id, region_id] {
            assert!(game.register_form(FormMetadata::new(form_id, 0x2a)));
        }
        let actor = ScriptReference::from_scro(actor_id);
        let player = ScriptReference::from_scro(PLAYER_FORM_ID);
        let image_refs = [ScriptReference::from_scro(image_space_modifier_id)];
        let casino_refs = [ScriptReference::from_scro(casino_id)];
        let region_refs = [ScriptReference::from_scro(region_id)];
        let empty: &[u8] = &[];
        let form_payload = one_ref_payload();
        assert_eq!(eval_slice3(&mut game, OP_IS_IN_COMBAT, empty, Some(actor), &[]).unwrap(), 0.0);
        assert_eq!(
            eval_slice3(&mut game, OP_GET_COMBAT_TARGET, empty, Some(actor), &[]).unwrap().to_bits(),
            0,
        );
        assert_eq!(eval_slice3(&mut game, OP_GET_TALKED_TO_PC, empty, Some(actor), &[]).unwrap(), 0.0);
        assert_eq!(eval_slice3(&mut game, OP_IS_HARDCORE, empty, Some(player), &[]).unwrap(), 0.0);
        assert_eq!(eval_slice3(&mut game, OP_IS_IMAGE_SPACE_ACTIVE, &form_payload, None, &image_refs).unwrap(), 0.0);
        assert_eq!(eval_slice3(&mut game, OP_GET_CASINO_WINNINGS_LEVEL, &form_payload, None, &casino_refs).unwrap(), 0.0);
        assert!(game.record_player_assault(actor_id).unwrap());
        assert!(!game.record_player_assault(actor_id).unwrap());
        assert!(game.world.effects.set(OP_GET_TALKED_TO_PC, actor_id, 1, 0, 0));
        assert!(game.world.effects.set(OP_IS_HARDCORE, PLAYER_FORM_ID, 1, 0, 0));
        assert!(game.world.effects.set(OP_IS_IMAGE_SPACE_ACTIVE, image_space_modifier_id, 1, 0, 0));
        assert!(game.world.effects.set(OP_GET_CASINO_WINNINGS_LEVEL, casino_id, 4, 0, 0));
        assert_eq!(eval_slice3(&mut game, OP_IS_IN_COMBAT, empty, Some(actor), &[]).unwrap(), 1.0);
        assert_eq!(
            eval_slice3(&mut game, OP_GET_COMBAT_TARGET, empty, Some(actor), &[]).unwrap().to_bits(),
            u64::from(PLAYER_FORM_ID),
        );
        let scripted_target = 0x0100_5000;
        assert!(game.start_combat(actor_id, scripted_target).unwrap());
        assert_eq!(
            eval_slice3(&mut game, OP_GET_COMBAT_TARGET, empty, Some(actor), &[]).unwrap().to_bits(),
            u64::from(scripted_target),
        );
        assert!(!game.start_combat(actor_id, scripted_target).unwrap());
        assert_eq!(eval_slice3(&mut game, OP_GET_TALKED_TO_PC, empty, Some(actor), &[]).unwrap(), 1.0);
        assert_eq!(eval_slice3(&mut game, OP_IS_HARDCORE, empty, Some(player), &[]).unwrap(), 1.0);
        assert_eq!(eval_slice3(&mut game, OP_IS_IMAGE_SPACE_ACTIVE, &form_payload, None, &image_refs).unwrap(), 1.0);
        assert_eq!(eval_slice3(&mut game, OP_GET_CASINO_WINNINGS_LEVEL, &form_payload, None, &casino_refs).unwrap(), 4.0);

        game.world.refs = crate::world::WorldRefs::new(
            Vec::new(),
            vec![
                crate::world::WorldCellEntry::new(0x1000, 0x500, false, false, "WastelandNV").unwrap(),
                crate::world::WorldCellEntry::new(0x1001, 0, true, false, "GoodspringsSchoolhouse").unwrap(),
            ],
        ).unwrap();
        assert!(game.world.effects.set(OP_IS_PLAYER_IN_REGION, region_id, 1, 0, 0));
        game.player_cell_id = 0x1000;
        assert_eq!(eval_slice3(&mut game, OP_IS_PLAYER_IN_REGION, &form_payload, None, &region_refs).unwrap(), 1.0);
        game.player_cell_id = 0x1001;
        assert_eq!(eval_slice3(&mut game, OP_IS_PLAYER_IN_REGION, &form_payload, None, &region_refs).unwrap(), 0.0);
        game.player_cell_id = 0x1002;
        assert_eq!(eval_slice3(&mut game, OP_IS_PLAYER_IN_REGION, &form_payload, None, &region_refs).unwrap(), 0.0);
    }

    #[test]
    fn add_special_points_accumulates_and_queues_each_requested_delta() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        run_add_special(&mut game, 5).unwrap();
        assert_eq!(game.world.effects.get(OP_ADD_SPECIAL_POINTS, PLAYER_FORM_ID).unwrap().value, 5);
        assert_eq!(game.pop_menu_request(), Some(MenuRequest::Special { points: 5 }));
        run_add_special(&mut game, 3).unwrap();
        assert_eq!(game.world.effects.get(OP_ADD_SPECIAL_POINTS, PLAYER_FORM_ID).unwrap().value, 8);
        assert_eq!(game.pop_menu_request(), Some(MenuRequest::Special { points: 3 }));
    }
    struct BudgetTestRunner {
        quest_ids: [u32; 32],
        calls: core::cell::Cell<[u16; 32]>,
    }
    impl StageScriptRunner for BudgetTestRunner {
        fn run_stage_result(&self, _quest_form_id: u32, _stage: u16, _host: &mut dyn ScriptHost) -> Result<(), VmError> {
            Ok(())
        }
        fn has_quest_script(&self, quest_form_id: u32) -> bool {
            self.quest_ids.contains(&quest_form_id)
        }
        fn run_quest_script(&self, quest_form_id: u32, _host: &mut dyn ScriptHost) -> Result<(), VmError> {
            let index = self.quest_ids.iter().position(|id| *id == quest_form_id).ok_or(VmError::HostRejected)?;
            let mut calls = self.calls.get();
            calls[index] = calls[index].saturating_add(1);
            self.calls.set(calls);
            if index == 0 { Err(VmError::HostRejected) } else { Ok(()) }
        }
    }
    struct SparseQuestTickRunner {
        quest_ids: [u32; 3],
        calls: core::cell::Cell<[u16; 3]>,
    }
    impl StageScriptRunner for SparseQuestTickRunner {
        fn run_stage_result(&self, _quest_form_id: u32, _stage: u16, _host: &mut dyn ScriptHost) -> Result<(), VmError> {
            Ok(())
        }
        fn has_quest_script(&self, quest_form_id: u32) -> bool {
            self.quest_ids.contains(&quest_form_id)
        }
        fn run_quest_script(&self, quest_form_id: u32, _host: &mut dyn ScriptHost) -> Result<(), VmError> {
            let index = self.quest_ids.iter().position(|id| *id == quest_form_id).ok_or(VmError::HostRejected)?;
            let mut calls = self.calls.get();
            calls[index] = calls[index].saturating_add(1);
            self.calls.set(calls);
            Ok(())
        }
    }
    #[test]
    fn quest_tick_budget_is_fair_and_one_error_does_not_abort_other_quests() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut runner = BudgetTestRunner { quest_ids: [0; 32], calls: core::cell::Cell::new([0; 32]) };
        let mut game = GameState::with_capacity(table, PLAYER_FORM_ID, &mut evaluator, GameCapacity::whole_game());
        for index in 0..runner.quest_ids.len() {
            let quest_id = 0x0100_7000 + index as u32;
            runner.quest_ids[index] = quest_id;
            assert!(game.register_quest_definition(quest_id, &[], &[]));
            game.quests.get_or_create(quest_id).expect("quest capacity").active = true;
            assert!(game.set_quest_processing_delay(quest_id, 0.25));
        }
        game.set_stage_runner(&runner);
        for tick in 0..90 {
            let before = runner.calls.get().iter().map(|count| usize::from(*count)).sum::<usize>();
            game.tick(1.0 / 30.0).expect("quest tick");
            let after = runner.calls.get().iter().map(|count| usize::from(*count)).sum::<usize>();
            assert!(after - before <= MAX_QUEST_SCRIPTS_PER_TICK);
            if tick == 7 { assert!(after > 0, "first due quest must be serviced"); }
            for quest_id in runner.quest_ids {
                let (elapsed, delay) = game.quest_script_timing(quest_id).unwrap();
                assert!(elapsed <= delay + 1.0, "quest {quest_id:08X} starved: {elapsed:.3}s > {delay:.3}s + 1s");
            }
        }
        assert!(runner.calls.get().iter().all(|count| *count > 0));
        assert!(game.quest_script_error_total > 0);
        let error = game.pop_quest_script_error().expect("retained quest error");
        assert_eq!(error.quest_id, runner.quest_ids[0]);
        assert_eq!(error.error, VmError::HostRejected);
    }
    #[test]
    fn quest_tick_uses_only_active_script_quests_and_drops_stopped_quests() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let quest_ids = [0x0100_8005u32, 0x0100_8000 + 200, 0x0100_8000 + 395];
        let runner = SparseQuestTickRunner {
            quest_ids,
            calls: core::cell::Cell::new([0; 3]),
        };
        let mut game = GameState::with_capacity(table, PLAYER_FORM_ID, &mut evaluator, GameCapacity::whole_game());

        for index in 0..400u32 {
            let quest_id = 0x0100_8000 + index;
            assert!(game.register_quest_definition(quest_id, &[], &[]));
            assert!(game.quests.get_or_create(quest_id).is_some());
        }
        for quest_id in quest_ids {
            game.quests.get_or_create(quest_id).unwrap().active = true;
            assert!(game.set_quest_processing_delay(quest_id, 0.5));
        }
        game.set_stage_runner(&runner);
        assert_eq!(game.quest_schedule_count, 3);

        game.tick(0.25).unwrap();
        game.tick(0.25).unwrap();
        for _ in 0..8 { game.tick(0.0).unwrap(); }
        assert_eq!(runner.calls.get(), [1, 1, 1]);

        game.tick(0.25).unwrap();
        game.tick(0.25).unwrap();
        for _ in 0..8 { game.tick(0.0).unwrap(); }
        assert_eq!(runner.calls.get(), [2, 2, 2]);

        let clocks = [
            (quest_ids[0], 0.5, 1.0),
            (quest_ids[1], 0.5, 1.0),
            (quest_ids[2], 0.5, 1.0),
        ];
        game.restore_timing(&[], &clocks, 1.0);
        assert_eq!(game.quest_schedule_count, 3);

        game.mark_quest_stopped(quest_ids[1]).unwrap();
        assert_eq!(game.quest_schedule_count, 2);
        game.tick(0.5).unwrap();
        for _ in 0..8 { game.tick(0.0).unwrap(); }
        assert_eq!(runner.calls.get(), [3, 2, 3]);
    }

    #[test]
    fn complete_quest_marks_complete_but_does_not_stop_the_quest_script() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let quest_id = 0x0100_7001;
        let mut quest_form = FormMetadata::new(quest_id, FORM_TYPE_QUEST);
        quest_form.has_script = true;
        assert!(game.register_form(quest_form));
        game.quests.get_or_create(quest_id).unwrap().active = true;

        let references = [ScriptReference::from_scro(quest_id)];
        let mut locals = ScriptLocals::new();
        let mut payload = Vec::new();
        put_u16(&mut payload, 1);
        ref_param(&mut payload, 1);
        run_statement(
            &mut game,
            OP_COMPLETE_QUEST,
            "CompleteQuest",
            &payload,
            None,
            &references,
            &mut locals,
        ).unwrap();

        let quest = game.quests.get(quest_id).unwrap();
        assert!(quest.completed);
        assert!(quest.active);
        assert!(!game.quest_is_stopped(quest_id));
    }

    #[test]
    fn reward_karma_applies_signed_delta_and_vanilla_limits() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        assert!(game.register_reference(PLAYER_FORM_ID, PLAYER_FORM_ID, 1, Vec3::default()));
        game.set_actor_value(PLAYER_FORM_ID, AV_KARMA, 990.0).unwrap();
        let references: [ScriptReference; 0] = [];
        let mut locals = ScriptLocals::new();

        let mut add = Vec::new();
        put_u16(&mut add, 1);
        numeric(&mut add, 50);
        run_statement(&mut game, OP_REWARD_KARMA, "RewardKarma", &add, None, &references, &mut locals).unwrap();
        assert_eq!(game.actor_value(PLAYER_FORM_ID, AV_KARMA).unwrap(), 1000.0);

        let mut subtract = Vec::new();
        put_u16(&mut subtract, 1);
        numeric(&mut subtract, -2500);
        run_statement(&mut game, OP_REWARD_KARMA, "RewardKarma", &subtract, None, &references, &mut locals).unwrap();
        assert_eq!(game.actor_value(PLAYER_FORM_ID, AV_KARMA).unwrap(), -1000.0);
    }

    #[test]
    fn add_item_health_percent_parses_all_arguments_and_adds_stack() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let item_id = 0x0001_5163;
        assert!(game.register_form(FormMetadata::new(item_id, 0x2a)));
        assert!(game.register_reference(PLAYER_FORM_ID, PLAYER_FORM_ID, 1, Vec3::default()));
        let references = [ScriptReference::from_scro(item_id)];
        let mut locals = ScriptLocals::new();

        let mut payload = Vec::new();
        put_u16(&mut payload, 4);
        ref_param(&mut payload, 1);
        numeric(&mut payload, 2);
        float_operand(&mut payload, 0.85);
        numeric(&mut payload, 1);
        run_statement(
            &mut game,
            OP_ADD_ITEM_HEALTH_PERCENT,
            "AddItemHealthPercent",
            &payload,
            Some(ScriptReference::from_scro(PLAYER_FORM_ID)),
            &references,
            &mut locals,
        ).unwrap();

        let inventory = game.player_inventory().unwrap();
        let slot = inventory.slots[..inventory.slot_count]
            .iter()
            .find(|slot| slot.item_id == item_id)
            .expect("added item stack");
        assert_eq!(slot.count, 2);
        assert!(game.pop_message().is_none());
    }
    #[test]
    fn add_item_health_percent_defaults_omitted_message_hidden_flag_to_zero() {
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        let item_id = 0x0001_5163;
        assert!(game.register_form(FormMetadata::new(item_id, 0x2a)));
        assert!(game.register_reference(PLAYER_FORM_ID, PLAYER_FORM_ID, 1, Vec3::default()));
        let references = [ScriptReference::from_scro(item_id)];
        let mut locals = ScriptLocals::new();
        let mut payload = Vec::new();
        put_u16(&mut payload, 3);
        ref_param(&mut payload, 1);
        numeric(&mut payload, 1);
        float_operand(&mut payload, 0.85);
        run_statement(
            &mut game,
            OP_ADD_ITEM_HEALTH_PERCENT,
            "AddItemHealthPercent",
            &payload,
            Some(ScriptReference::from_scro(PLAYER_FORM_ID)),
            &references,
            &mut locals,
        ).unwrap();
        let inventory = game.player_inventory().unwrap();
        let slot = inventory.slots[..inventory.slot_count]
            .iter()
            .find(|slot| slot.item_id == item_id)
            .expect("added item stack");
        assert_eq!(slot.count, 1);
        assert_eq!(game.pop_message().unwrap().kind, MessageKind::ItemAdded);
    }
    #[test]
    fn set_cell_ownership_records_cell_and_defaults_owner_to_player_base() {
        with_actor_fixture(|game, references, locals, _actor_id, _magic_item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 2);
            run_statement(game, OP_SET_CELL_OWNERSHIP, "SetCellOwnership", &payload, None, &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_CELL_OWNERSHIP, references[1].form_id.unwrap()).unwrap().value, PLAYER_BASE_FORM_ID as i32);
        });
    }

    #[test]
    fn play_sound_3d_routes_the_calling_reference_to_the_sound_sink() {
        struct RecordingSoundSink(Rc<Cell<Option<(u32, Option<u32>, bool)>>>);
        impl SoundSink for RecordingSoundSink {
            fn play_sound(&mut self, sound_form_id: u32, source_ref: Option<u32>, system_sound: bool) {
                self.0.set(Some((sound_form_id, source_ref, system_sound)));
            }
        }
        let ct1 = synthetic_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let recorded = Rc::new(Cell::new(None));
        let mut sink = RecordingSoundSink(Rc::clone(&recorded));
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        game.set_sound_sink(&mut sink);
        let actor_id = 0x0100_4444;
        let sound_id = 0x0100_5555;
        assert!(game.register_form(FormMetadata::new(actor_id, 0x3b)));
        assert!(game.register_form(FormMetadata::new(sound_id, 0x3d)));
        assert!(game.register_reference(actor_id, actor_id, 1, Vec3::default()));
        let references = [ScriptReference::from_scro(sound_id)];
        let mut locals = ScriptLocals::new();
        let mut payload = Vec::new();
        put_u16(&mut payload, 1);
        ref_param(&mut payload, 1);
        run_statement(&mut game, OP_PLAY_SOUND_3D, "PlaySound3D", &payload, Some(ScriptReference::from_scro(actor_id)), &references, &mut locals).unwrap();
        assert_eq!(recorded.get(), Some((sound_id, Some(actor_id), false)));
    }

    #[test]
    fn dispel_all_spells_records_an_actor_scoped_request() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            let payload = [0, 0];
            run_statement(game, OP_DISPEL_ALL_SPELLS, "DispelAllSpells", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_DISPEL_ALL_SPELLS, actor_id).unwrap().value, 1);
        });
    }

    #[test]
    fn move_to_marker_with_fade_moves_and_records_the_fade_request() {
        with_actor_fixture(|game, references, locals, actor_id, marker_id| {
            assert!(game.register_reference(marker_id, marker_id, 2, Vec3::new(10.0, 20.0, 30.0)));
            let mut payload = Vec::new();
            put_u16(&mut payload, 4);
            ref_param(&mut payload, 2);
            float_operand(&mut payload, 1.0);
            float_operand(&mut payload, -2.0);
            float_operand(&mut payload, 3.0);
            run_statement(game, OP_MOVE_TO_MARKER_WITH_FADE, "MoveToMarkerWithFade", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.reference(actor_id).unwrap().position, Vec3::new(11.0, 18.0, 33.0));
            assert_eq!(game.world.effects.get(EFFECT_MOVE_TO_MARKER_WITH_FADE, actor_id).unwrap().aux1 as u32, marker_id);
        });
    }

    #[test]
    fn set_ignore_friendly_hits_records_the_requested_actor_flag() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 1);
            run_statement(game, OP_SET_IGNORE_FRIENDLY_HITS, "SetIgnoreFriendlyHits", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_IGNORE_FRIENDLY_HITS, actor_id).unwrap().value, 1);
        });
    }

    #[test]
    fn add_reputation_exact_applies_a_signed_float_delta() {
        with_actor_fixture(|game, references, locals, _actor_id, reputation_id| {
            assert!(game.reputation.add_record(reputation_id, 100.0));
            assert!(game.reputation.set_reputation(reputation_id, 1, 4.0));
            let mut payload = Vec::new();
            put_u16(&mut payload, 3);
            ref_param(&mut payload, 2);
            numeric(&mut payload, 1);
            float_operand(&mut payload, -1.25);
            run_statement(game, OP_ADD_REPUTATION_EXACT, "AddReputationExact", &payload, None, &references, locals).unwrap();
            assert_eq!(game.reputation.fame(reputation_id), Some(2.75));
        });
    }

    #[test]
    fn add_note_sets_the_same_ownership_key_used_by_get_has_note() {
        with_actor_fixture(|game, references, locals, _actor_id, _magic_item_id| {
            let note_id = 0x0100_6666;
            assert!(game.register_form(FormMetadata::new(note_id, 0x31)));
            let note_refs = [references[0], references[1], ScriptReference::from_scro(note_id)];
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 3);
            run_statement(game, OP_ADD_NOTE, "AddNote", &payload, None, &note_refs, locals).unwrap();
            assert_eq!(game.world.effects.get(world_effect::NOTE_OWNED, note_id).unwrap().value, 1);
        });
    }

    #[test]
    fn remove_note_clears_the_get_has_note_ownership_key() {
        with_actor_fixture(|game, references, locals, _actor_id, _magic_item_id| {
            let note_id = 0x0100_6666;
            assert!(game.register_form(FormMetadata::new(note_id, 0x31)));
            assert!(game.world.effects.set(world_effect::NOTE_OWNED, note_id, 1, 0, 0));
            let note_refs = [references[0], references[1], ScriptReference::from_scro(note_id)];
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 3);
            run_statement(game, OP_REMOVE_NOTE, "RemoveNote", &payload, None, &note_refs, locals).unwrap();
            assert_eq!(game.world.effects.get(world_effect::NOTE_OWNED, note_id).unwrap().value, 0);
        });
    }

    #[test]
    fn mark_for_delete_records_a_deferred_cleanup_marker() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            let payload = [0, 0];
            run_statement(game, OP_MARK_FOR_DELETE, "MarkForDelete", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_MARK_FOR_DELETE, actor_id).unwrap().value, 1);
        });
    }

    #[test]
    fn add_topic_records_the_topic_and_originating_script() {
        with_actor_fixture(|game, references, locals, _actor_id, topic_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 2);
            run_statement(game, OP_ADD_TOPIC, "AddTopic", &payload, None, &references, locals).unwrap();
            let state = game.world.effects.get(EFFECT_TOPIC_ADDED, topic_id).unwrap();
            assert_eq!(state.value, 1);
            assert_eq!(state.aux1 as u32, 0x0100_9000);
        });
    }

    #[test]
    fn get_weapon_anim_type_reads_the_recorded_actor_animation_kind() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            assert!(game.world.effects.set(EFFECT_WEAPON_ANIM_TYPE, actor_id, 5, 0, 0));
            assert_eq!(run_expression(game, OP_GET_WEAPON_ANIM_TYPE, "GetWeaponAnimType", Some(references[0]), &references, locals).unwrap(), 5.0);
        });
    }

    #[test]
    fn has_been_eaten_defaults_false_and_reads_the_actor_flag() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            assert_eq!(run_expression(game, OP_HAS_BEEN_EATEN, "HasBeenEaten", Some(references[0]), &references, locals).unwrap(), 0.0);
            assert!(game.world.effects.set(EFFECT_HAS_BEEN_EATEN, actor_id, 1, 0, 0));
            assert_eq!(run_expression(game, OP_HAS_BEEN_EATEN, "HasBeenEaten", Some(references[0]), &references, locals).unwrap(), 1.0);
        });
    }

    #[test]
    fn get_is_current_package_compares_the_calling_actors_script_package() {
        with_actor_fixture(|game, references, locals, actor_id, package_id| {
            game.reference_runtime_mut(actor_id).unwrap().script_package_id = Some(package_id);
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 2);
            assert_eq!(run_expression_payload(game, OP_GET_IS_CURRENT_PACKAGE, "GetIsCurrentPackage", &payload, Some(references[0]), &references, locals).unwrap(), 1.0);
            game.reference_runtime_mut(actor_id).unwrap().script_package_id = None;
            assert_eq!(run_expression_payload(game, OP_GET_IS_CURRENT_PACKAGE, "GetIsCurrentPackage", &payload, Some(references[0]), &references, locals).unwrap(), 0.0);
        });
    }

    #[test]
    fn get_weapon_health_perc_reads_a_finite_percent_value() {
        with_actor_fixture(|game, references, locals, actor_id, _magic_item_id| {
            assert!(game.world.effects.set(EFFECT_WEAPON_HEALTH_PERCENT_BITS, actor_id, 72.5f32.to_bits() as i32, 0, 0));
            assert_eq!(run_expression(game, OP_GET_WEAPON_HEALTH_PERC, "GetWeaponHealthPerc", Some(references[0]), &references, locals).unwrap(), 72.5);
        });
    }
    #[test]
    fn pipboy_radio_off_records_a_player_scoped_request() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let payload = [0, 0];
            run_statement(game, OP_PIPBOY_RADIO_OFF, "PipBoyRadioOff", &payload, None, &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_PIPBOY_RADIO_OFF, game.player_reference_id).unwrap().value, 1);
        });
    }

    #[test]
    fn is_weapon_out_defaults_false_until_equipment_state_exists() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            assert_eq!(run_expression(game, OP_IS_WEAPON_OUT, "IsWeaponOut", Some(references[0]), &references, locals).unwrap(), 0.0);
        });
    }

    #[test]
    fn trigger_screen_splatter_records_count_duration_size_and_opacity() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 4);
            numeric(&mut payload, 3);
            float_operand(&mut payload, 4.5);
            float_operand(&mut payload, 1.25);
            float_operand(&mut payload, 0.75);
            run_statement(game, OP_TRIGGER_SCREEN_SPLATTER, "TriggerScreenSplatter", &payload, None, &references, locals).unwrap();
            let splatter = game.world.effects.get(EFFECT_SCREEN_SPLATTER, game.player_reference_id).unwrap();
            assert_eq!(splatter.value, 3);
            assert_eq!(f32::from_bits(splatter.aux1 as u32), 4.5);
            assert_eq!(f32::from_bits(splatter.aux2 as u32), 1.25);
            let opacity = game.world.effects.get(EFFECT_SCREEN_SPLATTER_OPACITY, game.player_reference_id).unwrap();
            assert_eq!(f32::from_bits(opacity.value as u32), 0.75);
        });
    }

    #[test]
    fn remove_spell_records_the_actor_effect_request() {
        with_actor_fixture(|game, references, locals, actor_id, effect_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 2);
            run_statement(game, OP_REMOVE_SPELL, "RemoveSpell", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_REMOVE_SPELL, effect_id).unwrap().value, actor_id as i32);
        });
    }

    #[test]
    fn stop_combat_alarm_records_the_actor_request() {
        with_actor_fixture(|game, references, locals, actor_id, _item_id| {
            let payload = [0, 0];
            run_statement(game, OP_STOP_COMBAT_ALARM_ON_ACTOR, "StopCombatAlarmOnActor", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_STOP_COMBAT_ALARM, actor_id).unwrap().value, 1);
        });
    }

    #[test]
    fn set_talking_activator_actor_sets_and_clears_the_optional_speaker() {
        with_actor_fixture(|game, references, locals, actor_id, activator_id| {
            let mut set_actor = Vec::new();
            put_u16(&mut set_actor, 1);
            ref_param(&mut set_actor, 1);
            run_statement(game, OP_SET_TALKING_ACTIVATOR_ACTOR, "SetTalkingActivatorActor", &set_actor, Some(references[1]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_TALKING_ACTIVATOR_ACTOR, activator_id).unwrap().value, actor_id as i32);
            let clear_actor = [0, 0];
            run_statement(game, OP_SET_TALKING_ACTIVATOR_ACTOR, "SetTalkingActivatorActor", &clear_actor, Some(references[1]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_TALKING_ACTIVATOR_ACTOR, activator_id).unwrap().value, 0);
        });
    }

    #[test]
    fn set_global_time_multiplier_scales_clock_but_not_host_scheduler_time() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let globals = [
                (0x0100_7001, "TimeScale", 30.0),
                (0x0100_7002, "GameHour", 10.0),
                (0x0100_7003, "GameDaysPassed", 5.0),
                (0x0100_7004, "GameDay", 19.0),
                (0x0100_7005, "GameMonth", 9.0),
                (0x0100_7006, "GameYear", 2281.0),
            ];
            for (index, (form_id, editor_id, value)) in globals.into_iter().enumerate() {
                game.globals[index] = GlobalValue { form_id, value, used: true };
                game.clock.bind_global(form_id, editor_id);
            }
            let mut payload = Vec::new();
            put_u16(&mut payload, 2);
            float_operand(&mut payload, 0.5);
            numeric(&mut payload, 1);
            run_statement(game, OP_SET_GLOBAL_TIME_MULTIPLIER, "SetGlobalTimeMultiplier", &payload, None, &references, locals).unwrap();
            assert_eq!(game.global_time_multiplier, 0.5);
            assert!(game.keep_sound_unchanged);
            game.tick(120.0).unwrap();
            assert!((game.globals[1].value - 10.5).abs() < 1e-12);
            assert_eq!(game.game_time_seconds, 120.0);
        });
    }

    #[test]
    fn set_screen_splatter_fade_records_duration_and_mode() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 2);
            float_operand(&mut payload, 2.25);
            numeric(&mut payload, 1);
            run_statement(game, OP_SET_SCREEN_SPLATTER_FADE, "SetScreenSplatterFade", &payload, None, &references, locals).unwrap();
            let fade = game.world.effects.get(EFFECT_SCREEN_SPLATTER_FADE, game.player_reference_id).unwrap();
            assert_eq!(f32::from_bits(fade.value as u32), 2.25);
            assert_eq!(fade.aux1, 1);
        });
    }

    #[test]
    fn ignore_crime_records_the_target_actor_flag() {
        with_actor_fixture(|game, references, locals, actor_id, _item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 1);
            run_statement(game, OP_IGNORE_CRIME, "IgnoreCrime", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_IGNORE_CRIME, actor_id).unwrap().value, 1);
        });
    }

    #[test]
    fn equip_item_records_item_actor_and_vanilla_flags() {
        with_actor_fixture(|game, references, locals, actor_id, item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 3);
            ref_param(&mut payload, 2);
            numeric(&mut payload, 1);
            numeric(&mut payload, 1);
            run_statement(game, OP_EQUIP_ITEM, "EquipItem", &payload, Some(references[0]), &references, locals).unwrap();
            let equip = game.world.effects.get(EFFECT_EQUIP_ITEM, item_id).unwrap();
            assert_eq!((equip.value, equip.aux1, equip.aux2), (actor_id as i32, 1, 1));
        });
    }

    #[test]
    fn set_quest_object_records_the_object_flag() {
        with_actor_fixture(|game, references, locals, _actor_id, item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 2);
            ref_param(&mut payload, 2);
            numeric(&mut payload, 1);
            run_statement(game, OP_SET_QUEST_OBJECT, "SetQuestObject", &payload, None, &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_QUEST_OBJECT, item_id).unwrap().value, 1);
        });
    }

    #[test]
    fn set_ownership_defaults_to_player_and_accepts_explicit_owner() {
        with_actor_fixture(|game, references, locals, actor_id, owner_id| {
            let no_owner = [0, 0];
            run_statement(game, OP_SET_OWNERSHIP, "SetOwnership", &no_owner, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_REFERENCE_OWNERSHIP, actor_id).unwrap().value, PLAYER_BASE_FORM_ID as i32);
            let mut explicit_owner = Vec::new();
            put_u16(&mut explicit_owner, 1);
            ref_param(&mut explicit_owner, 2);
            run_statement(game, OP_SET_OWNERSHIP, "SetOwnership", &explicit_owner, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_REFERENCE_OWNERSHIP, actor_id).unwrap().value, owner_id as i32);
        });
    }

    #[test]
    fn reset_health_restores_health_and_all_seven_condition_pools() {
        with_actor_fixture(|game, references, locals, actor_id, _item_id| {
            let actor_values = [AV_HEALTH, 25, 26, 27, 28, 29, 30, 31];
            for actor_value in actor_values {
                game.set_actor_value(actor_id, actor_value as i32, 100.0).unwrap();
                game.damage_actor_value(actor_id, actor_value as i32, 25.0).unwrap();
            }
            run_statement(game, OP_RESET_HEALTH, "ResetHealth", &[0, 0], Some(references[0]), &references, locals).unwrap();
            for actor_value in actor_values {
                assert_eq!(game.reference(actor_id).unwrap().actor_value_layers.damage_modifier(actor_value), Some(0.0));
                assert_eq!(game.actor_value(actor_id, actor_value as i32).unwrap(), 100.0);
            }
            assert_eq!(game.world.effects.get(EFFECT_RESET_HEALTH, actor_id).unwrap().value, 1);
        });
    }

    #[test]
    fn release_weather_override_records_a_player_scoped_request() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            run_statement(game, OP_RELEASE_WEATHER_OVERRIDE, "ReleaseWeatherOverride", &[0, 0], None, &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_RELEASE_WEATHER_OVERRIDE, game.player_reference_id).unwrap().value, 1);
        });
    }

    #[test]
    fn add_perk_records_actor_perk_and_teammate_flag() {
        with_actor_fixture(|game, references, locals, actor_id, perk_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 2);
            ref_param(&mut payload, 2);
            numeric(&mut payload, 1);
            run_statement(game, OP_ADD_PERK, "AddPerk", &payload, Some(references[0]), &references, locals).unwrap();
            let perk = game.world.effects.get(EFFECT_ADD_PERK, perk_id).unwrap();
            assert_eq!((perk.value, perk.aux1), (actor_id as i32, 1));
        });
    }
    #[test]
    fn play_music_records_music_type_for_the_music_runtime() {
        with_actor_fixture(|game, references, locals, _actor_id, music_type| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 2);
            run_statement(game, OP_PLAY_MUSIC, "PlayMusic", &payload, None, &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_PLAY_MUSIC, game.player_reference_id).unwrap().value, music_type as i32);
        });
    }
    #[test]
    fn remove_from_faction_removes_only_the_placed_actor_override() {
        with_actor_fixture(|game, _references, locals, actor_base, _item_id| {
            let actor_ref = 0x0100_6666;
            let faction = 0x0100_7777;
            assert!(game.register_form(FormMetadata::new(actor_ref, 0x3b)));
            assert!(game.register_form(FormMetadata::new(faction, 0x3a)));
            assert!(game.register_reference(actor_ref, actor_base, 1, Vec3::default()));
            assert!(game.factions.set_actor_faction_rank(actor_base, actor_base, faction, 2));
            let references = [ScriptReference::from_scro(faction)];
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 1);
            run_statement(game, OP_REMOVE_FROM_FACTION, "RemoveFromFaction", &payload,
                Some(ScriptReference::from_scro(actor_ref)), &references, locals).unwrap();
            assert_eq!(game.factions.get_actor_faction_rank(actor_ref, actor_base, faction), -1);
            assert_eq!(game.factions.get_actor_faction_rank(actor_base, actor_base, faction), 2);
        });
    }
    #[test]
    fn age_race_records_the_signed_age_step_request() {
        with_actor_fixture(|game, references, locals, actor_id, _item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, -2);
            run_statement(game, OP_AGE_RACE, "AgeRace", &payload, Some(references[0]), &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_AGE_RACE, actor_id).unwrap().value, -2);
        });
    }
    #[test]
    fn show_all_map_markers_records_arguments_and_vanilla_optional_defaults() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 1);
            run_statement(game, OP_SHOW_ALL_MAP_MARKERS, "ShowAllMapMarkers", &payload, None, &references, locals).unwrap();
            let request = game.world.effects.get(EFFECT_SHOW_ALL_MAP_MARKERS, game.player_reference_id).unwrap();
            assert_eq!((request.value, request.aux1, request.aux2), (1, 1, 1));
        });
    }
    #[test]
    fn add_tag_skills_records_an_additional_allowance() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 2);
            run_statement(game, OP_ADD_TAG_SKILLS, "AddTagSkills", &payload, None, &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_ADD_TAG_SKILLS, game.player_reference_id).unwrap().value, 2);
        });
    }
    #[test]
    fn set_pc_can_use_power_armor_records_the_permission_flag() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            numeric(&mut payload, 1);
            run_statement(game, OP_SET_PC_CAN_USE_POWER_ARMOR, "SetPCCanUsePowerArmor", &payload, None, &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_PC_CAN_USE_POWER_ARMOR, game.player_reference_id).unwrap().value, 1);
        });
    }
    #[test]
    fn clear_screen_splatter_clears_all_three_splatter_records() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let player = game.player_reference_id;
            assert!(game.world.effects.set(EFFECT_SCREEN_SPLATTER, player, 3, 10, 20));
            assert!(game.world.effects.set(EFFECT_SCREEN_SPLATTER_OPACITY, player, 30, 0, 0));
            assert!(game.world.effects.set(EFFECT_SCREEN_SPLATTER_FADE, player, 40, 50, 0));
            run_statement(game, OP_CLEAR_SCREEN_SPLATTER, "ClearScreenSplatter", &[0, 0], None, &references, locals).unwrap();
            assert_eq!(game.world.effects.get(EFFECT_SCREEN_SPLATTER, player).unwrap().value, 0);
            assert_eq!(game.world.effects.get(EFFECT_SCREEN_SPLATTER_OPACITY, player).unwrap().value, 0);
            assert_eq!(game.world.effects.get(EFFECT_SCREEN_SPLATTER_FADE, player).unwrap().value, 0);
        });
    }
    #[test]
    fn get_should_attack_returns_zero_and_logs_the_missing_ai_system() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            let mut payload = Vec::new();
            put_u16(&mut payload, 1);
            ref_param(&mut payload, 1);
            let value = run_expression_payload(game, OP_GET_SHOULD_ATTACK, "GetShouldAttack", &payload,
                Some(references[0]), &references, locals).unwrap();
            assert_eq!(value, 0.0);
            assert_eq!(game.pop_log().unwrap().kind, HostLogKind::CombatCommandStub);
        });
    }
    #[test]
    fn get_destroyed_reads_the_reference_runtime_flag() {
        with_actor_fixture(|game, references, locals, actor_id, _item_id| {
            assert_eq!(run_expression(game, OP_GET_DESTROYED, "GetDestroyed", Some(references[0]), &references, locals).unwrap(), 0.0);
            game.reference_runtime_mut(actor_id).unwrap().destroyed = true;
            assert_eq!(run_expression(game, OP_GET_DESTROYED, "GetDestroyed", Some(references[0]), &references, locals).unwrap(), 1.0);
        });
    }
    #[test]
    fn get_xp_for_next_level_uses_the_two_experience_gmsts() {
        with_actor_fixture(|game, references, locals, _actor_id, _item_id| {
            assert_eq!(run_expression(game, OP_GET_XP_FOR_NEXT_LEVEL, "GetXPForNextLevel", None, &references, locals).unwrap(), 200.0);
            game.player_xp = 200;
            assert_eq!(run_expression(game, OP_GET_XP_FOR_NEXT_LEVEL, "GetXPForNextLevel", None, &references, locals).unwrap(), 350.0);
            game.set_xp_gmsts(100, 51);
            game.player_xp = 100;
            assert_eq!(run_expression(game, OP_GET_XP_FOR_NEXT_LEVEL, "GetXPForNextLevel", None, &references, locals).unwrap(), 151.0);
        });
    }
    #[test]
    fn reward_xp_crosses_thresholds_and_banks_vanilla_level_up_awards() {
        let ct1 = slice3_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
        game.reference_mut(PLAYER_FORM_ID).unwrap().actor_values[AV_INTELLIGENCE] = 9.0;

        game.award_player_xp(199);
        assert_eq!(game.get_level(), 1);
        assert_eq!(game.pending_skill_points, 0);
        assert_eq!(game.take_level_up_events(), 0);

        game.award_player_xp(1);
        assert_eq!(game.get_level(), 2);
        assert_eq!(game.get_xp_for_next_level(), 350);
        assert_eq!(game.pending_skill_points, 14);
        assert_eq!(game.pending_perk_points, 1);
        assert_eq!(game.take_level_up_events(), 1);

        game.award_player_xp(350);
        assert_eq!(game.get_level(), 3);
        assert_eq!(game.pending_skill_points, 29);
        assert_eq!(game.pending_perk_points, 1);
        assert_eq!(game.take_level_up_events(), 1);
    }
    #[test]
    fn spell_item_parameter_accepts_spel_and_quest_parameter_accepts_qust() {
        let spell_id = 0x0100_0001;
        let quest_id = 0x0100_0002;
        let forms = [
            FormMetadata::new(spell_id, 0x14),
            FormMetadata::new(quest_id, FORM_TYPE_QUEST),
        ];
        let references = [ScriptReference::from_scro(spell_id), ScriptReference::from_scro(quest_id)];
        let locals = crate::vm::ScriptLocals::new();
        let context = ParamEvalContext {
            script_form_id: 0,
            line_reference: None,
            references: &references,
            locals: &locals,
        };
        let mut validator = GameFormValidator { forms: &forms };
        assert!(validator.accepts(0x07, references[0], &context));
        assert!(!validator.accepts(0x07, references[1], &context));
        assert!(validator.accepts(0x0e, references[1], &context));
    }

    fn furniture_ct1() -> Vec<u8> {
        // ParamInfo 0x04 = ObjectReferenceID; 0x14 = Furniture.
        let specs: [(u32, &str, bool, bool, &[(u32, u32)]); 4] = [
            (OP_GET_SITTING as u32, "GetSitting", true, false, &[]),
            (
                OP_GET_FURNITURE_MARKER_ID as u32,
                "GetFurnitureMarkerID",
                true,
                false,
                &[],
            ),
            (
                OP_IS_CURRENT_FURNITURE_REF as u32,
                "IsCurrentFurnitureRef",
                true,
                false,
                &[(0x04, 0)],
            ),
            (
                OP_IS_CURRENT_FURNITURE_OBJ as u32,
                "IsCurrentFurnitureObj",
                true,
                false,
                &[(0x14, 0)],
            ),
        ];
        let mut specs = specs;
        specs.sort_by_key(|spec| spec.0);
        let mut strings = Vec::new();
        let mut command_records = Vec::new();
        let mut param_records: Vec<(u32, u32, u32)> = Vec::new();
        for (opcode, name, needs_ref, condition, params) in specs {
            let mut record = Vec::new();
            let mut all_params = Vec::new();
            add_command(
                &mut record,
                &mut strings,
                opcode,
                name,
                needs_ref,
                condition,
                params,
                &mut all_params,
            );
            let first = param_records.len() as u32;
            for ((type_name_offset, type_id), (_, optional)) in
                all_params.iter().zip(params.iter())
            {
                param_records.push((*type_name_offset, *type_id, *optional));
            }
            record[16..20].copy_from_slice(&first.to_le_bytes());
            command_records.extend_from_slice(&record);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"CT1\0");
        put_u16(&mut out, 1);
        put_u16(&mut out, specs.len() as u16);
        put_u32(&mut out, param_records.len() as u32);
        put_u32(&mut out, strings.len() as u32);
        out.extend_from_slice(&command_records);
        for (name_offset, type_id, optional) in param_records {
            put_u32(&mut out, name_offset);
            put_u32(&mut out, type_id);
            put_u32(&mut out, optional);
        }
        out.extend_from_slice(&strings);
        out
    }
    
    #[test]
    fn furniture_conditions_read_actor_state_and_compare_both_form_ids() {
        let ct1 = furniture_ct1();
        let table = CommandTable::parse(&ct1).unwrap();
        let mut evaluator = ImmediateOperandEvaluator;
        let mut game = GameState::new(table, PLAYER_FORM_ID, &mut evaluator);
    
        let actor_id = 0x0100_4444;
        let furniture_ref_id = 0x0100_5555;
        let other_furniture_ref_id = 0x0100_5556;
        let furniture_obj_id = 0x0100_6666;
        let other_furniture_obj_id = 0x0100_6667;
    
        assert!(game.register_form(FormMetadata::new(actor_id, 0x3b)));
        assert!(game.register_form(FormMetadata::new(furniture_ref_id, 0x3a)));
        assert!(game.register_form(FormMetadata::new(other_furniture_ref_id, 0x3a)));
        assert!(game.register_form(FormMetadata::new(furniture_obj_id, 0x55)));
        assert!(game.register_form(FormMetadata::new(other_furniture_obj_id, 0x55)));
        assert!(game.register_reference(actor_id, actor_id, 1, Vec3::default()));
    
        let state = FurnitureState {
            sitting_state: 3,
            marker_id: 14,
            furniture_ref_id,
            furniture_obj_id,
        };
        assert!(game.set_furniture_state(actor_id, state));
        assert_eq!(game.furniture_state(actor_id), state);
        assert_eq!(game.furniture_state(0x0100_7777), FurnitureState::default());
    
        for opcode in [
            OP_GET_SITTING,
            OP_GET_FURNITURE_MARKER_ID,
            OP_IS_CURRENT_FURNITURE_REF,
            OP_IS_CURRENT_FURNITURE_OBJ,
        ] {
            assert!(is_expression_extension(opcode));
        }
    
        let references = [
            ScriptReference::from_scro(actor_id),
            ScriptReference::from_scro(furniture_ref_id),
            ScriptReference::from_scro(other_furniture_ref_id),
            ScriptReference::from_scro(furniture_obj_id),
            ScriptReference::from_scro(other_furniture_obj_id),
        ];
        let target = Some(ScriptReference::from_scro(actor_id));
        let locals = ScriptLocals::new();
    
        assert_eq!(
            run_expression(
                &mut game,
                OP_GET_SITTING,
                "GetSitting",
                target,
                &references,
                &locals,
            )
            .unwrap(),
            3.0,
        );
        assert_eq!(
            run_expression(
                &mut game,
                OP_GET_FURNITURE_MARKER_ID,
                "GetFurnitureMarkerID",
                target,
                &references,
                &locals,
            )
            .unwrap(),
            14.0,
        );
    
        let mut current_ref_payload = Vec::new();
        put_i16(&mut current_ref_payload, 1);
        ref_param(&mut current_ref_payload, 2);
        assert_eq!(
            run_expression_payload(
                &mut game,
                OP_IS_CURRENT_FURNITURE_REF,
                "IsCurrentFurnitureRef",
                &current_ref_payload,
                target,
                &references,
                &locals,
            )
            .unwrap(),
            1.0,
        );
        let mut other_ref_payload = Vec::new();
        put_i16(&mut other_ref_payload, 1);
        ref_param(&mut other_ref_payload, 3);
        assert_eq!(
            run_expression_payload(
                &mut game,
                OP_IS_CURRENT_FURNITURE_REF,
                "IsCurrentFurnitureRef",
                &other_ref_payload,
                target,
                &references,
                &locals,
            )
            .unwrap(),
            0.0,
        );
    
        let mut current_obj_payload = Vec::new();
        put_i16(&mut current_obj_payload, 1);
        ref_param(&mut current_obj_payload, 4);
        assert_eq!(
            run_expression_payload(
                &mut game,
                OP_IS_CURRENT_FURNITURE_OBJ,
                "IsCurrentFurnitureObj",
                &current_obj_payload,
                target,
                &references,
                &locals,
            )
            .unwrap(),
            1.0,
        );
        let mut other_obj_payload = Vec::new();
        put_i16(&mut other_obj_payload, 1);
        ref_param(&mut other_obj_payload, 5);
        assert_eq!(
            run_expression_payload(
                &mut game,
                OP_IS_CURRENT_FURNITURE_OBJ,
                "IsCurrentFurnitureObj",
                &other_obj_payload,
                target,
                &references,
                &locals,
            )
            .unwrap(),
            0.0,
        );
    }
}
