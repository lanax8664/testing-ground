//! Fallout 3 (GOTY) Karma rules and data identifiers.
//!
//!
//! This module intentionally contains no dialogue text. It describes the
//! Karma actor value and the public-facing gates used by perks, companions,
//! hunters, and Karma-tagged dialogue. Crime/faction qualification remains a
//! separate engine decision and can suppress non-Evil murder penalties.
//!
//! Sources:
//! - Actor value 23: <https://tes5edit.github.io/fopdoc/Fallout3/Records/Values/Actor%20Values.html>
//! - Karma bands, actions, hunters, and the faction-kill caveat:
//!   <https://fallout.fandom.com/wiki/Karma_(Fallout_3)>
//! - Fallout 3 Karma GMST defaults (the bracketed vanilla values):
//!   <https://www.nexusmods.com/fallout3/mods/26731>
//! - Fallout 3 Karma globals:
//!   <https://geckwiki.com/index.php?title=List_of_Fallout_3_Global_Variables>
//! - Fallout 3 speech/disposition Karma formula:
//!   <https://geckwiki.com/index.php?title=Speech_Formula_%28Fallout_3%29>
//! - Perk and companion gates:
//!   <https://fallout.fandom.com/wiki/Fallout_3_perks>
//!   <https://fallout.fandom.com/wiki/Karma_(Fallout_3)>
//! - The Power of the Atom quest ID and outcomes:
//!   <https://fallout.fandom.com/wiki/The_Power_of_the_Atom>

/// Fallout 3 actor-value index for Karma.
pub const KARMA_ACTOR_VALUE: u8 = 23;

/// Karma's hard range.  RewardKarma clamps to the iKarmaMin/iKarmaMax settings.
pub const KARMA_MIN: i32 = -1_000;
pub const KARMA_MAX: i32 = 1_000;

/// Inclusive lower boundary for the Very Evil tier.
pub const VERY_EVIL_MAX: i32 = -750;
/// Inclusive upper boundary for the Evil tier.
pub const EVIL_MAX: i32 = -250;
/// Inclusive lower boundary for the Good tier.
pub const GOOD_MIN: i32 = 250;
/// Inclusive lower boundary for the Very Good tier.
pub const VERY_GOOD_MIN: i32 = 750;

/// Five player Karma tiers, after the actor value has been clamped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tier {
    VeryEvil,
    Evil,
    Neutral,
    Good,
    VeryGood,
}

/// Clamp a Karma value to Fallout 3's configured range.
pub fn clamp(k: i32) -> i32 {
    k.clamp(KARMA_MIN, KARMA_MAX)
}

/// Convert a raw Karma actor value into one of the five displayed tiers.
pub fn tier(karma: i32) -> Tier {
    let karma = clamp(karma);
    if karma <= VERY_EVIL_MAX {
        Tier::VeryEvil
    } else if karma <= EVIL_MAX {
        Tier::Evil
    } else if karma < GOOD_MIN {
        Tier::Neutral
    } else if karma < VERY_GOOD_MIN {
        Tier::Good
    } else {
        Tier::VeryGood
    }
}

/// The three broad alignment bands used by companions and karma-side checks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KarmaSide {
    Evil,
    Neutral,
    Good,
}

pub fn side(karma: i32) -> KarmaSide {
    match tier(karma) {
        Tier::VeryEvil | Tier::Evil => KarmaSide::Evil,
        Tier::Neutral => KarmaSide::Neutral,
        Tier::Good | Tier::VeryGood => KarmaSide::Good,
    }
}

/// The Karma alignment assigned to the victim actor by the game data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Alignment {
    VeryEvil,
    Evil,
    Neutral,
    Good,
    VeryGood,
}

/// Player actions with a documented automatic Karma effect.
///
/// `KillNpc` and `KillCreature` mean a murder/kill event which has already
/// passed the game's crime/faction qualification.  Fallout 3 can suppress a
/// non-Evil kill penalty when the victim's faction is not configured to incur
/// one; use `delta_for_with_faction` when that condition is known.
///
/// Bobblehead collection and Speech checks are deliberately not actions here:
/// neither directly changes the Karma actor value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KarmaAction {
    Steal,
    Pickpocket,
    KillNpc,
    KillCreature,
    LockpickOwnedContainer,
}

