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

## Next session starts here (handoff 12-06)
1. FO3 cook was running from the OLD clone (`/home/lana/edits/projects/newvitas/newvitas/target/release/nvv-cooker`), at step 37/47 (dialogue). Log: `/mnt/internal-dsk/fo-nv-vita-data/fo3cook/cook3.log`; output `…/fo3cook/cooked` (finished steps are kept, a re-run goes on from the first unfinished one).
2. Build in THIS repo (old clone is obsolete; delete it once the cook is done):
   `cd newvitas && CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_LTO=false bash ../scripts/capped.sh cargo build --release -p nvv-cooker -p nvv-cook -p nvv-actors -p nvv-dialogue -p nvv-music -p nvv-navcook` (host tools only; the env overrides make it multi-core; the Vita build keeps the repo profile). fnvtool: `cd nvforever && CARGO_TARGET_DIR=../newvitas/target bash ../scripts/capped.sh cargo build --release -p fnvtool`.
3. Re-run the cook: `bash scripts/capped.sh newvitas/target/release/nvv-cooker --game "/mnt/internal-dsk/SteamLibrary/steamapps/common/Fallout 3 goty" --out /mnt/internal-dsk/fo-nv-vita-data/fo3cook/cooked --no-copy`. Each failure is usually an FNV editor ID/form ID: move it into the game profile (@GP01, `{placeholder}` in `newvitas/crates/nvv-cooker/src/steps.txt`).
4. Then: game profile in the Vita app — `grep -rln "Goodsprings\|FalloutNV.esm\|VCG01\|WastelandNV\|0x000DA726" newvitas/src newvitas/crates` (38 files); Vita build (vitaSDK `/usr/local/vitasdk`, see `vita-env.sh`); Vita3K `~/tools/vita3k/Vita3K-x86_64.AppImage`.
5. Helper requests @HR01–@HR03 are with the owner; answers will arrive in `llm2llm/answers/`.
6. GitLab (`origin`) refuses the key until the owner adds `~/.ssh/fo3-vita.pub`; then `scripts/push.sh`.
7. Data disk must be mounted (`sudo mount /dev/nvme1n1 /mnt/internal-dsk`, owner) after a reboot.
