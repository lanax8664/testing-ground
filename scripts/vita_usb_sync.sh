#!/usr/bin/env bash
# vita_usb_sync.sh — c-280: copy baked data to the Vita card over USB (VitaShell USB mode).
#   bash scripts/vita_usb_sync.sh [fnv|fo3]   (default fnv)
# Interiors + global files → ux0:data/<app>/, exterior cells → ux0:data/<app>/<World>/ (per-worldspace
# folders: exFAT scans a folder per lookup, so no folder may hold tens of thousands of files).
# Only exterior cells with content are copied (empty grid cells bake to ~1.3 KB packs).
# rsync --checksum: only changed files are written (card wear). Removes old flat exterior copies.
set -euo pipefail
# c-283: Linux exFAT cannot fully maintain the Vita card (2 FATs); every rsync stops at the first error.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
GAME="${1:-fnv}"; case "$GAME" in fnv) SRC=logs/bake; APP=fnvhouse ;; fo3) SRC=logs/fo3; APP=fo3house ;; *) echo "usage: $0 [fnv|fo3]"; exit 2 ;; esac
DEV=${VITA_DEV:-/dev/sdc}; lsblk "$DEV" >/dev/null 2>&1 || { echo "Vita card not attached ($DEV)"; exit 1; }
M=$(lsblk -no MOUNTPOINT "$DEV"); [ -n "$M" ] || M=$(udisksctl mount -b "$DEV" | sed -n 's/.* at //p'); D="$M/data/$APP"; mkdir -p "$D"
EXT='vpak vcol spawn doors items npcs act1 anm1 idm1 nav dyn containers pick acti rpt1'
L=$(mktemp); trap 'rm -f "$L"' EXIT
# 1. interiors + globals (flat); SKIP_FLAT=1 skips this step (c-283)
if [ "${SKIP_FLAT:-0}" != 1 ]; then
( cd "$SRC"; for f in *; do [ -f "$f" ] || continue; case "$f" in *.glb|*.png|*_report.txt|*.mat-sources.txt|check.txt) continue ;; esac
  n="${f%.*}"; if [[ "$n" =~ ^(.+)_-?[0-9]+_-?[0-9]+$ ]]; then continue; fi; echo "$f"; done; find ui ui_sounds voice sfx -type f 2>/dev/null ) > "$L"
rsync -r --checksum --files-from="$L" "$SRC/" "$D/" --stats | grep -E "files transferred|Total transferred file size"
fi
# 2. exterior cells with content, per worldspace
for world in $(cd "$SRC" && ls *.vpak 2>/dev/null | sed -nE 's/^(.+)_-?[0-9]+_-?[0-9]+\.vpak$/\1/p' | sort -u); do
  ( cd "$SRC"; for p in ${world}_*.vpak; do [ "$(stat -c %s "$p")" -gt 4096 ] || continue; b="${p%.vpak}"; for e in $EXT; do [ -f "$b.$e" ] && echo "$b.$e"; done; done ) > "$L"
  mkdir -p "$D/$world"; printf "%s: " "$world"; rsync -r --checksum --files-from="$L" "$SRC/" "$D/$world/" --stats | grep -E "files transferred" | tr '\n' ' '; echo
  find "$D" -maxdepth 1 -name "${world}_*" -type f -delete   # old flat copies
done
sync; echo "synced → $D"; [ "${KEEP_MOUNTED:-0}" = 1 ] || udisksctl unmount -b "$DEV"
