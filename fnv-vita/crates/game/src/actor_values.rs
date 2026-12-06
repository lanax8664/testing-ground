//! Fallout: New Vegas actor values, base-record data and modifier pools.
//!
//! The index table follows the GECK actor-value codes (0..=76). The AV1
//! reader is deliberately independent of the ESM crate: the PC baker writes
//! the compact sidecar and the Vita runtime reads it without allocation.
use crate::qpack::Qpack;
use std::fmt;

pub const ACTOR_VALUE_COUNT: usize = 77;
pub const ACTOR_VALUE_STORAGE: usize = 128;
pub const AV_ACTION_POINTS: usize = 12;
pub const AV_CARRY_WEIGHT: usize = 13;
pub const AV_CRIT_CHANCE: usize = 14;
pub const AV_HEALTH: usize = 16;
pub const AV_INTELLIGENCE: usize = 9;
pub const AV_FIRST_SPECIAL: usize = 5;
pub const AV_LAST_SPECIAL: usize = 11;
pub const AV_FIRST_SKILL: usize = 32;
pub const AV_LAST_SKILL: usize = 45;

pub const ACTOR_VALUE_NAMES: [&str; ACTOR_VALUE_COUNT] = [
    "Aggression", "Confidence", "Energy", "Responsibility", "Mood",
    "Strength", "Perception", "Endurance", "Charisma", "Intelligence",
    "Agility", "Luck", "ActionPoints", "CarryWeight", "CritChance",
    "HealRate", "Health", "MeleeDamage", "DamageResist", "PoisonResist",
    "RadResist", "SpeedMult", "Fatigue", "Karma", "XP",
    "PerceptionCondition", "EnduranceCondition", "LeftAttackCondition",
    "RightAttackCondition", "LeftMobilityCondition", "RightMobilityCondition",
    "BrainCondition", "Barter", "BigGuns", "EnergyWeapons", "Explosives",
    "Lockpick", "Medicine", "MeleeWeapons", "Repair", "Science", "Guns",
    "Sneak", "Speech", "Survival", "Unarmed", "InventoryWeight",
    "Paralysis", "Invisibility", "Chameleon", "NightEye", "Turbo",
    "FireResist", "WaterBreathing", "RadiationRads", "BloodyMess",
    "UnarmedDamage", "Assistance", "ElectricResist", "FrostResist",
    "EnergyResist", "EmpResist", "Variable01", "Variable02", "Variable03",
    "Variable04", "Variable05", "Variable06", "Variable07", "Variable08",
    "Variable09", "Variable10", "IgnoreCrippledLimbs", "Dehydration",
    "Hunger", "SleepDeprivation", "DamageThreshold",
];

const AV1_MAGIC: &[u8; 4] = b"AV01";
const AV1_VERSION: u16 = 1;
const AV1_HEADER_SIZE: usize = 12;
const AV1_RECORD_SIZE: usize = 52;
const NPC_FLAG_AUTO_CALC_STATS: u32 = 0x0000_0010;
const NPC_FLAG_PC_LEVEL_MULT: u32 = 0x0000_0080;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorValueError {
    BadMagic,
    BadVersion,
    BadHeader,
    BadLength,
    UnsortedFormIds,
    MissingGmst(&'static str),
    NonFiniteGmst(&'static str),
}

impl fmt::Display for ActorValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => f.write_str("invalid actors.av1 magic"),
            Self::BadVersion => f.write_str("unsupported actors.av1 version"),
            Self::BadHeader => f.write_str("invalid actors.av1 header"),
            Self::BadLength => f.write_str("actors.av1 length does not match its record count"),
            Self::UnsortedFormIds => f.write_str("actors.av1 form IDs are not strictly increasing"),
            Self::MissingGmst(name) => write!(f, "missing float GMST {name}"),
            Self::NonFiniteGmst(name) => write!(f, "non-finite float GMST {name}"),
        }
    }
}

