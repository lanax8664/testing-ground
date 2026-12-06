# STATE (@IX04) — 2026-12-06

## Where we are
- Repo = New Vitas fork + NVForever folded in. Linux cooker works (`newvitas/target/release/nvv-cooker --game "<FO3 dir>" --out <dir> --no-copy`).
- FO3 records: 97.7 % decode with the FNV layout; only 3 FO3-only gaps (`fnvtool esm coverage`).
- FO3 cook: steps 1–13 pass (logic, snapshot, Wasteland 16 641 cells, add-on worlds, interiors, actors, weapons…); step 14+ running. Wasteland cells = 3.1 GB: check vs FNV size.
- Game profile started: @GP01 (cook side: main world, LOD folder; `{pistol}` in cook steps).
- Helper requests @HR01–@HR03 ready in `llm2llm/current/`.
- GitLab push waits for the owner to add `~/.ssh/fo3-vita.pub`; GitHub mirror is live.

## Timeline to the rough release (tick as done)
Day 1
- [x] Linux cooker builds + runs on FO3
- [x] Record coverage FO3 vs FNV layout
- [ ] Cook finishes all 47 steps (fix FNV hard-codes as they fail)
- [ ] Game profile in the Vita app (@GP): start world/cell, master, FNV-only systems off for FO3 (38 files hard-code FNV)
- [ ] Debug start at the Vault 101 exit (from @HR02)
Day 2
- [ ] Adopt @HR01 (script functions) + @HR03 (engine differences); FO3 script scan on the PC
- [ ] Vita build (vitaSDK at /usr/local/vitasdk) with FO3 data → Vita3K → device: walk Vault 101 + Megaton
Day 3–4
- [ ] Opening (birth → G.O.A.T. → escape) + main quest start working
- [ ] Rough release: new game, Capital Wasteland, quests/dialogue/combat on New Vitas systems
Later: performance (GL state cache, batching, multicore), polish.

## Open questions
- Wasteland cooked size vs card budget (FNV comparison pending).
