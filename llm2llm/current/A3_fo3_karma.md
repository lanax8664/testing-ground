# Request A3 — FO3 karma system as a Rust module

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_karma.rs` (Rust module, std only) implementing FO3 karma: karma actor value (index 23) range -1000..1000; titles/tiers: Very Evil, Evil, Neutral, Good, Very Good with thresholds and the matching game-setting editor IDs (GMSTs, e.g. sKarma...) — give EDIDs only, not their text; reputation/karma interplay with Good/Evil/Neutral perks and NPC dialogue conditions; actions -> karma deltas (stealing, pickpocketing, killing good/evil/neutral NPCs, lockpicking owned containers, Bobbleheads/Speech checks excluded, quest outcomes as a table keyed by editor id where known, e.g. the Megaton bomb choices); karma-based NPC attitude (e.g. Talon Company/Regulator hunters spawn at certain karma). Interface: `pub enum Tier{VeryEvil,Evil,Neutral,Good,VeryGood}`, `pub fn tier(karma:i32)->Tier`, `pub fn clamp(k:i32)->i32`, `pub fn delta_for(action:KarmaAction, victim:Alignment)->i32`, `pub const KARMA_GMSTS:&[(&str,f32)]`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_karma.rs && ./fo3_karma` passes, no warnings; tests at tier boundaries, clamping, and each action. GMST editor IDs exist in Fallout3.esm (lead greps).

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
