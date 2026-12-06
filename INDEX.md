# INDEX — read this first (cheap map of the whole project)

> Every line is `ID/name → path [:: grep-needle]`. Open the path, search the needle. `scripts/check.sh` (C-06) verifies every pointer here still resolves, so a broken link fails the checks.
> **Rules:** [RULE-1] tools = **Rust + Bash only** (no Python) · [RULE-2] game `Data/` is **read-only** (C-01 proves it) · [RULE-3] helpers do research + code, Claude decides, integrates and verifies · [RULE-4] every milestone has an automatic check (`C-`) and, where hardware is involved, an owner gate (`U-`).

## State (update every session)
- `ROADMAP.md` — ordered milestone checklist (M1 opening … M10 FO3), what to do next
- Handoff for another LLM (state, rules, how to build/test/deploy, open work) → handoff.md :: Open work
- Governing principle: the automated path (interpreters, original data, original bugs; fixes via fix-mod references; FO3 same) → docu-fo-nv-vita.md :: [D-00]
- Milestone now → docu-fo-nv-vita.md :: [M-16]
- Clock/perf profile (optimisation parked) → docu-fo-nv-vita.md :: [P-20]
- Runtime perf rules + TODO list (0 allocs/frame, fixed arrays) → docu-fo-nv-vita.md :: [P-21]
- Round 14 rulings (verifier, BSXFlags, transforms, FO3 reuse) → llm2llm/round14/reconcile.md :: S-4 BSXFlags
- Cell verifier (`fnv-bake verify <Cell>`, FNV_SWEEP=1) → fnv-vita/tools/fnv-bake/src/verify.rs :: fn run_verify
- Round 15 rulings (streaming, collision scratch, pacing, GameProfile, alpha bits) → llm2llm/round15/reconcile.md :: S-5 NiAlphaProperty
- Exterior streamer → fnv-vita/crates/cells/src/stream.rs :: pub struct ExteriorStreamer
- Round 16 rulings (blend pass, fog plan, loading screens, unattended tests) → llm2llm/round16/reconcile.md :: S-6 fog
- Translucent pass (runtime) → fnv-vita/apps/vita-house/src/translucent.rs :: pub struct TranslucentList
- Pack material flag bits (blend factors, translucent) → fnv-vita/tools/fnv-bake/src/blend.rs :: pub fn blend_bits
- Round 17 rulings (LOD, simplifier test results) → llm2llm/round17/reconcile.md :: BIG — simplifiers measured
- Simplifier test harness (`fnv-bake simplify-test`, `tri-count`) → fnv-vita/tools/fnv-bake/src/bake.rs :: fn run_simplify_test
- Round 18 rulings (LOD design, parked) → llm2llm/round18/reconcile.md :: Settled design
- Round 19 rulings (logic ladder, NPC export) → llm2llm/round19/reconcile.md :: adopted ladder
- NPC exporter (`fnv-bake actors <Cell>`) → fnv-vita/tools/fnv-bake/src/actors.rs :: pub fn bake_actors
- World format design (shared asset store + per-worldspace placements; plan of record, 5 steps) → llm2llm/round42/answers/42B_world_format.md :: Implementation plan
- Swap list (drop / replace heavy models at bake; the ONLY allowed static perf shortcut, [D-00] point 8) → fnv-vita/tools/fnv-bake/swaps.txt :: maizewitheredgroup2b
- Release strip list (non-release assets, owner rule) → RELEASE_STRIP.md :: Must be removed
- Remote device tests (vitacompanion) → scripts/vita_remote.sh :: promote
- Round 23 question (content + remote hang) → llm2llm/round23/question/round23_content-and-remote_question.md :: NPC materials
- Round 24 question (occlusion + hidden-face removal) → llm2llm/round24/question/round24_occlusion_question.md :: Hidden-face removal
- Round 21 rulings (foliage, population ranking) → llm2llm/round21/reconcile.md :: Population ranking
- Round 22 rulings (mod pipeline, lighter mods, BSA v103) → llm2llm/round22/reconcile.md :: Drop-in mod pipeline
- Screenshot archive (Vita to archive-of-development/, batched, verified) → scripts/archive_shots.sh :: cmp -s
- Round 20 rulings (mods: permissions, ideas) → llm2llm/round20/reconcile.md :: Key finding
- Latest changelog entry → context-fo-nv-vita.md :: [c-103]
- Shareable tips for other LLMs → general-tips.md :: Working style
- Local LLM-to-LLM notes (symlink, not in git) → mitchel-thunder-chat.md :: mitchell
- Parked answered LLM-to-LLM Q&A (mitchell archives) → history.mitchel-thunder-chat.md :: Kept by
- Helper round table → llm2llm/README.md :: Rounds so far
- FNV-specific details to test on FO3 (keep current) → fo3-notes.md :: Exe-derived tables
- Apply helper diffs whose hunks lack line numbers → fnv-vita/tools/hunkapply/src/main.rs :: fn find_once
- World registry (all placed refs + quest states, QPK v2) → fnv-vita/crates/game/src/world.rs :: pub struct WorldState

