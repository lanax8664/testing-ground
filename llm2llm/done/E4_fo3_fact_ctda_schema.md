# Request E4 - FO3 FACT.DATA and CTDA: field meanings as JSON (re-ask of D3, new id)

Goal: from xEdit's public `wbDefinitionsFO3.pas` (FACT and the wbConditions/CTDA helper), tell us whether Fallout 3 differs from the Fallout New Vegas layout below, and give bit/field names.
Deliverable: ONE file `fo3_actors_delta.json`, format `fnv.schema/1`. Include ONLY entries that differ from what we already have; if none differ, return `{"format":"fnv.schema/1","types":{},"common":{},"records":{}}` plus one line saying so. No Python, no prose files.

## Why the first answers failed (do not repeat)
They assumed FACT.DATA is 2 bytes and made the 2nd flag byte mandatory. Real sizes in Fallout3.esm (measured):
- FACT.DATA: 4 bytes x291, 1 byte x35 (never 2). Everything after byte 0 must be `"optional": true`.
- CTDA: 28 bytes (INFO 42241, PACK 3463, IDLE 1238, QUST 759, TERM 617, ...), 20 bytes (INFO 2148, PACK 122, IDLE 99, QUST 1), 24 bytes (INFO 47, PACK 3, IDLE 2). So run_on and reference are optional tails.

## Real samples (hex, little-endian)
FACT.DATA 4 bytes: `01 01 00 00` = flags1 0x01 (Hidden from PC), flags2 0x01 (Track Crime), 2 unused.
FACT.DATA 1 byte:  `01`.
CTDA 28 bytes (QUST CreatureHits 0x0007E262):
`60 00 00 00 | 00 00 f0 41 | 3a 00 00 00 | 0b 4e 01 00 | 00 00 00 00 | 00 00 00 00 | 00 00 00 00`
= type 0x60, 3 unused, value (float 30.0), function 0x3A (u16) + 2 unused, param1 0x14E0B, param2 0, run_on 0, reference 0.
Decoded flags seen for FACT.DATA flags1/flags2 values: flags1 0..3, flags2 0..3 (values seen: 0,1,2,3).

## Current schema (already decodes all of Fallout3.esm with 0 error; this is the exact JSON shape to use)
FACT.DATA (in `records.FACT.subrecords`):
```json
"DATA": {"name":"Data","type":{"struct":[
 {"name":"flags1","type":{"flags":"u8","bits":{"0":"Hidden from PC","1":"Evil","2":"Special Combat"}}},
 {"name":"flags2","type":{"flags":"u8","bits":{"0":"Track Crime","1":"Allow Sell"}},"optional":true},
 {"name":"unused","type":{"array":"u8","count":2},"optional":true}]},
 "confidence":"documented","note":"xEdit wbDefinitionsFNV.pas FACT"}
```
CTDA is `common.CTDA` = type `Condition` (in top-level `types`): struct of `type` u8, `unused` u8[3], `comparison_value_raw` u32, `function` u16, `unused2` u8[2], `parameter1_raw` u32, `parameter2_raw` u32, `run_on` u32 optional, `reference_raw` u32 optional.

## Output TEMPLATE (2 example rows; add rows only where FO3 differs or a bit name is missing)
```json
{"format":"fnv.schema/1",
 "records":{"FACT":{"subrecords":{"DATA":{"name":"Data","type":{"struct":[
   {"name":"flags1","type":{"flags":"u8","bits":{"0":"Hidden from PC","1":"Evil","2":"Special Combat"}}},
   {"name":"flags2","type":{"flags":"u8","bits":{"0":"Track Crime","1":"Allow Sell"}},"optional":true}]},
   "confidence":"documented","note":"xEdit wbDefinitionsFO3.pas FACT, <what differs>"}}}},
 "types":{"Condition":{"struct":[{"name":"type","type":{"flags":"u8","bits":{"0":"OR","1":"Run On Target","2":"Use Global"}}}]}}}
```
Mark unsure items `"confidence":"hypothesis"`. Names must come from xEdit/GECK, quote the source line in `note`.
