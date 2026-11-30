# CLAUDE.md — fnv-vita (Fallout: New Vegas → PS Vita), read first

1. **Start every session by reading `handoff.md`** (state, rules, open work), then `INDEX.md` (pointer map). Governing principle: `docu-fo-nv-vita.md` **[D-00]** — build generic interpreters fed by the original game data, never hand-made content; behaviour faithful to the original, bugs included.
2. **Owner's rules:** Rust + Bash only (a little perl for setup is OK, TOML/YAML config OK, **no Python**). Never modify the game installs (checks C-01/C-01b). Run `bash scripts/check.sh quick` after every change (must say ALL PASS).
3. **Budget is tight:** be brief; let the helper LLMs (GPT, Gemini, Grok, DeepSeek) do the heavy coding. Write requests as **one self-contained paste file per request** in `llm2llm/current/PASTE_<round><part>_<helper>.md` (long context is fine, the task must be small: one deliverable file). Check GPT's answer first; judge every answer **on the real data** (compile, tests, PC harnesses like `fnv-bake questrun VCG01`), adopt, score it in `llm2llm/roundNN/reconcile.md`, turn failures into the next small request.
4. Log every step in `context-fo-nv-vita.md` (`[c-NNN]`, newest at the bottom) and keep `handoff.md` §6 "Open work" current.
5. Performance is on hold until the game runs; Vita kernel plugins only with the owner present.
