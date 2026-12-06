//! Fallout 3 crime, ownership, karma, and response rules.
//!
//! Sources:
//! - Fallout 3 PC manual, “Crime and Punishment” (major/minor crime behavior):
//!   https://cdn.akamai.steamstatic.com/steam/apps/22300/manuals/fallout3_us_pc_manual.pdf#page=36
//! - GECK `Interior Data` (NPC/faction cell ownership, rank, public/off-limits, inheritance):
//!   https://geckwiki.com/index.php/Interior_Data
//! - GECK `IsOwner` / `IsCellOwner` / `IsActorEvil`:
//!   https://geckwiki.com/index.php?title=IsOwner
//!   https://geckwiki.com/index.php?title=IsCellOwner
//!   https://geckwiki.com/index.php/IsActorEvil
//! - FO3 REFR record (`XOWN` owner, `XRNK` faction rank):
//!   https://tes5edit.github.io/fopdoc/Fallout3/Records/REFR.html
//! - GECK `Pickpocket` formula and defaults:
//!   https://geckwiki.com/index.php?title=Pickpocket
//! - FO3 Karma values and faction-equality caveats:
//!   https://fallout.fandom.com/wiki/Karma_%28Fallout_3%29
//!   https://fallout.fandom.com/wiki/Sneak_%28Fallout_3%29
//!
//! IMPORTANT: Fallout 3's documented vanilla crime response is primarily victim/faction
//! hostility, not Oblivion's universal guard arrest/fine/jail loop. The fine values below
//! expose legacy crime-related GMST data for quest-authored or compatibility systems; the
//! vanilla response resolver never automatically offers an arrest or a sentence.

/// Crime categories understood by the FO3 rules layer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Crime {
    Theft,
    Pickpocket,
    Trespass,
    LockpickOwned,
    HackOwned,
    Assault,
    Murder,
}

impl Crime {
    /// Theft and trespass are minor crimes; assault and murder are major crimes.
    pub const fn is_major(self) -> bool {
        matches!(self, Self::Assault | Self::Murder)
    }

    pub const fn is_minor(self) -> bool {
        !self.is_major()
    }
}

/// FO3 crime-related GMST names and documented/default values.
///
/// `fPickPocket*` values are the GECK defaults. Crime-gold values are legacy settings
/// documented by Bethesda's editor references; their exact use by vanilla FO3's runtime
/// is not established by the FO3 manual. `iCrimeGoldMinValue` is especially uncertain:
/// the commonly cited default is 50, while later GameSettings lists report other values.
// No `iCrimeValue*` name is included: no FO3 GECK source consulted here establishes one.
pub const CRIME_GMSTS: &[(&str, f32)] = &[
    ("fCrimeGoldSteal", 0.5),
    ("iCrimeGoldAttack", 40.0),
    ("iCrimeGoldMinValue", 50.0), // UNSURE: source default varies between game-setting lists.
    ("iCrimeGoldMurder", 1000.0),
    ("iCrimeGoldPickpocket", 25.0),
    ("iCrimeGoldTresspass", 5.0), // Bethesda spelling is “Tresspass”.
    ("fPickPocketActorSkillMult", 0.6),
    ("fPickPocketActorSkillBase", 40.0),
    ("fPickPocketTargetSkillMult", -0.6),
    ("fPickPocketTargetSkillBase", 0.0),
    ("fPickPocketAmountMult", -0.5),
    ("fPickPocketAmountBase", 0.0),
    ("fPickPocketMinChance", 5.0),
    ("fPickPocketMaxChance", 85.0),
    ("fAITrespassWarningTimer", 5.0),
    ("iGuardWarnings", 2.0),
];

/// Settings used by the legacy fine calculation and by the GECK pickpocket formula.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrimeSettings {
    pub steal_multiplier: f32,
    pub minimum_stolen_value: u32,
    pub assault_bounty: u32,
    pub murder_bounty: u32,
    pub pickpocket_bounty: u32,
    pub trespass_bounty: u32,
    pub pickpocket_actor_skill_mult: f32,
    pub pickpocket_actor_skill_base: f32,
    pub pickpocket_target_skill_mult: f32,
    pub pickpocket_target_skill_base: f32,
    pub pickpocket_amount_mult: f32,
    pub pickpocket_amount_base: f32,
    pub pickpocket_min_chance: f32,
    pub pickpocket_max_chance: f32,
}

