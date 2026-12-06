#!/usr/bin/env bash
# pack_cells_zip.sh — c-284: pack exterior cells (non-empty, runtime files only) into uncompressed zips
# of at most ~1.9 GB, each entry "<World>/<file>". Send them over FTP and extract them in VitaShell inside
# ux0:data/<app>/ — the Vita writes its own card (Linux exFAT can't write the Vita card safely, c-283).
#   bash scripts/pack_cells_zip.sh [fnv|fo3] [outdir]
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
case "${1:-fnv}" in fnv) SRC="$ROOT/logs/bake" ;; fo3) SRC="$ROOT/logs/fo3" ;; esac
OUT="${2:-<data-drive>/fo-nv-vita-data/cellzips}"; mkdir -p "$OUT"
LIMIT=$((1900*1048576)); EXT='vpak vcol spawn doors items npcs act1 anm1 idm1 nav dyn containers pick acti rpt1'
STAGE=$(mktemp -d); trap 'rm -rf "$STAGE"' EXIT
cd "$SRC"
for world in $(ls *.vpak | sed -nE 's/^(.+)_-?[0-9]+_-?[0-9]+\.vpak$/\1/p' | sort -u); do
  part=1; size=0; list="$STAGE/list"; : > "$list"; mkdir -p "$STAGE/$world"
  flush() { [ -s "$list" ] || return 0; z="$OUT/${world}_part$(printf %02d $part).zip"; rm -f "$z"
    (cd "$STAGE" && zip -q -0 "$z" -@ < "$list"); echo "$(basename "$z"): $(wc -l < "$list") files, $((size/1048576)) MB"
    part=$((part+1)); size=0; : > "$list"; }
  for p in ${world}_*.vpak; do
    [ "$(stat -c %s "$p")" -gt 4096 ] || continue; b="${p%.vpak}"
    for e in $EXT; do [ -f "$b.$e" ] || continue
      ln -sf "$SRC/$b.$e" "$STAGE/$world/$b.$e"; s=$(stat -c %s "$b.$e")
      if [ $((size+s)) -gt $LIMIT ]; then flush; fi
      echo "$world/$b.$e" >> "$list"; size=$((size+s)); done
  done; flush
done
