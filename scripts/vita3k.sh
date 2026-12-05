#!/usr/bin/env bash
# vita3k.sh — c-286: functional tests in the Vita3K emulator (logic, menus, crashes; NOT performance/visual truth).
#   bash scripts/vita3k.sh firmware <PSVUPDAT.PUP>   install the owner's official firmware (once)
#   bash scripts/vita3k.sh install [vpk]             install dist/fnvhouse.vpk (default)
#   bash scripts/vita3k.sh run [seconds]             run FNVHOUSE1, then copy its log to logs/vita3k_latest.log
# The emulated ux0:data/fnvhouse is a symlink to logs/bake (no copies), so the app's runtime writes
# (save/, shaders/, its log) land there too.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
V3K="${V3K:-$HOME/tools/vita3k/Vita3K-x86_64.AppImage}"
PREF="${V3K_PREF:-$HOME/.local/share/Vita3K/Vita3K}"
case "${1:-run}" in
  firmware) "$V3K" --firmware "$2" ;;
  install)  "$V3K" "${2:-dist/fnvhouse.vpk}" --frontend sdl & sleep "${WAIT:-20}"; kill $! 2>/dev/null || true ;;
  run)
    mkdir -p "$PREF/ux0/data"
    [ -e "$PREF/ux0/data/fnvhouse" ] || ln -s "$ROOT/logs/bake" "$PREF/ux0/data/fnvhouse"
    timeout "${2:-120}" "$V3K" -r FNVHOUSE1 --frontend sdl > logs/vita3k_emu.log 2>&1 || true
    cp "$PREF/ux0/data/fnvhouse/log.txt" logs/vita3k_latest.log 2>/dev/null && echo "app log → logs/vita3k_latest.log" || echo "no app log (see logs/vita3k_emu.log)"
    ;;
esac
