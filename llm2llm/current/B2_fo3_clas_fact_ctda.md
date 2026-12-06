# Request B2 — FO3 CLAS ATTR, FACT DATA and CTDA schema entries, redone (one JSON file)

## Project (context only)
Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `nvforever/` is the game logic, `nvforever/schemas/` the record tables (`fnv.schema/1`, spec: https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-esm/src/schema.rs).
We port **Fallout 3 (GOTY)** to the PS Vita on the NVForever engine. FO3 overlays live in `nvforever/schemas/fo3/` and are merged over `schemas/fnv/` (a record's subrecords replace the FNV ones of the same name).

## Why
Your earlier answers (F5, F6) were adopted except three entries that made `fnvtool esm coverage` on Fallout3.esm worse:
- `CLAS.ATTR` modelled as one `u8`: 53 subrecords now "trailing" (the real subrecord is longer than 1 byte in Fallout3.esm; FNV's `Attributes7` = 7 bytes decoded fine, so check the real size).
- `FACT.DATA` as a 4-byte struct: 35 records now "error" (Fallout3.esm has FACT DATA of 2 bytes in some records; make trailing fields `optional` or use a union by size).
- `common.CTDA` (`Fo3Condition`): 2422 errors (INFO/PACK/IDLE/QUST). Observed FO3 CTDA is 28 bytes (older records 24?) — use a size `union` or `optional` tail fields; keep the FNV layout when it decodes.

## Your task (one deliverable)
Write `nvforever/schemas/fo3/fixes.json` (`fnv.schema/1`): corrected `CLAS` (ATTR only), `FACT` (DATA only) under `records` and `CTDA` under `common` (plus any `types`). Acceptance: no unknown/trailing/error for these pairs on Fallout3.esm (lead runs the coverage). Sources: xEdit `wbDefinitionsFO3.pas`, UESP FO3 mod file format; cite in `note`. Anything unsure: `"confidence": "hypothesis"`. Output only the JSON file, no game text.