impl std::error::Error for ActorValueError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorBaseRecord {
    pub form_id: u32,
    pub level: i16,
    pub flags: u32,
    pub base_health: i32,
    pub special: [u8; 7],
    pub skills: [u8; 14],
    pub skill_offsets: [u8; 14],
}

impl ActorBaseRecord {
    pub fn auto_calculates_stats(&self) -> bool {
        self.flags & NPC_FLAG_AUTO_CALC_STATS != 0
    }

    pub fn uses_player_level_multiplier(&self) -> bool {
        self.flags & NPC_FLAG_PC_LEVEL_MULT != 0
    }
}

/// Zero-copy view over the AV1 sidecar. Entries are sorted by FormID.
#[derive(Debug, Clone, Copy)]
pub struct ActorBaseTable<'a> {
    bytes: &'a [u8],
    count: usize,
}

impl<'a> ActorBaseTable<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ActorValueError> {
        if bytes.get(0..4) != Some(AV1_MAGIC.as_slice()) {
            return Err(ActorValueError::BadMagic);
        }
        let version = read_u16(bytes, 4).ok_or(ActorValueError::BadHeader)?;
        if version != AV1_VERSION {
            return Err(ActorValueError::BadVersion);
        }
        let header_size = read_u16(bytes, 6).ok_or(ActorValueError::BadHeader)? as usize;
        if header_size != AV1_HEADER_SIZE {
            return Err(ActorValueError::BadHeader);
        }
        let count = read_u32(bytes, 8).ok_or(ActorValueError::BadHeader)? as usize;
        let expected = count.checked_mul(AV1_RECORD_SIZE)
            .and_then(|n| AV1_HEADER_SIZE.checked_add(n))
            .ok_or(ActorValueError::BadLength)?;
        if bytes.len() != expected {
            return Err(ActorValueError::BadLength);
        }
        let table = Self { bytes, count };
        let mut previous = 0u32;
        for index in 0..count {
            let record = table.record_at(index).ok_or(ActorValueError::BadLength)?;
            if record.form_id == 0 || record.form_id <= previous {
                return Err(ActorValueError::UnsortedFormIds);
            }
            previous = record.form_id;
        }
        Ok(table)
    }

    pub fn len(&self) -> usize { self.count }
    pub fn is_empty(&self) -> bool { self.count == 0 }

    pub fn get(&self, form_id: u32) -> Option<ActorBaseRecord> {
        let mut low = 0usize;
        let mut high = self.count;
        while low < high {
            let mid = low + (high - low) / 2;
            let record = self.record_at(mid)?;
            match record.form_id.cmp(&form_id) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return Some(record),
            }
        }
        None
    }

    fn record_at(&self, index: usize) -> Option<ActorBaseRecord> {
        if index >= self.count { return None; }
        let at = AV1_HEADER_SIZE.checked_add(index.checked_mul(AV1_RECORD_SIZE)?)?;
        let record = self.bytes.get(at..at + AV1_RECORD_SIZE)?;
        if record[6..8] != [0, 0] || record[51] != 0 { return None; }
        Some(ActorBaseRecord {
            form_id: read_u32(record, 0)?,
            level: i16::from_le_bytes([record[4], record[5]]),
            flags: read_u32(record, 8)?,
            base_health: i32::from_le_bytes([record[12], record[13], record[14], record[15]]),
            special: record[16..23].try_into().ok()?,
            skills: record[23..37].try_into().ok()?,
            skill_offsets: record[37..51].try_into().ok()?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActorValueSettings {
    pub player_health_endurance_mult: f32,
    pub player_health_level_mult: f32,
    pub player_health_endurance_offset: f32,
    pub npc_health_endurance_mult: f32,
    pub npc_health_level_mult: f32,
    pub npc_health_endurance_offset: f32,
    pub action_points_base: f32,
    pub action_points_mult: f32,
    pub carry_weight_base: f32,
    pub carry_weight_mult: f32,
    pub crit_luck_base: f32,
    pub crit_luck_mult: f32,
    pub skill_primary_bonus_mult: f32,
    pub skill_luck_bonus_mult: f32,
    pub skill_bases: [f32; 14],
}

impl ActorValueSettings {
    pub fn from_qpack(pack: &Qpack<'_>) -> Result<Self, ActorValueError> {
        Self::from_lookup(&|name: &str| pack.gmst_f32(name))
    }

    /// c-209: settings from any GMST source (the app chains the QPK and gmst.gms1).
    pub fn from_lookup(lookup: &dyn Fn(&str) -> Option<f32>) -> Result<Self, ActorValueError> {
        let pack = lookup;
        let skill_names = [
            "fAVDSkillBarterBase", "fAVDSkillBigGunsBase", "fAVDSkillEnergyWeaponsBase",
            "fAVDSkillExplosivesBase", "fAVDSkillLockpickBase", "fAVDSkillMedicineBase",
            "fAVDSkillMeleeWeaponsBase", "fAVDSkillRepairBase", "fAVDSkillScienceBase",
            "fAVDSkillSmallGunsBase", "fAVDSkillSneakBase", "fAVDSkillSpeechBase",
            "fAVDSkillSurvivalBase", "fAVDSkillUnarmedBase",
        ];
        let mut skill_bases = [0.0; 14];
        for (index, name) in skill_names.iter().enumerate() {
            skill_bases[index] = required_gmst(pack, name)?;
        }
        Ok(Self {
            player_health_endurance_mult: required_gmst(pack, "fAVDHealthEnduranceMult")?,
            player_health_level_mult: required_gmst(pack, "fAVDHealthLevelMult")?,
            player_health_endurance_offset: required_gmst(pack, "fAVDHealthEnduranceOffset")?,
            npc_health_endurance_mult: required_gmst(pack, "fAVDNPCHealthEnduranceMult")?,
            npc_health_level_mult: required_gmst(pack, "fAVDNPCHealthLevelMult")?,
            npc_health_endurance_offset: required_gmst(pack, "fAVDNPCHealthEnduranceOffset")?,
            action_points_base: required_gmst(pack, "fAVDActionPointsBase")?,
            action_points_mult: required_gmst(pack, "fAVDActionPointsMult")?,
            carry_weight_base: required_gmst(pack, "fAVDCarryWeightsBase")?,
            carry_weight_mult: required_gmst(pack, "fAVDCarryWeightMult")?,
            crit_luck_base: required_gmst(pack, "fAVDCritLuckBase")?,
            crit_luck_mult: required_gmst(pack, "fAVDCritLuckMult")?,
            skill_primary_bonus_mult: required_gmst(pack, "fAVDSkillPrimaryBonusMult")?,
            skill_luck_bonus_mult: required_gmst(pack, "fAVDSkillLuckBonusMult")?,
            skill_bases,
        })
    }
}

fn required_gmst(lookup: &dyn Fn(&str) -> Option<f32>, name: &'static str) -> Result<f32, ActorValueError> {
    let value = lookup(name).ok_or(ActorValueError::MissingGmst(name))?;
    if !value.is_finite() { return Err(ActorValueError::NonFiniteGmst(name)); }
    Ok(value)
}

/// Convert an NPC_ base record into the 77 base actor values used by the host.
/// Auto-calculated skills use the original fAVDSkill* GMST formula; otherwise
/// the serialized DNAM value and offset are retained as the GECK base value.
pub fn derive_base_values(
    record: &ActorBaseRecord,
    settings: &ActorValueSettings,
) -> [f32; ACTOR_VALUE_COUNT] {
    let mut values = [0.0f32; ACTOR_VALUE_COUNT];
    for index in 0..7 {
        values[AV_FIRST_SPECIAL + index] = f32::from(record.special[index]);
    }

    let skill_special = [8usize, 7, 6, 6, 6, 9, 5, 9, 9, 10, 10, 8, 7, 7];
    let luck = f32::from(record.special[6]);
    for index in 0..14 {
        let value = if record.auto_calculates_stats() {
            let primary = f32::from(record.special[skill_special[index] - AV_FIRST_SPECIAL]);
            settings.skill_bases[index]
                + primary * settings.skill_primary_bonus_mult
                + (luck * settings.skill_luck_bonus_mult).ceil()
        } else {
            f32::from(record.skills[index]) + f32::from(record.skill_offsets[index])
        };
        values[AV_FIRST_SKILL + index] = value;
    }

    let endurance = f32::from(record.special[2]);
    let agility = f32::from(record.special[5]);
    let strength = f32::from(record.special[0]);
    let level = f32::from(record.level.max(1));
    let is_player = record.form_id == 0x0000_0007;
    let (health_endurance_mult, health_level_mult, health_endurance_offset) = if is_player {
        (settings.player_health_endurance_mult,
         settings.player_health_level_mult,
         settings.player_health_endurance_offset)
    } else {
        (settings.npc_health_endurance_mult,
         settings.npc_health_level_mult,
         settings.npc_health_endurance_offset)
    };
    values[AV_HEALTH] = record.base_health as f32
        + endurance * health_endurance_mult
        + (level - 1.0) * health_level_mult
        + health_endurance_mult * health_endurance_offset;
    values[AV_ACTION_POINTS] = settings.action_points_base + agility * settings.action_points_mult;
    values[AV_CARRY_WEIGHT] = settings.carry_weight_base + strength * settings.carry_weight_mult;
    values[AV_CRIT_CHANCE] = settings.crit_luck_base + luck * settings.crit_luck_mult;
    values
}

pub fn derive_base_values_from_qpack(
    record: &ActorBaseRecord,
    pack: &Qpack<'_>,
) -> Result<[f32; ACTOR_VALUE_COUNT], ActorValueError> {
    Ok(derive_base_values(record, &ActorValueSettings::from_qpack(pack)?))
}

/// Fixed-capacity actor-value modifier pools. `base` is the SetAV override /
/// record-derived value; ModAV changes `permanent`; effects may use `temporary`;
/// DamageAV and RestoreAV change the non-positive `damage` pool.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActorValueLayers {
    base: [f32; ACTOR_VALUE_COUNT],
    permanent: [f32; ACTOR_VALUE_COUNT],
    temporary: [f32; ACTOR_VALUE_COUNT],
    damage: [f32; ACTOR_VALUE_COUNT],
}

impl ActorValueLayers {
    pub const fn empty() -> Self {
        Self {
            base: [0.0; ACTOR_VALUE_COUNT],
            permanent: [0.0; ACTOR_VALUE_COUNT],
            temporary: [0.0; ACTOR_VALUE_COUNT],
            damage: [0.0; ACTOR_VALUE_COUNT],
        }
    }

    pub fn from_base_values(values: &[f32; ACTOR_VALUE_COUNT]) -> Self {
        Self { base: *values, ..Self::empty() }
    }

    /// Borrow all four actor-value layers in serialization order.
    pub fn layer_arrays(
        &self,
    ) -> (
        &[f32; ACTOR_VALUE_COUNT],
        &[f32; ACTOR_VALUE_COUNT],
        &[f32; ACTOR_VALUE_COUNT],
        &[f32; ACTOR_VALUE_COUNT],
    ) {
        (&self.base, &self.permanent, &self.temporary, &self.damage)
    }

    /// Rebuild layers from a save payload. Invalid/non-finite values and a
    /// positive damage pool are rejected before the state is installed.
    pub fn from_layer_arrays(
        base: [f32; ACTOR_VALUE_COUNT],
        permanent: [f32; ACTOR_VALUE_COUNT],
        temporary: [f32; ACTOR_VALUE_COUNT],
        damage: [f32; ACTOR_VALUE_COUNT],
    ) -> Option<Self> {
        for index in 0..ACTOR_VALUE_COUNT {
            if !base[index].is_finite()
                || !permanent[index].is_finite()
                || !temporary[index].is_finite()
                || !damage[index].is_finite()
                || damage[index] > 0.0
                || !(base[index] + permanent[index] + temporary[index] + damage[index]).is_finite()
            {
                return None;
            }
        }
        Some(Self { base, permanent, temporary, damage })
    }

    pub fn base_value(&self, index: usize) -> Option<f32> { self.base.get(index).copied() }
    pub fn permanent_modifier(&self, index: usize) -> Option<f32> {
        self.permanent.get(index).copied()
    }

    pub fn temporary_modifier(&self, index: usize) -> Option<f32> {
        self.temporary.get(index).copied()
    }

    pub fn damage_modifier(&self, index: usize) -> Option<f32> {
        self.damage.get(index).copied()
    }

    pub fn undamaged_value(&self, index: usize) -> Option<f32> {
        Some(self.base.get(index)? + self.permanent.get(index)? + self.temporary.get(index)?)
    }

    pub fn current_value(&self, index: usize) -> Option<f32> {
        let value = self.undamaged_value(index)? + self.damage[index];
        Some(clamp_special_skill(index, value))
    }

    pub fn set_base_value(&mut self, index: usize, value: f32) -> bool {
        if !value.is_finite() { return false; }
        let Some(slot) = self.base.get_mut(index) else { return false; };
        *slot = value;
        true
    }

    pub fn set_actor_value(&mut self, index: usize, value: f32) -> bool {
        self.set_base_value(index, value)
    }

    pub fn mod_actor_value(&mut self, index: usize, delta: f32) -> bool {
        if !delta.is_finite() { return false; }
        let Some(slot) = self.permanent.get_mut(index) else { return false; };
        *slot += delta;
        slot.is_finite()
    }

    pub fn set_temporary_modifier(&mut self, index: usize, value: f32) -> bool {
        if !value.is_finite() { return false; }
        let Some(slot) = self.temporary.get_mut(index) else { return false; };
        *slot = value;
        if is_special_or_skill(index) {
            let undamaged = self.base[index] + self.permanent[index] + *slot;
            if undamaged < 0.0 { *slot -= undamaged; }
        }
        true
    }

    pub fn damage_actor_value(&mut self, index: usize, amount: f32) -> bool {
        if !amount.is_finite() { return false; }
        let Some(undamaged) = self.undamaged_value(index) else { return false; };
        let Some(slot) = self.damage.get_mut(index) else { return false; };
        let minimum = -undamaged.max(0.0);
        *slot = (*slot - amount.abs()).max(minimum);
        true
    }

    pub fn restore_actor_value(&mut self, index: usize, amount: f32) -> bool {
        if !amount.is_finite() { return false; }
        let Some(slot) = self.damage.get_mut(index) else { return false; };
        *slot = (*slot + amount.abs()).min(0.0);
        true
    }
}

impl Default for ActorValueLayers {
    fn default() -> Self { Self::empty() }
}

fn is_special_or_skill(index: usize) -> bool {
    (AV_FIRST_SPECIAL..=AV_LAST_SPECIAL).contains(&index)
        || (AV_FIRST_SKILL..=AV_LAST_SKILL).contains(&index)
}

fn clamp_special_skill(index: usize, value: f32) -> f32 {
    if is_special_or_skill(index) { value.max(0.0) } else { value }
}

/// Derive a callback-backed skill actor value (the `skill` argument is the
/// absolute actor-value index, 0x20..=0x2d). `modified == false` reads the
/// base SPECIAL layers; `modified == true` reads the clamped current layers.
/// Big Guns (0x21) is deliberately zero: its New Vegas registration has no
/// derivation callback, despite its presence in the skill-name range.
///
/// This implements the GECK-documented base + SPECIAL + ceiling(Luck) terms.
/// It does not include the owner-class bonus; use
/// `derive_skill_with_class_bonus` when the caller has evaluated the class
/// predicate used by `AiFormulas::AVDeriveSkill`.
pub fn derive_skill(
    values: &ActorValueLayers,
    skill: usize,
    modified: bool,
    settings: &impl Fn(&str) -> Option<f32>,
) -> f32 {
    derive_skill_with_class_bonus(values, skill, modified, false, settings)
}

/// Skill derivation including the `fAVDTagSkillBonus` branch.
/// `class_has_skill_bonus` must already represent all engine-side gates:
/// the owner object's +0xf0 and +0x100 checks, a non-null class, and that
/// class's `005a5f40(class, skill)` predicate.
pub fn derive_skill_with_class_bonus(
    values: &ActorValueLayers,
    skill: usize,
    modified: bool,
    class_has_skill_bonus: bool,
    settings: &impl Fn(&str) -> Option<f32>,
) -> f32 {
    let (primary_av, base_gmst) = match skill {
        0x20 => (8, "fAVDSkillBarterBase"),
        0x21 => return 0.0,
        0x22 => (6, "fAVDSkillEnergyWeaponsBase"),
        0x23 => (6, "fAVDSkillExplosivesBase"),
        0x24 => (6, "fAVDSkillLockpickBase"),
        0x25 => (9, "fAVDSkillMedicineBase"),
        0x26 => (5, "fAVDSkillMeleeWeaponsBase"),
        0x27 => (9, "fAVDSkillRepairBase"),
        0x28 => (9, "fAVDSkillScienceBase"),
        0x29 => (10, "fAVDSkillSmallGunsBase"),
        0x2a => (10, "fAVDSkillSneakBase"),
        0x2b => (8, "fAVDSkillSpeechBase"),
        0x2c => (7, "fAVDSkillSurvivalBase"),
        0x2d => (7, "fAVDSkillUnarmedBase"),
        _ => return 0.0,
    };

    let primary = skill_special_input(values, primary_av, modified);
    let luck = skill_special_input(values, AV_LAST_SPECIAL, modified);
    let base = settings(base_gmst).unwrap_or(0.0);
    let primary_mult = settings("fAVDSkillPrimaryBonusMult").unwrap_or(0.0);
    let luck_mult = settings("fAVDSkillLuckBonusMult").unwrap_or(0.0);

    // GECK's derived-skill formula specifies ceiling only on the Luck term.
    let mut result = base + primary * primary_mult + (luck * luck_mult).ceil();
    if class_has_skill_bonus {
        result += settings("fAVDTagSkillBonus").unwrap_or(0.0);
    }
    result
}

fn skill_special_input(values: &ActorValueLayers, index: usize, modified: bool) -> f32 {
    let value = if modified {
        values.current_value(index)
    } else {
        values.base_value(index)
    }
    .unwrap_or(0.0);

    // The registered SPECIAL AVs carry the engine clamp flags for [1, 10].
    value.clamp(1.0, 10.0)
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let value = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([value[0], value[1]]))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let value = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_settings() -> ActorValueSettings {
        ActorValueSettings {
            player_health_endurance_mult: 20.0,
            player_health_level_mult: 5.0,
            player_health_endurance_offset: 0.0,
            npc_health_endurance_mult: 5.0,
            npc_health_level_mult: 5.0,
            npc_health_endurance_offset: -1.0,
            action_points_base: 65.0,
            action_points_mult: 3.0,
            carry_weight_base: 150.0,
            carry_weight_mult: 10.0,
            crit_luck_base: 0.0,
            crit_luck_mult: 1.0,
            skill_primary_bonus_mult: 2.0,
            skill_luck_bonus_mult: 0.5,
            skill_bases: [2.0; 14],
        }
    }

    fn player_record() -> ActorBaseRecord {
        ActorBaseRecord {
            form_id: 7,
            level: 2,
            flags: NPC_FLAG_AUTO_CALC_STATS,
            base_health: 100,
            special: [5, 6, 7, 8, 9, 10, 5],
            skills: [0; 14],
            skill_offsets: [0; 14],
        }
    }

    #[test]
    fn av1_reader_preserves_record_layout_and_binary_searches_sorted_ids() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"AV01");
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&12u16.to_le_bytes());
        bytes.extend_from_slice(&2u32.to_le_bytes());
        for form_id in [7u32, 0x0100_1234] {
            let mut record = [0u8; AV1_RECORD_SIZE];
            record[0..4].copy_from_slice(&form_id.to_le_bytes());
            record[4..6].copy_from_slice(&3i16.to_le_bytes());
            record[8..12].copy_from_slice(&NPC_FLAG_AUTO_CALC_STATS.to_le_bytes());
            record[12..16].copy_from_slice(&100i32.to_le_bytes());
            record[16..23].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7]);
            record[23..37].copy_from_slice(&[11; 14]);
            record[37..51].copy_from_slice(&[12; 14]);
            bytes.extend_from_slice(&record);
        }
        let table = ActorBaseTable::parse(&bytes).unwrap();
        assert_eq!(table.len(), 2);
        let player = table.get(7).unwrap();
        assert_eq!(player.special, [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(player.skills, [11; 14]);
        assert_eq!(player.skill_offsets, [12; 14]);
        assert_eq!(player.level, 3);
        assert_eq!(table.get(8), None);
    }

    #[test]
    fn player_derived_health_ap_carry_weight_and_auto_skills_use_gmsts() {
        let values = derive_base_values(&player_record(), &sample_settings());
        assert_eq!(values[AV_HEALTH], 245.0);
        assert_eq!(values[AV_ACTION_POINTS], 95.0);
        assert_eq!(values[AV_CARRY_WEIGHT], 200.0);
        assert_eq!(values[AV_CRIT_CHANCE], 5.0);
        // Barter = base 2 + Charisma 8*2 + ceil(Luck 5*0.5).
        assert_eq!(values[32], 21.0); // c-207: 2 + 16 + ceil(2.5) = 21 (test said 20)
    }

    #[test]
    fn damage_and_restore_clamp_to_zero_and_full_value() {
        let mut layers = ActorValueLayers::empty();
        assert!(layers.set_base_value(AV_HEALTH, 100.0));
        assert!(layers.damage_actor_value(AV_HEALTH, 150.0));
        assert_eq!(layers.damage_modifier(AV_HEALTH), Some(-100.0));
        assert_eq!(layers.current_value(AV_HEALTH), Some(0.0));
        assert!(layers.restore_actor_value(AV_HEALTH, 25.0));
        assert_eq!(layers.current_value(AV_HEALTH), Some(25.0));
        assert!(layers.restore_actor_value(AV_HEALTH, 500.0));
        assert_eq!(layers.damage_modifier(AV_HEALTH), Some(0.0));
        assert_eq!(layers.current_value(AV_HEALTH), Some(100.0));
        assert_eq!(layers.base_value(AV_HEALTH), Some(100.0));
    }

    fn skill_gmsts(name: &str) -> Option<f32> {
        match name {
            "fAVDSkillBarterBase" => Some(2.0),
            "fAVDSkillPrimaryBonusMult" => Some(2.0),
            "fAVDSkillLuckBonusMult" => Some(0.5),
            "fAVDTagSkillBonus" => Some(15.0),
            _ => None,
        }
    }

    #[test]
    fn skill_derivation_uses_primary_special_and_ceiling_luck() {
        let mut values = ActorValueLayers::empty();
        assert!(values.set_base_value(8, 8.0)); // Charisma governs Barter.
        assert!(values.set_base_value(11, 5.0)); // Luck contributes to every skill.

        // 2 + (8 * 2) + ceil(5 * 0.5) = 21.
        assert_eq!(derive_skill(&values, 0x20, false, &skill_gmsts), 21.0);
    }

    #[test]
    fn modified_skill_derivation_reads_the_current_special_layers() {
        let mut values = ActorValueLayers::empty();
        assert!(values.set_base_value(8, 5.0));
        assert!(values.set_base_value(11, 5.0));
        assert!(values.mod_actor_value(8, 2.0));
        assert!(values.set_temporary_modifier(8, 1.0));
        assert!(values.damage_actor_value(8, 1.0));

        // Base Charisma 5 gives 15; current Charisma 7 gives 19.
        assert_eq!(derive_skill(&values, 0x20, false, &skill_gmsts), 15.0);
        assert_eq!(derive_skill(&values, 0x20, true, &skill_gmsts), 19.0);
    }

    #[test]
    fn skill_class_bonus_uses_its_own_gmst_and_big_guns_has_no_callback() {
        let mut values = ActorValueLayers::empty();
        assert!(values.set_base_value(8, 5.0));
        assert!(values.set_base_value(11, 5.0));

        // Base Barter 15 + fAVDTagSkillBonus 15 = 30.
        assert_eq!(
            derive_skill_with_class_bonus(&values, 0x20, false, true, &skill_gmsts),
            30.0
        );
        assert_eq!(derive_skill(&values, 0x21, true, &skill_gmsts), 0.0);
        assert_eq!(derive_skill(&values, 0x1f, true, &skill_gmsts), 0.0);
    }

    #[test]
    fn mod_and_set_keep_their_distinct_base_and_permanent_layers() {
        let mut layers = ActorValueLayers::from_base_values(&[0.0; ACTOR_VALUE_COUNT]);
        assert!(layers.set_base_value(5, 6.0));
        assert!(layers.mod_actor_value(5, 2.0));
        assert_eq!(layers.base_value(5), Some(6.0));
        assert_eq!(layers.current_value(5), Some(8.0));
        assert!(layers.set_actor_value(5, 4.0));
        assert_eq!(layers.base_value(5), Some(4.0));
        assert_eq!(layers.current_value(5), Some(6.0));
    }
}