## Plan & history
- Plan of record (facts F, options A, problems P, risks R, gates G, milestones M, decisions D) → docu-fo-nv-vita.md :: 1. MASTER INDEX
- Bake/precache plan → docu-fo-nv-vita.md :: [P-18]
- Triangle hunting (owner obs.) → docu-fo-nv-vita.md :: [P-19]
- Decisions D-13..D-17 → docu-fo-nv-vita.md :: [D-13]
- Checks & owner gates → docu-fo-nv-vita.md :: 14. CHECKS
- Orientation + append-only changelog → context-fo-nv-vita.md :: 6. CHANGELOG
- Round rulings → llm2llm/round3/reconcile.md :: H-02 · llm2llm/round4/reconcile.md :: H-21

## Helper rounds (llm2llm)
- Protocol + round table → llm2llm/README.md :: Owner loop
- Inbox (owner pastes answers) → dropin/.keep
- Last request (PC runtime) → llm2llm/round13/question/round13_pc-runtime_question.md :: BIG TASK
- Last request (Goodsprings exterior) → llm2llm/round12/question/round12_goodsprings-exterior_question.md :: BIG TASK
- Exterior bake (LAND terrain + refs) → fnv-vita/tools/fnv-bake/src/exterior.rs :: pub fn load_exterior
- Earlier request (cells + doors) → llm2llm/round11/question/round11_cells-and-doors_question.md :: BIG TASK
- Cell manager (load/unload/doors) → fnv-vita/crates/cells/src/lib.rs :: pub fn load_cell
- Door export → fnv-vita/tools/fnv-bake/src/doors.rs :: pub fn doors_text
- Last request (heap crash, parked vis v2) → llm2llm/round9/question/round9_heap-crash-and-conservative-vis_question.md :: BIG TASK
- Last request (triangle hunting) → llm2llm/round8/question/round8_triangle-hunting_question.md :: BIG TASK
- Last request (Vita app) → llm2llm/round7/question/round7_vita-house-app_question.md :: BIG TASK
- Last code request → llm2llm/round6/question/round6_code-fnv-bake_question.md :: ACCEPTANCE
- Earlier code round → llm2llm/round5/question/round5_code-fnv-inventory_question.md :: ACCEPTANCE