impl Default for CrimeSettings {
    fn default() -> Self {
        Self {
            steal_multiplier: 0.5,
            minimum_stolen_value: 50, // UNSURE: see CRIME_GMSTS comment.
            assault_bounty: 40,
            murder_bounty: 1000,
            pickpocket_bounty: 25,
            trespass_bounty: 5,
            pickpocket_actor_skill_mult: 0.6,
            pickpocket_actor_skill_base: 40.0,
            pickpocket_target_skill_mult: -0.6,
            pickpocket_target_skill_base: 0.0,
            pickpocket_amount_mult: -0.5,
            pickpocket_amount_base: 0.0,
            pickpocket_min_chance: 5.0,
            pickpocket_max_chance: 85.0,
        }
    }
}

impl CrimeSettings {
    /// Loads settings by EDID, preserving the documented defaults when an EDID is absent.
    /// The caller can source these values from GMST records in Fallout3.esm.
    pub fn from_gmst<F>(mut get: F) -> Self
    where
        F: FnMut(&str) -> Option<f32>,
    {
        let mut s = Self::default();
        if let Some(v) = get("fCrimeGoldSteal") {
            if v.is_finite() && v >= 0.0 {
                s.steal_multiplier = v;
            }
        }
        if let Some(v) = get("iCrimeGoldMinValue") {
            if v.is_finite() && v >= 0.0 {
                s.minimum_stolen_value = v as u32;
            }
        }
        if let Some(v) = get("iCrimeGoldAttack") {
            if v.is_finite() && v >= 0.0 {
                s.assault_bounty = v as u32;
            }
        }
        if let Some(v) = get("iCrimeGoldMurder") {
            if v.is_finite() && v >= 0.0 {
                s.murder_bounty = v as u32;
            }
        }
        if let Some(v) = get("iCrimeGoldPickpocket") {
            if v.is_finite() && v >= 0.0 {
                s.pickpocket_bounty = v as u32;
            }
        }
        if let Some(v) = get("iCrimeGoldTresspass") {
            if v.is_finite() && v >= 0.0 {
                s.trespass_bounty = v as u32;
            }
        }
        if let Some(v) = get("fPickPocketActorSkillMult") {
            if v.is_finite() {
                s.pickpocket_actor_skill_mult = v;
            }
        }
        if let Some(v) = get("fPickPocketActorSkillBase") {
            if v.is_finite() {
                s.pickpocket_actor_skill_base = v;
            }
        }
        if let Some(v) = get("fPickPocketTargetSkillMult") {
            if v.is_finite() {
                s.pickpocket_target_skill_mult = v;
            }
        }
        if let Some(v) = get("fPickPocketTargetSkillBase") {
            if v.is_finite() {
                s.pickpocket_target_skill_base = v;
            }
        }
        if let Some(v) = get("fPickPocketAmountMult") {
            if v.is_finite() {
                s.pickpocket_amount_mult = v;
            }
        }
        if let Some(v) = get("fPickPocketAmountBase") {
            if v.is_finite() {
                s.pickpocket_amount_base = v;
            }
        }
        if let Some(v) = get("fPickPocketMinChance") {
            if v.is_finite() {
                s.pickpocket_min_chance = v;
            }
        }
        if let Some(v) = get("fPickPocketMaxChance") {
            if v.is_finite() {
                s.pickpocket_max_chance = v;
            }
        }
        s
    }
}

/// Returns the legacy GMST-derived fine amount, not a vanilla FO3 global bounty award.
pub fn bounty(crime: Crime, item_value: u32) -> u32 {
    bounty_with_settings(crime, item_value, &CrimeSettings::default())
}

/// Fine calculation with caller-supplied values read from the original GMST records.
///
/// `iCrimeGoldMinValue` is treated as the minimum theft item value (CHOICE; its FO3
/// runtime interpretation has not been confirmed). `fCrimeGoldSteal` scales qualifying
/// theft value. Pickpocket, assault, murder, and trespass use their named fixed settings.
pub fn bounty_with_settings(crime: Crime, item_value: u32, s: &CrimeSettings) -> u32 {
    match crime {
        Crime::Theft => {
            if item_value < s.minimum_stolen_value {
                0
            } else {
                let amount = (item_value as f64) * (s.steal_multiplier as f64);
                if amount.is_finite() && amount > 0.0 {
                    amount.floor().min(u32::MAX as f64) as u32
                } else {
                    0
                }
            }
        }
        Crime::Pickpocket => s.pickpocket_bounty,
        Crime::Trespass | Crime::LockpickOwned | Crime::HackOwned => s.trespass_bounty,
        Crime::Assault => s.assault_bounty,
        Crime::Murder => s.murder_bounty,
    }
}

