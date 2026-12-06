# Request B11 — FO3 DLC quest entry points as a data table (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `newvitas/data/fo3/dlc_entry.toml`: for each GOTY DLC (Operation Anchorage, The Pitt, Broken Steel, Point Lookout, Mothership Zeta) the ESM file name and load order, the trigger that starts it (radio signal / transmission / ending of main quest / boat ride / abduction) as quest EDID + stage + condition, the first quest chain EDIDs with start stage numbers, the worldspace/cell EDID entered and its teleport marker, whether the player is stripped of gear (Anchorage simulation, Zeta) and how it is restored, level requirement GMSTs, and the Broken Steel MQ continuation (MQ11 after-ending quests, level cap hook, ending-slide differences). Editor IDs and numbers only.

## Acceptance (the lead checks)
- Parses as TOML; at least 90% of QUST/WRLD/CELL EDIDs exist in the DLC ESMs (lead greps); each entry has a `source`.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
