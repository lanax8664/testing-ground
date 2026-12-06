# Request B8 — FO3 crime, ownership and stealing rules (Rust)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_crime.rs` (std only): ownership checks (owner NPC / faction rank / global variable), stealing (item value thresholds, witnessed vs unwitnessed, GMSTs iCrimeValue*/fCrimeGold*), pickpocketing (chance formula, Sneak, weight/value limits, GMSTs fPickPocket*), trespass, assault, murder, lockpicking-owned bounties, crime gold values per crime, Evil/Good karma interplay (call only a trait, no import from other helper modules), witnesses alert/arrest/pay-fine flow states, jail/fine options and Vault-style outcomes as an enum state machine. Interface: `pub enum Crime{...}`, `pub fn bounty(crime:Crime, item_value:u32)->u32`, `pub fn pickpocket_chance(sneak:u32, weight:f32, value:u32, ...)->f32`, `pub enum Response{...}`, `pub const CRIME_GMSTS:&[(&str,f32)]`.

## Acceptance (the lead checks)
- `rustc --edition 2021 --test fo3_crime.rs && ./fo3_crime` passes, no warnings; a test per Crime variant; GMST EDIDs exist in Fallout3.esm.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
