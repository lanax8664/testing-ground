# Request B10 — FO3 chems, radiation, addiction and explosives table (Rust)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_chems.rs` (std only): radiation levels (rads thresholds 0..1000 -> sickness tiers and the SPECIAL/HP penalties, rad-resist), RadAway/Rad-X effect numbers, addiction mechanic (chance per use, onset, withdrawal duration, Chem Resistant/Med-X etc.), a table keyed by ALCH editor ID of the main chems (Stimpak, Psycho, Jet, Buffout, Mentats, Med-X, Nuka-Cola, Rad-X, RadAway, ...) with effect stats and duration seconds; and explosives/mines/grenades (EXPL: radius, damage, proximity arm time, falloff, GMSTs fExplosion*, fGrenade*, fMine*). Interface: `pub fn rad_tier(rads:u32)->RadTier`, `pub fn addiction_chance(chem:&str, resist:bool)->f32`, `pub const CHEMS:&[Chem]`, `pub fn explosion_damage(base:f32, dist:f32, radius:f32)->f32`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_chems.rs && ./fo3_chems` passes, no warnings; ALCH/EXPL editor IDs and GMSTs exist in Fallout3.esm (lead greps).

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
