# Workflow & code rules (general template for a new project)

How we build large ports/engines with one lead model (Claude Code, in the repo) and several helper LLMs (ChatGPT, Gemini, Grok, DeepSeek… in browser chats), on a tight budget. Distilled from the fnv-vita project; nothing here is game- or platform-specific.

---

## 1. Roles

| Who | Does | Does not |
|---|---|---|
| **Owner** | Sets goals and priorities, carries request files to helpers and answers back (Downloads), tests on the real target, decides anything risky or outward-facing | — |
| **Lead (Claude, in the repo)** | Diagnoses briefly, writes requests, applies answers, **verifies every answer on real data**, fixes small slips (≤ 3 quick tries), publishes, keeps the logs | Heavy implementation work — that goes to helpers first |
| **Helpers (chat LLMs)** | Write the code for one small, well-specified deliverable per request | Run code (they usually can't); they reason from the linked sources |

---

## 2. Request files (lead → helper)

- **One request = one file = one deliverable**, in `llm2llm/current/<ID>_LINKS_PASTE_GPT.md`. A big task is split into several requests touching **different files**, so helpers can work in parallel without collisions.
- **Every request is standalone for a brand-new chat.** Chats get reset at random and old chats get lost: a follow-up is a complete request (full task + decisions made + links), never "your earlier answer…".
- **Links, not pastes.** The code lives in a public read-only mirror (see §4); requests link the 2–5 files that matter as raw URLs **pinned to a commit**, and tell the helper to read anything else it needs itself. Data that is not in the repo (measurements, logs, real-file inventories) goes inline. Keep requests short (≈ 30–100 lines).
- **Long files get a "where" index:** for files over ~800 lines, list the relevant signatures with line numbers inline (helpers skim long raw files and then report existing definitions as MISSING).
- **Every request starts with the shared header** (project context + answer rules). The answer rules:
  1. One answer = one downloadable file (code + diffs + notes).
  2. Use only signatures you can see; if something is missing, list it under **MISSING** at the top and stop — no guessing.
  3. Unified diffs with ≥ 3 context lines copied **exactly** from the pinned files (small files may be sent whole).
  4. Tests with realistic layouts (optional sections present), built from hand-made bytes — never from proprietary data.
  5. A 5-line self-check at the top: what you called, what you couldn't verify, what to test first on real data.
  6. No placeholder code.
  7. The pinned commit is the current source; ignore older files from earlier conversations.
  8. **Size check first:** if the task is too large for one answer, say so in one line, split it into 2–3 continuable parts that each compile, deliver part 1.
- **State the pass criterion in numbers** ("every part z within −2..130", "clean % must rise above 76.37", "0 textures missing"), plus the exact command the lead will run.
- **Debugging tasks start with a trace.** Helpers can't run code: ask them to add the diagnostic first (env-var debug print, ranking, per-item trace), the lead runs it on real data and sends the numbers, then the fix. Blind "fix it" requests failed repeatedly; trace-first requests succeeded.
- **Design decisions are the lead's job.** A good MISSING report (missing API, data the format doesn't carry) is answered with an explicit decision ("approved: add exactly this accessor / bump the format to v4 with these tables"), not by re-sending the same request.
- **One in, one out.** New requests only after an answer has been **verified**; follow-ups for failed answers are fine. Never pile up more open requests than helpers available. Extra ready work waits in `llm2llm/current/queue/`.
- `llm2llm/current/STATUS.md` always lists exactly what to send next and to whom; sent requests move to `sent/`.
- **Fixed rounds (owner, 2026-12-01): the code is frozen while helpers work.** One round = owner tests build N → reports → lead fixes minor bugs → publishes **one** commit → sends a batch (≈ one request per free helper, all pinned to that commit) → waits for **all** answers (continuation parts included) → integrates + verifies → builds N+1 → owner tests. The lead never changes the code between publishing the batch and integrating it; fixes found meanwhile wait for the integration step. Otherwise helpers code against an outdated base.

## 3. Answers (helper → lead)

