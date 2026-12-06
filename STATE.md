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
- [x] Cook finishes all 47 steps (12-06, 37 min, 8.4 GB, 0 failed models; achievements left out)
- [x] Game profile in the Vita app (@GP02, cooked game.txt)
- [x] Debug start at the Vault 101 exit (12-06: Vita3K, CG04 200 → MQ01 10, 30 FPS, 7317 actors)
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
4. Vita build + emulator work (12-06): `NVV_VITA_LTO=thin NVV_VITA_CGU=16 bash newvitas/build-vpk.sh` (fat LTO default needs ~7 GB free) then `bash scripts/vita3k-run.sh` (logs in /tmp/vita3k-run/).
5. Then: game profile in the Vita app — `grep -rln "Goodsprings\|FalloutNV.esm\|VCG01\|WastelandNV\|0x000DA726" newvitas/src newvitas/crates` (38 files); Vita build (vitaSDK `/usr/local/vitasdk`, see `vita-env.sh`); Vita3K `~/tools/vita3k/Vita3K-x86_64.AppImage`.
5. Helper requests @HR01–@HR03 are with the owner; answers will arrive in `llm2llm/answers/`.
6. GitLab (`origin`) refuses the key until the owner adds `~/.ssh/fo3-vita.pub`; then `scripts/push.sh`.
7. Data disk must be mounted (`sudo mount /dev/nvme1n1 /mnt/internal-dsk`, owner) after a reboot.

## FO3 engine differences to act on (from F3)
(F3 answer: llm2llm/answers/F3_r1.md; mod-sourced claims unverified, check against exe/ESM.)
- Disable FNV-only runtime paths for FO3 (not just menus): Hardcore -> src/gameloot.rs, src/gamestatus.rs, nvv-game/src/settings.rs
- Faction reputation (REPU) off; Karma stays -> src/gamecrime.rs, src/gamegeneral.rs
- Caravan (CCRD/CDCK) off -> src/gamecaravan.rs; casinos (CSNO/CHIP) off -> src/gamecasino.rs
- Companion wheel off; FO3 commands go through dialogue -> src/gamewheel.rs
- Weapon mods (IMOD) and alt-ammo (AMEF) off -> src/gamemods.rs, src/gamecombat.rs, src/gameitems.rs
- Challenges (CHAL) off -> src/gameachievements.rs
- Armour is DR (percentage), no DT -> src/gamecombat.rs (damage resolution; F9 will give formulas)
- Level cap 20 (30 with Broken Steel), perk EVERY level, skill pts 10+INT (Educated +3) -> use nvv-game/src/fo3_progression.rs (adopted); wire into src/gamechargen.rs / gamestatus.rs
- Combat skills Small Guns/Big Guns/Energy/Melee/Unarmed (not Guns/Explosives) -> src/gamecombat.rs, src/gamechargen.rs (see F7)
- Old FO3 spread/aim model, no ADS (FNV ADS/controller path off) -> src/gamecombat.rs
- Bobbleheads (SPECIAL/skill permanent bonus) are script-driven data; no engine change expected
- Pip-Boy 3000 green default colour, no DT/REPU/mod pages -> nvv-game/src/pipboy.rs, src/gameterm.rs
- VATS: fVATSDistanceFactor exists in FO3, not FNV; AP 65+2*AG (FNV 3*AG) -> src/gamecombat.rs
- Sneak/detection uses older formula (no level/armour penalties) -> src/gameai.rs
- Doubtful claims: "Pip-Boy 3000A" for FNV and amber default (FNV is Pip-Boy 3000, green->amber is unverified); many rows cite wiki/fandom, not exe, so mark all as UNSURE until read from the exe or GMSTs.

## Vita3K FO3 run 12-06 (first boot) — issues
Card: `~/.local/share/Vita3K/Vita3K/ux0/data/newvitas/cooked` → symlink to fo3cook/cooked (old FNV data in cooked.fnv-old). Run: `V3K_SHOTS="60 75" bash scripts/vita3k-run.sh newvitas/out/newvitas.vpk 90` (log + shots in /tmp/vita3k-run/).
- FIXED 12-06: level-up + Pip-Boy skills = FO3's 13 (fo3_skills), 15 pts at INT 5 (iLevelUpSkillPointsBase 11), perk every level; values 15 = 2+2*5+ceil(5/2) (Player NPC_ SPECIAL all 5), Melee/Speech 17 = Vault suit EnchClothingVaultSuitNormal +2 (data). Start kit: 10mm pistol in hand + 36 Ammo10mm + VaultSuit101 worn (CG04 lines, CHOICE).
- Empty popup ~60 s: not reproduced on the 12-06 rerun; no app menu/IME/trophy dialog logged then. The first run had Vita3K font errors (initialize_codepage, no firmware font) at that moment and an 8 s app stall = a Vita3K-drawn overlay (likely its own menu/key press) with no fonts installed, not the app. Install the Vita3K firmware font package if it recurs.
- Music 0 markers; loading screens 0 pictures; no achievements.json.
