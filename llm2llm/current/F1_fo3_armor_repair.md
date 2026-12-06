# F1 - FO3 armor damage resistance by condition + vendor repair price (Rust)

Goal: replace two placeholders in our Rust (armor DR vs condition, vendor repair cost) with the documented Fallout 3 formulas, using ONLY the real GMSTs below.

Deliver ONE file named `fo3_armor_repair.rs` (Rust 2021, `std` only, no crates, no Python), compiled with `rustc --edition 2021 --test fo3_armor_repair.rs`, exact signatures below, a doc comment per function naming the source URL (GECK wiki "Armor"/"Damage Resistance", UESP "Fallout 3:Repair"/"Fallout 3:Barter", Fallout wiki "Damage Resistance"), and 3 `#[test]`s. Undocumented part: most normal choice, marked `// CHOICE: <why>`. No game text.

## REAL GMSTs in Fallout3.esm (f32, decoded)
fMaxArmorRating=85  fArmorRatingBase=0.2  fArmorRatingMax=1  fDamageToArmorPercentage=0.35  fItemRepairCostMult=2
fItemConditionValueMult=0.0316  fItemConditionValueBase=0  fRepairSkillMax=10  fAVDSkillRepairBase=2
fBarterSellMult=0.45  fBarterSellBase=0.45  fBarterBuyMult=-0.45  fBarterBuyBase=1.55
(no other armor/repair GMSTs exist; ARMO.DNAM `dr` is stored x100: 5000 = DR 50)
Example records: 0x000A6F77 ArmorPowerT51b (value 1000, max_condition 2000, weight 40, dr 5000); 0x0000431E VaultSuit101 (value 8, max_condition 100, weight 1, dr 100).

## Signatures (keep exactly)
```rust
pub struct Gmst { pub max_armor_rating: f32, pub armor_rating_base: f32, pub armor_rating_max: f32,
  pub damage_to_armor_pct: f32, pub repair_cost_mult: f32, pub cond_value_mult: f32, pub cond_value_base: f32 }
impl Gmst { pub fn fo3() -> Gmst }  // the values above
/// Effective DR of one armor piece (dr_raw = ARMO.DNAM dr, /100 inside) at condition 0..=1.
pub fn armor_dr_at_condition(g: &Gmst, dr_raw: u32, condition: f32) -> f32
/// Total DR from all worn pieces, clamped to fMaxArmorRating, as a damage fraction removed 0..=1.
pub fn total_dr_fraction(g: &Gmst, worn_dr: &[f32]) -> f32
/// Condition lost by armor when it absorbs `damage` (fDamageToArmorPercentage).
pub fn armor_condition_loss(g: &Gmst, damage: f32, max_condition: f32) -> f32
/// Caps charged by a repair vendor to take an item from `cur` to `target` condition (0..=1), `value` = base value.
pub fn vendor_repair_cost(g: &Gmst, value: u32, cur: f32, target: f32) -> u32
```
## Tests, template (2 filled rows; write a 3rd yourself and hand-compute it in a comment)
```rust
#[test] fn defaults_are_real() { let g = Gmst::fo3(); assert_eq!(g.max_armor_rating, 85.0); assert_eq!(g.repair_cost_mult, 2.0); }
#[test] fn full_condition_keeps_dr() { assert_eq!(armor_dr_at_condition(&Gmst::fo3(), 5000, 1.0), 50.0); }
```