1. Owner drops answers into Downloads. The lead archives each one into `llm2llm/roundNN/answers/` (dedupe by checksum), then clears Downloads.
2. **Snapshot before every batch** (see §5).
3. Apply with a tolerant applier: hunks are matched by text (chat UIs strip blank context lines and leading spaces); new files are created from `/dev/null` diffs or "New file" blocks; stray markers (`*** End Patch`) are removed. When several answers touch the same files, use a **3-way merge** against the answer's own base commit.
4. **Verify on real data**, not just compile: run the tests, then the real-data harness/probe named in the request, and compare with the pass criterion. Zero-effect patches ("compiles, numbers unchanged") are rejected.
5. Fix small slips (renames, a borrow, a missing import) — at most ~3 quick tries. Anything bigger goes back as a standalone follow-up with the exact failures and measurements.
6. Score every answer (A–D) in `llm2llm/roundNN/reconcile.md` with one line of evidence. Two helpers on the same hard task is fine on purpose — keep the better one.
7. Publish the adopted state to the mirror; new requests link to that commit.

## 4. Public source mirror (so helpers can read the code)

- A script (`scripts/publish_src.sh`) copies **only our own source and docs** into a separate mirror repo and pushes it. Never proprietary inputs, derived data, logs, or credentials.
- Scrub personal details (home paths, LAN addresses) **in docs and scripts only** — never rewrite source lines (helpers' context would no longer match our files).
- Host where the helpers can actually fetch: raw.githubusercontent.com worked for all of them; some sandboxes could not resolve other hosts. Verify every link returns `200 text/plain` before sending.
- Push with a dedicated deploy key used only for the mirror; never the owner's personal keys.
- Automating the helpers' chat **websites** is not done (terms of service, bot checks). The legitimate automation path is the providers' **APIs** (a small CLI that sends a request file and saves the answer).

## 5. A way back, always

- Before applying any batch: `tar --exclude=target -czf ../<project>-snapshots/src_<time>_<label>.tgz <src> scripts`.
- Every published mirror commit is a second safety net (`git show <commit>:<path>`).
- Merge/apply helpers must refuse to write when unsure: verify the base commit exists, write nothing unless the patch fully applies to its base, never write empty files, never overwrite an existing file with a "new" one.
- Restoring/overwriting files is confirmed with the owner first.

## 6. Logs and continuity

- `handoff.md` — current state, open work (top item = what to do next), rules; read first every session.
- `context-<project>.md` — one `[c-NNN]` line per step, newest at the bottom.
- `llm2llm/roundNN/reconcile.md` — answer scores with evidence.
- `scripts/check.sh quick` must say ALL PASS after every change (builds warning-free, tests, data invariants).
- A persistent memory/notes file holds the owner's standing rules.

---

## 7. How we want the code (performance-minded, platform-neutral)

**Architecture**
- **Generic interpreters fed by the original data** — never hand-made content or per-item fixes. One rule that works for all records beats a special case. Behaviour faithful to the original, bugs included (fixes later, deliberately).
- **Offline baking:** heavy work (parsing, decoding, mesh/texture conversion, data tables) happens in a PC baker; the runtime loads compact, versioned binary formats (magic + version + documented layout), shared assets stored once.
- Small crates with clear seams (format readers, runtime logic, renderer, tools); pure-logic crates are std-only and testable on PC.
- Formats evolve by version bump while still reading the previous version.

**Runtime performance**
- No heap allocation in the per-frame path; fixed or pre-sized capacities, allocated once (sized from real data counts plus headroom).
- Bounded work per frame (e.g. a ms budget for uploads); anything slow (loading, decoding, streaming, physics) runs on worker threads/cores — the main loop never stalls.
- Deterministic simulation: fixed timestep, no iteration-order or time-based randomness; identical inputs → bit-identical results.
- Sleep/cap expensive systems (e.g. physics bodies asleep until disturbed, hard cap on awake bodies) — cost scales with activity, not with scene size.
- Things that move or change (actors, physics objects, pick-ups) are **never** merged into static baked geometry.
- Measure before optimising; correctness first, then a dedicated optimisation pass with real numbers (benchmarks on the PC, then on the target).

**Robustness**
- Parsers are bounds-checked and never panic on real-world data; unknown/old variants are **parsed**, and genuinely unreadable records are skipped with a warning — one bad record never aborts the whole data set.
- Debug output via environment variables (e.g. `FNV_POSE_DEBUG=1`), generic (never hard-wired to one file name).
- Every bug fix leaves a short comment with its log id (`// c-123: why`).

**Tests**
- Unit tests from hand-built bytes (no proprietary data in tests), realistic layouts.
- Real-data harnesses on the PC (whole-data scans, coverage percentages, per-item extents) are the acceptance gate; their numbers are quoted in requests and logs.
