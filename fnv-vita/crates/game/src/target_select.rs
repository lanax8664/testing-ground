//! Actor-to-actor combat target selection (C1).
//!
//! This is the pure decision boundary between the actor/process layer and
//! `combat_ai::combat_tick`. The caller supplies live actor values, faction
//! memberships, cached pairwise detection values, and the two executable
//! globals used by target desirability. No world data is read here and no
//! storage is allocated by the selection functions.
//!
//! The hostility matrix is taken from `Actor::GetShouldAttackActor` at
//! 0x008B06D0 in fnv_decomp's actor.cpp. The faction table is the existing
//! FACT/XNAM + NPC_/SNAM store. See the accompanying patch notes for the
//! source-confidence limits around several similarly named decomp functions.

use crate::factions::{
    FactionTable, RELATION_ALLY, RELATION_ENEMY, RELATION_FRIEND, RELATION_NEUTRAL,
};

pub const AGGRESSION_UNAGGRESSIVE: i32 = 0;
pub const AGGRESSION_AGGRESSIVE: i32 = 1;
pub const AGGRESSION_VERY_AGGRESSIVE: i32 = 2;
pub const AGGRESSION_FRENZIED: i32 = 3;

pub const CONFIDENCE_COWARDLY: i32 = 0;
pub const CONFIDENCE_CAUTIOUS: i32 = 1;
pub const CONFIDENCE_AVERAGE: i32 = 2;
pub const CONFIDENCE_BRAVE: i32 = 3;
pub const CONFIDENCE_FOOLHARDY: i32 = 4;

/// FNV GECK confidence GMST thresholds, indexed by the Confidence AV 0..4.
/// The exact values are content/settings data and can be overridden by caller.
pub const FNV_CONFIDENCE_THRESHOLDS: [f32; 5] = [1000.0, 0.375, 0.1875, 0.0375, 0.0];

/// The FNV `iAICombatMinDetection` default documented by the GECK settings list.
pub const DEFAULT_MIN_COMBAT_DETECTION: i32 = -50;

/// Inputs resolved by the actor/process layer for one actor.
///
/// `base_aggression` is the actor-base Aggression AV. When the executable has a
/// valid cached actor-aggression value, pass it in `cached_aggression`; this
/// models `Actor::GetActorAggression`'s cached-value path without duplicating
/// the process cache. `combat_strength` is the actor's current combat strength
/// (health adjusted for armor, multiplied by DPS).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActorTargetInput {
    pub reference_id: u32,
    pub base_id: u32,
    pub position: [f32; 3],
    pub base_aggression: i32,
    pub cached_aggression: Option<i32>,
    pub cached_aggression_dirty: bool,
    pub confidence: i32,
    pub assistance: i32,
    pub combat_strength: f32,
    pub alive: bool,
    pub disabled: bool,
    pub is_player: bool,
    /// True when this actor process reports combat against the player. The
    /// executable has a direct player-target hostility branch using this flag.
    pub in_combat_with_player: bool,
    /// Resolved from the faction PCFactions/crime flags; FactionTable has no PCFactions store yet.
    pub pc_is_enemy_by_crime: bool,
    pub in_combat: bool,
    pub current_target: Option<u32>,
    /// Value stored at the decomp's `this + 0x158`; target desirability uses
    /// `(1 + value)` when the candidate is already this actor's combat target.
    pub current_target_weight: f32,
}

impl ActorTargetInput {
    pub const fn aggression(self) -> i32 {
        match self.cached_aggression {
            Some(value) if !self.cached_aggression_dirty => value,
            _ => self.base_aggression,
        }
    }
}

/// Recovered body of Actor::CalculateCachedActorAggression at 0x008BBE20:
/// evaluate the base value, store it when process cached values exist, return it.
pub fn calculate_cached_actor_aggression(
    base_aggression: i32,
    cached_aggression: &mut Option<i32>,
    cached_values_available: bool,
) -> i32 {
    if cached_values_available {
        *cached_aggression = Some(base_aggression);
    }
    base_aggression
}

/// Cached output of `Actor::GetDetectionLevelAgainstActor` for one ordered pair.
/// `was_attacked` is true for a direct attack or when the target is already
/// in combat with this observer; the executable treats both as its `bAttacked` path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectionInput {
    pub observer_id: u32,
    pub target_id: u32,
    pub detection_level: i32,
    pub line_of_sight: bool,
    pub was_attacked: bool,
    /// Corresponds to the extra target-side attenuation branch in the
    /// decompiled target-desirability helper; caller must resolve the flag.
    pub target_is_attenuated: bool,
    /// Optional result after HostApplyPerkModifiers(0xF).
    pub perk_hostility_override: Option<bool>,
}

