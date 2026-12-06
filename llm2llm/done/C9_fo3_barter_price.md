# Request C9 — Barter / price formula

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma.rs`, `fo3_progression.rs` as format models; `newvitas/data/fo3/*.toml` for data models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable: `fo3_barter.rs`)
Rust module (std only): FO3 buy/sell price formula: base value, condition scaling, Barter-skill price multiplier for buying and selling (GMSTs fBarterMin, fBarterMax, fBarterSellMult ... as present in Fallout3.esm), Speech/Intelligence/perk modifiers (Master Trader, Black Widow/Lady Killer, Child at Heart where they affect prices), vendor gold limits and restock rules, the 'stolen/owned' price rule if any. Interface: `pub fn buy_price(base:u32, cond:f32, barter:u32, perks:&PerkMods)->u32`, `pub fn sell_price(...)->u32`, `pub fn vendor_can_afford(...)->bool`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_barter.rs && ./fo3_barter` passes, no warnings; worked examples (barter 0/50/100, cond 50/100%); GMST EDIDs exist in Fallout3.esm.

## Rules
- Rust (std only, no unsafe, no deps) or TOML as stated; no Python. Output only the one deliverable file. Rough-but-sourced beats complete-but-guessed.
- **Source per ID/formula**: give a source for every editor ID, FormID and GMST (Fallout3.esm record, GECK wiki, UESP, xEdit wbDefinitionsFO3.pas) in a comment / `source` field. Earlier helpers guessed editor IDs and were rejected: if you are unsure of an ID or number, mark it `// UNSURE: reason` (or `unsure = true`) instead of inventing it. Partial output with correct sources is preferred over full output with guesses; refusing to fabricate is fine.
- No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
