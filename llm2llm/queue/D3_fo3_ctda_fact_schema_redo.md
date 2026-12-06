# Request D3 — FO3 FACT.DATA and CTDA schema entries, third attempt (one JSON file)

## Project (context only)
We port **Fallout 3 (GOTY)** to the PS Vita on the NVForever engine (Rust). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — record tables live in `nvforever/schemas/` (`fnv.schema/1`, spec: `nvforever/crates/fnv-esm/src/schema.rs`). FO3 overlays are in `nvforever/schemas/fo3/` and are merged over `schemas/fnv/` (a record's subrecords replace the FNV ones of the same name; `types` and `common` entries likewise).

## Why (measured on the real Fallout3.esm, baseline: 97.97 %, 0 trailing, 0 error)
Your answer B2 was tested piece by piece:
- `CLAS.ATTR` as `array u8 x7`: no change (already decodes). Drop it.
- `FACT.DATA` as struct `flags_1 u8, flags_2 u8, unused[2] optional`: **+35 errors**. Real sizes in Fallout3.esm FACT.DATA: **4 bytes x291, 1 byte x35** (not 2 bytes). A 1-byte payload fails because `flags_2` is mandatory.
- `common.CTDA` as `Fo3Condition` (u8 type, 3 unused bytes, u32 value, u32 function, u32 p1, u32 p2, optional u32 run_on, optional formid reference): **+2422 errors**. Real sizes: **28 bytes** (INFO 42241, PACK 3463, IDLE 1238, QUST 759, TERM 617, CPTH 375, PERK 107, ...), **20 bytes** (INFO 2148, PACK 122, IDLE 99, QUST 1) and **24 bytes** (INFO 47, PACK 3, IDLE 2). The FNV `Condition` type already decodes the FO3 data without error (baseline), so the error is in how your struct declares optional tails/typing.

## Your task (one deliverable)
Write ONE JSON file `fo3_actors_delta.json` (format `fnv.schema/1`) that, merged into `nvforever/schemas/fo3/actors.json`, gives:
1. `FACT.DATA`: flags byte 1 (Hidden from PC, Evil, Special Combat), flags byte 2 (Track Crime, Allow Sell), then 2 unused bytes, with everything after the first byte `optional` so that 1-, 2- and 4-byte payloads all decode with 0 trailing and 0 error. Look at how the FNV schema (`nvforever/schemas/fnv/*.json`) declares `optional` and flags so you use exactly the same syntax.
2. `common.CTDA` only if you can show it differs usefully from the FNV one (FO3: type u8 flags, 3 unused, value, function, 2 params, run-on, reference; sizes 20/24/28). If the FNV `Condition` already covers it, return no CTDA entry and say so in one line.
Do not include CLAS.

## Acceptance (the lead checks)
`fnvtool esm coverage --schema nvforever/schemas/fo3 Fallout3.esm` after merge: unknown 53448, trailing 0, error 0, and `pairs_fully_decoded` > 981 (FACT.DATA newly decoded).

## Rules
JSON only, no Python, no prose files. Mark unsure items with a `"confidence": "hypothesis"` field. No game dialogue/book text.
