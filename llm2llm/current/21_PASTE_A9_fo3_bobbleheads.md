# Request A9 — FO3 bobbleheads and skill books effects table (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_bobbleheads.toml`: the 20 Fallout 3 bobbleheads (7 S.P.E.C.I.A.L., 13 skills) as `[[item]]` with item editor id, pickup flag/global variable EDID where the ESM tracks collection, the exact effect (actor value, delta, permanent), how the effect is applied (script on use vs ingestible with ENCH — name the EDIDs), world location cell EDID where known. Also the 13 skill books series (one `[[book]]` per skill: item EDID pattern, skill raised, amount, how the skill-book effect is applied (script/ENCH), and the Comprehension perk modifier). Editor IDs and numbers only; no book text.

## Acceptance (the lead checks)
- Valid TOML. 20 bobbleheads + 13 skill series present. EDIDs exist in Fallout3.esm (lead greps). Effects magnitude cross-checkable with ESM ENCH/SPEL records.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
