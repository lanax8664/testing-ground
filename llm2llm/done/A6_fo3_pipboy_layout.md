# Request A6 — FO3 Pip-Boy 3000 page layout spec (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_pipboy_layout.toml`: layout of the FO3 Pip-Boy 3000 UI at 1280x720 reference (and the 4:3 variant if known): tabs (STATS, ITEMS, DATA, MAP) and sub-tabs (STATUS/SPECIAL/SKILLS/PERKS/GENERAL; WEAPONS/APPAREL/AID/MISC/AMMO; QUESTS/MISC/RADIO/MAP/LOCAL) each as `[[page]]` with the widgets shown (list column, detail pane, condition bars, 3D item preview, local/world map, radiation/limb condition figure), order of list entries, sort rules, what each key/button does (A/X/Y/B equivalents of Xbox pad), which values are shown from which actor value or record field. Compare to FNV (tabs STAT/ITEM/DATA/MAP, extra sub-tabs) and list differences. Do NOT cover the menu file names/codes (request F10).

## Acceptance (the lead checks)
- Valid TOML. Every data source named is an actor value index/name or ESM record field the lead can check. Differences-vs-FNV list present and non-empty.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
