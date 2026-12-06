# E1 - FO3 limb condition and crippling (Rust, std only)

Goal: a small Rust module that tracks limb condition for a humanoid and says what a crippled limb does. Use public docs only (UESP "Fallout 3:Combat", "Fallout 3:Limb Damage", GECK wiki); put the source URL in a `//` comment above each formula. If you do not know a number, use `None`/`0.0` and a comment `// UNSURE: reason`. Do not invent values.

Deliver ONE file named `fo3_limbs.rs`. It must pass `rustc --edition 2021 --test fo3_limbs.rs && ./fo3_limbs` with no warnings, no crates, no unsafe.

Required signatures (exact):
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limb { Head, Torso, LeftArm, RightArm, LeftLeg, RightLeg }
pub struct LimbState { pub condition: [f32; 6], pub max: [f32; 6] }   // index = Limb as usize
impl LimbState { pub fn new(max_per_limb: f32) -> Self; }
pub fn apply_limb_damage(s: &mut LimbState, limb: Limb, damage: f32, is_player: bool);
pub fn is_crippled(s: &LimbState, limb: Limb) -> bool;
pub fn move_speed_mult(s: &LimbState) -> f32;     // uses the three GMSTs below
pub fn heal_limb(s: &mut LimbState, limb: Limb, amount: f32);
```

Real values from Fallout3.esm (GMST EDID = value). Use these as `const` and name them exactly:
```
fCombatPlayerLimbDamageMult   = 0.5    (applied when the victim is the player)
fMoveOneCrippledLegSpeedMult  = 0.85
fMoveTwoCrippledLegsSpeedMult = 0.75
fMoveLegConditionMult         = 0.9
iMessCrippledLimbExplodeBonus = 25     (percent chance bonus, not needed in code, keep as const)
iMessIntactLimbDismemberChance = 15
```
Note: the exact use of fMoveLegConditionMult is for you to find in the docs; if unknown, leave it unused-const with `// UNSURE`.

Tests to include (expected numbers; if you know UESP says different, say so in a comment):
1. new(100.0), damage 100 to LeftLeg with is_player=false -> condition 0, is_crippled true, other limbs not crippled.
2. same damage with is_player=true -> condition 50 (damage halved), not crippled.
3. move_speed_mult: no cripples = 1.0; one crippled leg = 0.85; two = 0.75.

Template of the comment style (2 examples):
```
// source: https://fallout.fandom.com/wiki/Fallout_3_combat  (cripple at condition 0)
pub const F_COMBAT_PLAYER_LIMB_DAMAGE_MULT: f32 = 0.5; // GMST fCombatPlayerLimbDamageMult
```
