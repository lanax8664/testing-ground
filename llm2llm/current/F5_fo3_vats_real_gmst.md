# F5 - FO3 V.A.T.S. hit chance + AP costs on the REAL GMSTs (Rust)

Goal: give V.A.T.S. hit chance, AP pool and per-action AP cost as Rust using ONLY the GMSTs below. Our `fo3_combat.rs` uses three names that do not exist in Fallout3.esm (fVATSMaxChance, fVATSCriticalChanceBonus, fVATSHitChanceMult); do not use them.

Deliver ONE file named `fo3_vats.rs` (Rust 2021, `std` only, no crates, no Python), compiled with `rustc --edition 2021 --test fo3_vats.rs`, exact signatures below, a doc comment per function naming the source URL (GECK wiki "VATS Settings", "Weapon Damage Formula"; UESP "Fallout 3:V.A.T.S."; Fallout wiki "V.A.T.S."), 3 `#[test]`s. Undocumented part: most normal choice marked `// CHOICE: <why>` (the hit-chance formula is only partly documented; say so). No game text.

## REAL GMSTs in Fallout3.esm (decoded)
Hit chance: fVATSDistanceFactor=2  fVATSSpreadMult=0.5  fVATSRangeSpreadMax=3  fVATSRangeSpreadUncertainty=0.7  fVATSScreenPercentFactor=1
Damage: fVATSPlayerDamageMult=0.1  fVATSDamageToWeaponMult=5  fVATSParalyzePalmChance=0.3  fVATSStrangerOdds=0.1  iVATSStrangerMaxHP=150
AP pool: fAVDActionPointsBase=65  fAVDActionPointsMult=2  fActionPointsRestoreRate=4  fActionPointsFOVMult=0.25  fActionPointsRunAndGunMult=0
AP cost per action (fActionPoints*): AttackPistol=20 AttackRifle=25 AttackLauncher=40 AttackOneHandMelee=15 AttackTwoHandMelee=30 AttackUnarmed=22
  AttackGrenade=35 AttackMine=10 AttackHandle=20 Reload=10 SwitchWeapon=10 ToggleWeaponDrawn=10 Stand=10 Crouch=10 Heal=10
  SustainedFireMult=2 PowerAttackMult=1.5 VATSMeleeMult=1 AimAdjustment=0
(WEAP.DNAM has an AP override float; Flags 2 bit 0x08 enables it. There are NO fVATSMaxChance/fVATSHitChanceMult GMSTs.)

## Signatures (keep exactly)
```rust
pub struct Gmst { pub distance_factor: f32, pub spread_mult: f32, pub range_spread_max: f32, pub screen_pct_factor: f32,
  pub ap_base: f32, pub ap_mult: f32, pub ap_restore: f32, pub sustained_mult: f32, pub power_attack_mult: f32, pub vats_melee_mult: f32 }
impl Gmst { pub fn fo3() -> Gmst }  // the values above
pub enum ApAction { Pistol, Rifle, Launcher, OneHandMelee, TwoHandMelee, Unarmed, Grenade, Mine, Reload, SwitchWeapon }
/// AP pool at Agility 1..=10 (fAVDActionPointsBase + Agility * fAVDActionPointsMult).
pub fn ap_pool(g: &Gmst, agility: u8) -> f32
/// AP cost of one queued action; `weapon_override` = WEAP.DNAM override AP when its flag is set.
pub fn ap_cost(g: &Gmst, action: ApAction, weapon_override: Option<f32>) -> f32
/// Hit chance percent 0..=95 (state the cap's source) for a target limb: skill 0..=100, distance in game units, weapon base VATS to-hit percent, limb visible fraction 0..=1.
pub fn hit_chance(g: &Gmst, skill: f32, distance: f32, weapon_base_to_hit: f32, visible_fraction: f32) -> f32
```
## Tests, template (2 filled rows; write the 3rd yourself and hand-compute it in a comment)
```rust
#[test] fn ap_pool_agility_5() { assert_eq!(ap_pool(&Gmst::fo3(), 5), 75.0); }
#[test] fn pistol_costs_20() { assert_eq!(ap_cost(&Gmst::fo3(), ApAction::Pistol, None), 20.0); }
```
