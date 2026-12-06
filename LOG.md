# LOG (@IX05) — one line per step, newest last
- 12-06 fork set up: New Vitas + NVForever folded in; Linux cooker built (capped); FO3 load order + @GP01; coverage 97.7 %; cook steps 1–13 pass on FO3; @HR01–@HR03 written; index system @IX01/@IX02; rules @IX03.
- 12-06 FO3 cook: all 47 steps pass (old-clone binary), 8.4 GB in fo3cook/cooked; achievements left out.
- 12-06 judged F1 (rejected, off-by-one opcodes; F12 queued), F3 (adopted notes in STATE.md), F8 (adopted fo3_progression.rs, tests pass); requests moved to llm2llm/done/.
- 12-06 @GP02 runtime game profile (nvv-cooked::game_profile, game.txt written by nvv-cooker, read at boot): app/fos/pipboy/worlds use the current game's main world + load order; FO3 new game = debug start at the Vault 101 exit (Vault101CaveDoorExterior + offset, Pip-Boy, SetStage CG04 200); fo3cook/cooked/game.txt = fo3.
- 12-06 judged F7, F9 (adopted as fo3_actor_values.rs, fo3_combat.rs), F10 (menus.toml), F11 (partial worlds.toml; A1 queued); moved to llm2llm/done/.
- 12-06 idx.sh: request files may move between llm2llm folders (current/done/queue/cycleN) without breaking the index.
- 12-06 judged F4 (adopted), F5, F6 (partly; CLAS.ATTR/FACT.DATA/CTDA dropped -> queue/B2): schemas/fo3/{objects,actors,world}.json; composed fnv+fo3 coverage 97.66% -> 97.97%; fo3 deltas need a subrecord-level overlay loader (Schema::merge_str rejects duplicate records).
- 12-06 judged A3 (fo3_karma.rs) + A10 (fo3_rest.rs, patched Well Rested 6h/8h) adopted; F12 partly (fo3_functions.json, opcodes agree with FNV, 254 entries) -> queue/C1.
- 12-06 judged A1,A5-A9 adopted (data/fo3/{worlds,radio,pipboy_layout,hud,workbench,bobbleheads}.toml; IDs verified vs ESM inventories), A2 weak -> queue/B12, A4 rejected (4/108 pairs) -> queue/B11.
