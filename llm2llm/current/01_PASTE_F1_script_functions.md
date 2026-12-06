# Request F1 — Fallout 3 script function table (one JSON file)

## Project (context only)
Code (read it freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` is the Vita app + cooker, `nvforever/` the game logic (`nvforever/schemas/` = record and script tables).
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever code
(Rust, GPL-3). NVForever runs the game's compiled scripts (bytecode) with a table of script
functions taken from Fallout: New Vegas. Fallout 3 uses the same bytecode format; its function
opcodes are almost all shared with FNV, but FNV added functions and a few differ.

## Your task (one deliverable)
Write `schemas/script/fo3_functions.json`: every **vanilla Fallout 3** script/condition function
(no FOSE functions), one entry each:

```json
{ "format": "fo3.script.functions/1",
  "sources": ["…every source you used, with version…"],
  "functions": [
    { "opcode": "0x1000", "name": "GetDistance", "alias": null, "params": ["ObjectReference"],
      "returns": "float", "in_fnv": true, "fnv_opcode_same": true, "note": "" }
  ] }
```

- `opcode`: the function's opcode as hex (functions are `0x1000 + index`).
- `params`: the parameter types in order, using xEdit's names (ObjectReference, Integer, Float,
  ActorValue, Quest, Faction, InventoryObject, …); optional parameters end in `?`.
- `in_fnv` / `fnv_opcode_same`: whether Fallout: New Vegas has the same function, and at the same opcode.
- Include FO3 functions FNV removed or renumbered, and mark them clearly.

## Sources (use these, cite them; do not invent)
1. xEdit `Core/wbDefinitionsFO3.pas` (MPL-2.0): the `wbCTDAFunctions` table — index, name, parameter types.
   Compare with `wbDefinitionsFNV.pas` for `in_fnv` / `fnv_opcode_same`.
2. GECK wiki "Category:Functions (FO3)" / function pages for return types and console-only commands.
3. UESP Fallout 3 mod pages where 1 and 2 disagree (note the disagreement in `note`).

## Rules
- Output only the JSON file, valid, UTF-8, sorted by opcode.
- No game text, no guessed opcodes: if a value is not in a source, set it to null and say so in `note`.