/// Return the standard Fallout 3 Karma delta for an action and victim alignment.
///
/// Stealing uses the vanilla -5 setting for non-Evil victims.
/// UNSURE: Pickpocket is mapped to the same theft delta; public FO3 references
/// do not specify failed attempts or the precise crime-event timing.
/// Killing a Very Evil character or creature is reported as +100; killing an
/// Evil character gives no change. Murdering a qualifying non-Evil NPC is -100,
/// while a qualifying non-Evil creature is -25. The wiki notes that some Evil
/// factions can still incur theft penalties; this alignment-only function
/// returns the usual zero for Evil owners and cannot encode those exceptions.
/// UNSURE: lockpicking is penalized here only when the owned-container crime
/// event is actually recorded; exact vanilla detection/ownership conditions
/// are not specified by the public reference.
pub fn delta_for(action: KarmaAction, victim: Alignment) -> i32 {
    match action {
        KarmaAction::Steal | KarmaAction::Pickpocket => match victim {
            Alignment::VeryEvil | Alignment::Evil => 0,
            Alignment::Neutral | Alignment::Good | Alignment::VeryGood => -5,
        },
        KarmaAction::KillNpc => match victim {
            Alignment::VeryEvil => 100,
            Alignment::Evil => 0,
            Alignment::Neutral | Alignment::Good | Alignment::VeryGood => -100,
        },
        KarmaAction::KillCreature => match victim {
            Alignment::VeryEvil => 100,
            Alignment::Evil => 0,
            Alignment::Neutral | Alignment::Good | Alignment::VeryGood => -25,
        },
        KarmaAction::LockpickOwnedContainer => match victim {
            Alignment::VeryEvil | Alignment::Evil => 0,
            Alignment::Neutral | Alignment::Good | Alignment::VeryGood => -5,
        },
    }
}

/// Apply the extra Fallout 3 faction qualification for murder penalties.
///
/// The game does not universally subtract Karma for every non-Evil actor kill:
/// the victim must belong to a faction configured to penalize the player.
/// Theft and lockpicking deltas are not affected by this flag.
pub fn delta_for_with_faction(
    action: KarmaAction,
    victim: Alignment,
    victim_faction_penalizes_murder: bool,
) -> i32 {
    let is_non_evil = matches!(victim, Alignment::Neutral | Alignment::Good | Alignment::VeryGood);
    let is_murder = matches!(action, KarmaAction::KillNpc | KarmaAction::KillCreature);
    if is_murder && is_non_evil && !victim_faction_penalizes_murder {
        0
    } else {
        delta_for(action, victim)
    }
}

/// GameSetting editor IDs and vanilla values verified from Fallout 3-specific sources.
///
/// The FO3 Nexus tuning plugin publishes the vanilla defaults in brackets for
/// fKarmaModKillingEvilActor and fKarmaModStealing. The FO3 karma-disable mod
/// names iKarmaMin/iKarmaMax; their values are the documented -1000/+1000 limits.
/// Speech formula settings are documented by the Fallout 3 GECK formula page.
/// FNV-only fAlign*/murder settings are intentionally not copied here.
pub const KARMA_GMSTS: &[(&str, f32)] = &[
    ("iKarmaMin", -1_000.0),
    ("iKarmaMax", 1_000.0),
    // UNSURE: the FO3 tuning source confirms this ID/default, while player-facing
    // action tables describe the +100 case as killing a Very Evil character or creature.
    // Keep the observable delta separate from assumptions about the internal comparison.
    ("fKarmaModKillingEvilActor", 100.0),
    ("fKarmaModStealing", -5.0),
    ("fDispActorRespBase", -50.0),
    ("fDispActorRespMult", 1.0),
    ("fDispTargetKarmaMult", 0.002),
];

/// String-valued GMST editor IDs; values/text are intentionally not included.
/// The message IDs are named by the FO3 karma-disable mod. The first Evil title
/// is shown by the GECK SetGS page; Neutral/Good title IDs are UNSURE pending an
/// exact Fallout3.esm EDID grep.
pub const KARMA_STRING_GMSTS: &[&str] = &[
    "sKarmaMajorGained",
    "sKarmaMajorGainedImage",
    "sKarmaMajorLost",
    "sKarmaMajorLostImage",
    "sKarmaMinorGained",
    "sKarmaMinorGainedImage",
    "sKarmaMinorLost",
    "sKarmaMinorLostImage",
    "sKarmicTitleEvil01",
    "sKarmicTitleNeutral01",
    "sKarmicTitleGood01",
];

