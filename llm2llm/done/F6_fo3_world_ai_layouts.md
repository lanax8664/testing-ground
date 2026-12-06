# Request F6 — Fallout 3 world/AI/quest record layouts where they differ from New Vegas (one JSON schema file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever
engine (Rust). The engine reads the game's plugin files (ESM) with record layouts loaded from JSON
(`fnv.schema/1`), written for Fallout: New Vegas. Fallout3.esm decodes 97.7 % with them; three
subrecords appear **only** in Fallout 3 and are not decoded at all (the "FO3-only gaps", below).

- Format spec: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-esm/src/schema.rs (doc comment at the top)
- FNV layouts: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/schemas/fnv/ai.json (PACK), https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/schemas/fnv/sky.json (REGN),
  https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/schemas/fnv/gameplay.json (QUST, DIAL, INFO, IDLE), https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/schemas/fnv/world.json (CELL, WRLD, REFR)
- Navmesh reader (hand-written, not schema): https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-nav/src/record.rs

## Your task (one deliverable)
Write `nvforever/schemas/fo3/world.json` in the same `fnv.schema/1` format, containing **only** the
records/subrecords whose Fallout 3 layout or meaning differs from FNV. Must cover:

1. The FO3-only gaps (subrecord: records, sizes seen in Fallout3.esm):
   - `PACK IDLB` — 1 record, 4 bytes
   - `REGN RDMD` — 2 records, 4 bytes (FO3-only region data entry; give its meaning)
   - `NAVI NVER` — 1 record, 4 bytes (navmesh version); also state FO3's NAVM/NAVI `NVER` value(s) and
     whether FO3 NAVM NVTR/NVVX/NVGD/NVEX/NVDP and NAVI NVMI/NVCI have the same byte layout as the linked
     `record.rs` reads (answer in the `note` of a NAVM/NAVI entry; observed FO3 sizes: NVTR multiples of 16,
     NVVX of 12, NAVM DATA 24, NVEX multiples of 10, NVDP of 8, NVMI mostly 32).
2. Then check PACK (PKDT, PSDT, PLDT, PTDT, PKW3…), QUST (DATA, QSDT, QOBJ, QSTA), DIAL, INFO
   (DATA, TRDT), IDLE, CELL (XCLL, DATA), WRLD (MNAM, ONAM, DATA), REGN (RDAT, RDOT, RDWT, RDSD), IMAD, TERM, MESG.

Each differing subrecord: the **complete** FO3 layout, `"confidence": "documented"`, and a `"note"` naming
the source and what differs from FNV. FNV-only subrecords FO3 lacks: list in a top-level `"fo3_absent"`
array (`"PACK:XXXX"`).

## Sources (use these, cite them; do not invent)
1. xEdit `Core/wbDefinitionsFO3.pas` vs `Core/wbDefinitionsFNV.pas` (github.com/TES5Edit/TES5Edit, MPL-2.0).
2. UESP "Fallout3Mod:Mod File Format" pages; GECK wiki for meanings.

## Acceptance (the lead checks)
- Valid JSON, same keys and type vocabulary as the linked files; loads with the FNV schema loader.
- With it, `fnvtool esm coverage` on Fallout3.esm decodes PACK IDLB, REGN RDMD and NAVI NVER (0 unknown).

## Rules
- Output only the JSON file. Unsure entries: `"confidence": "hypothesis"` plus the reason. No game text.
