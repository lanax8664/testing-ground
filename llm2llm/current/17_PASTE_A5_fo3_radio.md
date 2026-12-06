# Request A5 — FO3 radio system table (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_radio.toml` describing the radio in Fallout 3: stations (Galaxy News Radio, Enclave Radio, Tranquility Lane? no — only real stations; Broken Steel / Mothership Zeta / DLC changes noted), with per station: editor ids of the quest/NPC/activator that hosts it, the radio range and signal/frequency settings (as GMSTs or script constants, EDIDs only), the order and rotation logic of music tracks vs news/DJ segments (how the engine picks the next item: random vs sequence, no-repeat window, which quest stage unlocks which news/segment), whether the station is a SOUN/MUSC/NOTE-driven (`SOUN`, `MUSC`, `QUST` record names) mechanism, and how the Pip-Boy 'Radio' list and the Pip-Boy light interplay (list order, volume, on/off). Add a `[engine]` section with the minimum runtime steps an interpreter must implement to play any station from the records.

## Acceptance (the lead checks)
- Valid TOML. Each EDID named exists in Fallout3.esm (lead greps). The `[engine]` steps are concrete enough to code (numbered, each tied to a record field).

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
