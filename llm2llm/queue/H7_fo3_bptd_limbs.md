# H7 - FO3 body-part data (BPTD): V.A.T.S. per-limb hit chance, damage multiplier, cripple threshold as Rust

Goal: turn the real BPND numbers of the body-part records into Rust rules that fill the two gaps our `fo3_vats::hit_chance` (no per-part factor) and `fo3_limbs::apply_limb_damage` (no BPTD multiplier) mark UNSURE.

Deliver ONE file named `fo3_bptd.rs` (Rust 2021, std only, no crates, no Python), checked with `rustc --edition 2021 --test fo3_bptd.rs`; exact signatures below; a doc comment per function naming the source (GECK wiki "Body Part Data", UESP, xEdit fopdoc BPND, Fallout wiki V.A.T.S.); 3 `#[test]`s (the third: Head at to_hit 30 vs Torso at 60, hand-computed in a comment). Undecidable part: most normal choice marked `// CHOICE: <why>`. No game text.

```rust
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part { pub name: &'static str, pub damage_mult: f32, pub health_percent: u8, pub to_hit: u8, pub explode_percent: u8 }
/// BPTD defaults: DefaultBodyPartData 0x0000001D (6 parts, embedded below), by BPTN name.
pub fn default_part(name: &str) -> Option<Part>
/// The part's share of V.A.T.S. chance: scale the weapon/skill chance (0..=95, see fo3_vats::HIT_CAP) by to_hit/100; clamp 0..=95.
pub fn part_hit_chance(chance_at_centre_mass: f32, part: &Part) -> f32
/// Damage applied to the part's condition: weapon damage * damage_mult (the multiplier also applies to HP damage for Head 2.0).
pub fn part_damage(raw: f32, part: &Part) -> f32
/// Condition points that cripple the limb: max_health * health_percent / 100 (UNSURE whether damage accrues or is compared to this).
pub fn cripple_threshold(max_health: f32, part: &Part) -> f32
```
Real data from Fallout3.esm (decoded by us). Columns: record EDID | part (BPTN) | damage multiplier, health percent, actor value condition, to-hit chance, explode chance, flags value:
```
DefaultBodyPartData | Head | mult 2.0 hp% 20 av Perception Condition hit 30 expl% 30 flags 59
DefaultBodyPartData | Torso | mult 1.0 hp% 60 av Endurance Condition hit 60 expl% 50 flags 8
DefaultBodyPartData | Left Arm | mult 1.0 hp% 25 av Left Attack Condition hit 45 expl% 10 flags 9
DefaultBodyPartData | Left Leg | mult 1.0 hp% 25 av Left Mobility Condition hit 50 expl% 10 flags 15
DefaultBodyPartData | Right Leg | mult 1.0 hp% 25 av Right Mobility Condition hit 50 expl% 10 flags 15
DefaultBodyPartData | Right Arm | mult 1.0 hp% 25 av Right Attack Condition hit 45 expl% 10 flags 9
PlayerBodyPartData | Left Leg | mult 1.0 hp% 150 av Left Mobility Condition hit 50 expl% 10 flags 15
PlayerBodyPartData | Right Leg | mult 1.0 hp% 150 av Right Mobility Condition hit 50 expl% 10 flags 15
PlayerBodyPartData | Torso | mult 1.0 hp% 255 av Endurance Condition hit 60 expl% 50 flags 8
PlayerBodyPartData | Right Arm | mult 1.0 hp% 100 av Right Attack Condition hit 45 expl% 10 flags 9
PlayerBodyPartData | Left Arm | mult 1.0 hp% 100 av Left Attack Condition hit 45 expl% 10 flags 9
PlayerBodyPartData | Head | mult 1.0 hp% 75 av Perception Condition hit 30 expl% 90 flags 27
SupermutantrBodyPartData | Head | mult 2.0 hp% 25 av Perception Condition hit 30 expl% 95 flags 59
SupermutantrBodyPartData | Torso | mult 1.0 hp% 75 av Endurance Condition hit 60 expl% 10 flags 8
SupermutantrBodyPartData | Left Arm | mult 1.0 hp% 30 av Left Attack Condition hit 45 expl% 50 flags 9
SupermutantrBodyPartData | Left Leg | mult 1.0 hp% 40 av Left Mobility Condition hit 50 expl% 40 flags 15
SupermutantrBodyPartData | Right Leg | mult 1.0 hp% 40 av Right Mobility Condition hit 50 expl% 40 flags 15
SupermutantrBodyPartData | Right Arm | mult 1.0 hp% 30 av Right Attack Condition hit 45 expl% 50 flags 9
ProtectronBodyPartData | Head | mult 1.0 hp% 30 av Perception Condition hit 30 expl% 70 flags 9
ProtectronBodyPartData | Torso | mult 1.0 hp% 75 av Endurance Condition hit 50 expl% 0 flags 0
ProtectronBodyPartData | Left Arm | mult 1.0 hp% 30 av Left Attack Condition hit 35 expl% 30 flags 9
ProtectronBodyPartData | Left Leg | mult 1.0 hp% 40 av Left Mobility Condition hit 40 expl% 30 flags 9
ProtectronBodyPartData | Right Leg | mult 1.0 hp% 40 av Right Mobility Condition hit 40 expl% 30 flags 9
ProtectronBodyPartData | Right Arm | mult 1.0 hp% 30 av Right Attack Condition hit 35 expl% 30 flags 9
ProtectronBodyPartData | Combat Inhibitor | mult 0.5 hp% 15 av Brain Condition hit 20 expl% 0 flags 1
DogBodyPartData | Right Legs | mult 1.0 hp% 30 av Right Mobility Condition hit 40 expl% 0 flags 1
DogBodyPartData | Right Legs | mult 1.0 hp% 30 av Right Mobility Condition hit 40 expl% 0 flags 1
DogBodyPartData | Left Legs | mult 1.0 hp% 30 av Left Mobility Condition hit 40 expl% 0 flags 1
DogBodyPartData | Left Legs | mult 1.0 hp% 30 av Left Mobility Condition hit 40 expl% 0 flags 1
DogBodyPartData | Torso | mult 1.0 hp% 60 av Endurance Condition hit 75 expl% 0 flags 0
DogBodyPartData | Head | mult 2.0 hp% 40 av Perception Condition hit 30 expl% 0 flags 1
MirelurkBodyPartData | Right Arm | mult 1.0 hp% 45 av Right Attack Condition hit 55 expl% 30 flags 9
MirelurkBodyPartData | Right Leg | mult 1.0 hp% 40 av Right Mobility Condition hit 50 expl% 30 flags 9
MirelurkBodyPartData | Left Leg | mult 1.0 hp% 40 av Left Mobility Condition hit 50 expl% 30 flags 9
MirelurkBodyPartData | Left Arm | mult 1.0 hp% 45 av Left Attack Condition hit 55 expl% 30 flags 9
MirelurkBodyPartData | Torso | mult 0.5 hp% 100 av Endurance Condition hit 75 expl% 10 flags 0
MirelurkBodyPartData | Face | mult 2.0 hp% 25 av Perception Condition hit 30 expl% 100 flags 73
FeralGhoulBodyPartData | Head | mult 2.0 hp% 40 av Perception Condition hit 30 expl% 95 flags 59
FeralGhoulBodyPartData | Torso | mult 1.0 hp% 75 av Endurance Condition hit 60 expl% 10 flags 8
FeralGhoulBodyPartData | Left Arm | mult 1.0 hp% 40 av Left Attack Condition hit 45 expl% 50 flags 9
FeralGhoulBodyPartData | Left Leg | mult 1.0 hp% 40 av Left Mobility Condition hit 50 expl% 50 flags 15
FeralGhoulBodyPartData | Right Leg | mult 1.0 hp% 40 av Right Mobility Condition hit 50 expl% 50 flags 15
FeralGhoulBodyPartData | Right Arm | mult 1.0 hp% 40 av Right Attack Condition hit 45 expl% 50 flags 9
```
Flag bits seen (value): 1 Severable, 2 IK Data, 4 IK Data Biped Data, 8 Explodable, 16 IK Is Head, 32 Headtracking (59 = head: 1+2+8+16+32). Questions for the helper (answer in doc comments, with sources): does to-hit chance multiply the V.A.T.S. percentage or replace it; does the head 2.0 multiplier apply to V.A.T.S. shots; is "health percent" the share of the actor's health a limb absorbs before crippling (Player 150 suggests more than 100).