/// Prefixes for level-indexed title GMSTs (append a two-digit level suffix).
///
/// Example ID `sKarmicTitleEvil01` is shown by the Fallout 3 GECK SetGS page.
/// UNSURE: the Neutral/Good prefixes and the complete 01..30 run are inferred
/// from the FO3 title table and shared naming pattern; grep Fallout3.esm before
/// treating every generated EDID as present.
pub const KARMA_TITLE_GMST_PREFIXES: &[&str] = &[
    "sKarmicTitleEvil",
    "sKarmicTitleNeutral",
    "sKarmicTitleGood",
];
pub const KARMA_TITLE_GMST_FIRST_LEVEL: u8 = 1;
pub const KARMA_TITLE_GMST_LAST_LEVEL: u8 = 30;

/// Return the level-indexed title GMST prefix associated with a Karma tier.
pub const fn title_gmst_prefix(value: Tier) -> &'static str {
    match value {
        Tier::VeryEvil | Tier::Evil => "sKarmicTitleEvil",
        Tier::Neutral => "sKarmicTitleNeutral",
        Tier::Good | Tier::VeryGood => "sKarmicTitleGood",
    }
}

/// Fallout 3 global-variable editor IDs used for karma-side conditions.
/// There is no separate `KarmaNeutral` global: Neutral means neither Good nor Evil.
pub const KARMA_GLOBALS: &[&str] = &[
    "KarmaVeryEvil",
    "KarmaEvil",
    "KarmaGood",
    "KarmaVeryGood",
];

/// Thresholds stored by Fallout 3 Karma global variables.
/// Source: GECK List of Fallout 3 Global Variables; ranges cross-checked against
/// the Fallout 3 Karma tier table.
pub const KARMA_GLOBAL_THRESHOLDS: &[(&str, f32)] = &[
    ("KarmaVeryEvil", -750.0),
    ("KarmaEvil", -250.0),
    ("KarmaGood", 250.0),
    ("KarmaVeryGood", 750.0),
];

/// Karma-side tests used by dialogue conditions and quest scripts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KarmaCondition {
    VeryEvil,
    Evil,
    Neutral,
    Good,
    VeryGood,
}

pub fn dialogue_karma_matches(condition: KarmaCondition, karma: i32) -> bool {
    match condition {
        KarmaCondition::VeryEvil => tier(karma) == Tier::VeryEvil,
        KarmaCondition::Evil => matches!(tier(karma), Tier::VeryEvil | Tier::Evil),
        KarmaCondition::Neutral => tier(karma) == Tier::Neutral,
        KarmaCondition::Good => matches!(tier(karma), Tier::Good | Tier::VeryGood),
        KarmaCondition::VeryGood => tier(karma) == Tier::VeryGood,
    }
}

/// Convert one of the documented Karma global EDIDs into a tier condition.
pub fn condition_for_global(editor_id: &str) -> Option<KarmaCondition> {
    match editor_id {
        "KarmaVeryEvil" => Some(KarmaCondition::VeryEvil),
        "KarmaEvil" => Some(KarmaCondition::Evil),
        "KarmaGood" => Some(KarmaCondition::Good),
        "KarmaVeryGood" => Some(KarmaCondition::VeryGood),
        _ => None,
    }
}

/// The Karma-derived component in Fallout 3's NPC speech disposition formula.
///
/// `actor_responsibility` is the target NPC's AI Data / Responsibility value.
/// Positive responsibility favours good Karma; responsibility below 50 reverses
/// the sign and favours evil Karma.  This is a disposition term, not a direct
/// Speech-skill bonus.
pub fn speech_karma_disposition(player_karma: i32, actor_responsibility: f32) -> f32 {
    (actor_responsibility - 50.0) * (clamp(player_karma) as f32 * 0.002)
}

/// Impartial Mediation's conditional Speech bonus.
pub const IMPARTIAL_MEDIATION_SPEECH_BONUS: f32 = 30.0;

pub fn impartial_mediation_speech_bonus(has_perk: bool, player_karma: i32) -> f32 {
    if has_perk && tier(player_karma) == Tier::Neutral {
        IMPARTIAL_MEDIATION_SPEECH_BONUS
    } else {
        0.0
    }
}

