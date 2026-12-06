# Request B5 — FO3 loading screens and LSCR condition table (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic (e.g. `nvv-game/src/fo3_combat.rs`, `fo3_karma`-style modules as format models). Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `newvitas/data/fo3/loadscreens.toml`: how the game picks a loading screen (LSCR records: CTDA conditions, location links, weight/random selection, worldspace vs interior), the tip/hint text source (record type and field names only, not the text), minimum display time GMSTs, the progress-bar/animation parameters, and a table listing LSCR editor IDs grouped by use (generic, per-worldspace, DLC-specific, startup/vault intro) with their FormIDs where decodable. Data from Fallout3.esm structure; if unsure mark unsure.

## Acceptance (the lead checks)
- Parses as TOML; at least 80% of listed LSCR FormIDs exist in Fallout3.esm (lead checks with `fnvtool esm`).

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
