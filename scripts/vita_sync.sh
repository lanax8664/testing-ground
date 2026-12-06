#!/usr/bin/env bash
# vita_sync.sh — c-303: one command to bring the Vita card up to date over Wi-Fi (FTP, vitacompanion :1337).
#   VITA_IP=10.168.161.51 bash scripts/vita_sync.sh            # sync everything that changed
#   DRY=1 ...   list what would be sent;   VPK=114 ...   also send dist/fnvhouse.vpk as ux0:vpk/fnvhouse_v114.vpk
#   JOBS=4 parallel uploads (3 parallel ≈ 1.8 MiB/s vs 1 ≈ 1 MiB/s, measured 2026-12-05)
# Rules this enforces (lessons of 12-05):
#  - every file goes to <name>.tmp first and is renamed only when complete → an interrupted sync never
#    leaves empty or half-written files (286 files were emptied by an interrupted copy);
#  - sends a file when the card size differs or its md5 differs from the md5 last sent (logs/.card_state);
#  - one FTP listing per folder (no per-file probes), small files first, manifest.txt last;
#  - voice clips go as one voice.vca (vca-pack --folder voice), not 17k loose files;
#  - worlds go as split parts (vca-pack → $PARTS: <World>.<bx>_<by>.vca + <World>.vcx); a re-bake only
#    re-sends the parts whose bytes changed. Linux USB writes are not used (this card goes read-only).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
: "${VITA_IP:?set VITA_IP}"
FTP="ftp://$VITA_IP:1337"; CARD=ux0:/data/fnvhouse; SRC=logs/bake
PARTS=${PARTS:-<data-drive>/fo-nv-vita-data/vcaparts}; JOBS=${JOBS:-4}
STATE=logs/.card_state; CACHE=logs/.md5cache; touch "$STATE" "$CACHE"
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT

bash scripts/card_manifest.sh >/dev/null

