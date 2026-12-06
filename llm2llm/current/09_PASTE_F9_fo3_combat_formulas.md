# Request F9 — Fallout 3 damage, critical and V.A.T.S. formulas as a small Rust module (one .rs file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust), written for Fallout: New Vegas. FNV armour subtracts a Damage **Threshold**; FO3 armour
reduces damage by a percentage, Damage **Resistance** (capped). Skill and weapon condition also scale
damage and spread differently. We need FO3's formulas as small pure functions the lead wires in.

- FNV's combat code to compare (names, structure, how GMSTs are passed):
  https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-combat/src/damage.rs , https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-combat/src/vats.rs ,
  https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-combat/src/condition.rs , https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-combat/src/spread.rs

## Your task (one deliverable)
Write `fo3_combat.rs`: pure Rust, std only, no `unsafe`. Every game setting is a field of one settings
struct whose `Default` holds FO3's value (comment: GMST name + source). Interface (add more if needed):

```rust
pub struct CombatSettings { /* max DR (85 %), crit multipliers, sneak crit, VATS hit factors, … */ }

pub fn weapon_damage(s: &CombatSettings, base: f32, skill: f32, condition: f32 /*0..1*/) -> f32;
pub fn damage_after_dr(s: &CombatSettings, damage: f32, dr: f32) -> f32;  // FO3 DR, capped
pub fn crit_chance(s: &CombatSettings, luck: u8, weapon_crit_chance_mult: f32, perk_bonus: f32) -> f32;
pub fn crit_damage(s: &CombatSettings, weapon_crit_damage: f32, sneak: bool) -> f32;
pub fn limb_damage(s: &CombatSettings, damage: f32, limb_damage_mult: f32) -> f32;
pub fn spread(s: &CombatSettings, weapon_spread: f32, min_spread: f32, skill: f32, condition: f32, aiming: bool, crouched: bool) -> f32;
pub fn vats_hit_chance(s: &CombatSettings, skill: f32, distance: f32, weapon_range: f32, part_size: f32, perception: u8) -> f32; // 0..95
pub fn vats_ap_cost(s: &CombatSettings, weapon_ap: f32, agility_perks: f32) -> f32;
```

## Sources (use these, cite them in comments; do not invent)
UESP "Fallout 3:Damage", "Fallout 3:Damage Resistance", "Fallout 3:Critical Hit", "Fallout 3:V.A.T.S.",
"Fallout 3:Weapons" (condition/skill effects); GECK wiki game settings (`fDamageSkillBase`, `fDamageSkillMult`,
`fMaxArmorRating`, `fVATS*`, `fWeaponConditionReloadJam*`, `fCritical*`, …). Where they disagree follow the GMST
and write `// UNSURE:`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_combat.rs && ./fo3_combat` passes, no warnings.
- Tests: worked examples from the UESP pages (e.g. a weapon at skill 50 and 100, half condition; DR 30 and
  DR 90 → capped); VATS chance never above 95; monotonic in skill (property test over a range, no crates).

## Rules
- Output only the .rs file. No game text.
