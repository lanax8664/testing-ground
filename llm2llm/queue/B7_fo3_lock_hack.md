# Request B7 — FO3 lockpicking and terminal hacking parameters (Rust)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_lockhack.rs` (std only): FO3 lockpicking (lock levels Very Easy..Very Hard / Requires Key mapping to LOCK level numbers, skill thresholds, bobby-pin count/break rules, sweet-spot width as function of Lockpick skill and lock level, the GMSTs fLockpick*, Intelligence/perk modifiers) and terminal hacking (word list length by Science skill/difficulty, likeness computation, dud removal, attempts count 4, lockout, replenish-attempts rule, GMSTs). Interface: `pub enum LockLevel{...}`, `pub fn sweet_spot_width(skill:u32, lock:LockLevel)->f32`, `pub fn pick_breaks(...)`, `pub fn likeness(a:&str,b:&str)->usize`, `pub fn word_count(skill:u32, difficulty:u8)->usize`, `pub fn can_attempt(skill:u32, lock:LockLevel)->bool`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_lockhack.rs && ./fo3_lockhack` passes, no warnings; tests on every lock level and likeness examples; GMST EDIDs exist in Fallout3.esm.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
