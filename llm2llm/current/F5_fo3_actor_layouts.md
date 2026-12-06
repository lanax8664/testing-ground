# Request F5 — Fallout 3 actor/perk record layouts where they differ from New Vegas (one JSON schema file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust). The engine reads the game's plugin files (ESM) with record layouts loaded from JSON
(`fnv.schema/1`), written for Fallout: New Vegas. A subrecord can decode "fine" with the FNV layout and
still mean something else (e.g. FNV's Guns/Survival skills sit where FO3 has Small Guns/Throwing).
We need a Fallout 3 overlay for the **actor** records.

- Format spec: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-esm/src/schema.rs (doc comment at the top)
- FNV layouts to compare against: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/schemas/fnv/gameplay.json (NPC_, CREA, RACE, CLAS, PERK, FACT, AVIF, levelled lists)
- FNV actor value indices (for skill/stat field names): https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-game/src/actor_values.rs

## Your task (one deliverable)
Write `nvforever/schemas/fo3/actors.json` in the same `fnv.schema/1` format, containing **only** the
records/subrecords whose Fallout 3 layout or meaning differs from FNV. Records to check: NPC_, CREA,
RACE, CLAS, PERK, FACT, AVIF, LVLN, LVLC, LVLI, HAIR, EYES, HDPT, VTYP.

- Each differing subrecord: the **complete** FO3 layout, `"confidence": "documented"`, and a `"note"` naming
  the source and what differs from FNV. Field names for skills must be FO3's (Big Guns, Small Guns,
  Throwing (unused), no Guns/Survival).
- FNV-only records/subrecords that FO3 does not have: list them in a top-level `"fo3_absent"` array of
  strings (`"NPC_:XXXX"`), so the loader can ignore them. (Unknown top-level keys are ignored by the loader.)
- Fallout3.esm observed, not decoded by the FNV layout (subrecord: count, most common sizes):
  PERK DATA 205 (5, 4, 3, 8 bytes); PERK EPFD 39 (4); CREA NIFT 533 (4, 221, 197); VTYP DNAM 65 (1);
  AVIF ANAM 59 (12, 4, 7, 10). Give FO3 layouts for these. For PERK also add, as an `enum` in `types`,
  FO3's **entry point** list (index → name) and FO3's PERK DATA effect-type variants.

## Sources (use these, cite them; do not invent)
1. xEdit `Core/wbDefinitionsFO3.pas` vs `Core/wbDefinitionsFNV.pas` (github.com/TES5Edit/TES5Edit, MPL-2.0).
2. UESP "Fallout3Mod:Mod File Format" pages; GECK wiki "Perk Entry Points" for FO3.

## Acceptance (the lead checks)
- Valid JSON, same keys and type vocabulary as the linked files; loads with the FNV schema loader.
- With it, `fnvtool esm coverage` on Fallout3.esm decodes the five listed subrecords (0 unknown/trailing/error).

## Rules
- Output only the JSON file. Unsure entries: `"confidence": "hypothesis"` plus the reason. No game text.
