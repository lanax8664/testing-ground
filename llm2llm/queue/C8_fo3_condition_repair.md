# Request C8 — Item condition and repair formulas

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma.rs`, `fo3_progression.rs` as format models; `newvitas/data/fo3/*.toml` for data models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable: `fo3_condition.rs`)
Rust module (std only): FO3 weapon/armour condition effects (damage and DR scaling by condition %, spread/DPS changes, how condition drops per shot/hit), the Repair skill formulas (self-repair with a duplicate item: resulting condition from the two conditions + Repair skill, cap), vendor repair cost, and the GMSTs involved (fWeaponConditionRateOfFire*, fRepair*, etc. as they exist in Fallout3.esm). Interface: `pub fn damage_mult(condition:f32)->f32`, `pub fn armor_dr_mult(condition:f32)->f32`, `pub fn condition_loss_per_shot(...)`, `pub fn merge_repair(cond_a:f32, cond_b:f32, repair_skill:u32)->f32`, `pub fn vendor_repair_cost(...)->u32`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_condition.rs && ./fo3_condition` passes, no warnings; boundary tests (0%, 100%, skill 0/100); GMST EDIDs exist in Fallout3.esm.

## Rules
- Rust (std only, no unsafe, no deps) or TOML as stated; no Python. Output only the one deliverable file. Rough-but-sourced beats complete-but-guessed.
- **Source per ID/formula**: give a source for every editor ID, FormID and GMST (Fallout3.esm record, GECK wiki, UESP, xEdit wbDefinitionsFO3.pas) in a comment / `source` field. Earlier helpers guessed editor IDs and were rejected: if you are unsure of an ID or number, mark it `// UNSURE: reason` (or `unsure = true`) instead of inventing it. Partial output with correct sources is preferred over full output with guesses; refusing to fabricate is fine.
- No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