/// FO3 pickpocket success chance, in percent, rounded down and clamped to GMST limits.
///
/// `weight` is accepted for callers that already have it, but intentionally ignored:
/// the documented FO3 formula uses the item's current value, not its weight.
pub fn pickpocket_chance(
    sneak: u32,
    _weight: f32,
    value: u32,
    target_sneak: u32,
) -> f32 {
    pickpocket_chance_with_settings(sneak, value, target_sneak, &CrimeSettings::default())
}

pub fn pickpocket_chance_with_settings(
    sneak: u32,
    value: u32,
    target_sneak: u32,
    s: &CrimeSettings,
) -> f32 {
    let raw = (sneak as f32 * s.pickpocket_actor_skill_mult
        + s.pickpocket_actor_skill_base)
        + (target_sneak as f32 * s.pickpocket_target_skill_mult
            + s.pickpocket_target_skill_base)
        + (value as f32 * s.pickpocket_amount_mult + s.pickpocket_amount_base);
    if !raw.is_finite() {
        return s.pickpocket_min_chance;
    }
    raw.floor()
        .max(s.pickpocket_min_chance)
        .min(s.pickpocket_max_chance)
}

/// The two FO3 owner form types represented by `XOWN` in FO3 placed-reference data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerId {
    Npc(u32),
    Faction(u32),
}

/// A player's membership in one faction. `rank` is the actor's current faction rank.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FactionMembership {
    pub form_id: u32,
    pub rank: i32,
    pub evil: bool,
    pub tracks_crime: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PlayerIdentity<'a> {
    pub base_npc_form_id: u32,
    pub reference_form_id: u32,
    pub factions: &'a [FactionMembership],
}

/// Prefer direct REFR ownership; otherwise inherit CELL ownership only when the caller
/// says this placed object inherits it. GECK excludes furniture and activators from this
/// inherited ownership, so those callers pass `inherits_cell_owner = false`.
pub fn effective_owner(
    reference_owner: Option<OwnerId>,
    cell_owner: Option<OwnerId>,
    inherits_cell_owner: bool,
) -> Option<OwnerId> {
    match reference_owner {
        Some(owner) => Some(owner),
        None if inherits_cell_owner => cell_owner,
        None => None,
    }
}

/// True when the player is the NPC owner or belongs to the owning faction at the required
/// rank. `None` owner means unowned and therefore freely usable.
pub fn may_use_owned(
    owner: Option<OwnerId>,
    required_rank: Option<i32>,
    player: &PlayerIdentity<'_>,
) -> bool {
    match owner {
        None => true,
        Some(OwnerId::Npc(form_id)) => {
            form_id == player.base_npc_form_id || form_id == player.reference_form_id
        }
        Some(OwnerId::Faction(form_id)) => player.factions.iter().any(|membership| {
            membership.form_id == form_id
                && membership.rank >= required_rank.unwrap_or(i32::MIN)
        }),
    }
}

/// FO3 `IsOwner` only checks direct reference ownership, while `IsCellOwner` checks CELL
/// ownership. This helper is the combined access check used by placed-object interactions.
pub fn is_trespassing(
    owner: Option<OwnerId>,
    required_rank: Option<i32>,
    player: &PlayerIdentity<'_>,
    public_area: bool,
    all_locked_load_doors_unlocked_by_owner: bool,
) -> bool {
    if public_area || all_locked_load_doors_unlocked_by_owner {
        return false;
    }
    owner.is_some() && !may_use_owned(owner, required_rank, player)
}

/// Script-level global gate. FO3 REFR records document `XOWN`/`XRNK`; no native `XGLB`
/// owner subrecord is documented for FO3. This is deliberately separate from record
/// ownership and is only for quest/script-authored access conditions (CHOICE).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlobalGate {
    pub global_form_id: u32,
    pub required_value: f32,
}

pub fn global_gate_allows(
    gate: Option<GlobalGate>,
    resolved_global: Option<(u32, f32)>,
) -> bool {
    match gate {
        None => true,
        Some(g) => match resolved_global {
            Some((form_id, value)) => {
                form_id == g.global_form_id
                    && value.is_finite()
                    && (value - g.required_value).abs() <= f32::EPSILON
            }
            None => false,
        },
    }
}

