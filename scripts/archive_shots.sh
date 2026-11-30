#!/usr/bin/env bash
# archive_shots.sh — move Vita screenshots into archive-of-development/ (uncommitted, owner 2026-11-28), in batches:
# copy → verify byte-for-byte (cmp) → only then delete from the card. Sources:
#   ux0:picture/SCREENSHOT/**  (PS+START system shots, JPG; may include other apps' shots)
#   ux0:data/fnvhouse/shots/*  (our R-button BMPs; usually already moved by vita_house.sh usblog → logs/screens/vita)
# Usage: bash scripts/archive_shots.sh [mount] [batch_size]
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT" || exit 1
M="${1:-$(ls -d /run/media/"$USER"/*/picture 2>/dev/null | head -1 | xargs -r dirname)}"; B="${2:-10}"
[ -d "$M/picture" ] || { echo "ux0 not mounted"; exit 1; }
DST=archive-of-development/screens; mkdir -p "$DST"
mapfile -t FILES < <(find "$M/picture/SCREENSHOT" "$M/data/fnvhouse/shots" -type f \( -iname '*.jpg' -o -iname '*.bmp' -o -iname '*.png' \) 2>/dev/null | sort)
moved=0; kept=0; i=0
for f in "${FILES[@]}"; do
  day=$(date -r "$f" +%Y-%m-%d); mkdir -p "$DST/$day"; d="$DST/$day/$(basename "$f")"
  [ -e "$d" ] && ! cmp -s "$f" "$d" && d="$DST/$day/$(date -r "$f" +%H%M%S)_$(basename "$f")"
  if cp -p "$f" "$d" && cmp -s "$f" "$d"; then rm -f "$f"; moved=$((moved+1)); else echo "KEPT (copy failed): $f"; kept=$((kept+1)); fi
  i=$((i+1)); if [ $((i % B)) -eq 0 ]; then sync; echo "batch done: $i/${#FILES[@]}"; fi
done
# our R shots already pulled by usblog: move them into the archive as well (local move, no card involved)
for f in logs/screens/vita/*.bmp; do [ -f "$f" ] || continue; day=$(date -r "$f" +%Y-%m-%d); mkdir -p "$DST/$day"; mv -n "$f" "$DST/$day/"; done
find "$M/picture/SCREENSHOT" -mindepth 1 -type d -empty -delete 2>/dev/null; sync
echo "archived $moved file(s) to $DST, kept $kept on the card"
