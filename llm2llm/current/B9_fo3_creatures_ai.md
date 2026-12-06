# Request B9 — FO3 creature types and AI combat styles (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `newvitas/data/fo3/creatures_ai.toml`: (1) CREA creature type enum values (Animal, Mutated Animal, Mutated Insect, Abomination, Super Mutant, Feral Ghoul, Robot, Giant) with which damage/perk/VATS rules key off them; (2) CSTY combat-style record fields (DATA/CSGD/CSME/CSAD layout meaning) and a table of the vanilla CSTY editor IDs with their key numbers where decodable; (3) AI package types used by creatures (wander, sandbox, patrol, guard, flee) and aggro-radius/detection GMSTs (fAIDetection*, fAIAggro*, fAIFlee*), fight/confidence/aggression enum meanings; (4) assistance and morality values. No text.

## Acceptance (the lead checks)
- Parses as TOML; CSTY editor IDs and GMST EDIDs exist in Fallout3.esm (lead greps/`fnvtool esm`).

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
