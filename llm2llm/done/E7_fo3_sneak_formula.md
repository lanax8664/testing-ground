# Request E7 - Fallout 3 sneak/detection formula using the REAL GMSTs (re-ask of D6, new id)

Goal: give the detection/sneak formula that uses the exact GMSTs below, as Rust code. The first answers invented 5 of 8 names; use ONLY these.
Deliverable: ONE file `fo3_sneak.rs` (Rust, no Python; `std` only, no crates), with the function signatures below, doc comments naming the source URL per formula (GECK wiki "Sneak"/"Detection", UESP "Fallout 3:Sneak", fallout.fandom "Sneak (Fallout 3)"), and 3 `#[test]`s. If a part is not documented, implement the most normal choice and mark it `// CHOICE: <why>`. No game text.

## REAL GMSTs in Fallout3.esm (decoded from the ESM; f32)
fSneakBaseValue=-35  fSneakSkillMult=0.5  fSneakActionMult=2  fSneakExteriorDistanceMult=2  fSneakMaxDistance=2500
fSneakSoundLosMult=0.1  fSneakLightMult=1.4  fSneakBootWeightBase=12  fSneakBootWeightMult=0.5  fSneakRunningMult=1.5
fSneakAmbushNonTargetMod=0  fMoveSneakMult=0.57  fAVDSkillSneakBase=2  fCombatDamageBonusSneakingMult=2  fCombatSneakAttackBonusMult=100
(There are no other sneak/detection GMSTs: no fDetection*/iDetection*/fStealth* exist.)

## Signatures to implement (keep exactly)
```rust
pub struct Gmst { pub base: f32, pub skill_mult: f32, pub action_mult: f32, pub exterior_dist_mult: f32,
  pub max_distance: f32, pub sound_los_mult: f32, pub light_mult: f32, pub boot_base: f32, pub boot_mult: f32,
  pub running_mult: f32, pub ambush_non_target_mod: f32 }
impl Gmst { pub fn fo3() -> Gmst }  // the values above
/// Player sneak value used for detection (skill, boot/armour weight, movement, light, distance).
pub fn sneak_value(g: &Gmst, sneak_skill: f32, agility: f32, boot_weight: f32, running: bool, light_0_to_1: f32, distance: f32, exterior: bool) -> f32
/// True when `sneak_value` exceeds the watcher's perception roll (state which side wins).
pub fn is_detected(g: &Gmst, sneak_value: f32, watcher_perception: f32, has_los: bool, noise: f32) -> bool
/// Sneak-attack damage multiplier (fCombatDamageBonusSneakingMult, fCombatSneakAttackBonusMult for criticals).
pub fn sneak_attack_mult(g: &Gmst, crit: bool) -> f32
```
## Tests, template (2 filled example rows; write a 3rd yourself; hand-compute the expected value in a comment)
```rust
#[test] fn defaults_are_real() { let g = Gmst::fo3(); assert_eq!(g.base, -35.0); assert_eq!(g.max_distance, 2500.0); }
#[test] fn sneak_attack_is_x2() { assert_eq!(sneak_attack_mult(&Gmst::fo3(), false), 2.0); }
```
