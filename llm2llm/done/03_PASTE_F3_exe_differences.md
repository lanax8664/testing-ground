# Request F3 — what Fallout 3's engine does differently from New Vegas's in code (one Markdown file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust). That engine reproduces **Fallout: New Vegas's executable** behaviour and reads the
game's data files. Fallout 3 runs on the same engine one version earlier. Most behaviour comes from
the data (records, game settings, scripts), but some is **hard-coded in the executable** and
differs between the two games. We need the list of those differences, so we can switch them by
game.

## Your task (one deliverable)
Write `fo3_vs_fnv_engine.md`: a table, one row per behaviour, columns:
`System | Fallout 3 behaviour | New Vegas behaviour | In data or in exe? | Source`.

Cover at least:
- **FNV-only systems** to turn off for FO3: Hardcore mode, reputation, Caravan, casinos and gambling,
  companion wheel, weapon mods, ammo types/crafting, challenges, iron sights.
- **FO3-only systems**: karma effects and karma titles, bobbleheads, schematics and custom weapons,
  level cap (20, 30 with Broken Steel) and the Broken Steel ending change, the Pip-Boy differences.
- **Shared systems that differ**: VATS (action points, chances, the slow-motion kill camera),
  damage and armour formulas (DR in FO3 vs DT in FNV), skill effects on weapon damage and spread,
  levelling (skill points per level, perk every level), radiation, limb damage, sneak and detection,
  barter prices, companions (FO3's follower dialogue), fast travel and map markers, the HUD layout.
- For each, say whether the original reads it from data (game setting name, record field) or
  whether it is fixed in the executable.

## Sources (cite each row; do not invent)
UESP Fallout 3 and Fallout: New Vegas pages, the GECK wiki (game settings `f*/i*` names), the
Fallout wiki pages on game mechanics, xEdit definitions, and established FO3 mods
(FWE, the Unofficial Fallout 3 Patch notes) for documented engine behaviour.

## Rules
- Output only the Markdown file. Mark anything uncertain as `UNSURE` with the reason.
- No game text beyond setting names and editor IDs.
