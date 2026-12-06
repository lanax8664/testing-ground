# Request C10 — Sneak and detection formula

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma.rs`, `fo3_progression.rs` as format models; `newvitas/data/fo3/*.toml` for data models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable: `fo3_sneak.rs`)
Rust module (std only): FO3 stealth: player sneak state, detection value from Sneak skill, distance, light level, movement (still/walk/run), armour/weapon noise, line of sight, facing (the older formula, no level/armour penalty as noted in our STATE), detection thresholds and alert states, sneak attack crit multipliers (x2 melee/unarmed, x1.5-ish ranged etc.), Mister Sandman/Ninja effects, GMSTs fSneak*/fAIDetection*/fSneakStealthBoy*. Interface: `pub fn detection_value(...)->f32`, `pub fn is_detected(...)->bool`, `pub fn sneak_attack_mult(...)->f32`, `pub fn noise(...)->f32`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_sneak.rs && ./fo3_sneak` passes, no warnings; tests at sneak 0/50/100 and for each state; GMST EDIDs exist in Fallout3.esm.

## Rules
- Rust (std only, no unsafe, no deps) or TOML as stated; no Python. Output only the one deliverable file. Rough-but-sourced beats complete-but-guessed.
- **Source per ID/formula**: give a source for every editor ID, FormID and GMST (Fallout3.esm record, GECK wiki, UESP, xEdit wbDefinitionsFO3.pas) in a comment / `source` field. Earlier helpers guessed editor IDs and were rejected: if you are unsure of an ID or number, mark it `// UNSURE: reason` (or `unsure = true`) instead of inventing it. Partial output with correct sources is preferred over full output with guesses; refusing to fabricate is fine.
- No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
