# Request D1 — Encounter zones and levelled-list rules

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma.rs`, `fo3_progression.rs` as format models; `newvitas/data/fo3/*.toml` for data models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable: `fo3_levels.rs`)
Rust module (std only): FO3 levelled lists (LVLI/LVLC/LVLN) and encounter zones (ECZN): choose entries by player level (highest entry level <= player level, 'calculate from all levels', 'calculate for each item', chance-none, use-all flag, count), ECZN min level / never-resets / match-PC-below-level flags, zone level = player level clamp rules, respawn/reset interplay, and the Broken Steel level changes. Interface: `pub struct LvlEntry{level:u16,count:u16,id:u32}`, `pub fn pick(list:&LvlList, player_level:u16, rng:&mut impl FnMut()->u32)->Vec<(u32,u16)>`, `pub fn zone_level(...)->u16`. Record layouts: see nvforever/schemas/fo3/*.json in the repo.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_levels.rs && ./fo3_levels` passes, no warnings; tests for each flag combination; flag bit values match xEdit definitions.

## Rules
- Rust (std only, no unsafe, no deps) or TOML as stated; no Python. Output only the one deliverable file. Rough-but-sourced beats complete-but-guessed.
- **Source per ID/formula**: give a source for every editor ID, FormID and GMST (Fallout3.esm record, GECK wiki, UESP, xEdit wbDefinitionsFO3.pas) in a comment / `source` field. Earlier helpers guessed editor IDs and were rejected: if you are unsure of an ID or number, mark it `// UNSURE: reason` (or `unsure = true`) instead of inventing it. Partial output with correct sources is preferred over full output with guesses; refusing to fabricate is fine.
- No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