/// Karma-restricted Fallout 3 companions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KarmaCompanion {
    StarPaladinCross,
    Fawkes,
    SergeantRl3,
    Butch,
    Clover,
    Jericho,
}

/// Initial recruitment gate only; post-recruit dismissal/re-hire exceptions are
/// stateful companion behavior and are not represented by this predicate.
pub fn companion_karma_allowed(companion: KarmaCompanion, player_karma: i32) -> bool {
    match companion {
        KarmaCompanion::StarPaladinCross | KarmaCompanion::Fawkes => {
            side(player_karma) == KarmaSide::Good
        }
        KarmaCompanion::SergeantRl3 | KarmaCompanion::Butch => {
            side(player_karma) == KarmaSide::Neutral
        }
        KarmaCompanion::Clover | KarmaCompanion::Jericho => {
            side(player_karma) == KarmaSide::Evil
        }
    }
}

/// Perks whose availability or effect is directly tied to player Karma.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KarmaPerk {
    ImpartialMediation,
    DevilsHighway,
    EscalatorToHeaven,
    KarmicRebalance,
}

/// Return the documented Karma prerequisite for a Karma-sensitive perk.
///
/// FO3 perk references specify Devil's Highway at any Karma except Very Evil,
/// and Escalator to Heaven at any Karma except Very Good. They are not limited
/// to the opposite alignment plus Neutral.
pub fn perk_karma_allowed(perk: KarmaPerk, player_karma: i32) -> bool {
    match perk {
        KarmaPerk::ImpartialMediation => side(player_karma) == KarmaSide::Neutral,
        KarmaPerk::DevilsHighway => tier(player_karma) != Tier::VeryEvil,
        KarmaPerk::EscalatorToHeaven => tier(player_karma) != Tier::VeryGood,
        KarmaPerk::KarmicRebalance => side(player_karma) != KarmaSide::Neutral,
    }
}

/// Karma-based random-encounter hunter faction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HunterFaction {
    TalonCompany,
    Regulators,
}

/// Return which faction may begin hunting at the player's current Karma tier.
/// Previously spawned hostile squads are not despawned when Karma later changes.
pub fn hunter_faction(player_karma: i32) -> Option<HunterFaction> {
    match side(player_karma) {
        KarmaSide::Good => Some(HunterFaction::TalonCompany),
        KarmaSide::Evil => Some(HunterFaction::Regulators),
        KarmaSide::Neutral => None,
    }
}

/// Whether the Karma-matched faction's *scripted* hunter encounters remain enabled.
/// Randomly encountered squads can still appear even when the related perk is owned.
pub fn scripted_hunter_encounters_enabled(
    player_karma: i32,
    has_contract_killer: bool,
    has_lawbringer: bool,
) -> bool {
    match hunter_faction(player_karma) {
        Some(HunterFaction::TalonCompany) => !has_contract_killer,
        Some(HunterFaction::Regulators) => !has_lawbringer,
        None => false,
    }
}

/// A known quest outcome with a Karma reward/penalty.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuestKarma {
    pub quest_edid: &'static str,
    /// A code-side outcome key, not in-game dialogue or book text.
    pub outcome: &'static str,
    pub delta: i32,
}

/// Known base-game quest Karma outcomes keyed by the quest EditorID.
pub const QUEST_KARMA: &[QuestKarma] = &[
    // MS11: Power of the Atom; quest EditorID and reward outcomes are documented
    // by the FO3 quest technical entry and Karma reward table.
    QuestKarma {
        quest_edid: "MS11",
        outcome: "DisarmBombForFree",
        delta: 200,
    },
    QuestKarma {
        quest_edid: "MS11",
        outcome: "DetonateMegatonBomb",
        delta: -1_000,
    },
    // MQ04: Tranquility Lane; failsafe activation grants +300 Karma.
    QuestKarma {
        quest_edid: "MQ04",
        outcome: "ActivateFailsafe",
        delta: 300,
    },
];

