# Request D2 — Wasteland random encounters

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma.rs`, `fo3_progression.rs` as format models; `newvitas/data/fo3/*.toml` for data models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable: `fo3_encounters.toml`)
Table how FO3 spawns random/wandering encounters in the Capital Wasteland: which records drive them (REGN region data, encounter-zone/level-list refs, placed spawn markers, scripted travel encounters), spawn distance/time/chance GMSTs, which groups exist (raiders, super mutants, Talon Company, Enclave patrols, Regulators, Brotherhood patrols, traders/Wanderers, creatures per region) with their LVLN/LVLC editor IDs and FormIDs, and conditions (karma, level, quest stage). Format `[[encounter]] editor_id, form_id, kind, condition, source, unsure` plus `[gmst]`. Rough release needs the world to feel alive, so rule summaries matter as much as IDs.

## Acceptance (the lead checks)
- TOML parses; every editor_id exists in Fallout3.esm with the given FormID; report verified/unsure counts.

## Rules
- Rust (std only, no unsafe, no deps) or TOML as stated; no Python. Output only the one deliverable file. Rough-but-sourced beats complete-but-guessed.
- **Source per ID/formula**: give a source for every editor ID, FormID and GMST (Fallout3.esm record, GECK wiki, UESP, xEdit wbDefinitionsFO3.pas) in a comment / `source` field. Earlier helpers guessed editor IDs and were rejected: if you are unsure of an ID or number, mark it `// UNSURE: reason` (or `unsure = true`) instead of inventing it. Partial output with correct sources is preferred over full output with guesses; refusing to fabricate is fine.
- No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
