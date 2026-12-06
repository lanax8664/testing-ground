//! Fallout 3 (GOTY) consumable, radiation, addiction, and explosive reference data.
//!
//! Validation status: `rustc` is not installed in the authoring environment, so the
//! requested standalone test command could not be executed here. The `#[cfg(test)]`
//! fixtures are included for the project toolchain.
//!
//! This file is std-only and is intended to be compiled as a standalone module:
//!     rustc --edition 2021 --test fo3_chems.rs && ./fo3_chems
//!
//! Source notes:
//! - FO3 manual, radiation poisoning page: 200/400/600/800/1000-rad thresholds.
//!   https://cdn.akamai.steamstatic.com/steam/apps/22300/manuals/fallout3_us_pc_manual.pdf
//! - GECK Wiki, Addiction Formula and UMON: UMON usage-count formula and threshold.
//!   https://geckwiki.com/index.php?title=Addiction_Formula
//!   https://geckwiki.com/index.php/UMON
//! - GECK Wiki, Ingestible: UMON means the nominal Addiction Chance field is a nonzero gate.
//!   https://geckwiki.com/index.php?title=Ingestible
//! - FO3 Medicine skill: Medicine multiplier for Stimpaks, Rad-X, and RadAway.
//!   https://fallout.fandom.com/wiki/Medicine_(Fallout_3)
//! - FO3 Addiction list: UMON values/windows and withdrawal actor-value deltas.
//!   https://fallout-archive.fandom.com/wiki/Fallout_3_addictions
//! - FO3 item-specific data and editor IDs are cited beside CHEMS entries below.
//! - GECK Wiki Explosion and Projectile forms: EXPL owns damage/radius; projectile owns
//!   proximity/timer; mine delay formula and settings are described separately.
//!   https://geckwiki.com/index.php?title=Explosion
//!   https://geckwiki.com/index.php/Projectile
//!   https://geckwiki.com/index.php?title=Mine_Settings
//!
//! Important verification boundary:
//! Fallout3.esm itself was not available in this environment. Form IDs/editor IDs below
//! were cross-checked against FO3 reference pages, not grepped from the user's local ESM.
//! GMST defaults are GECK/documentation values; their presence as explicit GMST records in
//! Fallout3.esm is not asserted (the executable can supply hard-coded defaults).

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RadTier {
    None,
    Minor,
    Advanced,
    Critical,
    Deadly,
    Fatal,
}

