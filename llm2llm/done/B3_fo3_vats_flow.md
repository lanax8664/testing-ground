# Request B3 — FO3 VATS flow and UI parameters (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `newvitas/data/fo3/vats.toml`: VATS rules as data. AP cost per action and the AP actor-value formula references, body-part target list with per-part hit-chance modifiers and limb-cripple rules, queue length limit, time-scale during VATS (GMST editor IDs fVATS*, iVATS*, e.g. fVATSPlayerDamageMult, fVATSSpeed... with default values), camera-shot types (normal, critical, ranged, melee, unarmed) with the GMSTs that tune them, critical-meter fill/use rules, Bloody Mess / Grim Reaper's Sprint / Action Boy style perk interplay as entry-point names only, and the HUD pieces shown in VATS (names only). Keep GMST names as keys.

## Acceptance (the lead checks)
- Parses as TOML. Every GMST EDID listed exists in Fallout3.esm (lead greps). Each key has a `source` comment.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
