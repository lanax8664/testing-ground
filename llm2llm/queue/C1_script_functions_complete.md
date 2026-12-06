# C1 - FO3 script function table, completion (follow-up to F12)
Project: https://github.com/lanax8664/testing-ground/tree/fo3-vita - FO3 PS Vita port (Rust).
Judged F12: opcodes are now right (221 of 223 shared names equal FNV's `nvforever/schemas/script/functions.json`, 0x1000 + one-based index), but only 254 entries (need >= 450), 222 entries have `in_fnv: null`.
## Task (one deliverable)
Extend `nvforever/schemas/script/fo3_functions.json` (same schema `fo3.script.functions/1`, current file attached by path; keep the existing 254 entries) to every vanilla FO3 condition/script function (xEdit wbDefinitionsFO3.pas wbConditionFunctions, no FOSE). Set `in_fnv`/`fnv_opcode_same` honestly from the FNV table (look the name up case-insensitively; opcodes are in `opcodes[0]`). Sorted by opcode, valid JSON. Output only the JSON file.
Acceptance: jq parses; >= 450 entries; no null `in_fnv`; shared names have FNV's opcode unless noted.
