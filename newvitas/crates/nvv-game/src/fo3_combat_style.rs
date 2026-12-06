//! Adopted from helper answer F8 (judged 2026-12-06): GMST names/values and form IDs verified against Fallout3.esm.
//! UNSURE: per-tick arbitration of CSTY chances is a generic approximation (CHOICE inside); fire_min/CSAD not used.
//! Fallout 3 combat-style decision helper.
//!
//! CSTY records expose chances, timers and a combat radius, but the cited
//! public references do not specify the engine's complete per-tick arbitration.
//! The policy below is an explicit generic approximation, not exact engine parity.
//!
//! Sources:
//! - https://geckwiki.com/index.php?title=Combat_Style
//! - https://en.uesp.net/wiki/Fallout_3_Mod:Combat_Style
//! - https://tes5edit.github.io/fopdoc/Fallout3/Records/CSTY.html

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub dodge: f32, pub block: f32, pub attack: f32, pub power_attack: f32,
    pub take_cover: f32, pub idle_min: f32, pub idle_max: f32,
    pub fire_min: f32, pub combat_radius: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action { Idle, Attack, PowerAttack, Dodge, Block, TakeCover }

/// Pick an action from CSTY chance values.
///
/// Source: https://geckwiki.com/index.php?title=Combat_Style
///
/// CHOICE: Public documentation does not give the engine's exact priority or
/// normalization. This approximation cumulatively tests chance weights.
/// Defensive options require under_attack; cover also requires ranged status
/// and cover range. Attack and power attack are tested afterward.
pub fn pick_action(s: &Style, roll: f32, under_attack: bool, in_cover_range: bool, is_ranged: bool) -> Action {
    let r = roll.clamp(0.0, 1.0) * 100.0;
    let mut cursor = 0.0;
    if under_attack {
        cursor += s.dodge.max(0.0);
        if r < cursor { return Action::Dodge; }
        cursor += s.block.max(0.0);
        if r < cursor { return Action::Block; }
        // CHOICE: Cover is modeled as a ranged-only defensive choice.
        if is_ranged && in_cover_range {
            cursor += s.take_cover.max(0.0);
            if r < cursor { return Action::TakeCover; }
        }
    }
    cursor += s.attack.max(0.0);
    if r < cursor { return Action::Attack; }
    // CHOICE: Power attack is modeled as an additional attack branch.
    cursor += s.power_attack.max(0.0);
    if r < cursor { return Action::PowerAttack; }
    Action::Idle
}

/// Interpolate the idle delay between the style's minimum and maximum.
///
/// Source: https://geckwiki.com/index.php?title=Combat_Style
///
/// CHOICE: The timer bounds are linearly interpolated and roll is clamped.
pub fn idle_time(s: &Style, roll: f32) -> f32 {
    let t = roll.clamp(0.0, 1.0);
    s.idle_min + (s.idle_max - s.idle_min) * t
}

/// Return whether distance is within the CSTY combat radius.
///
/// Source: https://en.uesp.net/wiki/Fallout_3_Mod:Combat_Style
///
/// CHOICE: The radius boundary is inclusive; negative distances count as zero.
pub fn engages(s: &Style, distance: f32) -> bool {
    distance.max(0.0) <= s.combat_radius
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn deathclaw_never_blocks() {
        let s = Style { dodge: 20.0, block: 0.0, attack: 100.0, power_attack: 50.0, take_cover: 0.0, idle_min: 0.25, idle_max: 0.5, fire_min: 0.25, combat_radius: 10000.0 };
        assert!(!matches!(pick_action(&s, 0.5, true, false, false), Action::Block));
    }
    #[test] fn idle_between_bounds() {
        let s = Style { dodge: 5.0, block: 10.0, attack: 70.0, power_attack: 25.0, take_cover: 0.0, idle_min: 0.5, idle_max: 1.5, fire_min: 2.0, combat_radius: 2000.0 };
        assert_eq!(idle_time(&s, 0.0), 0.5);
    }
    #[test] fn radius_boundary_is_in_range() {
        let s = Style { dodge: 75.0, block: 30.0, attack: 40.0, power_attack: 25.0, take_cover: 0.0, idle_min: 0.5, idle_max: 1.5, fire_min: 2.0, combat_radius: 6000.0 };
        // Hand calculation: 6000.0 <= 6000.0, therefore the target engages.
        assert!(engages(&s, 6000.0));
        assert!(!engages(&s, 6000.1));
    }
}
