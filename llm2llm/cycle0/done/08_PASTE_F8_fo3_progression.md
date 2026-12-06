# Request F8 — Fallout 3 character progression formulas as a small Rust module (one .rs file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust), written for Fallout: New Vegas. The levelling rules differ between the games (FO3: a perk
every level, 10 + Intelligence skill points, level cap 20 / 30 with Broken Steel, other health formula).
Where the original reads a game setting (GMST, e.g. `iXPBase`), the function takes it as a parameter and the
module gives FO3's default value.

- FNV's level-up code (style, how GMSTs are used): https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-game/src/levelup.rs
- FNV's experience code: https://github.com/lanax8664/testing-ground/blob/fo3-vita/newvitas/crates/nvv-game/src/xp.rs

## Your task (one deliverable)
Write `fo3_progression.rs`: pure Rust, std only, no `unsafe`, with this interface (add more if needed):

```rust
pub struct Special { pub s: u8, pub p: u8, pub e: u8, pub c: u8, pub i: u8, pub a: u8, pub l: u8 }

/// FO3 game settings used below; Default = FO3's values (cite each: GMST name + source).
pub struct Fo3Settings { /* e.g. xp_base, xp_bump_base, health_base, health_per_endurance,
    health_per_level, skill_points_base, ap_base, ap_per_agility, carry_base, carry_per_strength,
    tag_bonus, levels_per_perk, max_level, max_level_broken_steel, … */ }

pub fn xp_for_level(s: &Fo3Settings, level: u32) -> u32;            // total XP needed to reach level
pub fn level_for_xp(s: &Fo3Settings, xp: u32, broken_steel: bool) -> u32;
pub fn skill_points_at_level_up(s: &Fo3Settings, intelligence: u8, educated: bool) -> u32;
pub fn initial_skill(governing: u8, luck: u8, tagged: bool, s: &Fo3Settings) -> u32;
pub fn max_health(s: &Fo3Settings, endurance: u8, level: u32) -> u32;
pub fn action_points(s: &Fo3Settings, agility: u8) -> u32;
pub fn carry_weight(s: &Fo3Settings, strength: u8) -> u32;
pub fn perk_at_level(s: &Fo3Settings, level: u32) -> bool;
pub fn level_cap(s: &Fo3Settings, broken_steel: bool) -> u32;
```

## Sources (use these, cite them in comments; do not invent)
UESP "Fallout 3:Level", "Fallout 3:Skills", "Fallout 3:Statistics" / "Derived statistics", "Fallout 3:Perks"
(Educated, Intense Training does not matter here); GECK wiki game-setting pages (`iXPBase`, `iXPBumpBase`,
`fAVDHealth*`, `iLevelsPerPerk`, `iLevelUpSkillPoint*`, …). Where UESP and the GECK wiki disagree, follow the
GMST and write `// UNSURE:`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_progression.rs && ./fo3_progression` passes, no warnings.
- Tests check values printed on UESP: XP needed for levels 2, 10, 20, 30; health at a given Endurance/level;
  skill points with Int 5 with and without Educated; initial skill with/without tag; cap 20 vs 30;
  `level_for_xp(xp_for_level(n)) == n` for n in 1..=30.

## Rules
- Output only the .rs file. No game text.
