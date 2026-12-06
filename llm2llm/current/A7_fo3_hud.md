# Request A7 — FO3 HUD element list vs FNV (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_hud.toml`: every element of the Fallout 3 in-game HUD (HP/AP bars, compass with markers, enemy health bar, crosshair states, ammo counter, radiation/limb condition indicator, Pip-Boy light, sneak indicator, message log, XP/level-up popups, location discovered popup, VATS overlay (percentages, limb figure, queue), dialogue subtitles, lockpick/terminal/hacking entry hooks) as `[[element]]` with: id, anchor (corner/centre), approx normalised position and size, what triggers it, data source (actor value / game setting EDID / event), animation (fade/timing seconds where known), and `in_fnv` (yes/no/changed). Note FNV-only elements (hardcore needs, weapon mods, reputation popups, ammo-type indicator) under `[fnv_only]` so they can be switched off.

## Acceptance (the lead checks)
- Valid TOML. Each data source is a real actor value or GMST EDID (lead greps). At least 20 elements; `fnv_only` has at least 4 entries.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
