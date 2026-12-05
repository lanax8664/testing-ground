#!/usr/bin/env bash
# card_manifest.sh — c-302: write logs/bake/manifest.txt ("size path" per global data file) for the app's
# start-up data check (stale or empty files on the card are named in the log: v113 ran on old data unnoticed).
# Cells are not listed (too many; each cell load already reports its own read errors).
set -eu; cd "$(dirname "$0")/../logs/bake"
{ for f in *; do [ -f "$f" ] || continue
    case "$f" in *.glb|*.png|*_report.txt|*.mat-sources.txt|check.txt|autosteps.txt|log*.txt|snapshot_*|manifest.txt|*.vca) continue ;; esac
    case "$f" in *.vpak|*.vcol|*.spawn|*.doors|*.items|*.npcs|*.act1|*.anm1|*.idm1|*.nav|*.dyn|*.containers|*.pick|*.acti|*.term|*.rpt1|*.fog|*.dialogue) continue ;; esac
    echo "$(stat -L -c%s "$f") $f"; done
  find ui -maxdepth 1 -type f \( -name '*.vui' -o -name '*.vfn' -o -name '*.ini' -o -name '*.bin' -o -name '*.iic' \) -printf '%s %p\n'
  [ -f ui_sounds/index.bin ] && echo "$(stat -c%s ui_sounds/index.bin) ui_sounds/index.bin"
} > manifest.txt
echo "manifest: $(wc -l < manifest.txt) files"
