# Request C6 — GNR / Three Dog radio quest flags

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma.rs`, `fo3_progression.rs` as format models; `newvitas/data/fo3/*.toml` for data models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable: `fo3_gnr_flags.toml`)
Table the quests/globals/script variables that gate Galaxy News Radio and Three Dog behaviour (Tell Three Dog quests, Wasteland Survival Guide, GNR transmitter/antenna state, broadcast-on conditions, signal-strength switches). Give quest editor IDs, FormIDs, stage numbers that change what the station broadcasts, plus the globals they set. Complements existing radio.toml (station/track rotation, already done) — do NOT redo track lists. Format `[[quest]]`/`[[global]]` with `source` and `unsure`.

## Acceptance (the lead checks)
- TOML parses; each EDID verifies in Fallout3.esm (QUST or GLOB) with the stated FormID. Report verified count.

## Rules
- Rust (std only, no unsafe, no deps) or TOML as stated; no Python. Output only the one deliverable file. Rough-but-sourced beats complete-but-guessed.
- **Source per ID/formula**: give a source for every editor ID, FormID and GMST (Fallout3.esm record, GECK wiki, UESP, xEdit wbDefinitionsFO3.pas) in a comment / `source` field. Earlier helpers guessed editor IDs and were rejected: if you are unsure of an ID or number, mark it `// UNSURE: reason` (or `unsure = true`) instead of inventing it. Partial output with correct sources is preferred over full output with guesses; refusing to fabricate is fine.
- No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
