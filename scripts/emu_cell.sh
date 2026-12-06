#!/usr/bin/env bash
# c-372: one emulator run in a cell, then restore the default autosteps.
#   bash scripts/emu_cell.sh <CellEDID> [quit_at_s=60] [run_s=130] [grep-regex]
# Uses scripts/vita3k.sh (install + run); log → logs/vita3k_latest.log; prints matching lines.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CELL=${1:?cell EDID}; QUIT=${2:-60}; RUN=${3:-130}; RE=${4:-PANIC|furniture:|blob_draws|fps=}
trap 'cp "$ROOT/checklists/autosteps.freeside.txt" "$ROOT/logs/bake/autosteps.txt"' EXIT
printf '25 goto %s\n%s quit\n' "$CELL" "$QUIT" > "$ROOT/logs/bake/autosteps.txt"
WAIT=25 bash "$ROOT/scripts/vita3k.sh" install >/dev/null 2>&1
bash "$ROOT/scripts/vita3k.sh" run "$RUN" >/dev/null 2>&1 || true
grep -E "$RE" "$ROOT/logs/vita3k_latest.log" | cut -c1-220 | tail -40
