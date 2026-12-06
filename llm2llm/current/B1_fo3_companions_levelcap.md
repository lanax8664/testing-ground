# Request B1 — FO3 companions (Dogmeat, followers) + Broken Steel level cap rules (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_companions.toml`: (1) the FO3 follower system: max followers, which NPC/creature editor IDs are companions (Dogmeat/Canine variants, Charon, Fawkes, Clover, Jericho, Sergeant RL-3, Butch? only the real ones), the faction EDIDs used (CurrentFollowerFaction), the package/AI behaviours (follow distance, wait, combat style, fast-travel with player, teleport-to-player rules), the commands in dialogue as mechanic tags, how companions die/revive, perks that affect them (Animal Friend etc.), karma restrictions for hiring (Charon/Jericho/Clover/Fawkes conditions as Good/Evil thresholds). (2) `[levelcap]` table: base cap 20, Broken Steel cap 30, GMSTs/globals involved (EDIDs), the perk-per-level schedule, XP formula changes if any. Do NOT cover the generic progression formulas (done) or the perk list (A4).

## Acceptance (the lead checks)
- Valid TOML. Every EDID exists in Fallout3.esm or Broken Steel (lead greps). Faction + package EDIDs per companion, max-followers value stated.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
