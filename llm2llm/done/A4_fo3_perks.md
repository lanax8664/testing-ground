# Request A4 — FO3 perk table with entry points (TOML)

## Project (context only)
We are porting **Fallout 3 (GOTY)** to the PS Vita on top of the open-source New Vitas / NVForever engine (Rust, written for Fallout: New Vegas). Code (read freely): https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` = Vita app + cooker, `nvforever/` = game logic. Behaviour must match the original FO3 exe/ESM; we only need the data and rules, not new design.

## Your task (one deliverable)
Write `fo3_perks.toml`: every vanilla Fallout 3 perk (base game + the five add-ons, tagged `source`) as `[[perk]]` with: editor id, `ranks`, `level_req`, required skill (name + value) / S.P.E.C.I.A.L. / karma / sex requirements as fields, `kind` (`perk`, `trait_like`, `karma_perk`, `quest_reward`, `companion`, `broken_steel`), and the mechanical effect as a list of entry-point tags in xEdit terms (e.g. `Mod Weapon Damage x1.1`, `Mod Skill +10 Lockpick`, `Mod Incoming Damage`, `Add Leveled List`, `Set Actor Value`) with magnitude per rank. No flavour text. Do NOT include the PERK record binary layout (that is request F5).

## Acceptance (the lead checks)
- Valid TOML. Perk editor IDs exist in Fallout3.esm/add-on ESMs (lead greps PERK records). Count of base-game perks matches the ESM's PERK record count within a few (explain differences in a comment). Level-up perk every level (cap 20 base, 30 with Broken Steel) noted in a `[meta]` table.

## Rules
- Rust (std only, no unsafe, no deps) or TOML/JSON as stated; no Python. Output only the one deliverable file. Mark anything unsure with `// UNSURE: reason` (or `"unsure"` field). Cite the source per block (GECK wiki, UESP, xEdit wbDefinitionsFO3.pas, Fallout3.esm editor IDs). No dialogue/book text: editor IDs, form IDs, numbers and short mechanic descriptions only.
