# Request A8 — FO3 workbench / schematics / custom weapons recipe table (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_workbench.toml`: FO3 weapon workbench crafting: the three base-game schematic-based custom weapons (Rock-It Launcher, Shishkebab, Railway Rifle, Dart Gun, Sheepsquatch? only those that exist — Mothership Zeta/Point Lookout/Broken Steel ones tagged) as `[[recipe]]`: result item editor id, schematic item editor id(s) needed, component item EDIDs and counts, required skill (Repair) value, whether the part is consumed, which workbench activator EDID or script handles it, and the mechanics of the repair interface (condition merge of two same-type items: formula, Repair skill dependence, rounding). Also the tag/skill thresholds for Jury Rigging perk and vendor repair price formula (GMST EDIDs).

## Acceptance (the lead checks)
- Valid TOML. Each EDID exists in Fallout3.esm or add-on ESMs (lead greps). The condition-merge formula is stated as an explicit equation plus 2 worked numeric examples.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