# 1. Deploy list: "<local path>\t<card relative path>"
{
  ( cd "$SRC"; for f in *; do [ -f "$f" ] || continue
      case "$f" in *.glb|*.png|*_report.txt|*.mat-sources.txt|check.txt|autosteps.txt|log*.txt|snapshot_*|manifest.txt|*.vca) continue ;; esac
      n="${f%.*}"; [[ "$n" =~ ^(.+)_-?[0-9]+_-?[0-9]+$ ]] && continue      # exterior cells travel inside the parts
      if [ -f "$PARTS/cells.vcx" ]; then case "$f" in *.vpak|*.vcol|*.spawn|*.doors|*.items|*.npcs|*.act1|*.anm1|*.idm1|*.nav|*.dyn|*.containers|*.pick|*.acti|*.term|*.rpt1|*.dialogue|*.furn|*.refs) continue ;; esac; fi  # c-304: inside cells.<part>.vca
      printf '%s\t%s\n' "$SRC/$f" "$f"; done )
  ( cd "$SRC"; find ui ui_sounds sfx -type f 2>/dev/null | while read -r f; do printf '%s\t%s\n' "$SRC/$f" "$f"; done )
  [ -d "$PARTS" ] && for f in "$PARTS"/*.vca "$PARTS"/*.vcx; do [ -f "$f" ] && printf '%s\t%s\n' "$f" "$(basename "$f")"; done
} > "$W/deploy"
echo "deploy list: $(wc -l < "$W/deploy") files"

# 2. Card sizes: one listing per folder that the deploy list uses.
cut -f2 "$W/deploy" | xargs -I{} dirname {} | sort -u > "$W/dirs"
: > "$W/card"
while read -r d; do
  rel=$([ "$d" = . ] && echo "" || echo "$d/")
  curl -sS "$FTP//$CARD/$rel" 2>/dev/null | awk -v d="$rel" '$1 ~ /^-/ { n=$9; for (i = 10; i <= NF; i++) n = n " " $i; print d n "\t" $5 }' >> "$W/card" || true
done < "$W/dirs"

# 3. Local md5 (cached by size + mtime + path; one batch md5sum for the misses) and the send decision.
#    First run (no state for a path): a card file of the right size counts as sent (recorded, not re-sent).
cut -f1 "$W/deploy" | xargs -d "\n" stat -L -c "%s %Y %n" > "$W/stat"
awk 'NR == FNR { k = $2 " " $3 " " $4; c[k] = $1; next } { k = $1 " " $2 " " $3; if (!(k in c)) print $3 }' "$CACHE" "$W/stat" > "$W/miss"
if [ -s "$W/miss" ]; then
  echo "md5 of $(wc -l < "$W/miss") new/changed local files..."
  xargs -d "\n" md5sum < "$W/miss" | while read -r sum path; do echo "$sum $(stat -L -c "%s %Y" "$path") $path"; done >> "$CACHE"
fi
awk -F"\t" -v state="$STATE" -v card="$W/card" -v cache="$CACHE" -v st="$W/stat" -v seed="$W/seed" '
  BEGIN {
    while ((getline l < cache) > 0) { split(l, a, " "); md5[a[2] " " a[3] " " a[4]] = a[1] }
    while ((getline l < st) > 0) { split(l, a, " "); key[a[3]] = a[1] " " a[2] " " a[3]; size[a[3]] = a[1] }
    while ((getline l < state) > 0) { split(l, a, " "); sent[a[2]] = a[1] }
    while ((getline l < card) > 0) { split(l, a, "\t"); have[a[1]] = a[2] }
  }
  { loc = $1; rel = $2; s = md5[key[loc]]
    if (!(rel in sent) && have[rel] == size[loc]) { print s " " rel > seed; next }
    if (have[rel] != size[loc] || sent[rel] != s) print size[loc] "\t" loc "\t" rel "\t" s }' "$W/deploy" > "$W/send"
if [ -s "$W/seed" ] && [ "${DRY:-0}" != 1 ]; then cat "$W/seed" >> "$STATE"; echo "recorded $(wc -l < "$W/seed") files already on the card"; fi
sort -n "$W/send" -o "$W/send"
n=$(wc -l < "$W/send"); mb=$(awk -F'\t' '{ s += $1 } END { printf "%.0f", s / 1048576 }' "$W/send")
echo "to send: $n files, $mb MB (≈ $(( mb / 2 / 60 + 1 )) min at ~1.8 MiB/s)"
if [ "${DRY:-0}" = 1 ]; then cut -f3 "$W/send" | head -50; exit 0; fi

# 4. Parallel upload: <rel>.tmp, then DELE (ignored if absent) + RNFR/RNTO onto the real name.
send_one() { # <local> <rel> <md5>
  local l="$1" r="$2" s="$3" try
  for try in 1 2 3; do
    if curl -sS --ftp-method nocwd --ftp-create-dirs -T "$l" "$FTP//$CARD/$r.tmp" \
         -Q "-*DELE /$CARD/$r" -Q "-RNFR /$CARD/$r.tmp" -Q "-RNTO /$CARD/$r" 2>/dev/null; then
      echo "$s $r" >> "$W/ok"; echo "sent $r"; return 0
    fi
    echo "retry $try $r"
  done
  echo "FAILED $r"; return 0
}
export -f send_one; export FTP CARD W; : > "$W/ok"
cut -f2- "$W/send" | tr '\t' '\n' | xargs -d '\n' -n 3 -P "$JOBS" bash -c 'send_one "$0" "$1" "$2"'

# 5. Record what was sent (md5 per card path), then manifest.txt last, then the vpk.
if [ -s "$W/ok" ]; then
  awk 'NR == FNR { sent[$2] = $1; next } !($2 in sent) { print } END { for (r in sent) print sent[r], r }' "$W/ok" "$STATE" > "$W/state" && mv "$W/state" "$STATE"
fi
send_one "$SRC/manifest.txt" manifest.txt - >/dev/null && echo "manifest.txt sent"
if [ -n "${VPK:-}" ]; then
  curl -sS --ftp-method nocwd -T dist/fnvhouse.vpk "$FTP//ux0:/vpk/fnvhouse_v$VPK.vpk.tmp" \
    -Q "-*DELE /ux0:/vpk/fnvhouse_v$VPK.vpk" -Q "-RNFR /ux0:/vpk/fnvhouse_v$VPK.vpk.tmp" -Q "-RNTO /ux0:/vpk/fnvhouse_v$VPK.vpk" \
    && echo "vpk → ux0:vpk/fnvhouse_v$VPK.vpk"
fi
echo "sync done: $(wc -l < "$W/ok")/$n files sent; failures: $(( n - $(wc -l < "$W/ok") ))"