pub fn quest_karma_delta(quest_edid: &str, outcome: &str) -> Option<i32> {
    QUEST_KARMA
        .iter()
        .find(|entry| entry.quest_edid == quest_edid && entry.outcome == outcome)
        .map(|entry| entry.delta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_boundaries_are_inclusive_and_clamped() {
        let cases = [
            (-1_001, Tier::VeryEvil),
            (-1_000, Tier::VeryEvil),
            (-750, Tier::VeryEvil),
            (-749, Tier::Evil),
            (-250, Tier::Evil),
            (-249, Tier::Neutral),
            (0, Tier::Neutral),
            (249, Tier::Neutral),
            (250, Tier::Good),
            (749, Tier::Good),
            (750, Tier::VeryGood),
            (1_000, Tier::VeryGood),
            (1_001, Tier::VeryGood),
        ];
        for (value, expected) in cases {
            assert_eq!(tier(value), expected, "karma={value}");
        }
    }

    #[test]
    fn clamp_uses_the_configured_actor_value_limits() {
        assert_eq!(clamp(i32::MIN), KARMA_MIN);
        assert_eq!(clamp(-1_001), -1_000);
        assert_eq!(clamp(-1_000), -1_000);
        assert_eq!(clamp(0), 0);
        assert_eq!(clamp(1_000), 1_000);
        assert_eq!(clamp(1_001), 1_000);
        assert_eq!(clamp(i32::MAX), KARMA_MAX);
    }

    #[test]
    fn stealing_and_pickpocketing_use_the_stealing_delta() {
        assert_eq!(delta_for(KarmaAction::Steal, Alignment::Neutral), -5);
        assert_eq!(delta_for(KarmaAction::Steal, Alignment::Good), -5);
        assert_eq!(delta_for(KarmaAction::Pickpocket, Alignment::VeryGood), -5);
        assert_eq!(delta_for_with_faction(KarmaAction::Steal, Alignment::Neutral, false), -5);
        assert_eq!(delta_for(KarmaAction::Steal, Alignment::Evil), 0);
        assert_eq!(delta_for(KarmaAction::Pickpocket, Alignment::VeryEvil), 0);
    }

    #[test]
    fn npc_kill_deltas_follow_victim_alignment() {
        assert_eq!(delta_for(KarmaAction::KillNpc, Alignment::VeryEvil), 100);
        assert_eq!(delta_for(KarmaAction::KillNpc, Alignment::Evil), 0);
        assert_eq!(delta_for(KarmaAction::KillNpc, Alignment::Neutral), -100);
        assert_eq!(delta_for(KarmaAction::KillNpc, Alignment::Good), -100);
        assert_eq!(delta_for(KarmaAction::KillNpc, Alignment::VeryGood), -100);
    }

    #[test]
    fn creature_kill_deltas_are_distinct_from_npc_murder() {
        assert_eq!(delta_for(KarmaAction::KillCreature, Alignment::VeryEvil), 100);
        assert_eq!(delta_for(KarmaAction::KillCreature, Alignment::Evil), 0);
        assert_eq!(delta_for(KarmaAction::KillCreature, Alignment::Neutral), -25);
        assert_eq!(delta_for(KarmaAction::KillCreature, Alignment::Good), -25);
        assert_eq!(delta_for(KarmaAction::KillCreature, Alignment::VeryGood), -25);
    }

    #[test]
    fn non_evil_murder_penalty_requires_a_qualifying_faction() {
        assert_eq!(
            delta_for_with_faction(KarmaAction::KillNpc, Alignment::Good, false),
            0
        );
        assert_eq!(
            delta_for_with_faction(KarmaAction::KillNpc, Alignment::Good, true),
            -100
        );
        assert_eq!(
            delta_for_with_faction(KarmaAction::KillCreature, Alignment::Neutral, false),
            0
        );
        assert_eq!(
            delta_for_with_faction(KarmaAction::KillCreature, Alignment::Neutral, true),
            -25
        );
    }

    #[test]
    fn lockpicking_an_owned_container_has_the_reported_crime_delta() {
        assert_eq!(
            delta_for(KarmaAction::LockpickOwnedContainer, Alignment::Neutral),
            -5
        );
        assert_eq!(
            delta_for(KarmaAction::LockpickOwnedContainer, Alignment::Good),
            -5
        );
        assert_eq!(
            delta_for(KarmaAction::LockpickOwnedContainer, Alignment::Evil),
            0
        );
    }

    #[test]
    fn megaton_quest_outcomes_are_keyed_by_editor_id() {
        assert_eq!(quest_karma_delta("MS11", "DisarmBombForFree"), Some(200));
        assert_eq!(quest_karma_delta("MS11", "DetonateMegatonBomb"), Some(-1_000));
        assert_eq!(quest_karma_delta("MQ04", "ActivateFailsafe"), Some(300));
        assert_eq!(quest_karma_delta("MS11", "DisarmBombForPayment"), None);
        assert_eq!(quest_karma_delta("not-an-edid", "DisarmBombForFree"), None);
    }

    #[test]
    fn neutral_perk_and_companion_gates_follow_tier_side() {
        assert_eq!(
            impartial_mediation_speech_bonus(true, 249),
            IMPARTIAL_MEDIATION_SPEECH_BONUS
        );
        assert_eq!(impartial_mediation_speech_bonus(true, 250), 0.0);
        assert_eq!(impartial_mediation_speech_bonus(false, 0), 0.0);
        assert!(companion_karma_allowed(KarmaCompanion::Fawkes, 250));
        assert!(companion_karma_allowed(KarmaCompanion::Butch, 0));
        assert!(companion_karma_allowed(KarmaCompanion::Jericho, -250));
        assert!(!companion_karma_allowed(KarmaCompanion::Jericho, 0));
        assert!(perk_karma_allowed(KarmaPerk::DevilsHighway, 0));
        assert!(perk_karma_allowed(KarmaPerk::DevilsHighway, -250));
        assert!(!perk_karma_allowed(KarmaPerk::DevilsHighway, -750));
        assert!(perk_karma_allowed(KarmaPerk::EscalatorToHeaven, -250));
        assert!(perk_karma_allowed(KarmaPerk::EscalatorToHeaven, 250));
        assert!(!perk_karma_allowed(KarmaPerk::EscalatorToHeaven, 750));
        assert!(perk_karma_allowed(KarmaPerk::KarmicRebalance, 250));
        assert!(!perk_karma_allowed(KarmaPerk::KarmicRebalance, 0));
    }

    #[test]
    fn hunter_factions_and_scripted_perk_exceptions_are_separate() {
        assert_eq!(hunter_faction(250), Some(HunterFaction::TalonCompany));
        assert_eq!(hunter_faction(-250), Some(HunterFaction::Regulators));
        assert_eq!(hunter_faction(0), None);
        assert!(!scripted_hunter_encounters_enabled(250, true, false));
        assert!(!scripted_hunter_encounters_enabled(-250, false, true));
        assert!(!scripted_hunter_encounters_enabled(0, false, false));
        // Random hit squads are deliberately outside this scripted gate.
    }

    #[test]
    fn dialogue_karma_and_responsibility_use_fo3_rules() {
        assert!(dialogue_karma_matches(KarmaCondition::Good, 250));
        assert!(dialogue_karma_matches(KarmaCondition::VeryEvil, -750));
        assert!(dialogue_karma_matches(KarmaCondition::Neutral, 0));
        assert_eq!(condition_for_global("KarmaGood"), Some(KarmaCondition::Good));
        assert_eq!(condition_for_global("KarmaEvil"), Some(KarmaCondition::Evil));
        assert_eq!(KARMA_GLOBAL_THRESHOLDS[0], ("KarmaVeryEvil", -750.0));
        assert_eq!(KARMA_GLOBAL_THRESHOLDS[1], ("KarmaEvil", -250.0));
        assert_eq!(KARMA_GLOBAL_THRESHOLDS[2], ("KarmaGood", 250.0));
        assert_eq!(KARMA_GLOBAL_THRESHOLDS[3], ("KarmaVeryGood", 750.0));
        assert_eq!(condition_for_global("KarmaNeutral"), None);
        assert!(speech_karma_disposition(100, 100.0) > 0.0);
        assert!(speech_karma_disposition(-100, 100.0) < 0.0);
        assert!(speech_karma_disposition(100, 0.0) < 0.0);
        assert_eq!(speech_karma_disposition(1_000, 50.0), 0.0);
    }

    #[test]
    fn title_prefixes_collapse_the_five_tiers_into_three_tables() {
        assert_eq!(title_gmst_prefix(Tier::VeryEvil), "sKarmicTitleEvil");
        assert_eq!(title_gmst_prefix(Tier::Evil), "sKarmicTitleEvil");
        assert_eq!(title_gmst_prefix(Tier::Neutral), "sKarmicTitleNeutral");
        assert_eq!(title_gmst_prefix(Tier::Good), "sKarmicTitleGood");
        assert_eq!(title_gmst_prefix(Tier::VeryGood), "sKarmicTitleGood");
    }
}
