# Request F4 — Fallout 3 item record layouts where they differ from New Vegas (one JSON schema file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust). The engine reads the game's plugin files (ESM) with record layouts loaded from JSON
(`fnv.schema/1`). Those layouts are Fallout: New Vegas's. Fallout3.esm decodes 97.7 % with them, but
a subrecord can decode "fine" and still mean something else (FNV added fields, shortened or reordered
some). We need a Fallout 3 overlay for the **item** records.

- Format spec: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-esm/src/schema.rs (doc comment at the top)
- FNV layouts to compare against: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/schemas/fnv/objects.json and https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/schemas/fnv/combat.json
- Shared types: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/schemas/fnv/common.json

## Your task (one deliverable)
Write `nvforever/schemas/fo3/objects.json` in the same `fnv.schema/1` format, containing **only** the
records/subrecords whose Fallout 3 layout differs from the FNV file (field missing, added, other size,
other order, other enum/flag values). Records to check: WEAP, AMMO, ARMO, ARMA, ALCH, INGR, MISC, BOOK,
KEYM, NOTE, PROJ, EXPL, ENCH, MGEF.

- Each differing subrecord: the **complete** FO3 layout (not a patch), `"confidence": "documented"`,
  and a `"note"` naming the source and saying in a few words what differs from FNV.
- Known hints to verify, not to trust: FO3 WEAP DNAM/CRDT are shorter (no mod slots, no ammo-type list,
  no FNV-added fields); FO3 has no weapon mods (WEAP MOD/WNM*/WMI*), AMMO has no FNV-only DAT2/ONAM/QNAM/
  RCIL; ARMO DATA/DNAM: FO3 uses Damage **Resistance** (DR), FNV Damage **Threshold** (DT).
- Fallout3.esm observed: `INGR DATA` 4 bytes and `INGR ENIT` 8 bytes (1 record) are not decoded by the FNV
  layout: include INGR.

## Sources (use these, cite them; do not invent)
1. xEdit `Core/wbDefinitionsFO3.pas` vs `Core/wbDefinitionsFNV.pas` (github.com/TES5Edit/TES5Edit, MPL-2.0).
2. UESP "Fallout3Mod:Mod File Format" pages, GECK wiki where xEdit is unclear (say so in `note`).

## Acceptance (the lead checks)
- Valid JSON, loads with the FNV schema loader (same keys and type vocabulary as the linked files).
- With it, `fnvtool esm coverage` on Fallout3.esm shows no new unknown/trailing/error for these records.

## Rules
- Output only the JSON file. Only layouts from the sources; anything unsure gets `"confidence": "hypothesis"` and the reason.
- No game text.