/// Returns the FO3 radiation-poisoning tier for the player's accumulated rads.
pub fn rad_tier(rads: u32) -> RadTier {
    match rads {
        0..=199 => RadTier::None,
        200..=399 => RadTier::Minor,
        400..=599 => RadTier::Advanced,
        600..=799 => RadTier::Critical,
        800..=999 => RadTier::Deadly,
        _ => RadTier::Fatal,
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RadPenalty {
    pub strength: i8,
    pub perception: i8,
    pub endurance: i8,
    pub charisma: i8,
    pub intelligence: i8,
    pub agility: i8,
    pub luck: i8,
    /// Direct Health damage. Non-fatal radiation tiers do not directly subtract Health.
    pub health: i32,
}

/// SPECIAL penalties shown in the FO3 manual. At 1000 rads the player dies.
pub const fn rad_penalty(tier: RadTier) -> RadPenalty {
    match tier {
        RadTier::None => RadPenalty {
            strength: 0, perception: 0, endurance: 0, charisma: 0,
            intelligence: 0, agility: 0, luck: 0, health: 0,
        },
        RadTier::Minor => RadPenalty {
            strength: 0, perception: 0, endurance: -1, charisma: 0,
            intelligence: 0, agility: 0, luck: 0, health: 0,
        },
        RadTier::Advanced => RadPenalty {
            strength: 0, perception: 0, endurance: -2, charisma: 0,
            intelligence: 0, agility: -1, luck: 0, health: 0,
        },
        RadTier::Critical => RadPenalty {
            strength: -1, perception: 0, endurance: -3, charisma: 0,
            intelligence: 0, agility: -2, luck: 0, health: 0,
        },
        RadTier::Deadly => RadPenalty {
            strength: -2, perception: 0, endurance: -3, charisma: 0,
            intelligence: 0, agility: -2, luck: 0, health: 0,
        },
        RadTier::Fatal => RadPenalty {
            strength: 0, perception: 0, endurance: 0, charisma: 0,
            intelligence: 0, agility: 0, luck: 0, health: -10_000,
        },
    }
}

/// FO3's Medicine scaling for Stimpaks, Rad-X, and RadAway: base * (1 + Medicine / 50).
pub fn medicine_multiplier(medicine: u32) -> f32 {
    1.0 + medicine as f32 / 50.0
}

pub fn stimpak_healing(medicine: u32) -> f32 {
    30.0 * medicine_multiplier(medicine)
}

pub fn radaway_removed(medicine: u32) -> f32 {
    50.0 * medicine_multiplier(medicine)
}

pub fn rad_x_resistance(medicine: u32) -> f32 {
    25.0 * medicine_multiplier(medicine)
}

/// FO3 radiation resistance cap from the Rad-X reference page.
pub const MAX_RADIATION_RESISTANCE_PERCENT: f32 = 85.0;

/// The Chemist perk (PERK:0009982D) doubles timed chem effects in FO3.
pub const CHEMIST_DURATION_MULTIPLIER: f32 = 2.0;

pub fn chem_duration_seconds(base_seconds: u32, chemist: bool) -> u32 {
    if chemist {
        base_seconds.saturating_mul(2)
    } else {
        base_seconds
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EffectUnit {
    Points,
    Percent,
    Rads,
    Caps,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ChemEffect {
    /// FO3 actor-value or effect name, e.g. "Strength", "DamageResistance", "Radiation".
    pub actor_value: &'static str,
    pub magnitude: f32,
    pub unit: EffectUnit,
    /// 0 means an immediate effect. Timed positive effects are normally 240 seconds.
    pub duration_seconds: u32,
    /// Only Stimpak, Rad-X, and RadAway effects are Medicine-scaled.
    pub medicine_scaled: bool,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ActorValueDelta {
    pub actor_value: &'static str,
    pub magnitude: f32,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AddictionInfo {
    /// Secondary-reference nominal risk. With UMON, the exe uses the usage-count formula
    /// below; this value is primarily the nonzero enable flag, not a per-dose roll.
    pub nominal_risk: f32,
    /// Accumulated UMON value contributed by each use.
    pub umon_value_per_use: f32,
    /// Time window for retaining UMON contributions, in seconds.
    pub umon_window_seconds: u32,
    /// Withdrawal actor-value changes. They persist while addicted, not just for the UMON
    /// window; FO3 addiction itself does not naturally expire.
    pub withdrawal: &'static [ActorValueDelta],
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Chem {
    /// Exact Fallout3.esm ALCH EDID.
    pub editor_id: &'static str,
    pub form_id: u32,
    pub effects: &'static [ChemEffect],
    pub addiction: Option<AddictionInfo>,
}


const BUFFOUT_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Health", magnitude: 60.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Endurance", magnitude: 3.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Strength", magnitude: 2.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const JET_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "ActionPoints", magnitude: 30.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const MED_X_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "DamageResistance", magnitude: 25.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const MENTATS_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Intelligence", magnitude: 5.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Perception", magnitude: 5.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const PSYCHO_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Damage", magnitude: 25.0, unit: EffectUnit::Percent, duration_seconds: 240, medicine_scaled: false },
];
const RADAWAY_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Radiation", magnitude: -50.0, unit: EffectUnit::Rads, duration_seconds: 0, medicine_scaled: true },
];
const RAD_X_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "RadiationResistance", magnitude: 25.0, unit: EffectUnit::Percent, duration_seconds: 240, medicine_scaled: true },
];
const STIMPAK_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Health", magnitude: 30.0, unit: EffectUnit::Points, duration_seconds: 0, medicine_scaled: true },
];
const ULTRAJET_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "ActionPoints", magnitude: 40.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const NUKA_COLA_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Health", magnitude: 10.0, unit: EffectUnit::Points, duration_seconds: 0, medicine_scaled: false },
    // UNSURE: references disagree between +2 and +3 rads for standard Nuka-Cola; +3 is
    // used by the item-specific technical page. Verify the ALCH SPEL/ENCH effect in ESM.
    ChemEffect { actor_value: "Radiation", magnitude: 3.0, unit: EffectUnit::Rads, duration_seconds: 0, medicine_scaled: false },
    ChemEffect { actor_value: "BottleCaps", magnitude: 1.0, unit: EffectUnit::Caps, duration_seconds: 0, medicine_scaled: false },
];
const QUANTUM_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "ActionPoints", magnitude: 20.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    // UNSURE: item-specific page reports +10 rads; one consumables summary reports +6.
    ChemEffect { actor_value: "Radiation", magnitude: 10.0, unit: EffectUnit::Rads, duration_seconds: 0, medicine_scaled: false },
    ChemEffect { actor_value: "BottleCaps", magnitude: 1.0, unit: EffectUnit::Caps, duration_seconds: 0, medicine_scaled: false },
];
const BERRY_MENTATS_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Intelligence", magnitude: 5.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const GRAPE_MENTATS_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Charisma", magnitude: 5.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const ORANGE_MENTATS_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Perception", magnitude: 5.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const ANT_NECTAR_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Strength", magnitude: 4.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Charisma", magnitude: -2.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Intelligence", magnitude: -2.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const ANT_QUEEN_PHEROMONES_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "Charisma", magnitude: 3.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Intelligence", magnitude: -3.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Perception", magnitude: -3.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];
const FIRE_ANT_NECTAR_EFFECTS: &[ChemEffect] = &[
    ChemEffect { actor_value: "FireResistance", magnitude: 25.0, unit: EffectUnit::Percent, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Intelligence", magnitude: -3.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
    ChemEffect { actor_value: "Agility", magnitude: 4.0, unit: EffectUnit::Points, duration_seconds: 240, medicine_scaled: false },
];

const WITHDRAW_BUFFOUT: &[ActorValueDelta] = &[
    ActorValueDelta { actor_value: "Endurance", magnitude: -1.0 },
    ActorValueDelta { actor_value: "Strength", magnitude: -1.0 },
];
const WITHDRAW_JET: &[ActorValueDelta] = &[
    ActorValueDelta { actor_value: "Agility", magnitude: -1.0 },
    ActorValueDelta { actor_value: "Charisma", magnitude: -1.0 },
];
const WITHDRAW_MENTATS: &[ActorValueDelta] = &[
    ActorValueDelta { actor_value: "Intelligence", magnitude: -1.0 },
    ActorValueDelta { actor_value: "Perception", magnitude: -1.0 },
];
const WITHDRAW_PSYCHO: &[ActorValueDelta] = &[
    ActorValueDelta { actor_value: "Endurance", magnitude: -1.0 },
    ActorValueDelta { actor_value: "Perception", magnitude: -1.0 },
];
const WITHDRAW_MED_X: &[ActorValueDelta] = &[
    ActorValueDelta { actor_value: "Agility", magnitude: -1.0 },
    ActorValueDelta { actor_value: "Intelligence", magnitude: -1.0 },
];
const WITHDRAW_ULTRAJET: &[ActorValueDelta] = &[
    ActorValueDelta { actor_value: "Agility", magnitude: -2.0 },
    ActorValueDelta { actor_value: "Perception", magnitude: -1.0 },
    ActorValueDelta { actor_value: "Strength", magnitude: -1.0 },
];
const WITHDRAW_ANT_NECTAR: &[ActorValueDelta] = &[
    ActorValueDelta { actor_value: "Strength", magnitude: -2.0 },
];
const WITHDRAW_QUANTUM: &[ActorValueDelta] = &[
    ActorValueDelta { actor_value: "Charisma", magnitude: -1.0 },
    ActorValueDelta { actor_value: "RadiationResistance", magnitude: -15.0 },
];

/// FO3's known vanilla ALCH forms. Timed positive effects are 240 seconds before Chemist.
/// Item-specific references:
/// Buffout: https://fallout.fandom.com/wiki/Buffout_(Fallout_3)
/// Jet: https://fallout.fandom.com/wiki/Jet_(Fallout_3)
/// Med-X (record EDID Morphine): https://fallout.fandom.com/wiki/Med-X_(Fallout_3)
/// Mentats/Psycho: https://fallout.fandom.com/wiki/Mentats_(Fallout_3)
/// https://fallout.fandom.com/wiki/Psycho_(Fallout_3)
/// Rad-X/RadAway/Stimpak: corresponding Fallout 3 item pages on fallout.fandom.com.
/// Nuka-Cola/Quantum: corresponding Fallout 3 item pages on fallout.fandom.com.
/// Ant nectar/pheromones: corresponding Fallout 3 item pages on fallout.fandom.com.
pub const CHEMS: &[Chem] = &[
    Chem {
        editor_id: "Stimpak", form_id: 0x0001_5169, effects: STIMPAK_EFFECTS, addiction: None,
    },
    Chem {
        editor_id: "Buffout", form_id: 0x0001_5163, effects: BUFFOUT_EFFECTS,
        addiction: Some(AddictionInfo {
            nominal_risk: 0.10, umon_value_per_use: 30.0, umon_window_seconds: 30 * 60 * 60,
            withdrawal: WITHDRAW_BUFFOUT,
        }),
    },
    Chem {
        editor_id: "Jet", form_id: 0x0001_5164, effects: JET_EFFECTS,
        addiction: Some(AddictionInfo {
            nominal_risk: 0.20, umon_value_per_use: 30.0, umon_window_seconds: 30 * 60 * 60,
            withdrawal: WITHDRAW_JET,
        }),
    },
    // The FO3 ALCH EDID is Morphine even though the item is called Med-X in-game.
    Chem {
        editor_id: "Morphine", form_id: 0x0005_0F8F, effects: MED_X_EFFECTS,
        addiction: Some(AddictionInfo {
            nominal_risk: 0.10, umon_value_per_use: 30.0, umon_window_seconds: 30 * 60 * 60,
            withdrawal: WITHDRAW_MED_X,
        }),
    },
    Chem {
        editor_id: "Mentats", form_id: 0x0001_5165, effects: MENTATS_EFFECTS,
        addiction: Some(AddictionInfo {
            nominal_risk: 0.05, umon_value_per_use: 30.0, umon_window_seconds: 30 * 60 * 60,
            withdrawal: WITHDRAW_MENTATS,
        }),
    },
    Chem {
        editor_id: "Psycho", form_id: 0x0001_5166, effects: PSYCHO_EFFECTS,
        addiction: Some(AddictionInfo {
            nominal_risk: 0.10, umon_value_per_use: 30.0, umon_window_seconds: 30 * 60 * 60,
            withdrawal: WITHDRAW_PSYCHO,
        }),
    },
    Chem {
        editor_id: "RadAway", form_id: 0x0001_5167, effects: RADAWAY_EFFECTS, addiction: None,
    },
    Chem {
        editor_id: "RadX", form_id: 0x0001_5168, effects: RAD_X_EFFECTS, addiction: None,
    },
    Chem {
        editor_id: "MS09Ultrajet", form_id: 0x000C_9CF4, effects: ULTRAJET_EFFECTS,
        addiction: Some(AddictionInfo {
            nominal_risk: 0.20, umon_value_per_use: 12.0, umon_window_seconds: 48 * 60,
            withdrawal: WITHDRAW_ULTRAJET,
        }),
    },
    Chem {
        editor_id: "NukaCola", form_id: 0x0001_519E, effects: NUKA_COLA_EFFECTS, addiction: None,
    },
    Chem {
        editor_id: "MS05NukaColaQtm", form_id: 0x0002_84F9, effects: QUANTUM_EFFECTS,
        addiction: Some(AddictionInfo {
            nominal_risk: 0.10, umon_value_per_use: 12.0, umon_window_seconds: 48 * 60,
            withdrawal: WITHDRAW_QUANTUM,
        }),
    },
    Chem {
        editor_id: "MS15Mentat02", form_id: 0x000B_F7C6, effects: BERRY_MENTATS_EFFECTS, addiction: None,
    },
    Chem {
        editor_id: "MS15Mentat01", form_id: 0x000B_F7C5, effects: GRAPE_MENTATS_EFFECTS, addiction: None,
    },
    Chem {
        editor_id: "MS15Mentat03", form_id: 0x000B_F7C7, effects: ORANGE_MENTATS_EFFECTS, addiction: None,
    },
    Chem {
        editor_id: "AntNectar", form_id: 0x0003_1020, effects: ANT_NECTAR_EFFECTS,
        addiction: Some(AddictionInfo {
            nominal_risk: 0.05, umon_value_per_use: 20.0, umon_window_seconds: 60 * 60,
            withdrawal: WITHDRAW_ANT_NECTAR,
        }),
    },
    Chem {
        editor_id: "AntQueenPheromones", form_id: 0x0003_3068,
        effects: ANT_QUEEN_PHEROMONES_EFFECTS, addiction: None,
    },
    Chem {
        editor_id: "FireAntNectar", form_id: 0x0008_5ABB,
        effects: FIRE_ANT_NECTAR_EFFECTS, addiction: None,
    },
];

/// Chem Resistant perk: 50% lower addiction chance (PERK:00099827).
pub const CHEM_RESISTANT_MULTIPLIER: f32 = 0.5;
/// GECK default threshold for UMON-based addiction checks.
pub const ADDICTION_USAGE_MONITOR_THRESHOLD: f32 = 70.0;
/// FO3 addiction conditions are permanent until cured; UMON window expiry only clears
/// accumulated use-monitor contributions, not the addiction/withdrawal condition.
pub const ADDICTION_NATURALLY_EXPIRES: bool = false;

fn find_chem(editor_id: &str) -> Option<&'static Chem> {
    CHEMS.iter().find(|chem| chem.editor_id.eq_ignore_ascii_case(editor_id))
}

