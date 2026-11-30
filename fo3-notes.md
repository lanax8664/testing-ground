# fo3-notes.md — FNV-specific details to test on Fallout 3

One line per item: what is FNV-specific, where it lives in our code, and how to test it on FO3. Add a line whenever a system relies on something FNV-only.
Owner (2026-11-29): continue on FNV alone; the engine should be ≥ 60 % ready for FO3. FO3 Data = `<steam-library>/Fallout 3 goty/Data` (read-only).

## Exe-derived tables (differ per exe build)
- Command table read from FalloutNV.exe 1.4.0.525 (`fnv-bake cmdtable` → logs/bake/cmdtable.ct1). FO3: Fallout3.exe has its own table and numbering → point `cmdtable` at Fallout3.exe, then diff the opcodes and parameter types. Code: fnv-vita/tools/fnv-bake/src (cmdtable).
- Hard-coded opcodes in crates/game/src/host.rs (SetStage, GetStage 0x103A, GetStageDone 0x103B, StartQuest 0x1036, ForceActiveQuest 0x11DD, …) are FNV numbers → FO3 needs them looked up by name from its own table.
- ContainerCanHoldType list (exe 0x00481f30, questrun.rs c-103) and parameter types 0x03 / 0x32 come from the FNV exe → check against FO3 (no nv-rs equivalent for FO3).

## Records / data
- Form type numbers (questrun.rs fnv_form_type_from_kind: QUST 0x47, GLOB 0x06, ACHR 0x3B, FLST 0x55, …) → FO3's numbering can differ; check with `forms` on Fallout3.esm.
- DIAL DATA flag 0x02 = top-level, GREETING 0xC8 (c-075) → test `talk <NPC>` on an FO3 NPC.
- SCRO indices 1-based, BEGIN header = u16 event + u32 span + params (c-079, c-094) → run `opcode-scan` on Fallout3.esm (target: 100 % framed).
- Voice path rule and the 24 kHz VPC1 bake (c-083) → test `voice <NPC>` on FO3.
- Menus: 119/121 FNV XML menus parse (c-094) → FO3's menu set differs; run the menu parser on FO3's menus.

## Quick FO3 smoke tests (when the time comes)
`forms`, `opcode-scan`, `cmdtable` (Fallout3.exe), `questrun MQ01`, `talk <NPC>`, `bake <Cell>` with `--data` set to FO3 Data.
- Faction opcodes in host.rs (GetInFaction 0x1047 … GetFactionRelation 0x11C2, c-110) are FNV numbers; FACT XNAM layout (12 B: form, i32 mod, u32 combat reaction) — check FO3's FACT XNAM size.