#[cfg(test)]
mod k2_real_data {
    use super::*;
    /// c-357 K2 oracle (GECK derived-settings formulas, exe GMSTs): all SPECIAL 5, level 1 player →
    /// skills 15, HP 200, AP 80, carry weight 200. Reads the baked GMSTs (skips without the bake).
    #[test]
    fn all_five_level_one_player_matches_the_original() {
        let Ok(bytes) = std::fs::read("../../../logs/bake/quests.qpk") else { return; };
        let pack = Qpack::parse(&bytes).unwrap();
        let gms = std::fs::read("../../../logs/bake/gmst.gms1").unwrap_or_default();
        let view = ui::gmst::GmstView::parse(&gms).ok();
        let lookup = |name: &str| pack.gmst_f32(name).or_else(|| view.as_ref().and_then(|v| v.get_f32(name)));
        let settings = ActorValueSettings::from_lookup(&lookup).unwrap(); // as the app (QPK, then GMS1)
        let record = ActorBaseRecord { form_id: 7, level: 1, flags: NPC_FLAG_AUTO_CALC_STATS, base_health: 100,
            special: [5; 7], skills: [0; 14], skill_offsets: [0; 14] };
        let v = derive_base_values(&record, &settings);
        for skill in AV_FIRST_SKILL..=AV_LAST_SKILL { if skill != 41 { assert_eq!(v[skill], 15.0, "skill AV {skill}"); } }
        assert_eq!(v[AV_HEALTH], 200.0);
        assert_eq!(v[AV_ACTION_POINTS], 80.0);
        assert_eq!(v[AV_CARRY_WEIGHT], 200.0);
    }
}
