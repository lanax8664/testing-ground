# handoff.md — fnv-vita (Fallout: New Vegas → PS Vita), state 2026-11-29

For an LLM taking over. Read this, then `INDEX.md` (pointer map), then `docu-fo-nv-vita.md` **[D-00]** (governing principle). History of every step: `context-fo-nv-vita.md` (changelog `[c-NNN]`, newest at the bottom).

## 1. Goal and the one rule that matters
Own Rust **1:1 engine** that fully runs FNV **and FO3** on the owner's PCH-2000 Vita from the owner's own game files (private hobby; nothing redistributed). Ideally one engine for both; where the games differ a per-game fork is fine as long as everything the games share exactly is reused (owner, 2026-11-29).
**[D-00] We build generic interpreters fed by the original data, never hand-made content.** Records, compiled scripts, the exe's command table, menus, fonts, animations, sounds must run by default. Behaviour = the original, **bugs included**; fixes later via known fix mods (switchable). nv-rs (`ref/nv-rs`, github.com/slaterain/nv-rs: a function-by-function Rust translation of FalloutNV.exe 1.4.0.525) is the semantic reference — read it, don't run its emulated memory model (impossible on the Vita). Same path later for FO3. **Performance is on hold** until the game runs.

## 2. Owner's standing rules (keep them)
- Rust + Bash only. A *little* perl is OK for setup; TOML/YAML config OK; no Python anywhere (check C-05). Vita runtime = Rust only; a few native libs OK in PC tools (meshopt).
- **Never modify the game installs** (`<steam-library>/Fallout New Vegas/Data`, FO3 `…/Fallout 3 goty/Data`; checks C-01/C-01b).
- Delegate big code/research to the helper LLMs (GPT-6, Gemini, Grok, DeepSeek) through `llm2llm/`; check **GPT's code first**; judge every answer **on the real data**, not on how it reads.
- Tight token budget: be brief, no endless tuning, one measurement per experiment.
- Mods only for testing, marked non-release (`RELEASE_STRIP.md`).
- **Swap list** `fnv-vita/tools/fnv-bake/swaps.txt` (heavy models such as motorcycles → low-poly game meshes like barrels/tires): the only static performance shortcut allowed for now ([D-00] point 8). Keep it, extend it by one line per model.
- **Kernel plugins on the Vita only with the owner present** (udcd_uvc 1.7 hung the boot on 2026-11-29; recovery = hold L at power-on, edit `ur0:tai/config.txt` in VitaShell). The active taiHEN config is **`ur0:tai/config.txt`**.
- Share useful workflow findings with the sibling project "thunder" in `mitchel-thunder-chat.md` (symlink); mention it in the next debrief.

## 3. Layout
- `fnv-vita/` — Rust workspace. `crates/game` (pure Rust, std only, Vita + PC tests): `vm.rs` (SCDA statement VM), `expr.rs` (CExpression evaluator), `forms.rs` (form store), `conditions.rs`, `dialogue.rs`, `quests.rs`, `inventory.rs`. `crates/{nif,vpak,collide,cells}`. `tools/fnv-bake` (PC baker, many subcommands). `apps/vita-house` (the Vita app; built with cargo-vita, excluded from the workspace).
- `llm2llm/` — helper rounds 1–30 (`roundNN/{question,answers,attachments}`, `reconcile.md` with per-helper scores), `current/` = open requests, `parked-perf/` = performance questions on hold. README has the conventions.
- `scripts/` — `check.sh` (run `bash scripts/check.sh quick` after every change; must say ALL PASS), `vita_house.sh` (build / usb copy / usblog), `vita_remote.sh` (Wi-Fi via vitacompanion), `chat_seen.sh`, `archive_shots.sh`, `llm_extract.sh`.
- `logs/` (not in git): bake outputs `logs/bake/*` (packs + sidecars), device logs `logs/device_v*.txt`. `archive-of-development/` (not in git): screenshots, backups, retired code (`retired-2026-11-29/`). `ref/` (not in git): nv-rs, fnv_decomp. `mods-test/` (not in git).