/// Returns the per-item nominal risk value from the community item tables, halved by
/// Chem Resistant. For UMON items this is NOT the actual fresh-use chance: GECK specifies
/// that UMON replaces the nominal roll with `addiction_chance_for_usage` below.
pub fn addiction_chance(chem: &str, resist: bool) -> f32 {
    let nominal = find_chem(chem)
        .and_then(|entry| entry.addiction)
        .map_or(0.0, |info| info.nominal_risk);
    if resist { nominal * CHEM_RESISTANT_MULTIPLIER } else { nominal }
}

/// GECK UMON runtime formula, using the value returned by GetSpellUsageNum:
/// max(0, (spell_usage_num - fAddictionUsageMonitorThreshold) / 100).
/// `spell_usage_num` must be the tracked usage-count value for the chem being consumed.
pub fn addiction_chance_for_usage(chem: &str, spell_usage_num: f32, resist: bool) -> f32 {
    let Some(info) = find_chem(chem).and_then(|entry| entry.addiction) else {
        return 0.0;
    };
    let chance = if info.umon_value_per_use > 0.0 {
        ((spell_usage_num - ADDICTION_USAGE_MONITOR_THRESHOLD) / 100.0).clamp(0.0, 1.0)
    } else {
        info.nominal_risk.clamp(0.0, 1.0)
    };
    if resist { chance * CHEM_RESISTANT_MULTIPLIER } else { chance }
}

