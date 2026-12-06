# Request A2 — FO3 opening quests CG00–CG04 + MQ01 stage/flow table (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_opening_quests.toml`. For the Fallout 3 quests with editor IDs starting CG00, CG01, CG02, CG03, CG04 (Vault 101 birth/childhood/G.O.A.T./escape) and MQ01 (and, if known, MQ02), list per quest: editor id, display-name-free description in your own words (max 12 words), start-enabled flag, priority, and a `[[quest.stage]]` array: stage index, what it does mechanically (mechanic tags only: `start_quest X`, `set_stage Y N`, `enable_ref <edid>`, `move_player <cell edid>`, `give_item <edid>`, `open_menu <name>`, `set_av <av> <n>`, `complete_quest`, `fail_quest`), the trigger that advances it (script var / condition / dialogue topic EDID / location). Also a top-level `[flow]` list giving the order the player passes the stages from new game to leaving the vault, with the cell EDIDs entered.

## Acceptance (the lead checks)
- Valid TOML (a TOML parser must accept it). Every quest id exists in Fallout3.esm (lead greps the QUST records). Stage numbers monotonic. Flow list contains the 5 CG quests in order. Unknown stage actions listed under `unsure`.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