/// Runtime settings required by the recovered formula.
///
/// `detection_lost_distance` is the float setting read by the decomp at
/// `originalRuntimeFloatSetting179`; its GMST name/value was not verified from
/// this source slice. `detection_attenuation` is the global at 0x01011588.
/// Both are therefore explicit caller inputs rather than guessed constants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetSelectRules {
    pub minimum_detection: i32,
    pub detection_lost_distance: f32,
    pub detection_attenuation: f32,
    pub confidence_thresholds: [f32; 5],
}

impl TargetSelectRules {
    pub const fn new(detection_lost_distance: f32, detection_attenuation: f32) -> Self {
        Self {
            minimum_detection: DEFAULT_MIN_COMBAT_DETECTION,
            detection_lost_distance,
            detection_attenuation,
            confidence_thresholds: FNV_CONFIDENCE_THRESHOLDS,
        }
    }

    pub const fn with_confidence_thresholds(mut self, thresholds: [f32; 5]) -> Self {
        self.confidence_thresholds = thresholds;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetAction {
    None,
    Attack,
    Assist,
    Avoid,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetCandidate {
    pub target_id: u32,
    pub action: TargetAction,
    pub faction_relation: u32,
    pub detection_level: i32,
    pub distance: f32,
    pub desirability: f32,
    pub threat_ratio: f32,
}

impl TargetCandidate {
    pub const EMPTY: Self = Self {
        target_id: 0,
        action: TargetAction::None,
        faction_relation: RELATION_NEUTRAL,
        detection_level: i32::MIN,
        distance: f32::INFINITY,
        desirability: f32::NEG_INFINITY,
        threat_ratio: 0.0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActorTargetDecision {
    pub actor_id: u32,
    pub action: TargetAction,
    pub target_id: Option<u32>,
    pub desirability: f32,
    pub ranked_targets: u16,
}

impl ActorTargetDecision {
    pub const EMPTY: Self = Self {
        actor_id: 0,
        action: TargetAction::None,
        target_id: None,
        desirability: f32::NEG_INFINITY,
        ranked_targets: 0,
    };
}

/// Translate the aggression/reaction matrix from `Actor::GetShouldAttackActor`
/// (actor.cpp, 0x008B06D0). The caller must pass the reaction from observer to
/// target; FACT reactions are directional.
///
/// The `was_attacked` path mirrors the decomp's `bAttacked` branch. Without
/// that path, Aggression 3 returns hostile immediately before checking the
/// faction relation (including Friend/Ally), as the reconstructed executable
/// does. Unaggressive actors are routed to Avoid by the confidence stage.
pub fn should_attack_for_aggression(
    observer_aggression: i32,
    target_aggression: i32,
    relation: u32,
    was_attacked: bool,
) -> bool {
    if observer_aggression == AGGRESSION_FRENZIED {
        return true;
    }
    if was_attacked {
        return target_aggression == AGGRESSION_FRENZIED
            || (relation != RELATION_FRIEND && relation != RELATION_ALLY);
    }

    match observer_aggression {
        AGGRESSION_UNAGGRESSIVE => false,
        AGGRESSION_AGGRESSIVE => relation == RELATION_ENEMY,
        AGGRESSION_VERY_AGGRESSIVE => {
            relation == RELATION_ENEMY || relation == RELATION_NEUTRAL
        }
        AGGRESSION_FRENZIED => true,
        _ => false,
    }
}

/// The executable's combat-strength helper at 0x008ACBE0:
/// `DPS * (health / (1 - armorRating))`, with armor capped at 0.99.
/// A negative explicit DPS asks the caller-supplied weapon DPS to be used.
pub fn calculate_combat_strength(
    damage_per_second: f32,
    weapon_damage_per_second: f32,
    current_health: f32,
    armor_rating_fraction: f32,
) -> f32 {
    let dps = if damage_per_second < 0.0 {
        weapon_damage_per_second
    } else {
        damage_per_second
    };
    let armor = armor_rating_fraction.min(0.99);
    dps * (current_health / (1.0 - armor))
}

/// Survival-time ratio used by Confidence: own combat strength divided by
/// the other actor's combat strength. This is equivalent to the ratio of
/// survival times documented by GECK.
pub fn threat_ratio(my_strength: f32, enemy_strength: f32) -> f32 {
    if enemy_strength <= 0.0 {
        if my_strength <= 0.0 { 1.0 } else { f32::INFINITY }
    } else {
        my_strength / enemy_strength
    }
}

fn find_actor(actors: &[ActorTargetInput], reference_id: u32) -> Option<&ActorTargetInput> {
    actors.iter().find(|actor| actor.reference_id == reference_id)
}

fn find_detection(
    detections: &[DetectionInput],
    observer_id: u32,
    target_id: u32,
) -> Option<&DetectionInput> {
    detections
        .iter()
        .find(|entry| entry.observer_id == observer_id && entry.target_id == target_id)
}

/// Combine one faction-pair reaction using the executable's
/// UpdateFightReaction helper at actor.cpp:0x008B8740.
fn combine_fight_reaction(current: u32, next: u32) -> u32 {
    match current {
        RELATION_NEUTRAL => next,
        RELATION_ENEMY if next != RELATION_NEUTRAL => next,
        RELATION_FRIEND if next == RELATION_ALLY => RELATION_ALLY,
        _ => current,
    }
}

/// Resolve the ordered actor-to-actor reaction using Actor::GetFactionFightReaction
/// (actor.cpp:0x008B87A0) and its CombineFightReaction helper. The executable
/// integrates at most 128 factions per actor and exits early on Ally. The crime
/// flag is supplied as a pre-resolved boolean because this FactionTable has no
/// per-faction PCAnEnemy storage.
pub fn get_actor_fight_reaction(
    factions: &FactionTable,
    observer: &ActorTargetInput,
    target: &ActorTargetInput,
) -> u32 {
    let mut observer_factions = [0u32; 128];
    let mut target_factions = [0u32; 128];
    let observer_count = factions.fill_actor_faction_ids(
        observer.reference_id,
        observer.base_id,
        &mut observer_factions,
    );
    let target_count = factions.fill_actor_faction_ids(
        target.reference_id,
        target.base_id,
        &mut target_factions,
    );

    let mut reaction = if target.is_player && observer.pc_is_enemy_by_crime {
        RELATION_ENEMY
    } else {
        RELATION_NEUTRAL
    };
    for observer_faction in observer_factions[..observer_count].iter().copied() {
        if observer_faction == 0 {
            continue;
        }
        for target_faction in target_factions[..target_count].iter().copied() {
            if target_faction == 0 {
                continue;
            }
            reaction = combine_fight_reaction(
                reaction,
                factions.get_combat_reaction(observer_faction, target_faction),
            );
            if reaction == RELATION_ALLY {
                return reaction;
            }
        }
    }
    reaction
}

fn distance_between(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// GetDetectionLevelAgainstActor returns -100 when either participant is at
/// least 8192 units from the player (actor.cpp:0x008A0D10). If the player is
/// not present in the caller's actor slice, the host must already have applied
/// that cutoff to the supplied detection level.
fn within_player_detection_scope(
    actors: &[ActorTargetInput],
    observer: &ActorTargetInput,
    target: &ActorTargetInput,
) -> bool {
    let Some(player) = actors.iter().find(|actor| actor.is_player) else {
        return true;
    };
    distance_between(observer.position, player.position) < 8192.0
        && distance_between(target.position, player.position) < 8192.0
}

/// Translation of the recoverable arithmetic in `ComputeTargetDesirability`
/// at actor.cpp 0x008A46C0. Unknown setting/global values are supplied in
/// `rules`, rather than baked into this module.
pub fn compute_target_desirability(
    observer: &ActorTargetInput,
    target: &ActorTargetInput,
    detection: &DetectionInput,
    rules: &TargetSelectRules,
) -> (f32, f32) {
    let distance = distance_between(observer.position, target.position);
    let denominator = 1000.0 - rules.detection_lost_distance;
    if !distance.is_finite() || !denominator.is_finite() || denominator == 0.0 {
        return (f32::NEG_INFINITY, distance);
    }

    let mut result = (1000.0 - distance) / denominator;
    if !detection.line_of_sight {
        result *= rules.detection_attenuation;
    }
    if observer.current_target == Some(target.reference_id) {
        result *= 1.0 + observer.current_target_weight;
    }
    if detection.target_is_attenuated {
        result *= rules.detection_attenuation;
    }
    (result, distance)
}

fn confidence_threshold(actor: &ActorTargetInput, rules: &TargetSelectRules) -> f32 {
    let confidence = actor.confidence.clamp(0, 4) as usize;
    rules.confidence_thresholds[confidence]
}

fn should_avoid_for_confidence(
    observer: &ActorTargetInput,
    target: &ActorTargetInput,
    rules: &TargetSelectRules,
) -> f32 {
    let ratio = threat_ratio(observer.combat_strength, target.combat_strength);
    let threshold = confidence_threshold(observer, rules);
    if ratio < threshold {
        ratio
    } else {
        f32::NAN
    }
}

fn assistance_allows(assistance: i32, relation_to_combatant: u32) -> bool {
    match relation_to_combatant {
        RELATION_ALLY => assistance >= 1,
        RELATION_FRIEND => assistance >= 2,
        _ => false,
    }
}

fn make_candidate(
    observer: &ActorTargetInput,
    target: &ActorTargetInput,
    detection: Option<&DetectionInput>,
    action: TargetAction,
    relation: u32,
    rules: &TargetSelectRules,
    threat: f32,
) -> TargetCandidate {
    let fallback = DetectionInput {
        observer_id: observer.reference_id,
        target_id: target.reference_id,
        detection_level: i32::MIN,
        line_of_sight: false,
        was_attacked: false,
        target_is_attenuated: false,
        perk_hostility_override: None,
    };
    let input = detection.unwrap_or(&fallback);
    let (desirability, distance) = compute_target_desirability(observer, target, input, rules);
    TargetCandidate {
        target_id: target.reference_id,
        action,
        faction_relation: relation,
        detection_level: input.detection_level,
        distance,
        desirability,
        threat_ratio: threat,
    }
}

fn better_candidate(a: &TargetCandidate, b: &TargetCandidate) -> bool {
    if a.desirability > b.desirability {
        return true;
    }
    if a.desirability < b.desirability {
        return false;
    }
    if a.detection_level > b.detection_level {
        return true;
    }
    if a.detection_level < b.detection_level {
        return false;
    }
    if a.distance < b.distance {
        return true;
    }
    if a.distance > b.distance {
        return false;
    }
    a.target_id < b.target_id
}

fn insert_ranked(out: &mut [TargetCandidate], count: &mut usize, candidate: TargetCandidate) {
    if out.is_empty() {
        return;
    }
    let insert_at = if *count < out.len() {
        let at = *count;
        out[at] = candidate;
        *count += 1;
        at
    } else {
        if !better_candidate(&candidate, &out[*count - 1]) {
            return;
        }
        out[*count - 1] = candidate;
        *count - 1
    };

    let mut index = insert_at;
    while index > 0 && better_candidate(&out[index], &out[index - 1]) {
        out.swap(index, index - 1);
        index -= 1;
    }
}

/// Return target candidates in descending desirability order. The output slice
/// is caller-owned; the function performs no allocation and truncates to its
/// capacity while retaining the highest-ranked candidates.
///
/// Selection phases mirror the AI rules: direct aggression first, then help
/// requested by an already-fighting Ally/Friend, then non-combat Avoid for
/// Unaggressive actors. An empty result means Ignore/Idle.
pub fn rank_targets_for_actor(
    observer: &ActorTargetInput,
    actors: &[ActorTargetInput],
    detections: &[DetectionInput],
    factions: &FactionTable,
    rules: &TargetSelectRules,
    out: &mut [TargetCandidate],
) -> usize {
    for slot in out.iter_mut() {
        *slot = TargetCandidate::EMPTY;
    }
    if !observer.alive || observer.disabled || observer.reference_id == 0 || out.is_empty() {
        return 0;
    }

    let aggression = observer.aggression().clamp(0, 3);
    let mut count = 0;

    // Phase 1: actors this actor attacks by its Aggression AV, plus a target
    // that has actually attacked it (the bAttacked path in GetShouldAttackActor).
    for target in actors {
        if target.reference_id == observer.reference_id
            || target.reference_id == 0
            || !target.alive
            || target.disabled
        {
            continue;
        }
        let Some(detection) = find_detection(detections, observer.reference_id, target.reference_id)
        else {
            continue;
        };
        if !detection.was_attacked
            && (detection.detection_level < rules.minimum_detection
                || !within_player_detection_scope(actors, observer, target))
        {
            continue;
        }
        let relation = get_actor_fight_reaction(factions, observer, target);
        let player_combat_hostility = target.is_player && observer.in_combat_with_player;
        let hostile = detection.perk_hostility_override.unwrap_or_else(|| {
            player_combat_hostility || should_attack_for_aggression(
                aggression,
                target.aggression().clamp(0, 3),
                relation,
                detection.was_attacked,
            )
        });
        // This first-pass planner treats Aggression 0 as Avoid/Ignore rather than
        // issuing an Attack intent; Confidence filters its Avoid candidates below.
        if hostile
            && (aggression != AGGRESSION_UNAGGRESSIVE || player_combat_hostility)
        {
            let candidate = make_candidate(
                observer,
                target,
                Some(detection),
                TargetAction::Attack,
                relation,
                rules,
                threat_ratio(observer.combat_strength, target.combat_strength),
            );
            insert_ranked(out, &mut count, candidate);
        }
    }
    if count > 0 {
        return count;
    }

    // Phase 2: assistance is independent of the assisting actor's Aggression.
    // Frenzied actors never form combat groups (GECK AI Data Tab).
    if aggression != AGGRESSION_FRENZIED {
        for combatant in actors {
            if combatant.reference_id == observer.reference_id
                || !combatant.alive
                || combatant.disabled
                || !combatant.in_combat
            {
                continue;
            }
            let Some(target_id) = combatant.current_target else { continue };
            if !assistance_allows(
                observer.assistance,
                get_actor_fight_reaction(factions, observer, combatant),
            ) {
                continue;
            }
            let Some(target) = find_actor(actors, target_id) else { continue };
            if !target.alive || target.disabled || target.reference_id == observer.reference_id {
                continue;
            }
            let target_relation = get_actor_fight_reaction(factions, observer, target);
            let combatant_target_relation = get_actor_fight_reaction(factions, combatant, target);
            if (target_relation == RELATION_FRIEND || target_relation == RELATION_ALLY)
                || (combatant_target_relation == RELATION_FRIEND
                    || combatant_target_relation == RELATION_ALLY)
            {
                continue;
            }
            let candidate = make_candidate(
                observer,
                target,
                None,
                TargetAction::Assist,
                target_relation,
                rules,
                threat_ratio(observer.combat_strength, target.combat_strength),
            );
            insert_ranked(out, &mut count, candidate);
        }
    }
    if count > 0 {
        return count;
    }

    // Phase 3: only Unaggressive actors can avoid without first entering combat.
    if aggression != AGGRESSION_UNAGGRESSIVE {
        return 0;
    }
    for target in actors {
        if target.reference_id == observer.reference_id
            || target.reference_id == 0
            || !target.alive
            || target.disabled
        {
            continue;
        }
        let Some(detection) = find_detection(detections, observer.reference_id, target.reference_id)
        else {
            continue;
        };
        if !detection.was_attacked
            && (detection.detection_level < rules.minimum_detection
                || !within_player_detection_scope(actors, observer, target))
        {
            continue;
        }
        let relation = get_actor_fight_reaction(factions, observer, target);
        let attacked_hostile = detection.was_attacked
            && detection.perk_hostility_override.unwrap_or_else(|| {
                should_attack_for_aggression(
                    aggression,
                    target.aggression().clamp(0, 3),
                    relation,
                    true,
                )
            });
        let target_aggression = target.aggression().clamp(0, 3);
        let potential_threat = attacked_hostile
            || target_aggression == AGGRESSION_FRENZIED
            || relation == RELATION_ENEMY
            || (relation == RELATION_NEUTRAL
                && should_attack_for_aggression(
                    target_aggression,
                    aggression,
                    get_actor_fight_reaction(factions, target, observer),
                    false,
                ));
        if !potential_threat {
            continue;
        }
        let ratio = should_avoid_for_confidence(observer, target, rules);
        if ratio.is_nan() {
            continue;
        }
        let candidate = make_candidate(
            observer,
            target,
            Some(detection),
            TargetAction::Avoid,
            relation,
            rules,
            ratio,
        );
        insert_ranked(out, &mut count, candidate);
    }
    count
}

/// Select one best target per actor. `out` must contain one entry per actor;
/// the return value is the number of actor decisions written.
pub fn select_actor_targets(
    actors: &[ActorTargetInput],
    detections: &[DetectionInput],
    factions: &FactionTable,
    rules: &TargetSelectRules,
    out: &mut [ActorTargetDecision],
) -> usize {
    let written = actors.len().min(out.len());
    let mut best = [TargetCandidate::EMPTY; 1];
    for index in 0..written {
        out[index] = ActorTargetDecision::EMPTY;
        out[index].actor_id = actors[index].reference_id;
        let count = rank_targets_for_actor(
            &actors[index],
            actors,
            detections,
            factions,
            rules,
            &mut best,
        );
        if count > 0 {
            out[index] = ActorTargetDecision {
                actor_id: actors[index].reference_id,
                action: best[0].action,
                target_id: Some(best[0].target_id),
                desirability: best[0].desirability,
                ranked_targets: 1,
            };
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xnam(target: u32, reaction: u32) -> [u8; 12] {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&target.to_le_bytes());
        bytes[4..8].copy_from_slice(&0i32.to_le_bytes());
        bytes[8..12].copy_from_slice(&reaction.to_le_bytes());
        bytes
    }

    fn snam(faction: u32) -> [u8; 8] {
        let mut bytes = [0u8; 8];
        bytes[0..4].copy_from_slice(&faction.to_le_bytes());
        bytes[4] = 0;
        bytes
    }

    fn add_member(table: &mut FactionTable, base: u32, faction: u32) {
        assert!(table.add_npc_snam(base, &snam(faction)));
    }

    fn actor(
        reference_id: u32,
        base_id: u32,
        position: [f32; 3],
        aggression: i32,
        confidence: i32,
        assistance: i32,
        combat_strength: f32,
        faction: u32,
    ) -> ActorTargetInput {
        let _ = faction; // membership is deliberately stored in FactionTable.
        ActorTargetInput {
            reference_id,
            base_id,
            position,
            base_aggression: aggression,
            cached_aggression: None,
            cached_aggression_dirty: false,
            confidence,
            assistance,
            combat_strength,
            alive: true,
            disabled: false,
            is_player: false,
            in_combat_with_player: false,
            pc_is_enemy_by_crime: false,
            in_combat: false,
            current_target: None,
            current_target_weight: 0.0,
        }
    }

    fn rules() -> TargetSelectRules {
        // The lost-detection distance and attenuation are explicitly supplied
        // because the exact values behind the two decomp globals are unverified.
        TargetSelectRules::new(0.0, 0.5)
    }

    #[test]
    fn aggressive_goodsprings_settlers_engage_hostile_creature() {
        let mut factions = FactionTable::new();
        // The relation is directed in FACT; author both directions for this fixture.
        assert!(factions.add_fact_xnam(10, &xnam(20, RELATION_ENEMY)));
        assert!(factions.add_fact_xnam(20, &xnam(10, RELATION_ENEMY)));
        add_member(&mut factions, 1001, 10);
        add_member(&mut factions, 1002, 10);
        add_member(&mut factions, 2001, 20);

        let settlers = [
            actor(101, 1001, [0.0, 0.0, 0.0], AGGRESSION_AGGRESSIVE, 2, 1, 80.0, 10),
            actor(102, 1002, [30.0, 0.0, 0.0], AGGRESSION_VERY_AGGRESSIVE, 2, 1, 80.0, 10),
        ];
        let creature = actor(201, 2001, [100.0, 0.0, 0.0], AGGRESSION_AGGRESSIVE, 4, 0, 120.0, 20);
        let actors = [settlers[0], settlers[1], creature];
        let detections = [
            DetectionInput { observer_id: 101, target_id: 201, detection_level: 25, line_of_sight: true, was_attacked: false, target_is_attenuated: false, perk_hostility_override: None },
            DetectionInput { observer_id: 102, target_id: 201, detection_level: 25, line_of_sight: true, was_attacked: false, target_is_attenuated: false, perk_hostility_override: None },
        ];
        let mut out = [ActorTargetDecision::EMPTY; 3];
        assert_eq!(select_actor_targets(&actors, &detections, &factions, &rules(), &mut out), 3);
        assert_eq!(out[0].action, TargetAction::Attack);
        assert_eq!(out[0].target_id, Some(201));
        assert_eq!(out[1].action, TargetAction::Attack);
        assert_eq!(out[1].target_id, Some(201));
    }

    #[test]
    fn unaggressive_actor_avoids_or_ignores_by_confidence() {
        let mut factions = FactionTable::new();
        assert!(factions.add_fact_xnam(10, &xnam(20, RELATION_ENEMY)));
        add_member(&mut factions, 1001, 10);
        add_member(&mut factions, 2001, 20);

        let coward = actor(101, 1001, [0.0, 0.0, 0.0], 0, CONFIDENCE_COWARDLY, 0, 20.0, 10);
        let foolhardy = actor(102, 1001, [0.0, 10.0, 0.0], 0, CONFIDENCE_FOOLHARDY, 0, 20.0, 10);
        let threat = actor(201, 2001, [10.0, 0.0, 0.0], 1, 4, 0, 100.0, 20);
        let actors = [coward, foolhardy, threat];
        let detections = [
            DetectionInput { observer_id: 101, target_id: 201, detection_level: 10, line_of_sight: true, was_attacked: false, target_is_attenuated: false, perk_hostility_override: None },
            DetectionInput { observer_id: 102, target_id: 201, detection_level: 10, line_of_sight: true, was_attacked: false, target_is_attenuated: false, perk_hostility_override: None },
        ];
        let mut out = [ActorTargetDecision::EMPTY; 3];
        select_actor_targets(&actors, &detections, &factions, &rules(), &mut out);
        assert_eq!(out[0].action, TargetAction::Avoid);
        assert_eq!(out[0].target_id, Some(201));
        assert_eq!(out[1].action, TargetAction::None);
    }

    #[test]
    fn allied_same_faction_member_assists_combatant() {
        let mut factions = FactionTable::new();
        assert!(factions.add_fact_xnam(10, &xnam(10, RELATION_ALLY)));
        assert!(factions.add_fact_xnam(10, &xnam(20, RELATION_ENEMY)));
        assert!(factions.add_fact_xnam(20, &xnam(10, RELATION_ENEMY)));
        add_member(&mut factions, 1001, 10);
        add_member(&mut factions, 1002, 10);
        add_member(&mut factions, 2001, 20);

        let mut fighter = actor(101, 1001, [0.0, 0.0, 0.0], 1, 2, 0, 80.0, 10);
        fighter.in_combat = true;
        fighter.current_target = Some(201);
        let helper = actor(102, 1002, [15.0, 0.0, 0.0], 0, 2, 1, 60.0, 10);
        let creature = actor(201, 2001, [60.0, 0.0, 0.0], 1, 4, 0, 120.0, 20);
        let actors = [fighter, helper, creature];
        let detections = [DetectionInput {
            observer_id: 101,
            target_id: 201,
            detection_level: 20,
            line_of_sight: true,
            was_attacked: false,
            target_is_attenuated: false,
        perk_hostility_override: None,
        }];
        let mut out = [ActorTargetDecision::EMPTY; 3];
        select_actor_targets(&actors, &detections, &factions, &rules(), &mut out);
        assert_eq!(out[1].action, TargetAction::Assist);
        assert_eq!(out[1].target_id, Some(201));
    }

    #[test]
    fn faction_list_merge_honors_instance_removal_and_addition() {
        let mut factions = FactionTable::new();
        add_member(&mut factions, 1001, 10);
        assert!(factions.set_actor_faction_rank(1001, 101, 10, -1));
        assert!(factions.set_actor_faction_rank(1001, 101, 11, 0));
        let mut ids = [0u32; 128];
        let count = factions.fill_actor_faction_ids(101, 1001, &mut ids);
        assert_eq!(&ids[..count], &[11]);
    }

    #[test]
    fn calculate_cached_aggression_refreshes_only_when_cache_exists() {
        let mut cached = Some(AGGRESSION_UNAGGRESSIVE);
        assert_eq!(
            calculate_cached_actor_aggression(AGGRESSION_AGGRESSIVE, &mut cached, true),
            AGGRESSION_AGGRESSIVE,
        );
        assert_eq!(cached, Some(AGGRESSION_AGGRESSIVE));
        assert_eq!(
            calculate_cached_actor_aggression(AGGRESSION_FRENZIED, &mut cached, false),
            AGGRESSION_FRENZIED,
        );
        assert_eq!(cached, Some(AGGRESSION_AGGRESSIVE));
    }

    #[test]
    fn aggression_reaction_matrix_matches_get_should_attack_actor() {
        let relations = [
            (RELATION_NEUTRAL, false, false, true), // c-357: exe GetShouldAttackActor disposition 2: relation <= 1 (neutral|enemy)
            (RELATION_ENEMY, false, true, true),
            (RELATION_ALLY, false, false, false),
            (RELATION_FRIEND, false, false, false),
        ];
        for (relation, attacked, aggressive, very_aggressive) in relations {
            assert_eq!(
                should_attack_for_aggression(AGGRESSION_AGGRESSIVE, 1, relation, false),
                aggressive,
            );
            assert_eq!(
                should_attack_for_aggression(AGGRESSION_VERY_AGGRESSIVE, 1, relation, false),
                very_aggressive,
            );
            assert_eq!(
                should_attack_for_aggression(AGGRESSION_UNAGGRESSIVE, 1, relation, false),
                false,
            );
            assert_eq!(
                should_attack_for_aggression(AGGRESSION_FRENZIED, 1, relation, false),
                true,
            );
            assert_eq!(
                should_attack_for_aggression(AGGRESSION_AGGRESSIVE, 1, relation, true),
                attacked || relation != RELATION_ALLY && relation != RELATION_FRIEND,
            );
        }
        assert!(should_attack_for_aggression(
            AGGRESSION_UNAGGRESSIVE,
            AGGRESSION_FRENZIED,
            RELATION_ALLY,
            true,
        ));
        assert!(should_attack_for_aggression(
            AGGRESSION_FRENZIED,
            AGGRESSION_UNAGGRESSIVE,
            RELATION_ALLY,
            true,
        ));
    }

    #[test]
    fn executable_faction_reaction_combiner_prioritizes_ally_over_friend() {
        let mut factions = FactionTable::new();
        assert!(factions.add_fact_xnam(10, &xnam(20, RELATION_FRIEND)));
        assert!(factions.add_fact_xnam(11, &xnam(20, RELATION_ALLY)));
        add_member(&mut factions, 1001, 10);
        add_member(&mut factions, 1001, 11);
        add_member(&mut factions, 2001, 20);
        let observer = actor(101, 1001, [0.0, 0.0, 0.0], 1, 2, 1, 80.0, 10);
        let target = actor(201, 2001, [1.0, 0.0, 0.0], 1, 2, 1, 80.0, 20);
        assert_eq!(get_actor_fight_reaction(&factions, &observer, &target), RELATION_ALLY);
        // The script-oriented aggregate currently returns Friend (3); the
        // executable combat helper returns Ally (2) for this ordered pair.
        assert_eq!(
            factions.get_actor_faction_relation(101, 1001, 201, 2001),
            RELATION_FRIEND,
        );
    }

    #[test]
    fn detection_scope_uses_the_players_8192_unit_cutoff() {
        let mut factions = FactionTable::new();
        assert!(factions.add_fact_xnam(10, &xnam(20, RELATION_ENEMY)));
        add_member(&mut factions, 1001, 10);
        add_member(&mut factions, 2001, 20);
        let mut player = actor(1, 1, [0.0, 0.0, 0.0], 0, 2, 0, 0.0, 0);
        player.is_player = true;
        let observer = actor(101, 1001, [9000.0, 0.0, 0.0], 1, 2, 1, 80.0, 10);
        let target = actor(201, 2001, [9010.0, 0.0, 0.0], 1, 4, 0, 100.0, 20);
        let actors = [player, observer, target];
        let detections = [DetectionInput {
            observer_id: 101,
            target_id: 201,
            detection_level: 100,
            line_of_sight: true,
            was_attacked: false,
            target_is_attenuated: false,
            perk_hostility_override: None,
        }];
        let mut out = [ActorTargetDecision::EMPTY; 3];
        select_actor_targets(&actors, &detections, &factions, &rules(), &mut out);
        assert_eq!(out[1].action, TargetAction::None);
    }

    #[test]
    fn unaggressive_actor_avoids_a_frenzied_attacker_even_if_ally() {
        let mut factions = FactionTable::new();
        assert!(factions.add_fact_xnam(10, &xnam(20, RELATION_ALLY)));
        add_member(&mut factions, 1001, 10);
        add_member(&mut factions, 2001, 20);
        let coward = actor(101, 1001, [0.0, 0.0, 0.0], 0, CONFIDENCE_COWARDLY, 0, 20.0, 10);
        let attacker = actor(201, 2001, [10.0, 0.0, 0.0], AGGRESSION_FRENZIED, 4, 0, 100.0, 20);
        let actors = [coward, attacker];
        let detections = [DetectionInput {
            observer_id: 101,
            target_id: 201,
            detection_level: -100,
            line_of_sight: false,
            was_attacked: true,
            target_is_attenuated: false,
            perk_hostility_override: None,
        }];
        let mut out = [ActorTargetDecision::EMPTY; 2];
        select_actor_targets(&actors, &detections, &factions, &rules(), &mut out);
        assert_eq!(out[0].action, TargetAction::Avoid);
        assert_eq!(out[0].target_id, Some(201));
    }

    #[test]
    fn dirty_aggression_cache_falls_back_to_base_aggression() {
        let mut observer = actor(101, 1001, [0.0, 0.0, 0.0], AGGRESSION_UNAGGRESSIVE, 2, 0, 80.0, 10);
        observer.cached_aggression = Some(AGGRESSION_FRENZIED);
        observer.cached_aggression_dirty = true;
        assert_eq!(observer.aggression(), AGGRESSION_UNAGGRESSIVE);
    }

    #[test]
    fn dead_player_does_not_disable_other_actor_target_selection() {
        let mut factions = FactionTable::new();
        assert!(factions.add_fact_xnam(10, &xnam(20, RELATION_ENEMY)));
        add_member(&mut factions, 1001, 10);
        add_member(&mut factions, 2001, 20);
        let mut dead_player = actor(1, 1, [0.0, 0.0, 0.0], 0, 2, 0, 0.0, 0);
        dead_player.is_player = true;
        dead_player.alive = false;
        let settler = actor(101, 1001, [0.0, 0.0, 0.0], 1, 2, 1, 80.0, 10);
        let creature = actor(201, 2001, [40.0, 0.0, 0.0], 1, 4, 0, 100.0, 20);
        let actors = [dead_player, settler, creature];
        let detections = [DetectionInput {
            observer_id: 101,
            target_id: 201,
            detection_level: 30,
            line_of_sight: true,
            was_attacked: false,
            target_is_attenuated: false,
        perk_hostility_override: None,
        }];
        let mut out = [ActorTargetDecision::EMPTY; 3];
        select_actor_targets(&actors, &detections, &factions, &rules(), &mut out);
        assert_eq!(out[1].action, TargetAction::Attack);
        assert_eq!(out[1].target_id, Some(201));
    }

    #[test]
    fn desirability_orders_closer_visible_targets_and_respects_cached_aggression() {
        let mut factions = FactionTable::new();
        assert!(factions.add_fact_xnam(10, &xnam(20, RELATION_ENEMY)));
        add_member(&mut factions, 1001, 10);
        add_member(&mut factions, 2001, 20);
        let mut observer = actor(101, 1001, [0.0, 0.0, 0.0], 0, 2, 0, 80.0, 10);
        observer.cached_aggression = Some(AGGRESSION_AGGRESSIVE);
        let near = actor(201, 2001, [100.0, 0.0, 0.0], 0, 2, 0, 80.0, 20);
        let far = actor(202, 2001, [300.0, 0.0, 0.0], 0, 2, 0, 80.0, 20);
        let actors = [observer, near, far];
        let detections = [
            DetectionInput { observer_id: 101, target_id: 201, detection_level: 20, line_of_sight: true, was_attacked: false, target_is_attenuated: false, perk_hostility_override: None },
            DetectionInput { observer_id: 101, target_id: 202, detection_level: 20, line_of_sight: true, was_attacked: false, target_is_attenuated: false, perk_hostility_override: None },
        ];
        let mut ranked = [TargetCandidate::EMPTY; 2];
        let count = rank_targets_for_actor(&actors[0], &actors, &detections, &factions, &rules(), &mut ranked);
        assert_eq!(count, 2);
        assert_eq!(ranked[0].target_id, 201);
        assert_eq!(ranked[1].target_id, 202);
    }

    #[test]
    fn combat_strength_uses_weapon_dps_sentinel_and_armor_cap() {
        assert_eq!(calculate_combat_strength(-1.0, 10.0, 100.0, 0.5), 2000.0);
        assert!((calculate_combat_strength(10.0, 99.0, 100.0, 1.0) - 100_000.0).abs() < 1.0); // c-357: exe 0x008ACBE0, armor capped 0.99 → 10 × 100 / 0.01
        assert_eq!(threat_ratio(50.0, 100.0), 0.5);
    }
}
