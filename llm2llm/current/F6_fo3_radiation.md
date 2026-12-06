# F6 - FO3 radiation: sources, accumulation, decay, sickness tiers (Rust)

Goal: give the radiation rules as Rust using the real GMSTs/records below: how rads accumulate from areas and water, how radiation resistance reduces them, and the sickness tiers.

Deliver ONE file named `fo3_radiation.rs` (Rust 2021, `std` only, no crates, no Python), compiled with `rustc --edition 2021 --test fo3_radiation.rs`, exact signatures below, a doc comment per function naming the source URL (GECK wiki "Radiation", "GetRadiationLevel"; UESP "Fallout 3:Radiation"; Fallout wiki "Radiation (Fallout 3)"), 3 `#[test]`s. Undocumented part: most normal choice marked `// CHOICE: <why>`. No game text.

## REAL GMSTs in Fallout3.esm (decoded)
fRadiationAccumulationRate=1  fRadiationDecayRate=0.01  fRadiationResistanceAvoidLevel=50  fWadeRadiationDamageMult=0.1  fSwimRadiationDamageMult=0.1
(no other fRad*/iRad* GMSTs exist)
Sickness spells (SPEL FormID EDID): 0x00032DEE Radiation200  0x00032DEF Radiation400  0x00032DED Radiation600  0x00032DF0 Radiation800  0x00033597 Radiation1000
Resist/immunity: 0x00031D85 PerkRadResistance  0x00060C16 RadImmunity  0x000617BD RadResistGhoul  0x000617BE GhoulRadHeal  0x0006E770 RadResistGlowingOne
Water spells: 0x000B878F WaterHeal1Purified  0x00020D76 WaterHeal1Rads500  0x00020517 WaterHeal2Good  0x00020D78 WaterHeal3Average  0x00045656 WaterHeal4Bad  0x00020D77 WaterHeal5Terrible
Items (ALCH): 0x00015167 RadAway  0x00015168 RadX  0x000151A3 WaterPurified  0x000151A4 WaterUnpurified  0x0009C957 RadroachMeat  0x0008C564 RadioactiveGumDrops
Actor values: Radiation Resistance 0..100, Radiation Rads 0..1000.

## Signatures (keep exactly)
```rust
pub struct Gmst { pub accumulation_rate: f32, pub decay_rate: f32, pub avoid_level: f32, pub wade_mult: f32, pub swim_mult: f32 }
impl Gmst { pub fn fo3() -> Gmst }  // the values above
/// Rads gained over `dt` seconds from a source of `rads_per_sec` after Radiation Resistance 0..=100.
pub fn rads_gained(g: &Gmst, rads_per_sec: f32, resistance: f32, dt: f32) -> f32
/// Rads per second while wading/swimming in water whose radiation value is `water_rads`.
pub fn water_rads(g: &Gmst, water_rads: f32, swimming: bool) -> f32
/// Sickness tier 0..=5 (none, 200, 400, 600, 800, 1000 spell) for a rad level 0..=1000, with the SPEL EDID of that tier.
pub fn sickness_tier(rads: f32) -> (u8, &'static str)
```
## Tests, template (2 filled rows; write the 3rd yourself and hand-compute it in a comment)
```rust
#[test] fn defaults_are_real() { let g = Gmst::fo3(); assert_eq!(g.decay_rate, 0.01); assert_eq!(g.avoid_level, 50.0); }
#[test] fn tier_none_below_200() { assert_eq!(sickness_tier(0.0).0, 0); }
```
