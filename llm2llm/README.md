# llm2llm — how questions and answers flow

```
dropin/                         <- owner pastes each helper's answer file here, as-is
llm2llm/
  current/round<N>_<title>_question.md   <- THE file to send to helper LLMs right now (self-contained)
  round<N>/question/                      <- archived question of round N (same file, moved here when the round closes)
  round<N>/answers/round<N>_<model>.md    <- answers, sorted out of dropin/ by Claude
  round<N>/reconcile.md                   <- Claude's ruling per item (written after answers arrive)
```

**Owner loop**
1. Send `llm2llm/current/round<N>_*_question.md` to each helper (paste the whole file; it is self-contained).
2. Save each answer as **one** `.md` file named `round<N>_<model-signature>.md` (e.g. `round3_grok-4.5.md`) into `dropin/`.
3. Tell Claude "answers are in". Claude moves them to `llm2llm/round<N>/answers/`, reconciles, updates the docu, and puts the next round into `current/`.

**Rounds so far**
| Round | Title | Status |
|---|---|---|
| 1 | kickoff (Q-01..Q-19) | closed, reconciled in docu v0.2 §12 |
| 2 | own Rust engine (Q-20..Q-31) | closed; rulings in round 3 §2 |
| 3 | probe results + hypotheses (H-01..H-20) | closed → `round3/reconcile.md`, docu v0.3 §13 |
| 4 | bake pipeline facts (H-21..H-28) | closed → `round4/reconcile.md` |
| 5 | CODE: `nif` crate + `fnv-inventory` | closed: claude-sonnet-5-5 adopted (C-03, C-04) |
| 6 | CODE: `nif::scene` + `vpak` + `fnv-bake` | closed: grok-4.5 adopted + 6 fixes by Claude (C-07..C-09); GPT-6 stub, Claude ran out of window |
| 7 | BIG: Vita app `vita-house` + SMALL batch S-1..S-4 | closed: grok-4.5 adopted + 5 fixes → `round7/reconcile.md` |
| 8 | BIG: triangle-visibility pass `visibility.rs` + SMALL S-1..S-5 | closed (BIG): GPT-6 A adopted via ray-cast proof; small batch not yet read → `round8/reconcile.md` |
| 9 | BIG: conservative visibility v2 + SMALL S-1..S-5 | S-1 used (crash); rest parked with optimisation → `round9/reconcile.md` |
| 10 | BIG: `collide` crate + SMALL S-1..S-4 (M-16 walkable) | closed: GPT-6 adopted → `round10/reconcile.md` |
| 11 | BIG: cell manager + door travel (`cells.rs`, `doors.rs`) + SMALL S-1..S-3 | closed: grok cells + GPT doors adopted → `round11/reconcile.md` |
| 12 | BIG: Goodsprings exterior bake (`exterior.rs`: LAND terrain + statics) + SMALL S-1..S-3 | closed: GPT-6 exterior adopted → `round12/reconcile.md` |
| 13 | BIG: PC window/input layer (`apps/pc-house`, winit+glutin, GLES 2.0) + SMALL S-1..S-3 (vitaGL mipmaps, wall decals, daylight data) | closed: none compiled+ran; Claude writes the PC layer → `round13/reconcile.md` |
| 14 | BIG: bake verifier `verify.rs` + SMALL S-1..S-6 research (root transform, Matrix33, Euler, BSXFlags, light rays, FO3 reuse) | closed: Gemini verifier adopted + Havok reader replaced by Claude; BSX 0x20 fix adopted → `round14/reconcile.md` |
| 15 | PLAN REVIEW + BIG: exterior streaming `stream.rs` + collide no-alloc + SMALL S-1..S-5 | closed: GPT streamer adopted (+VpakDecoder, walk test), collide scratch by Claude; Grok failed the walk test → `round15/reconcile.md` |
| 16 | BIG: sorted alpha-blend pass + SMALL S-6 fog, S-7 loading screens, S-8 unattended tests | closed: GPT translucent list + blend_bits adopted, texture-alpha rule by Claude (v22); fog/loading/remote = plans → `round16/reconcile.md` |
| 17 | BIG: exterior LOD plan + seam-safe QEM + SMALL S-1..S-4 | closed: simplifiers safe but reduce only 0–20 % (FNV meshes unwelded, seams locked); game `_lod.nif` far-only (saloon 9 798→46); meshopt decision pending → `round17/reconcile.md` |
| 18 | PLAN REVIEW + BIG: per-chunk distance LOD + runtime selection + SMALL S-1..S-3 | closed: design settled (XL per-ref far groups, foliage card removal, ≤128 draws); integration PARKED (owner: logic first) → `round18/reconcile.md` |
| 19 | PLAN REVIEW (logic roadmap) + BIG: NPC export + SMALL S-1..S-4 | closed: ladder reordered (interaction + dialogue before idle/VM); DeepSeek exporter adopted (Doc, Chet, Sunny found, human-sized); GPT core to merge → `round19/reconcile.md` |
| 20 | RESEARCH: optimisation / asset-remake mods (FNV + FO3) | closed: most strong mods forbid asset reuse/conversion → benchmarks + ideas (occlusion planes, hidden-geometry removal, tree billboards); use only with author permission → `round20/reconcile.md` |
| 21 | foliage thinning, billboards, hidden geometry, draw calls, population plan | closed: GPT card thinning adopted (v28); billboards / hidden geometry / merging / population = next → `round21/reconcile.md` |
| 22 | mod pipeline + lighter mods + BSA v103 | closed: GPT ranking (Optimised Meshes, Micro Clutter, NVMIM, WFO vanilla replacer, High Priority LOD); v103 read bug not the 0x100 flag → dumper next; pipeline design adopted, modset.rs to integrate → `round22/reconcile.md` |
| 23 | BIG: content — NPC materials, items / containers + activate, dialogue export, minimal UI · SMALL: remote-start hang, autopilot logging | answered → `round23/` (reconcile: GXP cache adopted; content pending integration) |
| 24 | BIG: occlusion culling (queries / software / PVS), bake-time hidden-face removal, game occlusion data · box far proxies as occluders | answered → `round24/` (reconcile pending) |
| 25 | cheap hiding: baked PVS vs hunting vs chunk splits vs game occlusion data; crate case; runtime ≤ 0.3 ms at 166 MHz | closed: GPT PVS adopted (own ray caster) + DeepSeek triangle budget → `round25/reconcile.md` |
| 26 | content porting (items, dialogue + conditions, quests, scripts VM, animation, AI, sound, UI, saves, exterior NPCs, ranking) | answered (designs, guessed APIs) → `round26/` ; follow-up = round 27 |
| 27 | detailed build round with real API + real record dumps: dialogue/conditions/quests/scripts (GPT), UI/font + exterior NPCs/look-at (Grok), items/inventory/save + sound (DeepSeek) | closed: Gemini wins on real data (dialogue/quests/items adopted into crates/game + baker); bugs → round 28 → `round27/reconcile.md` |
| 28 | fix topic selection + CTDA flags/function ids, integrate dialogue/items/quests/UI into the Vita app, item chunks for pickup, tests — with our real source bundle | closed: Gemini adopted + real-data fixes (top-level flag, GREETING start) → v37 talk/pickup/inventory → `round28/reconcile.md` |
| 29 | pivot to a generic data-driven engine: form store, complete script VM + command table, complete condition table, original XML UI loader, batching plan (nv-rs as semantic reference) | answered (Gemini form store adopted; GPT 29-A VM adopted; 29-B2 pending) → `round29/`, paste file `current/PASTE_29B2_gpt.md` |
| 30 | A: VM↔expr wiring (GPT) · B: command table from FalloutNV.exe (GPT) · C: form store split (Gemini) · D: menu XML reader (Grok) · E: sound/voice resolver (DeepSeek) | OPEN → `current/PASTE_30*.md` (one paste file each) |
| 31 | B: script host over the game state (GPT) · C: menu trait/operator evaluator (GPT) · D: split form store runtime loader (Gemini) · E: Vita mixer voice+sfx+music (DeepSeek) | OPEN → `current/PASTE_31*.md` |
| 32 | A: menu parser dialect (GPT) · B: questrun VCG01 harness (GPT) · C: sfx bake (DeepSeek) | OPEN → `current/PASTE_32*.md` |
| 33 | A: questrun compile fix (GPT) · B: menus last 4 files + entities (GPT) · 32-C sfx still open (DeepSeek) | OPEN → `current/PASTE_33*.md`, `PASTE_32C_deepseek.md` |
| 34 | A: questrun follows QUST SCRI → SCPT (GPT) · 33-B menus.rs file still to be re-sent | OPEN → `current/PASTE_34A_gpt.md`, `current/PASTE_33B_gpt.md` |

