# CLAUDE.md — fo3-vita (@IX03). Read first, then STATE.md (@IX04). Lookups: idx/AREAS.md, `scripts/idx.sh find @CODE`.

Goal: **a working Fallout 3 (GOTY) on the PS Vita, recycling as much existing code as possible** (New Vitas, NVForever, OpenMW, …; GPL-3). **Test in the local Vita3K emulator (`~/tools/vita3k`, read-only folder) every few iterations**; real Vita only at milestones. **Delivery speed first**: working first, rough is fine; a long polishing phase (performance, faithfulness) comes after.

## Owner's rules
1. **Rust + Bash only. No Python, anywhere** (tools, checks, one-offs). Perl only for one-off setup edits, never in what ships. TOML/YAML/JSON config OK. Vita runtime = pure Rust.
2. **Never modify the game installs** (`/mnt/internal-dsk/SteamLibrary/steamapps/common/{Fallout 3 goty,Fallout New Vegas}`). Cook output → `/mnt/internal-dsk/fo-nv-vita-data/fo3cook/`.
3. **Every heavy job via `scripts/capped.sh`** (cargo, cooks): keeps 1.5 GB+ RAM and core 0 free (the laptop froze from OOM on 12-06).
4. **Behaviour from the original data**; generic systems, nothing hand-made per place. If the data can't decide, pick the most normal option and mark `CHOICE`.
5. **Take code and knowledge freely** from New Vitas, NVForever, OpenMW (esm4), xEdit, SugarBomb — credit every source in `CREDITS-FO3.md` and the file header.
6. **Keep it open source**; push with `scripts/push.sh` (GitLab private main + GitHub `testing-ground` branch `fo3-vita`; never push GitHub `main`).
7. **Budget is tight:** be brief, no narration, don't over-research. The lead wires modules and builds big cross-cutting systems; helpers get small one-file tasks.
8. **Index everything:** new topic/file/key function → `scripts/idx.sh new AA "title" path` + one `// @AA00 title` comment; `scripts/idx.sh build` must say OK. Docs and index stay lean.
9. **Log each step** in `LOG.md` (one line, with codes); keep `STATE.md` current.
10. **Vita card:** data over FTP only (no bulk Linux USB writes, never fsck the card). Kernel plugins only with the owner present. Never circumvent DRM.
11. **Don't re-cook everything per change:** test on one cell/step (`nvv-cooker --only <step>`), full cook only before a device trip.

## Helpers (GPT, Gemini, Grok, DeepSeek; the owner pastes)
- One request = one paste file `llm2llm/current/<id>_<topic>.md`, id from `scripts/next-id.sh` (A1–A10, B1–B10 … Z10; then archive the cycle in `llm2llm/cycleN/`, 11 per run), **standalone** (helpers get wiped), **≤ 2400 lines**, one deliverable file. Link code on GitHub (`testing-ground/tree/fo3-vita`) instead of pasting big files.
- Never send game text (dialogue, books) to helpers; editor IDs and form IDs are fine.
- Judge answers on real data (compile, run the cook/tools), check GPT's first, record the verdict in `llm2llm/STATUS.md`.
