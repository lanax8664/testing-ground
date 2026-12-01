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

## 6. Open work (in order)
1. **Now (c-219): v74 on the card (untested): opt-in full clocks (maxclocks file), incremental HUD, physics without the mesh copy + cell release, Pip-Boy rows/tabs, original dialog menu. Batch 63 (pinned a3d4d60, `llm2llm/current/STATUS.md`) is performance-first (owner 2026-12-01: 4 fps is unacceptable; spread work over cores; simplify physics): 67A quests, 67B physics, 67C worker core, 67D 720×408 render, plus 63A2a1/a2, 57A3b, 64C2. Fixed-round loop (WORKFLOW §2): owner tests → lead fixes minor bugs → 8 requests → integrate when all are in.**
2. Then: a script host that implements commands over the form store + quest log (SetStage, Get/SetObjective…, AddItem/RemoveItem, Enable/Disable, MoveTo, StartConversation, ShowMessage…) driven by `cmdtable.ct1`; conditions from the same table (condition id = opcode − 0x1000); run quest scripts + INFO result scripts → VCG01 plays from the data.
3. Original UI: evaluate the menu XML (after 30-D), game fonts. Then KF animation + skinning, AI packages, sound playback (after 30-E2), saves.
4. Vita: split forms loading (after 30-C2), swap the scaffolding for the generic systems, autopilot runs.
5. Performance is active again since c-219 (owner: 4 fps unacceptable). FO3: FNV only for now, but log every FNV-specific detail in `fo3-notes.md` (owner: ≥ 60 % reusable).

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
