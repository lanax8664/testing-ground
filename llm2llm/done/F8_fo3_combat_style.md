# F8 - FO3 creature/NPC combat styles (CSTY): how the numbers drive attack, dodge, block and cover (Rust)

Goal: give the per-tick decision rules that turn a CSTY record's numbers into actions (attack / power attack / dodge / block / take cover / idle), so our generic AI runs the original styles for radroaches, mole rats, super mutants, deathclaws and others.

Deliver ONE file named `fo3_combat_style.rs` (Rust 2021, `std` only, no crates, no Python), compiled with `rustc --edition 2021 --test fo3_combat_style.rs`, exact signatures below, doc comment per function naming the source URL (GECK wiki "Combat Style", UESP "Fallout 3 Mod:Combat Style", xEdit fopdoc "Fallout3/Records/CSTY"). Undocumented part: most normal choice marked `// CHOICE: <why>`. No game text.

## Real CSTY values in Fallout3.esm (decoded; CSTD/CSSD fields; chances are percent, timers seconds, radius game units)
```
FormID     EDID                  dodge block attack power  cover  idle_min idle_max fire_min combat_radius
0x0003A382 CSRadroach              5    10    70    25     0     0.5   1.5   2.0   2000
0x0003A379 CSMolerat              75    30    40    25     0     0.5   1.5   2.0   6000
0x0001D541 CSSupermutantGun       50     0    80    70    65     1.0   1.0   5.0  10000
0x000269BA CSSupermutantMelee      0     0   100    50     0     0.0   0.5   2.0  10000
0x00026544 CSSupermutantBehemoth   0     0   100    50     0     0.5   0.75  0.5  10000
0x0003BC67 CSDeathclaw            20     0   100    50     0     0.25  0.5   0.25 10000
0x0003A384 CSRadscorpion          75    30    70    50     0     0.0   0.2   2.0   6000
0x0003A36F CSFeralGhoul           10    10    90    10     0     0.1   0.5   2.0  10000
0x0003A386 CSYaoGuai               5    30    40    25     0     0.0   0.5   2.0  10000
0x0003A37D CSCentaur               0     0    50    50    50     0.5   1.0   5.0  10000
0x000AB5F0 CSMirelurk             35     0    75    45     0     0.0   0.5   2.0   6000
0x0003A371 CSBrahmin              75    30    40    25     0     0.5   1.5   2.0   2000
0x0002A44B CSRaider               75    30    40    25    50     0.5   1.5   2.0  10000
0x0000003D DefaultCombatstyle     75    30    40    25   100     0.5   1.5   2.0  10000
```
(Columns: CSTD dodge_chance, block_chance, attack_chance, power_attack_chance; CSSD take_cover_chance, idle timers, fire_timer_min, combat_radius.) CSRadroach also has CSAD dodge/block/attack multipliers (e.g. dodge_fatigue_mod_mult -20, block_skill_modifier_mult 20, attack_skill_modifier_mult 20).

## Signatures (keep exactly)
```rust
pub struct Style { pub dodge: f32, pub block: f32, pub attack: f32, pub power_attack: f32, pub take_cover: f32,
  pub idle_min: f32, pub idle_max: f32, pub fire_min: f32, pub combat_radius: f32 }
pub enum Action { Idle, Attack, PowerAttack, Dodge, Block, TakeCover }
/// Pick the next action; `roll` is a uniform 0.0..1.0, `under_attack` and `in_cover_range` are the situation.
pub fn pick_action(s: &Style, roll: f32, under_attack: bool, in_cover_range: bool, is_ranged: bool) -> Action
/// Seconds the actor idles before the next decision (linear between idle_min and idle_max by `roll` 0..1).
pub fn idle_time(s: &Style, roll: f32) -> f32
/// True when a target farther than `combat_radius` is out of the style's engagement range.
pub fn engages(s: &Style, distance: f32) -> bool
```
## Tests, template (2 filled rows; write the 3rd yourself and hand-compute it in a comment)
```rust
#[test] fn deathclaw_never_blocks() { let s = Style { dodge: 20.0, block: 0.0, attack: 100.0, power_attack: 50.0, take_cover: 0.0, idle_min: 0.25, idle_max: 0.5, fire_min: 0.25, combat_radius: 10000.0 }; assert!(!matches!(pick_action(&s, 0.5, true, false, false), Action::Block)); }
#[test] fn idle_between_bounds() { let s = Style { dodge: 5.0, block: 10.0, attack: 70.0, power_attack: 25.0, take_cover: 0.0, idle_min: 0.5, idle_max: 1.5, fire_min: 2.0, combat_radius: 2000.0 }; assert_eq!(idle_time(&s, 0.0), 0.5); }
```