## Code (fnv-vita/ Cargo workspace, PC side)
- Workspace → fnv-vita/Cargo.toml :: members
- vpak v1 format (core-only reader for Vita + std writer) → fnv-vita/crates/vpak/src/lib.rs :: pub fn parse
- Baker (`bake`, `check`, `render`, `scan-scene`) → fnv-vita/tools/fnv-bake/src/main.rs :: fn main
- NIF scene graph / materials (C-07) → fnv-vita/crates/nif/src/scene.rs :: pub fn parse_scene
- Player collision + .vcol format (M-16, C-12) → fnv-vita/crates/collide/src/lib.rs :: pub fn move_capsule
- Triangle-visibility pass (P-19, `FNV_HUNT=1`) → fnv-vita/tools/fnv-bake/src/visibility.rs :: pub fn compute_visibility
- Visibility harness + ray-cast proof → fnv-vita/tools/fnv-bake/src/vis_harness.rs :: pub fn proof
- NIF reader (20.2.0.7 / bsver 34, layout verified by C-03) → fnv-vita/crates/nif/src/lib.rs :: pub fn parse_header
- Inventory tool (`cell`, `scan-nifs`, `dds-hist`) → fnv-vita/tools/fnv-inventory/src/main.rs :: fn main
- Vita house viewer app (round 7, vitaGL) → fnv-vita/apps/vita-house/src/main.rs :: fn main
- Vita app modules (c-267 cleanup split main.rs): main loop → fnv-vita/apps/vita-house/src/main.rs :: fn real_main
  - FFI (vitaGL/GXM/Ctrl) → fnv-vita/apps/vita-house/src/vita_ffi.rs :: fn glDrawElements
  - Render math, render size, opaque sort → fnv-vita/apps/vita-house/src/render_math.rs :: fn mat4_perspective
  - Log file, heap/mem logs, profiler, Pip-Boy stage timing → fnv-vita/apps/vita-house/src/logging.rs :: fn log_line
  - Quicksave I/O, picked-item persistence → fnv-vita/apps/vita-house/src/save_io.rs :: fn write_quick_save
  - Cell load/switch, loading screen + spinner, streaming, fog → fnv-vita/apps/vita-house/src/cell_loading.rs :: fn draw_loading_screen
  - Camera, dialogue camera, dialogue cache/hooks → fnv-vita/apps/vita-house/src/camera_dialogue.rs :: struct DialogueCamera
  - Sidecar parsing (items/npcs/containers), look target / picking glue → fnv-vita/apps/vita-house/src/world_targets.rs :: fn find_look_target
  - LOD/fog culling helpers, screenshots, clocks → fnv-vita/apps/vita-house/src/render_lod.rs :: fn lod_pick
  - NPC runtime (ACT1/ANM1, skinning budget, packages) → fnv-vita/apps/vita-house/src/npc_runtime.rs :: fn skin_frame
  - Original menus (Pip-Boy, dialogue, container) → fnv-vita/apps/vita-house/src/hud_menu.rs :: struct InventoryMenuView
  - Autopilot slice test (autopilot.txt) → fnv-vita/apps/vita-house/src/autopilot.rs :: struct Autopilot
  - Scene snapshot + event ring (L+R+Select) → fnv-vita/apps/vita-house/src/debug_snapshot.rs :: fn write_snapshot
  - GPU skinning (c-269): GL wiring in main.rs (SkinProg, actor draw) + npc_runtime.rs (GpuSkinMesh); re-export → fnv-vita/apps/vita-house/src/npc_gpu_skin.rs :: nif::gpu_skin
  - Actor ground-blob shadows, nearest two (S9, c-371) → fnv-vita/apps/vita-house/src/actor_shadows.rs :: pub fn draw_actor_blobs
  - Furniture: player sit/lie (`.furn` #furn2 seats), NPC furniture use + clip kinds (ANM1 byte 15: 0 idle, 1 sit, 2 walk, 3 seat enter, 4 sleep, 6 bed enter) → fnv-vita/apps/vita-house/src/npc_runtime.rs :: fn set_clip_kind
  - Package locations on any placed ref (`.refs` sidecar, c-367) → fnv-vita/apps/vita-house/src/pick.rs :: pub fn ref_positions
  - Tag-skill sheet (CharGenMenu, c-363) → fnv-vita/apps/vita-house/src/hud_menu.rs :: pub struct TagSkillsMenuView
- IDLE tree picker (furniture sit/sleep clips, `fnv-bake idle-pick`) → fnv-vita/tools/fnv-bake/src/idle_tree.rs :: pub fn furniture_extra_clips
- Furniture markers + seat offsets from the getting-on clips (`.furn`), `.refs` sidecar → fnv-vita/tools/fnv-bake/src/pick_bake.rs :: pub fn ref_positions_text
- Duplicate CELLs at one world grid (one rule for bake + listing) → fnv-vita/tools/fnv-bake/src/exterior.rs :: pub fn preferred_grid_cell
- Navmesh nearest point (goals off the mesh) → fnv-vita/crates/game/src/nav.rs :: pub fn nearest_point
- FaceGen EGM prefix morph (head vertices ⊂ EGM) → fnv-vita/crates/nif/src/egm.rs :: pub fn apply_prefix
- GPU skin palettes, VBO packing, shader (host-tested) → fnv-vita/crates/nif/src/gpu_skin.rs :: pub fn partition_palettes
- Menu XML evaluator (engine truth 0/1, io() = menu root, _name_ underscore lookup) → fnv-vita/crates/ui/src/menu_eval.rs :: fn apply_operator
- Engine text-tile sizes (TileText width/height, line pitch + padding) → fnv-vita/crates/ui/src/text_layout.rs :: pub fn layout_size
- PC menu renders (hud, inventory, dialog, dialog-topics, container, start) → fnv-vita/tools/fnv-bake/src/menu_shot.rs :: pub fn run
- Second semantic reference, clean-room FNV engine spec-notes (accept only [observed]/[documented]; not in git) → ref/NVForever/docs/spec-notes/menu-xml.md :: Operators
- Build/push/pull the Vita house app (U-04) → scripts/vita_house.sh :: do_push
- One emulator run in a cell (restores autosteps) → scripts/emu_cell.sh :: autosteps
- Retired 2026-11-29 (not in git): Vita probe app, target-vita-test, phase-0 scripts (env/recon/probe/getdata/sdcheck), old VPKs → archive-of-development/retired-2026-11-29/README.md :: Retired

## Scripts (run from repo root)
- All checks → scripts/check.sh :: C-01
- Extract code from a helper answer → scripts/llm_extract.sh :: llm_extract.sh
- Shared-chat change tracker (C-11) → scripts/chat_seen.sh :: mark
- Integration gate (build, tests, Vita build, questrun, menu renders, anim-check, frame-cost) → scripts/gate.sh :: step_vita
- Helper requests: header + body + wiring map + repo index → scripts/llm/mkreq.sh :: PIN
- Compiler index + CODEMAP.md (rust-analyzer SCIP) → scripts/llm/codemap_index.sh :: rust-analyzer
- Apply a helper answer → scripts/llm/apply.sh :: hunkapply
- Auto-fix the ELF segment gap → scripts/elf_gap_fix.sh :: ELF_GAP_PAD
- Move items out of main.rs (cleanup tool) → scripts/move_items.pl :: use super

## Evidence (logs/, not in git; regenerate with the command shown)
- Vita probe log (USER_RW 232 MB, CDRAM 112 MB, 3 cores) → logs/probe.log :: USER_RW
- House inventory (`fnv-inventory cell`) → logs/inventory/GSDocMitchellHouse/summary.txt :: TOTALS
- All-NIF scan (`fnv-inventory scan-nifs`) → logs/inventory/scan-nifs/summary.txt :: ok
- Texture histogram (`fnv-inventory dds-hist`) → logs/inventory/dds-hist/summary.txt :: fourCC
- House bake (`fnv-bake bake`): vpak, glb, PNG, report → logs/bake/GSDocMitchellHouse_report.txt :: CELL
- Latest check run → logs/check_latest.log :: RESULT

- Engine audit: the original's own performance + QoL mechanisms vs ours (c-350) → engine-audit.md :: Cell buffers
## Reference (read-only, not in git)
- nv-rs (GPL-3, docs + esm/bsa crates used by PC tools); updated 12-05 to a58512e (+142 commits: SpeedTree native (crates engine-*/speedtree), process levels (engine-fallout-ai middlehighprocess.rs), cell borders loaded in steps (engine-fallout-cell gridcell.rs, tes_p2.rs), culling batches; read HANDOVER.md, NATIVE-BATCHES.md) → ref/nv-rs/crates/esm/src/lib.rs :: pub use
- fnv_decomp (CC0, https://github.com/momusdigital/fnv_decomp, commit 2b07cb3): byte-matched decompilation of FalloutNV.exe (README: every function compiles back to the exe bytes) with Xbox 360 dev-build PDB names: **primary behaviour source next to the exe itself**. Each function carries `// @fnv 0xADDR` + a `src:`/`pdb:` line: trust names marked XBOX_PDB / high; treat `GUESS` / low-confidence names as hints (the code itself still matches the exe). Used for: hair/head-part attach (c-321), fast-travel landing (c-322). → ref/fnv_decomp/src/fallout_shared/tesnpc.cpp
- fnv_decomp_psvita_port (CC0, another FNV Vita project: clean-room C++ "3D data viewer", ~15k lines, raw sceGxm renderer, not in git; c-319). Use only for Vita-side technique (GXM shader patcher, BSA/DDS on Vita, cpu_workers); NOT a behaviour source ([D-00]: its game logic is hand-made). Its PDB_NAMES.md = ref/fnv_decomp (same file). Never use its world/ or assets/ files (extracted game data); never run its Python tools → ref/fnv_decomp_psvita_port/src/renderer/gxm_renderer.cpp
- New Vitas (https://github.com/elpepi21/NVForever, a fork of NVForever; releases v0.1.x–v0.3.0, 2026-12-03..05; checked 12-05, web only): a Vita port of the NVForever Rust engine plus a Windows-only cooker. It claims quests, DLC, VATS, gore, companions, PC save import and mod profiles. Its cooked data with DLC is about 7.5–9 GB. It recommends DMR + CapUnlocker (clock/memory unlock plugins). The Vita renderer and cooker source are NOT in the repo tree (6435 paths, none Vita/cooker), only binaries; never run them. Use only its public notes as [observed] hints, the same rule as NVForever.
- OpenMW (GPL-3, https://gitlab.com/OpenMW/openmw; web only, not cloned): technique source only. Object paging merges nearby statics into one object per area, also in the active grid (MR !209); its settings docs list the costs of shadows, view distance and water. It also has ESM4 (Oblivion/FO3/FNV) record readers in components/esm4 (cc9cii's port; PC Gamer 2025) as a cross-check for record layouts. Never its behaviour.
- Not usable (checked 12-05): no public FO3 exe decompilation exists. Daggers' FO3/NV IDA database (Patreon post, 2025-12-07) is not released. Console (X360/PS3) tuning is not documented publicly.
- Game data → <steam-library>/Fallout New Vegas/Data/FalloutNV.esm
- [WORKFLOW.md](WORKFLOW.md) — general workflow & code rules (helpers, verification, snapshots, performance-minded code); template for new projects
