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
  - 12-06 (@GP03): real opening is the default: CG00 runs in the birth cell (Vault101d 00028138, cooked); Vita3K reached stage 22 (boy/girl box, Dr Li talks) at 100 s. Debug vault-exit start: put `ux0:data/fo3-vita/debug-vault-exit.txt` on the card. All CG00-CG04 script functions are registered in NVForever (GetPlayerName = name menu, ShowRaceMenu, ShowSPECIALBookMenuParams -> menu 1074, SetTagSkills, SexChange, MatchRace, AgeRace, SetPCYoung/Toddler, PlayBink, ...). Not yet checked past stage 22 (needs input): name menu (stage 40), race menu (60, closes at once, no face editor), You're SPECIAL book (CG01), G.O.A.T. tags (CG03 dialogue `settagskills 3`).
  - Issues (first run; see below): DLC quests start during chargen (Outcasts "Aiding the Outcasts" alert at 70 s; check their start conditions); 200 quests running at start; HUD (HP/AP/compass) shows in the birth scene; Dr Li drawn as a black silhouette (lighting); CG04 radroach actors already in combat at boot; the first-person rig still loads the 10mm pistol (`start_weapon`) for the baby.
  - 12-06 evening (@VA04): Vita3K with autoinput (scripts/autoinput/fo3_opening.txt) gets through CG00 (Boy/Girl box, name menu, Reflectron, stages 0-100) into CG01 (Baby Steps): stage 10 walk to Dad, 12 reached Dad, 14 Dad leaves the playpen; stops there (no stage 16+ in 2 min: Dad's package/talk after `CG01DadREF.evp` does not move the quest on). SPECIAL book (CG01 40) and G.O.A.T. not reached yet.
  - FIXED 12-06: DLC quest at chargen (DLC02OA1 stage 10 came from a radio line's result script: StartRadioConversation on the disabled DLC02OutcastRadioSignalREF now ignored, fnv-game radio.rs); CG04 radroaches in combat at boot (OnLoad StartCombat on initially disabled actors now ignored, awareness.rs); HUD, crosshair and use prompts hidden while DisablePlayerControls movement is off (CHOICE); FO3 real opening starts with empty hands (Fists), the 10mm only with the debug start. 200 quests running is faithful (FO3 quests carry Start game enabled, e.g. MQ03/MS01).
  - 12-06 night: player size wired (@VA05): CG01 baby 0.32 (low camera verified); CG02 child 0.8 not verified (CG01 stalls at stage 14). Pace scales with size (CHOICE). creator.txt recooked with raceheight lines.
  - Open: all actors black silhouettes in the birth cell (lit fine in CG01's room: lighting of Vault101d, cause not found); baby camera at adult eye height (player.setscale .4 ignored, EYE 118 in nvv-phys); default name "Courier" (FNV's); the Boy/Girl box sometimes answers itself (button 1) without pad input in Vita3K.
  - Test notes: autoinput lines `<when> <button>[ hold_ms]` / `<when> LSTICK x y ms`; `<when>` = process s, `+s` after the new game, `QUEST:stage+s` after a stage. Run with no save on the card (`rm -rf ~/.local/share/Vita3K/Vita3K/ux0/data/fo3-vita/saves/auto`). The system keyboard is skipped under autoinput (TRIANGLE = Done in the name menu and the Reflectron). Owner tip: in Baby Steps, forward alone sticks on the playpen fence: press LEFT 3-4 times on the way, then forward (in the file). Host probe: `nvv-openingprobe <cooked> CG00 <secs> [ref edids]`.
- [ ] Rough release: new game, Capital Wasteland, quests/dialogue/combat on New Vitas systems
Later: performance (GL state cache, batching, multicore), polish.


## Record a playthrough (@VA06)
1. Remove the emulator's save so the game starts fresh: `rm -rf ~/.local/share/Vita3K/Vita3K/ux0/data/fo3-vita/saves/auto`.
2. Run `V3K_RECORD=1 bash scripts/vita3k-run.sh newvitas/out/newvitas.vpk` (no time limit) and play with the pad; in the name menu use the game's own keys (TRIANGLE = Done; the system keyboard stays off while recording).
3. Close the emulator window when done: the recording is copied to `scripts/autoinput/recorded_<date>.txt` (times `+s` from the new game, last quest stage as a comment).
4. Replay: `rm -rf .../saves/auto` again, then `V3K_INPUT=scripts/autoinput/recorded_<date>.txt bash scripts/vita3k-run.sh newvitas/out/newvitas.vpk <secs>`.
5. If a replay drifts, change a line's time to a stage anchor (`CG01:20+3 CROSS`) using the comment beside it.
## Open questions
- Wasteland cooked size vs card budget (FNV comparison pending).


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
- Music 0 markers; ~~loading screens 0 pictures~~ (30 of 68 distinct LSCR pictures, 12-06); ~~no achievements.json~~ (72 from scripts, names CHOICE, 12-06).


## Next session starts here (handoff 12-06 ~18:10)
- App = "FO3 Vita" (FO3V00001), card data ux0:data/fo3-vita/ (separate from New Vitas). Real FO3 opening is the default new game; debug vault-exit start = empty file ux0:data/fo3-vita/debug-vault-exit.txt.
- Device test kit: /mnt/internal-dsk/fo-nv-vita-data/fo3-release/ (fo3-vita.vpk once built from a clean worktree at scratchpad/rel, CHECKLIST.txt); data = fo3cook/cooked (skip _work). game.snap re-cooked after the FO3 script-function fix (redo_gamesnap.log).
- Done today (see LOG.md): FO3 cook + profile, Vita3K boot, opening CG00→, FO3 skills/start kit, music/weather/loading screens/achievements cooks, schema overlay, FO3 function table from the exe (100 % of script calls resolve), ~40 FO3 rule modules/data tables (nvv-game fo3_*.rs, newvitas/data/fo3/), FNV UI leftovers.
- MAY STILL BE RUNNING / resume or redo if not in git log: (1) opening agent: autoinput replay + input RECORDING (V3K_RECORD=1), opening fixes (DLC quests during chargen, HUD in birth scene, baby weapon, roaches), player height as baby/child (SetPCToddler/SetPCYoung → race height → camera); (2) fnvtool `esm xref` script search filling gnr_news/followers/radio_switch/encounters_zones/side_gating from the ESM; (3) helper batch H1–I1 being written into llm2llm/queue/ (move into current/ when written); G2 (DLC start stages) still unanswered in current/.
- Helper loop: answers in ~/Downloads → llm2llm/answers/<id>_r1.<ext> (raw), remove Downloads copies, judge with cheap agents, 11 per run, ids from scripts/next-id.sh, redo misunderstood ones short with real IDs embedded.
