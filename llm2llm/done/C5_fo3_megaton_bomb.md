# Request C5 — Megaton bomb quest stage logic

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma.rs`, `fo3_progression.rs` as format models; `newvitas/data/fo3/*.toml` for data models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable: `fo3_megaton.toml`)
Table the Megaton bomb quest line (the bomb in the town centre; disarm / detonate outcomes, Tenpenny Tower side, Moriarty/Lucas Simms/Burke involvement) as stage logic: quest editor IDs and FormIDs, stage numbers, what each stage means (flag/objective/world change), which stage leads to which outcome, variables/globals set, and the world-state consequences (Megaton alive/destroyed cell swaps, who is hostile). Format: `[[quest]] editor_id, form_id, source`, `[[quest.stage]] index, meaning, sets, next`, `unsure`.

## Acceptance (the lead checks)
- TOML parses; every quest editor_id exists in Fallout3.esm QUST records with the stated FormID; stage indices exist in that quest's INDX subrecords. Report verified count.

## Rules
- Rust (std only, no unsafe, no deps) or TOML as stated; no Python. Output only the one deliverable file. Rough-but-sourced beats complete-but-guessed.
- **Source per ID/formula**: give a source for every editor ID, FormID and GMST (Fallout3.esm record, GECK wiki, UESP, xEdit wbDefinitionsFO3.pas) in a comment / `source` field. Earlier helpers guessed editor IDs and were rejected: if you are unsure of an ID or number, mark it `// UNSURE: reason` (or `unsure = true`) instead of inventing it. Partial output with correct sources is preferred over full output with guesses; refusing to fabricate is fine.
- No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