## 4. How to build, test, deploy
- Baker: `cd fnv-vita && cargo build --release -p fnv-bake`; run from anywhere (default paths are CARGO_MANIFEST_DIR-based). `D=".../Fallout New Vegas/Data"`.
- Game crate tests: `cargo test -p game` (32 pass).
- Real-data harnesses (PC, owner's ESM): `fnv-bake --data "$D" opcode-scan` (frames all 11 108 compiled scripts, evaluates IF/ELSEIF), `talk <NPC EDID>` (walks a conversation; `FNV_STAGES="VCG01=10"`, `FNV_TALK_TEXT=1` prints text locally only), `dialogue <NPC>`, `quests` (`FNV_QUESTS=VCG01,VCG02`), `items <Cell>`, `forms`, `forms-split`, `sound-scan`, `cmdtable` (reads FalloutNV.exe), `dump-rec EDID[,…]` / `dump-rec npc-info:<NPC>` (structure only, text as length), `bake <Cell>`, `bake-ext` (`FNV_EXT_CELL="-18,0" --chunk 2048`).
- Vita app: `bash scripts/vita_house.sh build` (fails loudly now), then with ux0 mounted over USB (VitaShell) `VER=N bash scripts/vita_house.sh usb` (copies vpk/fnvhouse_vN.vpk + packs/sidecars). Logs: `ux0:data/fnvhouse/log.txt` (appends; a panic hook writes `PANIC: …`). Autopilot: `ux0:data/fnvhouse/autopilot.txt` (currently renamed `autopilot.off` for manual tests).
- **Owner test path:** `VITA_IP=<vita-ip> VER=N bash scripts/vita_remote.sh vpk` → ux0:vpk/fnvhouse_vN.vpk, owner installs + reports (USB alt: Vita shows up as /dev/sdX, mount it yourself).
- Vita over Wi-Fi: IP <vita-ip> (`logs/vita_ip.txt`), vitacompanion FTP 1337 / commands 1338; take the token `~/edits/projects/open-thunder/vita.lock` (scripts do it). Keep the screen on during runs; no FTP traffic during a run.

## 5. State (what works)
- **Device (v43 on the Vita, confirmed by the owner: NPC voices loud and clear through the 8-channel 24 kHz mixer; dialogue prompts):** Doc Mitchell's house, Goodsprings store/saloon, 3 streamed Goodsprings exterior cells; textured statics with LOD, collision/walking, doors, baked lighting, fog toggle; NPCs Doc/Chet/Sunny in bind pose; look-at prompt, CROSS talk/pick up, START-tap inventory, dialogue panel with our 5×7 font. 33–59 fps outdoors (perf on hold).
- **MILESTONE: Doc's opening quest VCG01 advances on the PC from the original data (`fnv-bake --out logs/bake questrun VCG01`).**
- **Generic systems on the PC (verified on the real ESM):** form store (all 72 910 records), script VM (100 % of scripts frame; SCRO indices are **1-based**), expression evaluator (95.7 % of IF/ELSEIF evaluate with a zero stub; float→int truncates like `_ftol2_sse`), VM↔expr wiring, **command table from the owner's exe** (640 commands, 250 condition-capable; `logs/bake/cmdtable.ct1`), dialogue flow (GREETING 0xC8 start, DIAL DATA flag 0x02 = top-level), quest log, items sidecar.
- Scaffolding to be replaced by generic versions (see [D-00] point 7): per-NPC `.dialogue`, `.items`, `quests.qst`, `.npcs` sidecars, the 5×7 font, Gemini's hand-patched UI.

## 6. Open work (in order) — owner 2026-12-03: "you choose the order, finish into fully working order, speed up"
- **Now (c-342, 12-06):** v123 built (freeze-hunt log lines). Integrated S1/S4/S10/T4/S8-baker/T3 (unwired). Parked: S5, S7, P1, Q4, Q5, Q6. Open requests: llm2llm/current (10). New Vitas: device-only comparison (needs extra memory; owner copying its data with cp -r).
- **Rendering budget (owner 12-05, c-329):** all world shadows baked into vertex lighting (S8, ONE fixed sun position; day/night = colour blend from WTHR NAM0 × CLMT times, S10); runtime shadows only for the 1–2 closest actors, blob/lightest (S9); no heavy runtime effects — logic + ~10 streamed cells already use the budget.
- **FPS floor (owner 12-05):** busy big places ≥ 35 fps average, never below 28 (at 166/83). Measure the frame log at the Strip/Freeside as soon as the store loader works.
- **Scene tricks approved (owner 12-05):** all of them — requests S4, S8–S10, T1–T5 (fade distances, rooms/portals, low-process AI, upload budget, render scale).
- **Data layout (c-325):** moving to the shared asset store (owner approved): R1–R3 out; loader switch next; one full re-bake once it works.
- **Now (c-322):** rounds M+N integrated (reconcile in llm2llm/round88, round89); ready to paste: P1–P2 (terminal menu view, pick-rebake) + Q1–Q6 (hair exe chain, combat test, UI fixes, spawn settling, name keyboard wiring, map view); O1–O3 out with helpers; N1–N4 ready in llm2llm/current (L5/L6 re-requests as whole functions, hair attach rule from the exe, fast-travel destination rule). Outdoors NPCs/doors/items/containers/activators all come from the 3x3 ring (c-309/c-314/c-315). Test on Vita3K (folder ~/tools/vita3k is read-only to stop its self-updater); device only at checkpoints, card sync paused (16/73).
- **c-312 hair: see context c-312 (pose-space mismatch traced, not fixed yet; N3).** 
- **c-306 owner device reports (v115–v119), do generically, not per town:** (a) hair/beards/eyes sit slightly behind the face (hidden inside it) on most NPCs: actors.rs head-part attach (c-157/c-275 path, fallback = identity rotation) + FaceGen morphs (FGGS on head, hair, beard, eyes via .egm) are NOT applied at all (actors.rs header) — trace with FNV_ACT1_DEBUG, compare vs exe BSFaceGenManager; (b) outdoor NPC talk; (c) quests outdoors; (d) save in streamed cells; (e) Pip-Boy map (player position) + fast travel; (f) start-up/new-game load 52 s → read the v119 time-stamped log; (g) restart card sync (interior parts cells.*.vca not yet on card).
**State (v90, c-248):** HUD bars/prompt/crosshair/compass correct; main menu options work (no background); loading screens show; sounds OK; doors/containers via prompt; questrun 378/436. Doc house 37–44 fps, saloon 15–17 fps (GPU 99 %).
**Owner 2026-12-03 (hand-over):** the project is in Claude's hands; Claude picks the order, verifies on PC, and asks for a Vita test only every ~5–10 rounds with a checklist (do X/Y/Z; right? crash?). FO3 1:1 comes right after FNV — keep fo3-notes.md current.
**Tooling (owner 2026-12-03: free hand for light/medium helper tools):** codemap (B1), gate.sh (B8), anim-check (B7), menu-shot, frame-cost, hunkapply skip-applied.
**Per round:** `bash scripts/llm/codemap_index.sh` before mkreq; `bash scripts/gate.sh` after integrating (must say gate ok).
**Card sync (c-303):** `VITA_IP=… VPK=N bash scripts/vita_sync.sh` is the only way to send data (FTP, tmp+rename, changed files only); never Linux USB writes. Worlds = split parts in `<data-drive>/fo-nv-vita-data/vcaparts` (re-pack with `vca-pack logs/bake <World> <dir>` after a world bake).
**Now (c-300):** opening reaches VCG01 80 on PC (Vigor Tester OnActivate via pick kind 5 + `.acti`); LoveTesterMenu logic driver in (c-301; 3D machine render still to do); next: IsCurrentFurnitureRef 0x10A2 + player seated, wire K1 TextEdit / K3 RaceSex drivers, K2 re-request, dialogue scrolling via list_box. Device: re-bake + sync `.acti` (Doc house) then check the Vigor Tester prompt.
**Now (2026-12-05, c-280):** full Mojave + 388 interiors baking in the background (check `logs/world_wastelandnv.log`, `logs/interiors_bake.log`); when done: attach the Vita over USB and run `bash scripts/vita_usb_sync.sh fnv` (per-worldspace folders), then copy dist/fnvhouse.vpk as v103. Pip-Boy STATS/DATA render on PC (`menu-shot stats|map`) → J6/J7. Earlier: **Now (2026-12-05, c-279):** v102 + fo3house_v3 on the card. Rule: no per-entry stat on the Vita (lookup tables; per-worldspace folders/pack index TODO). Next: verify opening sequence on device, Pip-Boy pages (J6/J7), NPC mesh sharing (J8), quest tick (J9), per-world pack index, more worldspaces. Earlier: **Now (2026-12-05, c-278):** v100 (NV) + fo3house_v1.vpk (FO3 demo: Megaton house, FO3 menus) on the card via USB. FO3 build = `bash scripts/vita_fo3.sh`, FO3 bakes = `FNV_ESM=Fallout3.esm fnv-bake --data "<FO3 Data>" --out ../logs/fo3 …`. Earlier: **Now (2026-12-05, c-277):** v98 on the card, v99 in dist/ (INFO scripts run on the speaker). Stale own lock ~/edits/projects/open-thunder/vita.lock ("mitchell") to release. Then: v98 (USB copy: mount /dev/sdc with udisksctl, rsync --checksum, 52 s for 1.6 GB — prefer over Wi-Fi). Done c-276: Freeside baked + any-worldspace streaming, creative fast travel (Triangle in Pip-Boy), generic greetings for all NPCs, real condition ids + actor_base.abt1. Next (lead): quests + scripted opening (VCG01 on device: QPK runtime, INFO/stage scripts, Doc Mitchell intro), then Pip-Boy pages (J6/J7 helpers), NPC behaviour, FO3 peek. Helpers: round 85 J1–J8 (llm2llm/round85/README.md). World bake rule: systemd-run MemoryMax=7G, FNV_JOBS=2. Earlier: **Now (2026-12-05, c-275):** v97 on the card (owner tests). Next, in order (owner priority = game logic + wiring like the original, performance, faster development): (1) LoadingMenu driver on menus\loading_menu.xml (tip on its tip_matte bar, objective, level progress, spinner) replacing cell_loading.rs scaffolding; (2) Pip-Boy pages STATS / ITEMS / DATA with L/R (stats_menu, map/quest/radio menus via the evaluator + drivers; nv-rs statsmenu.rs, mapmenu.rs, …); (3) idle clips for settlers/Easy Pete (gpu=no = no animation row); (4) skin_frame cost 4–6 ms: AnimFile::parse + KF sampling every frame → parse once, cache; (5) ListBox pixel scrolling; (6) real_main split + 17 old warnings. Knobs: ui::text_layout::UI_TEXT_DPI (1.0), menu_eval LINE_PIXEL_FACTOR (0.75). Rules: nv-rs = authority; ref/NVForever only [observed]/[documented]; undecodable → most normal-looking CHOICE (owner checks on Vita). Helpers may run round 84 I3 + I8.
**Speed rules:** (a) verify UI on PC with `fnv-bake menu-shot` (V7) before any device trip; (b) answers must carry diff headers (hdr.md rule 3; apply.sh injects them anyway); (c) the lead fixes ≤ 20-line bugs directly instead of a helper round; (d) device builds only when a round has visible changes.
**Priority ladder (do top-down; each item = 1–3 short helper tasks):**
1. Core loop playable: crosshair picking by real bounds (V8) · Pip-Boy/dialogue/HUD code-placed positions (V1–V3) · main-menu background (V4) · taken items stay taken (V5).
2. Saves: original-format-independent save/load of world state (taken items, doors, quests, inventory, player) — Continue must restore everything.
3. NPCs alive: idle animation (bake X_idle_bake → runtime skinning) → AI packages (sandbox/travel/eat/sleep from PACK) → NPC movement on navmesh.
4. Combat: weapons (fire/reload/damage from WEAP), VATS later, NPC combat AI, death/loot.
5. World: walk the Goodsprings exteriors seamlessly → whole Mojave streaming; saloon GPU cost (fill/overdraw) before that.
6. Remaining scripts/quests to 100 % (X_quest_cmds and onwards), leveled lists, barter, repair, levelling/perks, radio.
7. Performance pass to the 166/83 target (22–30 fps out, 25–60 in), load times (V6 file read first).
**Perf target (owner 2026-12-04):** ~35 fps is enough for testing now; 60+ fps in empty areas and ≥ 35 in the busiest NPC areas is the later goal. Clocks stay 166/83 — only one specific clock (e.g. bus) may rise if measured to be a disproportionate bottleneck; never all clocks to max. Record every bottleneck in the Bottleneck log below.
**Bottleneck log (measured; work through later):**
- c-298/299 (PC-measured, device check pending): NPC pose 8.9× cheaper per pose; quest scripts 3× cheaper (form lookup binary search); GL state cache; sleeping clutter batched (Doc house 280 → 175 draws in EMU). Next: hud+ui spikes 10–21 ms (v104 log), opaque sort by texture? (TBDR HSR makes front-to-back less useful; measure on device), expression precompile.
- NPC skinning: CPU 37–116 ms per NPC/frame (v92) → GPU skinning (v95+): device skin_us 0.2–6.6 ms/frame avg (c-275); rest = AnimFile::parse + KF sampling per frame → cache (next).
- Doc house v93: 314 draws / submit_ms 14–16 (CPU vitaGL submission); 164 dynamic clutter objects drawn individually → batch resting ones (H1). Vsync halves to 30 when a frame exceeds 16.7 ms.
- Cell load: file_read still 1.28–1.71 s in v94 (~7–9 MB/s) despite the one-read loader; physics build 0.2–0.36 s → H10 (itemised timing + sceIoRead path).
- Saloon: blended pixels 2–8× Doc house (frame-cost); TBDR → blend/discard cost; per-object light limit (Z4).
- Pip-Boy open latency: textures now resident (v94, sound instant) but UI still late → menu re-created/evaluated per open (H9).

## 7. How to work with the helpers (what proved itself)
- **Every request and follow-up is written for a brand-new chat** (owner 2026-12-01: chats get reset; old chats get lost). Full task + decisions + links; never "your earlier answer".
- **Source mirror LIVE (c-174/c-185): GitHub https://github.com/lanax8664/testing-ground (main; raw.githubusercontent.com — helpers can reach it) + GitLab https://gitlab.com/lanex8664/testing-ground1 (optional; many helpers cannot resolve gitlab.com). Publish: `bash scripts/publish_src.sh push "<msg>"` (mirror at ../fnv-vita-mirror, own SSH key ~/.ssh/fnv-mirror via core.sshCommand). Raw links for helpers, pinned to a commit: `https://raw.githubusercontent.com/lanax8664/testing-ground/<commit>/<path>` (text/plain, verified). Publish before writing a request, then link the 2–5 files that matter instead of pasting. Helpers only read; answers still come as one patch.**
- **A request needing more than 2400 lines goes as PART1/PART2 pastes in the same chat ("reply got part 1"), each under the limit (c-169).**
- **≤ 2400 lines per paste file, no ZIPs, each file standalone (helpers get wiped; no "your earlier answer") (owner 2026-11-30)** (ChatGPT limit; excerpts + signatures instead of whole big files). **One paste file per request** in `current/` (`PASTE_<round><part>_<helper>.md`): full context + the request + all needed code **inlined** (helpers limit attachments and renew sessions). Common header: `llm2llm/round30/question/common_header.md` (includes "search before guessing": GECK wiki, UESP, fopdoc/xEdit, xNVSE/JIP source, NifTools, fix-mod lists, nv-rs).
- **Long context is fine; the task must be small** (one deliverable file). Multi-file tasks timed out ("error in input stream").
- Give real data: API signatures, `dump-rec` dumps, our source, harness outputs. Never send game text (dumps replace it by length).
- Extract code with awk on `File: \`path\`` headings; `git apply --reject --recount` rescues hand-written diffs; compile, run tests, run the real-data harness; score the helper in `roundNN/reconcile.md`; failures become the next refresh request with the real numbers.
- Helpers usually can't compile; expect 1–4 small fixes per file (wrong esm constants, lifetimes, associated-fn calls, missing derives).

## 8. Gotchas
- **Way back (owner 2026-12-01): snapshot before every batch** — `tar --exclude=target -czf ../fnv-vita-snapshots/src_<time>_<label>.tgz fnv-vita scripts`; plus every published mirror commit (../fnv-vita-mirror, `git show <commit>:fnv-vita/<file>`). merge3.sh (3-way merge of a helper patch onto its base commit) has guards: verified commit, no empty files, nothing written unless the patch fully applies to the base.
- **Steam FalloutNV.exe: .text is encrypted (SteamStub; 1 function prologue in 12 MB). .rdata strings are readable (used for 50-B string addresses), code tables are not.** GMST defaults (only 648 GMSTs are in the ESM, e.g. sStatsXP/sAccept are exe-only) therefore need another source: owner decision pending (c-164). Never circumvent the DRM.
- The build script used to print BUILD OK on failures — now fixed; still check the vpk timestamp.
- The baker's mod overlay (`mods-test/`) and swap list are picked up automatically; bakes from the wrong cwd once dropped them silently (fixed).
- `ArchiveSet::read` paths are lower-case with backslashes; SOUN FNAM paths are relative to `sound\`.
- vitaGL: GL calls on the main thread only; shader program binary cache in `ux0:data/fnvhouse/shaders/`.
- FormStore capacity was too small once (65 536 vs 72 910 records): check counts after every bake.

## 9. Switching Claude accounts (owner, 2026-11-29)
The owner may continue on a second subscription: `/logout` → `/login` with the other account in Claude Code, same project folder. All continuity is local (repo, `handoff.md`, `INDEX.md`, memory in `~/.claude/projects/-home-lana-edits-projects-fo-nv-vita/memory/`), so nothing is lost. Start a fresh session with "read handoff.md and continue". Done in v44 (c-106, test pending): **dialogue responses auto-advance** — an INFO's responses play one after another (voice `_1`, `_2`, …); when a line's audio ends (or a text-length timer if no voice) go to the next response; X only skips the current one (apps/vita-house/src/main.rs dialogue block + audio play length).
**Owner 2026-12-03:** the second account is for handoff when limits get tight (no slowdown), not for parallel sessions. Before limits run out: finish or snapshot the current step, update §6 + the context log, so the next account resumes with "read handoff.md and continue". The lead keeps a free hand on order and decisions; goal = finish faster under the same rules.

## NEXT SESSION START HERE (c-290, 2026-12-05)
- **c-297 HANDOFF (start here):** (1) Freeside on the Vita: EMU loads it fine → verify the card copies (`VITA_IP=<vita-ip> bash scripts/vita_remote.sh verify`, and read back Freeside*.vca from <data-drive>/fo-nv-vita-data/vca), then pull the log. Trim `vita_remote.sh data` (loose WastelandNV_*.vpak are obsolete since v106). (2) Opening faithfulness (owner): player seated on the couch facing Doc in his chair (VCG01PlayerSection* script packages = sit on furniture), camera effects (imod/ISFX), NPC anims + lip sync, dialogue answer UI for Doc, name entry (K1 TextEditMenu), Vigor Tester = LoveTesterMenu SPECIAL (ShowLoveTesterMenuParams; needs OnActivate on reference scripts — next after triggers), IsCurrentFurnitureRef 0x10A2. (3) State: M1.1 done (EMU VCG01 → 60 with trigger_walk.txt), triggers + reference scripts in (c-296), harness `cargo run --release -p game --example opening_flow -- ../logs/bake 60`. v111 FTP was queued (logs/ftp_v111.log) — check it finished; rebuild/send v112 for c-296+.
- **Work from ROADMAP.md** (milestones M1–M10, checkable items, lead + helper lanes; tick items with the c-number). Current: M1 (opening sequence).
- **c-295 next (M1.9 plan):** trigger volumes. (a) bake per cell the REFRs of ACTI with XPRM (box/sphere primitive) + their SCRI (VCG01VigorTesterTriggerSCRIPT 00104C02, VCG01DocMitchellChairTriggerSCRIPT 00105BCB, GSDocMitchellExitTriggerScript 0010722F); (b) runtime: player/actor point vs oriented box each frame → OnTriggerEnter / OnTrigger / OnTriggerLeave blocks (event ids + target from the exe block table), per-reference persistent script locals, IsActionRef; (c) check in `opening_flow` first (add a fake player position), then EMU. GetRandomPercent fixed (c-295).
- **c-294 (latest):** M1.1 DONE — EMU New Game reaches VCG01 stage 55 (Doc's intro lines, name + race stand-in menus). Fixed: INFO flag decoding, QUST processing delay (bake), MenuMode <type>, INFO-script form registration; new SayTo lane (say_runtime.rs). PC harness: `cargo run --release -p game --example opening_flow -- ../logs/bake 120` (seconds instead of 6-min EMU runs). v111 FTP queued (logs/ftp_v111.log). Next: M1.9 trigger volumes after stage 55; errors 001617A2/0013AE42 opcode 4173; chargen menus K1–K4 replace the stand-ins.
- **c-293:** New Game starts sCharGenQuest (VCG00); Quest.var writes now land in the quest script locals → VCG00 0→90→95→100 → VCG01 0→1→3 on PC (`cargo run --release -p game --example new_game_flow -- ../logs/bake 60`) and in EMU. v110 sent by FTP (logs/ftp_v110.log; if it stopped, rerun `VITA_IP=<vita-ip> bash scripts/vita_remote.sh data`). Next: VCG01 past stage 3 (Doc talk, ForceGreet, chargen menus from helpers K1–K3), then M1.6 derived skills.
- **c-292:** VCG00 clean, questrun 428/436; next: GetDistance HostRejected (VEuclid/VReaction), New Game → VCG00 path in EMU, then FTP v109 to the card + checklist.
- **c-291:** helper round 86 (K1–K8) is in llm2llm/current (STATUS.md); answers go to dropin/. Lead is on M1.1 + VCG00 (UnknownCommand in questrun). Device copies: FTP every ~5 steps with a checklist (never USB writes). Last build on the card: v106; local dist = v108+ (not sent yet).
- **Test loop:** Vita3K emulator works. `bash scripts/vita3k.sh install` (dist/fnvhouse.vpk), then `bash scripts/vita3k.sh run 60`; the app log is logs/bake/log.txt. Emulator = logic, menus and crashes; the real Vita = performance and visuals (owner tests every few rounds).
- **Card:** never write to the Vita card from Linux over USB (2-FAT exFAT). Use FTP (scripts/vita_remote.sh). Exterior cells are VCA1 archives (cells::archive, `cargo run -p cells --bin vca-pack`); WastelandNV.vca (7 GB) may still be transferring (logs/vca_send.log). Then send v107.
- **Priority list:**
  1. DONE c-287 (menu highlight 58 → 6 ms in Vita3K). Check the Pip-Boy menus the same way (they use the same evaluator, so they should already benefit).
  2. DONE c-288 (quest GameMode blocks never ran; fixed in GameState::tick).
  3. STATS values DONE c-289 (Status/SPECIAL/Skills); next: Perks + General pages, face sprite, list scrolling, DATA map (J7). Needs avnames.txt on the card (fnv-bake av-names).
  4. Scripted opening VCG01 end to end in Vita3K; NPC idles (J2); Freeside shared meshes (J8).
  5. Helper round 85 (J1–J10): the owner runs `bash scripts/publish_src.sh push "c-276..c-286"` first.

## c-284 status: v106 reads exterior cells from per-world VCA1 archives (LZ4) in ux0:data/fnvhouse/<World>.vca. Archives in <data-drive>/fo-nv-vita-data/vca; FTP transfer in logs/vca_send.log. No Linux USB writes to the card. ux0 backup at <data-drive>/PSV-gamedata/ux0_backup_20261205. Next: owner tests v106 (Freeside + Mojave travel, cell load timings → codec choice), then STATS values (J6), NPC behaviour, Freeside perf (J8), quest ticks (J9).

## Session end 2026-12-05 (c-280) — next steps in order
- **State:** v103 on the card over Wi-Fi (not installed or tested). FO3 demo fo3house_v3.vpk on the card. Gate ok (613).
- **Background bake:** WastelandNV world bake at [3198/16396] when this note was written, resumable (re-run the same `bake-world WastelandNV` command, see c-280; FNV_JOBS=2 under a 7G cap). All 388 interiors are baked.
- **1. Card data:** attach the Vita over USB, then run `bash scripts/vita_usb_sync.sh fnv` (per-worldspace folders, only changed files). Re-run it after the world bake finishes.
- **2. Owner on the Vita:** test v103.
  - Menu speed: log line `main menu: highlight row N (us)`.
  - Menu sounds.
  - Loading screen after New/Continue.
  - Exterior travel no longer freezes.
  - Pull the log over Wi-Fi with `scripts/vita_remote.sh pull`.
- **3. Pip-Boy:** STATS/DATA drivers plus L/R paging (J6/J7). The XML renders on PC: `fnv-bake menu-shot stats|map`.
- **4. Performance:**
  - J8: share Freeside actor meshes (21 NPCs, 41 MB).
  - J9: quest tick cost (2–11 ms).
- **5. Opening:** scripted opening (VCG01) on the device.
- **6. NPC behaviour:** default idles (J2).
- **7. FO3:** run `scripts/bake_interiors.sh fo3`, then add the FO3 script command table for quests.
- **Helper round 85:** first run `bash scripts/publish_src.sh push "c-276..c-280"` (owner only), then `scripts/llm/mkreq.sh` for each of J1–J10.
- **Rules learned this session:**
  - No per-entry stat()/exists() on the Vita: exFAT rescans the folder each time. Use one read_dir plus a lookup table.
  - Collections with hundreds or thousands of entries go through lookup tables.
  - UI lines are 1 px (LINE_PIXEL_FACTOR 0.5).
