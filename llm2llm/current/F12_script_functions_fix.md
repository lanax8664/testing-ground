# F12 - FO3 script function table, corrected (follow-up to F1)
Project: https://github.com/lanax8664/testing-ground/tree/fo3-vita - Fallout 3 (GOTY) PS Vita port (Rust, New Vitas / NVForever).
FNV's function table is `nvforever/schemas/script/functions.json` (schema `fnv.script.functions/1`; entries have `name`, `opcodes` e.g. ["0x1001"], `family`, `categories` incl. "Functions (FO3)").

## Problem with your first answer (F1)
Your file had 237 entries; every opcode that also exists in the FNV table is exactly 1 lower than FNV's (e.g. GetDistance you 0x1000, FNV 0x1001, GetPos 0x1005 vs 0x1006), yet you set `fnv_opcode_same: true`. Function opcodes are `0x1000 + condition-function index`, and the first index is 1 (index 0 unused), so GetDistance = 0x1001. Also the FNV table lists ~476 FO3 functions; you had 237 and 31 of your names are not in it (mostly Oblivion leftovers).

## Task (one deliverable)
Write `schemas/script/fo3_functions.json`, same schema as before (`fo3.script.functions/1`, sorted by opcode, valid JSON), every vanilla FO3 script/condition function (no FOSE), with:
- opcode = 0x1000 + condition index (check against the FNV table: the shared functions must give the same opcode as FNV unless a source says otherwise);
- `in_fnv`, `fnv_opcode_same` computed honestly against the FNV table;
- sources: xEdit wbDefinitionsFO3.pas condition-function table (https://github.com/TES5Edit/TES5Edit) and GECK wiki "Functions (FO3)"; unknown value -> null + note.
Acceptance: `jq` parses; >= 450 entries; for names in both games the opcodes match FNV's unless noted.
Output only the JSON file.