/// Addiction/withdrawal has no cold-turkey expiration in FO3; doctors and specific scripted
/// services remove it. The UMON window values are data-retention windows, not withdrawal time.
pub fn addiction_withdrawal_duration_seconds(_chem: &str) -> Option<u32> {
    None
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExplosiveKind {
    Grenade,
    Mine,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Explosive {
    pub weapon_editor_id: &'static str,
    pub form_id: u32,
    pub kind: ExplosiveKind,
    /// Direct weapon collision damage, separate from the EXPL blast damage.
    pub direct_hit_damage: f32,
    /// Base explosion damage in the linked EXPL form, before perks/skill adjustments.
    pub explosion_damage: f32,
    /// Blast radius in GECK units, not Image Space radius.
    pub blast_radius: f32,
    /// Projectile proximity field. The default mine trigger radius documented by GECK is 100.
    pub mine_proximity: f32,
    pub robot_bonus_damage: f32,
    pub radiation_damage: f32,
    pub fire_damage_per_second: f32,
    pub fire_duration_seconds: u32,
}

/// Fallout 3 base explosive weapons and their reported vanilla blast values.
/// Weapon IDs and base damage/radius are cross-checked against FO3 weapon entries and tables;
/// exact EXPL form linkage should still be confirmed in the local Fallout3.esm.
pub const EXPLOSIVES: &[Explosive] = &[
    Explosive {
        weapon_editor_id: "WeapGrenadeFrag", form_id: 0x0000_4330, kind: ExplosiveKind::Grenade,
        direct_hit_damage: 1.0, explosion_damage: 100.0, blast_radius: 450.0,
        mine_proximity: 0.0, robot_bonus_damage: 0.0, radiation_damage: 0.0,
        fire_damage_per_second: 0.0, fire_duration_seconds: 0,
    },
    Explosive {
        weapon_editor_id: "WeapGrenadePlasma", form_id: 0x0000_4332, kind: ExplosiveKind::Grenade,
        direct_hit_damage: 1.0, explosion_damage: 150.0, blast_radius: 450.0,
        mine_proximity: 0.0, robot_bonus_damage: 0.0, radiation_damage: 0.0,
        fire_damage_per_second: 0.0, fire_duration_seconds: 0,
    },
    Explosive {
        weapon_editor_id: "WeapGrenadePulse", form_id: 0x0000_4331, kind: ExplosiveKind::Grenade,
        direct_hit_damage: 1.0, explosion_damage: 10.0, blast_radius: 450.0,
        mine_proximity: 0.0, robot_bonus_damage: 200.0, radiation_damage: 0.0,
        fire_damage_per_second: 0.0, fire_duration_seconds: 0,
    },
    Explosive {
        weapon_editor_id: "WeapGrenadeNuka", form_id: 0x0000_4342, kind: ExplosiveKind::Grenade,
        direct_hit_damage: 1.0, explosion_damage: 500.0, blast_radius: 328.0,
        mine_proximity: 0.0, robot_bonus_damage: 0.0, radiation_damage: 100.0,
        fire_damage_per_second: 2.0, fire_duration_seconds: 5,
    },
    Explosive {
        weapon_editor_id: "WeapMineFrag", form_id: 0x0000_433C, kind: ExplosiveKind::Mine,
        direct_hit_damage: 1.0, explosion_damage: 100.0, blast_radius: 192.0,
        mine_proximity: 100.0, robot_bonus_damage: 0.0, radiation_damage: 0.0,
        fire_damage_per_second: 0.0, fire_duration_seconds: 0,
    },
    Explosive {
        weapon_editor_id: "WeapMinePlasma", form_id: 0x0000_433D, kind: ExplosiveKind::Mine,
        direct_hit_damage: 1.0, explosion_damage: 150.0, blast_radius: 192.0,
        mine_proximity: 100.0, robot_bonus_damage: 0.0, radiation_damage: 0.0,
        fire_damage_per_second: 0.0, fire_duration_seconds: 0,
    },
    Explosive {
        weapon_editor_id: "WeapMinePulse", form_id: 0x0000_433E, kind: ExplosiveKind::Mine,
        direct_hit_damage: 1.0, explosion_damage: 10.0, blast_radius: 450.0,
        mine_proximity: 100.0, robot_bonus_damage: 200.0, radiation_damage: 0.0,
        fire_damage_per_second: 0.0, fire_duration_seconds: 0,
    },
    Explosive {
        weapon_editor_id: "WeapMineBottlecap", form_id: 0x0000_433A, kind: ExplosiveKind::Mine,
        direct_hit_damage: 1.0, explosion_damage: 500.0, blast_radius: 256.0,
        mine_proximity: 100.0, robot_bonus_damage: 0.0, radiation_damage: 0.0,
        fire_damage_per_second: 0.0, fire_duration_seconds: 0,
    },
];

/// Documented EXPL Editor IDs. The frag mine explosion ID is used by GECK examples; the
/// bottlecap mine name is documented by a FO3 shrapnel mod. Exact per-weapon EXPL links for
/// plasma and pulse variants are intentionally resolved from weapon/projectile records at bake.
pub const KNOWN_EXPLOSION_EDITOR_IDS: &[&str] = &[
    "FragGrenadeExplosion",
    "MineFragExplosion",
    "BottlecapMineExplosion",
];

/// GECK mine defaults. `fMinesDelayMin` is the minimum delay after a mine detects an actor.
pub const MINE_MIN_DELAY_SECONDS: f32 = 0.2;
/// Default mine proximity distance is 100 units; exterior trigger range is multiplied by 1.6.
pub const MINE_DEFAULT_PROXIMITY_UNITS: f32 = 100.0;
pub const MINE_EXTERIOR_RADIUS_MULTIPLIER: f32 = 1.6;

/// Returns the mine's effective trigger distance from its PROJ proximity field.
pub fn mine_trigger_radius(projectile_proximity: f32, exterior: bool) -> f32 {
    let base = projectile_proximity.max(0.0);
    if exterior { base * MINE_EXTERIOR_RADIUS_MULTIPLIER } else { base }
}

/// GECK Projectile: when proximity is enabled, delay is `fMinesDelayMin + Timer * Explosives/100`.
pub fn mine_detonation_delay_seconds(projectile_timer: f32, explosives_skill: u32) -> f32 {
    MINE_MIN_DELAY_SECONDS
        + projectile_timer.max(0.0) * (explosives_skill.min(100) as f32 / 100.0)
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GameSetting {
    pub editor_id: &'static str,
    pub value: f32,
    pub unit: &'static str,
    /// False means the value is described in a community source as a guess, not a confirmed
    /// executable/GECK default. `esm_record_verified` is separate because ESMs can omit defaults.
    pub documented_value: bool,
    pub esm_record_verified: bool,
}

/// Relevant mine/grenade settings documented for the FO3 GECK workflow.
/// `esm_record_verified` is false for every entry: explicit Fallout3.esm overrides were not
/// inspectable here. xEdit documentation explains that hard-coded defaults can be absent as
/// GMST records from an ESM.
pub const GAME_SETTINGS: &[GameSetting] = &[
    GameSetting { editor_id: "fMinesDelayMin", value: 0.2, unit: "seconds", documented_value: true, esm_record_verified: false },
    GameSetting { editor_id: "fMineExteriorRadiusMult", value: 1.6, unit: "multiplier", documented_value: true, esm_record_verified: false },
    GameSetting { editor_id: "fMineAgeMax", value: 0.0, unit: "seconds; zero means indefinite", documented_value: true, esm_record_verified: false },
    GameSetting { editor_id: "fMinesBlinkFast", value: 0.10, unit: "seconds", documented_value: true, esm_record_verified: false },
    GameSetting { editor_id: "fMinesBlinkSlow", value: 0.25, unit: "seconds", documented_value: true, esm_record_verified: false },
    GameSetting { editor_id: "fMinesBlinkMax", value: 2.0, unit: "seconds", documented_value: true, esm_record_verified: false },
    GameSetting { editor_id: "fGrenadeFriction", value: 5.0, unit: "GECK friction setting", documented_value: true, esm_record_verified: false },
    // The FO3 guide reports these two as guesses; don't use as authoritative runtime constants.
    GameSetting { editor_id: "fCombatGrenadeBounceTimeMin", value: 0.5, unit: "seconds; community guess", documented_value: false, esm_record_verified: false },
    GameSetting { editor_id: "fCombatGrenadeBounceTimeMax", value: 5.0, unit: "seconds; community guess", documented_value: false, esm_record_verified: false },
];

/// No global `fExplosion*` GMST was confirmed in the cited FO3 references. Explosion Damage,
/// Radius, Image Space Radius, Force, and RAD properties belong to individual EXPL records.
pub const KNOWN_EXPLOSION_GMST_IDS: &[&str] = &[];

/// Linear radial attenuation approximation: full damage at the origin, zero at/outside radius.
/// UNSURE: GECK documents EXPL Damage and Radius, but not the FO3 executable's exact distance
/// attenuation curve. Treat this helper as a provisional approximation until measured against
/// the FO3 executable; do not claim it is verified vanilla falloff.
pub fn explosion_damage(base: f32, dist: f32, radius: f32) -> f32 {
    if !base.is_finite() || !dist.is_finite() || !radius.is_finite() || radius <= 0.0 || base <= 0.0 {
        return 0.0;
    }
    let distance = dist.max(0.0);
    if distance >= radius {
        0.0
    } else {
        base * (1.0 - distance / radius).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(left: f32, right: f32) {
        assert!((left - right).abs() < 0.0001, "{left} != {right}");
    }

    #[test]
    fn radiation_thresholds_and_manual_penalties() {
        assert_eq!(rad_tier(0), RadTier::None);
        assert_eq!(rad_tier(199), RadTier::None);
        assert_eq!(rad_tier(200), RadTier::Minor);
        assert_eq!(rad_tier(399), RadTier::Minor);
        assert_eq!(rad_tier(400), RadTier::Advanced);
        assert_eq!(rad_tier(600), RadTier::Critical);
        assert_eq!(rad_tier(800), RadTier::Deadly);
        assert_eq!(rad_tier(999), RadTier::Deadly);
        assert_eq!(rad_tier(1_000), RadTier::Fatal);
        assert_eq!(rad_penalty(RadTier::Minor).endurance, -1);
        assert_eq!(rad_penalty(RadTier::Advanced).agility, -1);
        assert_eq!(rad_penalty(RadTier::Critical).strength, -1);
        assert_eq!(rad_penalty(RadTier::Deadly).strength, -2);
        assert_eq!(rad_penalty(RadTier::Fatal).health, -10_000);
    }

    #[test]
    fn medicine_scales_medical_items_and_chemist_doubles_timed_chems() {
        approx_eq(stimpak_healing(0), 30.0);
        approx_eq(stimpak_healing(50), 60.0);
        approx_eq(stimpak_healing(100), 90.0);
        approx_eq(radaway_removed(100), 150.0);
        approx_eq(rad_x_resistance(100), 75.0);
        assert_eq!(chem_duration_seconds(240, false), 240);
        assert_eq!(chem_duration_seconds(240, true), 480);
    }

    #[test]
    fn chem_table_contains_expected_editor_ids_and_effects() {
        assert!(find_chem("Morphine").is_some());
        assert!(find_chem("RadX").is_some());
        assert!(find_chem("MS05NukaColaQtm").is_some());
        assert_eq!(find_chem("Stimpak").unwrap().effects[0].magnitude, 30.0);
        assert_eq!(find_chem("Buffout").unwrap().effects.len(), 3);
        assert_eq!(find_chem("Morphine").unwrap().effects[0].duration_seconds, 240);
        assert_eq!(find_chem("BerryMentats").is_none(), true);
        assert!(CHEMS.iter().all(|chem| !chem.editor_id.is_empty()));
    }

    #[test]
    fn addiction_static_metadata_and_umon_runtime_formula_are_distinct() {
        approx_eq(addiction_chance("Buffout", false), 0.10);
        approx_eq(addiction_chance("Buffout", true), 0.05);
        approx_eq(addiction_chance("Jet", false), 0.20);
        approx_eq(addiction_chance("RadAway", false), 0.0);
        approx_eq(addiction_chance_for_usage("Jet", 70.0, false), 0.0);
        approx_eq(addiction_chance_for_usage("Jet", 90.0, false), 0.20);
        approx_eq(addiction_chance_for_usage("Jet", 90.0, true), 0.10);
        approx_eq(addiction_chance_for_usage("Jet", 200.0, false), 1.0);
        assert_eq!(addiction_withdrawal_duration_seconds("Jet"), None);
        assert_eq!(ADDICTION_NATURALLY_EXPIRES, false);
    }

    #[test]
    fn mine_trigger_and_detonation_timing_follow_geck_values() {
        approx_eq(mine_trigger_radius(100.0, false), 100.0);
        approx_eq(mine_trigger_radius(100.0, true), 160.0);
        approx_eq(mine_detonation_delay_seconds(0.0, 100), 0.2);
        approx_eq(mine_detonation_delay_seconds(10.0, 50), 5.2);
        approx_eq(mine_detonation_delay_seconds(10.0, 150), 10.2);
    }

    #[test]
    fn explosion_falloff_helper_is_bounded_and_finite() {
        approx_eq(explosion_damage(100.0, 0.0, 450.0), 100.0);
        approx_eq(explosion_damage(100.0, 225.0, 450.0), 50.0);
        approx_eq(explosion_damage(100.0, 450.0, 450.0), 0.0);
        approx_eq(explosion_damage(100.0, 451.0, 450.0), 0.0);
        approx_eq(explosion_damage(100.0, -10.0, 450.0), 100.0);
        approx_eq(explosion_damage(100.0, 1.0, 0.0), 0.0);
        approx_eq(explosion_damage(f32::NAN, 1.0, 450.0), 0.0);
    }

    #[test]
    fn explosive_reference_has_mines_and_grenades() {
        assert!(EXPLOSIVES.iter().any(|entry| entry.weapon_editor_id == "WeapGrenadeFrag"));
        assert!(EXPLOSIVES.iter().any(|entry| entry.weapon_editor_id == "WeapMineFrag"));
        assert!(EXPLOSIVES.iter().any(|entry| entry.weapon_editor_id == "WeapMineBottlecap"));
        assert!(EXPLOSIVES.iter().all(|entry| entry.blast_radius > 0.0));
    }
}