**ID prefixes added for llm2llm:** `H-` = Claude's hypothesis/guess awaiting verification by helpers. Answers address them as `## A-H<nn>`.

## Parked
- `parked-perf/` — performance questions/answers on hold (owner 2026-11-29); not part of the numbered rounds.

## current/ convention (owner 2026-11-29)
- One file per request: `current/PASTE_<round><part>_<helper>.md` = context + request + all code inlined, pasted whole into one fresh chat (helpers limit attachments and renew sessions). Answers come back into `current/`; processed rounds move to `roundNN/{question,answers,attachments}`.
- **Scope rule (owner 2026-11-29):** questions may be long (full context is good), but each **task must be small** — one deliverable file per request; split integration into a follow-up request. Long multi-file tasks failed ("error in input stream", 30+ min runs).
- **Search before guessing (owner 2026-11-29):** every request tells helpers to use the existing online documentation (GECK wiki, UESP, fopdoc/xEdit, xNVSE/JIP source, NifTools, fix-mod lists, nv-rs) and cite it. Common header: `round30/question/common_header.md`.

## Cooperation rules + scores (c-147, 2026-11-30)
Lessons from rounds 37–48 (all GPT unless noted), now in `round30/question/common_header.md` (every request starts with it):
- one answer = one downloadable file (lost downloads: 43-A scene diff, 45-A integration diff);
- use only signatures shown, otherwise "MISSING: …" and stop (guessed signatures: 42-A stub name, 45-A2 load_exterior args, 47-B call site);
- hunks with ≥ 3 exact context lines; we apply with `fnv-vita/target/release/hunkapply` (git apply rejected 42-A/43-A/46-A, hunkapply took them all);
- realistic test layouts (47-B passed its own test, failed on the real pack);
- a 5-line self-check at the top of every answer.
On our side: every request standalone (helpers get wiped), ≤ ~1 000 lines when possible (max 2 400), one deliverable, no ZIPs, real data dumps (structure only), exact signatures for everything the helper must call.
Scores so far: 37-A A, 37-B A−, 38-A A, 38-B A−, 39-A B+, 40-B A, 42-A A−, 42-B A, 43-A A, 45-A B, 45-A1 A, 45-A2 A−, 45-B A−, 46-A A, 47-B B+. Failures: the ZIP agent on 41A2/41B2/45A2 (too big). "Ask for context" answers (41-A, 47-C, 47-C1, 47-C1a) were correct behaviour, not failures.