/// FO3 `IsActorEvil` behavior: at least one evil faction and no non-evil factions.
/// Creatures are not considered evil by this condition; pass `is_character = false` for one.
pub fn is_actor_evil(factions: &[FactionMembership], is_character: bool) -> bool {
    if !is_character || factions.is_empty() {
        return false;
    }
    let mut has_evil = false;
    for faction in factions {
        if faction.evil {
            has_evil = true;
        } else {
            return false;
        }
    }
    has_evil
}

/// Only crime-tracking factions are marked as enemies for a major crime.
pub fn should_mark_faction_enemy(crime: Crime, faction: &FactionMembership) -> bool {
    crime.is_major() && faction.tracks_crime
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MoralAlignment {
    VeryEvil,
    Evil,
    Neutral,
    Good,
    VeryGood,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KarmaTarget {
    Character,
    Creature,
}

/// Computes the direct Karma change for the event. `item_count` is the number of items
/// in a theft/pickpocket event; owned containers normally call once per activation.
pub fn karma_delta(
    crime: Crime,
    item_count: u32,
    owner_is_evil: bool,
    target_alignment: MoralAlignment,
    target_kind: KarmaTarget,
) -> i32 {
    match crime {
        Crime::Theft | Crime::Pickpocket => {
            if owner_is_evil {
                0
            } else {
                -5_i32.saturating_mul(item_count.min(i32::MAX as u32) as i32)
            }
        }
        Crime::HackOwned => {
            if owner_is_evil { 0 } else { -5 }
        }
        Crime::Murder => match target_alignment {
            MoralAlignment::VeryEvil => 100,
            MoralAlignment::Evil => 0,
            MoralAlignment::Neutral | MoralAlignment::Good | MoralAlignment::VeryGood => {
                match target_kind {
                    KarmaTarget::Character => -100,
                    KarmaTarget::Creature => -25,
                }
            }
        },
        Crime::Trespass | Crime::LockpickOwned | Crime::Assault => 0,
    }
}

/// Minimal integration point for the existing Karma implementation. This module owns no
/// Karma state and imports no other game helper modules.
pub trait KarmaSink {
    fn change_karma(&mut self, delta: i32);
}

pub fn apply_karma<S: KarmaSink>(sink: &mut S, delta: i32) {
    if delta != 0 {
        sink.change_karma(delta);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Response {
    NoCrime,
    Unwitnessed,
    VictimAttemptsReclaim,
    VictimReclaimedItem,
    VictimHostileOrCallsForHelp,
    VictimHostile,
    VictimAndFriendsHostile,
    CaringWitnessesHostile,
    YieldAccepted,
    YieldRejected,
    ScriptedArrestOffered,
    FinePaid,
    JailStarted,
    ResistedArrest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CrimeObservation {
    pub witnessed: bool,
    pub victim_present: bool,
    pub witness_cares_about_victim: bool,
    /// Set when the actor's attack is in self-defence / the target is already hostile.
    pub self_defense: bool,
}

impl Default for CrimeObservation {
    fn default() -> Self {
        Self {
            witnessed: false,
            victim_present: false,
            witness_cares_about_victim: false,
            self_defense: false,
        }
    }
}

/// Resolves only the documented vanilla FO3 witness/hostility response.
pub fn observed_crime_response(crime: Crime, observation: CrimeObservation) -> Response {
    if crime == Crime::Assault && observation.self_defense {
        return Response::NoCrime;
    }
    if !observation.witnessed {
        return Response::Unwitnessed;
    }
    match crime {
        Crime::Theft | Crime::Pickpocket => {
            if observation.victim_present {
                Response::VictimAttemptsReclaim
            } else {
                Response::Unwitnessed
            }
        }
        Crime::Trespass | Crime::LockpickOwned | Crime::HackOwned => {
            if observation.victim_present {
                Response::VictimHostile
            } else {
                Response::Unwitnessed
            }
        }
        Crime::Assault => Response::VictimAndFriendsHostile,
        Crime::Murder => {
            if observation.witness_cares_about_victim {
                Response::CaringWitnessesHostile
            } else {
                Response::Unwitnessed
            }
        }
    }
}

/// The owner tries to reclaim stolen goods first. Escaping or persisting in theft causes
/// the owner to attack or run for help, as described in the FO3 manual.
pub fn theft_follow_up(escaped_or_persisted: bool, item_recovered: bool) -> Response {
    if escaped_or_persisted {
        Response::VictimHostileOrCallsForHelp
    } else if item_recovered {
        Response::VictimReclaimedItem
    } else {
        Response::VictimAttemptsReclaim
    }
}

/// Yielding is performed by holstering the weapon. Acceptance is dependent on the attacker.
pub fn yield_outcome(attacker_accepts: bool) -> Response {
    if attacker_accepts {
        Response::YieldAccepted
    } else {
        Response::YieldRejected
    }
}

/// A quest-authored guard/arrest scene can explicitly open a fine/jail choice. Vanilla FO3's
/// documented crime response does not produce this state automatically.
pub fn offer_scripted_arrest() -> Response {
    Response::ScriptedArrestOffered
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SentenceChoice {
    PayFine,
    GoToJail,
    Resist,
}

/// Resolves a sentence choice only after a scripted arrest offer; otherwise leaves the
/// current response unchanged. Fine payment/jail logistics remain the calling quest's job.
pub fn resolve_sentence(current: Response, choice: SentenceChoice) -> Response {
    if current != Response::ScriptedArrestOffered {
        return current;
    }
    match choice {
        SentenceChoice::PayFine => Response::FinePaid,
        SentenceChoice::GoToJail => Response::JailStarted,
        SentenceChoice::Resist => Response::ResistedArrest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_crime_variant_has_expected_legacy_amount() {
        assert_eq!(bounty(Crime::Theft, 400), 200);
        assert_eq!(bounty(Crime::Theft, 49), 0);
        assert_eq!(bounty(Crime::Pickpocket, 1), 25);
        assert_eq!(bounty(Crime::Trespass, 1), 5);
        assert_eq!(bounty(Crime::LockpickOwned, 1), 5);
        assert_eq!(bounty(Crime::HackOwned, 1), 5);
        assert_eq!(bounty(Crime::Assault, 1), 40);
        assert_eq!(bounty(Crime::Murder, 1), 1000);
        assert!(Crime::Theft.is_minor());
        assert!(Crime::Pickpocket.is_minor());
        assert!(Crime::Trespass.is_minor());
        assert!(Crime::LockpickOwned.is_minor());
        assert!(Crime::HackOwned.is_minor());
        assert!(Crime::Assault.is_major());
        assert!(Crime::Murder.is_major());
    }

    #[test]
    fn gmst_values_override_defaults() {
        let settings = CrimeSettings::from_gmst(|name| match name {
            "fCrimeGoldSteal" => Some(0.25),
            "iCrimeGoldMinValue" => Some(20.0),
            "iCrimeGoldMurder" => Some(900.0),
            _ => None,
        });
        assert_eq!(bounty_with_settings(Crime::Theft, 80, &settings), 20);
        assert_eq!(bounty_with_settings(Crime::Theft, 19, &settings), 0);
        assert_eq!(bounty_with_settings(Crime::Murder, 1, &settings), 900);
        assert_eq!(settings.assault_bounty, 40);
    }

    #[test]
    fn pickpocket_uses_value_not_weight() {
        let light = pickpocket_chance(50, 0.1, 20, 10);
        let heavy = pickpocket_chance(50, 100.0, 20, 10);
        assert_eq!(light, 54.0);
        assert_eq!(heavy, light);
        assert_eq!(pickpocket_chance(0, 1.0, 1000, 100), 5.0);
        assert_eq!(pickpocket_chance(100, 1.0, 0, 0), 85.0);
    }

    #[test]
    fn reference_and_cell_ownership_respect_faction_rank() {
        let factions = [FactionMembership {
            form_id: 0x100,
            rank: 2,
            evil: false,
            tracks_crime: true,
        }];
        let player = PlayerIdentity {
            base_npc_form_id: 0x200,
            reference_form_id: 0x201,
            factions: &factions,
        };
        assert!(may_use_owned(Some(OwnerId::Npc(0x200)), None, &player));
        assert!(!may_use_owned(Some(OwnerId::Npc(0x999)), None, &player));
        assert!(may_use_owned(Some(OwnerId::Faction(0x100)), Some(2), &player));
        assert!(!may_use_owned(Some(OwnerId::Faction(0x100)), Some(3), &player));
        assert_eq!(
            effective_owner(None, Some(OwnerId::Faction(0x100)), true),
            Some(OwnerId::Faction(0x100))
        );
        assert_eq!(effective_owner(None, Some(OwnerId::Faction(0x100)), false), None);
        assert!(!is_trespassing(
            Some(OwnerId::Faction(0x100)),
            Some(2),
            &player,
            false,
            false
        ));
        assert!(is_trespassing(
            Some(OwnerId::Faction(0x100)),
            Some(3),
            &player,
            false,
            false
        ));
        assert!(!is_trespassing(
            Some(OwnerId::Faction(0x100)),
            Some(3),
            &player,
            true,
            false
        ));
    }

    #[test]
    fn global_access_is_a_separate_script_gate() {
        let gate = Some(GlobalGate {
            global_form_id: 0x300,
            required_value: 1.0,
        });
        assert!(global_gate_allows(gate, Some((0x300, 1.0))));
        assert!(!global_gate_allows(gate, Some((0x301, 1.0))));
        assert!(!global_gate_allows(gate, Some((0x300, 0.0))));
        assert!(global_gate_allows(None, None));
    }

    #[test]
    fn evil_actor_rule_requires_only_evil_factions() {
        let evil = FactionMembership {
            form_id: 1,
            rank: 0,
            evil: true,
            tracks_crime: false,
        };
        assert!(is_actor_evil(&[evil], true));
        assert!(!is_actor_evil(&[evil], false));
        let mixed = [
            evil,
            FactionMembership {
                form_id: 2,
                rank: 0,
                evil: false,
                tracks_crime: false,
            },
        ];
        assert!(!is_actor_evil(&mixed, true));
    }

    #[test]
    fn witnessed_minor_and_major_crimes_differ() {
        let witnessed = CrimeObservation {
            witnessed: true,
            victim_present: true,
            witness_cares_about_victim: true,
            self_defense: false,
        };
        assert_eq!(
            observed_crime_response(Crime::Theft, witnessed),
            Response::VictimAttemptsReclaim
        );
        assert_eq!(
            observed_crime_response(Crime::Trespass, witnessed),
            Response::VictimHostile
        );
        assert_eq!(
            observed_crime_response(Crime::Assault, witnessed),
            Response::VictimAndFriendsHostile
        );
        assert_eq!(
            observed_crime_response(Crime::Murder, witnessed),
            Response::CaringWitnessesHostile
        );
        assert_eq!(
            observed_crime_response(
                Crime::Assault,
                CrimeObservation {
                    self_defense: true,
                    ..witnessed
                }
            ),
            Response::NoCrime
        );
        assert!(should_mark_faction_enemy(
            Crime::Murder,
            &FactionMembership {
                form_id: 5,
                rank: 0,
                evil: false,
                tracks_crime: true,
            }
        ));
    }

    #[test]
    fn theft_recovery_and_yield_states_follow_manual() {
        assert_eq!(
            theft_follow_up(false, true),
            Response::VictimReclaimedItem
        );
        assert_eq!(
            theft_follow_up(true, false),
            Response::VictimHostileOrCallsForHelp
        );
        assert_eq!(yield_outcome(true), Response::YieldAccepted);
        assert_eq!(yield_outcome(false), Response::YieldRejected);
    }

    #[test]
    fn karma_changes_respect_owner_and_victim_alignment() {
        assert_eq!(
            karma_delta(
                Crime::Theft,
                2,
                false,
                MoralAlignment::Neutral,
                KarmaTarget::Character
            ),
            -10
        );
        assert_eq!(
            karma_delta(
                Crime::Pickpocket,
                1,
                true,
                MoralAlignment::Neutral,
                KarmaTarget::Character
            ),
            0
        );
        assert_eq!(
            karma_delta(
                Crime::Murder,
                1,
                false,
                MoralAlignment::Good,
                KarmaTarget::Creature
            ),
            -25
        );
        assert_eq!(
            karma_delta(
                Crime::Murder,
                1,
                false,
                MoralAlignment::VeryEvil,
                KarmaTarget::Character
            ),
            100
        );
    }

    #[test]
    fn sentence_choice_requires_an_explicit_scripted_arrest() {
        assert_eq!(
            resolve_sentence(Response::Unwitnessed, SentenceChoice::PayFine),
            Response::Unwitnessed
        );
        let offered = offer_scripted_arrest();
        assert_eq!(
            resolve_sentence(offered, SentenceChoice::PayFine),
            Response::FinePaid
        );
        assert_eq!(
            resolve_sentence(offered, SentenceChoice::GoToJail),
            Response::JailStarted
        );
        assert_eq!(
            resolve_sentence(offered, SentenceChoice::Resist),
            Response::ResistedArrest
        );
    }
}
