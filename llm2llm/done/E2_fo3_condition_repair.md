# E2 - FO3 item condition and repair (Rust, std only)

Goal: a small Rust module for weapon condition effects and the Repair skill. Use public docs only (UESP "Fallout 3:Repair", "Fallout 3:Weapons", GECK wiki); put the source URL in a `//` comment above each formula. Unknown number: use a conservative value and `// UNSURE: reason`; never invent a source.

Deliver ONE file named `fo3_condition.rs`. It must pass `rustc --edition 2021 --test fo3_condition.rs && ./fo3_condition` with no warnings, no crates, no unsafe.

Required signatures (exact; condition is 0.0..=1.0):
```rust
pub fn rate_of_fire_mult(condition: f32) -> f32;      // from the 9 GMST steps below
pub fn damage_mult(condition: f32) -> f32;            // damage scales with condition
pub fn armor_dr_mult(condition: f32) -> f32;
pub fn merge_repair(cond_a: f32, cond_b: f32, repair_skill: u32) -> f32;  // two copies of an item combined
pub fn vendor_repair_cost(base_value: u32, condition: f32, repair_skill: u32) -> u32;
```

Real values from Fallout3.esm (GMST EDID = value). Use as `const`, exact names:
```
fWeaponConditionRateOfFire1..9 = 0.82 0.84 0.86 0.88 0.90 0.92 0.94 0.96 0.98   (steps from low to high condition; find how the 9 steps map to condition %)
fWeaponConditionSpread1..9     = 0 (all nine)
fWeaponConditionJam1..4        = 0 (all four)
fItemConditionValueBase = 0       fItemConditionValueMult = 0.0316
fItemRepairCostMult     = 2       fRepairSkillMax = 10
fAVDSkillRepairBase     = 2       fMaxArmorRating = 85    fArmorRatingBase = 0.2   fArmorRatingMax = 1
```
Tests to include (expected numbers; correct them from UESP if you know better and say so in a comment):
1. rate_of_fire_mult(1.0) = 0.98 or 1.0 (decide from docs, comment why); rate_of_fire_mult(0.0) = 0.82.
2. merge_repair(0.5, 0.5, 0): result <= 1.0 and >= 0.5; merge_repair at skill 100 is >= result at skill 0.
3. vendor_repair_cost(100, 0.5, 100) <= vendor_repair_cost(100, 0.5, 0); repair cost at condition 1.0 is 0.

Template of the comment style:
```
// source: https://fallout.fandom.com/wiki/Repair  (repair skill 100 caps item condition at 100%)
pub const F_REPAIR_SKILL_MAX: f32 = 10.0; // GMST fRepairSkillMax
```
