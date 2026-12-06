# Request B4 — FO3 dialogue menu mechanics (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `newvitas/data/fo3/dialogue_rules.toml`: mechanics only, no line text. Speech-challenge display (how the success chance % is shown/computed from Speech/Barter skill vs INFO CTDA thresholds, GMSTs), how karma-check/skill-check/SPECIAL-check conditions appear in the choice list (tag format names, colour coding by editor setting names), topic ordering/priority rules, 'goodbye'/'Say once'/'Say once a day' flags, INFO flag meanings that differ from FNV (INFO DATA/ENAM flags), dialogue camera/zoom behaviour GMSTs (fDialogue*), and which FNV dialogue features must be disabled (companion wheel, reputation conditions).

## Acceptance (the lead checks)
- Parses as TOML; each GMST EDID exists in Fallout3.esm (lead greps); each rule has a `source`.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
