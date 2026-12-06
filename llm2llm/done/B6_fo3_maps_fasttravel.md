# Request B6 — FO3 map markers and fast-travel discovery rules (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `newvitas/data/fo3/map_rules.toml`: map marker flags (REFR XMRK/FNAM/TNAM marker types, visible/can-travel-to/hidden bits), discovery rules (when a marker becomes known: on-enter, on-proximity radius GMSTs, quest-given, script `MarkerSetVisible`/`SetVisible` style flags), fast-travel rules (allowed only on discovered markers, blocked when in combat/overencumbered/interior/quest flags, travel-time and day-advance formula with GMSTs fFastTravel*), the local-map vs world-map behaviour, map-marker icon list (type id to icon name), and the player-marker/quest-marker (compass) rules. No game text.

## Acceptance (the lead checks)
- Parses as TOML; GMST EDIDs exist in Fallout3.esm; marker type ids cover all values found in Fallout3.esm XMRK data (lead checks).

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
