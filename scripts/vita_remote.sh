#!/usr/bin/env bash
# vita_remote.sh — unattended device tests over Wi-Fi via vitacompanion 1.11 (FTP :1337, commands :1338).
# Owner set-up once: see docs in context c-061. Token rule: only one LLM uses the Vita at a time → lock file
# ~/edits/projects/open-thunder/vita.lock ("<nick> <start time>"); this script takes and releases it.
#   VITA_IP=192.168.x.y bash scripts/vita_remote.sh <cmd>
#   ping                 → `version` (proves the plugin answers)
#   vpk  (VER=N)         → copy dist/fnvhouse.vpk to ux0:vpk/fnvhouse_vN.vpk for the owner to install (usual test path)
#   install              → upload the unpacked dist/fnvhouse.vpk to ux0:data/pkg_fnvhouse and `promote` it
#   data                 → upload changed packs from logs/bake to ux0:data/fnvhouse/ (only files whose size changed)
#   run [seconds]        → quit, launch FNVHOUSE1, wait, quit, then pull log + shots
#   cmd '<commands>'     → raw command line, e.g. 'press cross; wait 100ms; release cross'
#   pull                 → fetch ux0:data/fnvhouse/log.txt → logs/vita_house_latest.log (+ shots)
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT" || exit 1
: "${VITA_IP:?set VITA_IP (VitaShell or Settings > Network shows it)}"
NICK="${NICK:-mitchell}"; LOCK=~/edits/projects/open-thunder/vita.lock; TID=FNVHOUSE1
FTP="ftp://$VITA_IP:1337"
vc(){ printf '%s\n' "$1" | nc -w 120 "$VITA_IP" 1338 2>/dev/null; }
take(){ if [ -f "$LOCK" ] && ! grep -q "^$NICK " "$LOCK"; then echo "Vita busy: $(cat "$LOCK")"; exit 2; fi; echo "$NICK $(date -Is)" > "$LOCK"; }
give(){ grep -q "^$NICK " "$LOCK" 2>/dev/null && rm -f "$LOCK"; }
up(){ curl -sS -q --ftp-method nocwd --ftp-create-dirs -T "$1" "$FTP//$2"; }
# c-209 (owner: "checksum when copying"): every copy is read back and md5-compared, 2 retries.
# Skips a file only when the card size matches AND the md5 we last verified matches; VERIFY=1 reads back every file.
remsize(){ curl -sSI -q --ftp-method nocwd "$FTP//$1" 2>/dev/null | awk '/Content-Length/{print $2+0}'; }
readback_ok(){ local t; t=$(mktemp); curl -sS -q --ftp-method nocwd -o "$t" "$FTP//$2" 2>/dev/null; local a b; a=$(md5sum < "$1" | cut -c1-32); b=$(md5sum < "$t" | cut -c1-32); rm -f "$t"; [ "$a" = "$b" ]; }
SYNC_UP=0; SYNC_SKIP=0; SYNC_FAIL=0
sync_file(){ # <local> <remote path without ftp prefix>
  local f="$1" r="$2" key="${2#ux0:/data/fnvhouse/}" sum; sum=$(md5sum "$f" | cut -c1-32)
  if [ "$(remsize "$r")" = "$(stat -c %s "$f")" ] && grep -qx "$sum $key" logs/.vita_sent.md5 2>/dev/null; then
    if [ "${VERIFY:-0}" != 1 ] || readback_ok "$f" "$r"; then SYNC_SKIP=$((SYNC_SKIP+1)); return 0; fi
    echo "MISMATCH on card: $key → re-sending"
  fi
  local try; for try in 1 2 3; do
    up "$f" "$r" && readback_ok "$f" "$r" && { grep -v " $key$" logs/.vita_sent.md5 2>/dev/null > logs/.vita_sent.tmp; echo "$sum $key" >> logs/.vita_sent.tmp; mv logs/.vita_sent.tmp logs/.vita_sent.md5; echo "sent+verified $key"; SYNC_UP=$((SYNC_UP+1)); return 0; }
    echo "retry $try: $key (md5 differs after copy)"
  done; echo "FAILED $key"; SYNC_FAIL=$((SYNC_FAIL+1)); return 1; }
mkd(){ curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/fnvhouse/$1" "$FTP//ux0:/data/" >/dev/null 2>&1; }
sync_all(){
  for f in logs/bake/{GS,WastelandNV,Freeside}*.{vpak,vcol,spawn,doors,fog,items,npcs,act1,nav,dyn,containers,pick,acti,idm1,anm1,rpt1} logs/bake/*.dialogue logs/bake/actor_base.abt1 logs/bake/mapmarkers.txt logs/bake/quests.qst logs/bake/quests.qpk logs/bake/triggers.txt logs/bake/cmdtable.ct1 logs/bake/items.it1 logs/bake/packages.pk1 logs/bake/actors.av1; do [ -f "$f" ] && sync_file "$f" "ux0:/data/fnvhouse/$(basename "$f")"; done
  # c-257: gmst.gms1 only if it is not smaller than the copy last sent (a fresh gmst-bake shrank it to ~30 KB once)
  G=logs/bake/gmst.gms1; if [ -f $G ]; then if [ "$(stat -c %s $G)" -ge "${GMST_MIN_BYTES:-60000}" ]; then sync_file $G ux0:/data/fnvhouse/gmst.gms1; else echo "SKIP gmst.gms1: only $(stat -c %s $G) bytes (< ${GMST_MIN_BYTES:-60000}); pull the Vita copy back first"; fi; fi
  # c-276: CREATIVE=1 creates ux0:data/fnvhouse/creative (owner test aid: caps, fast travel)
  if [ -n "${CREATIVE:-}" ]; then c=$(mktemp); up "$c" ux0:/data/fnvhouse/creative && echo "creative mode file set"; rm -f "$c"; fi
  mkd voice; for f in logs/bake/voice/*.pcm; do [ -f "$f" ] && sync_file "$f" "ux0:/data/fnvhouse/voice/$(basename "$f")"; done
  mkd sfx; for f in logs/bake/sfx/*; do [ -f "$f" ] && sync_file "$f" "ux0:/data/fnvhouse/sfx/$(basename "$f")"; done # c-213 (64C)
  if [ -n "${MUSIC:-}" ]; then mkd music; for f in logs/bake/music/*; do [ -f "$f" ] && sync_file "$f" "ux0:/data/fnvhouse/music/$(basename "$f")"; done; fi # c-224 (64E): ~56 MB for Goodsprings, opt-in MUSIC=1
  mkd ui; for f in logs/bake/ui/*.vfn logs/bake/ui/*.vui logs/bake/ui/item_icons.iic logs/bake/ui/loadscreens.bin logs/bake/ui/loadscreen_textures.bin logs/bake/ui/*.ini; do [ -f "$f" ] && sync_file "$f" "ux0:/data/fnvhouse/ui/$(basename "$f")"; done
  mkd ui_sounds; for f in logs/bake/ui_sounds/*; do [ -f "$f" ] && sync_file "$f" "ux0:/data/fnvhouse/ui_sounds/$(basename "$f")"; done # c-234 (64-F3)
  mkd music; [ -f logs/bake/music/title.pcm ] && sync_file logs/bake/music/title.pcm ux0:/data/fnvhouse/music/title.pcm # c-234 (68-B2 main menu)
  for d in $(cd logs/bake/ui && find menus -type d); do mkd "ui/$d"; done
  for f in $(cd logs/bake/ui && find menus -name "*.xml"); do sync_file "logs/bake/ui/$f" "ux0:/data/fnvhouse/ui/$f"; done
  echo "sync: $SYNC_UP sent+verified, $SYNC_SKIP unchanged$([ "${VERIFY:-0}" = 1 ] && echo ' (read back OK)'), $SYNC_FAIL FAILED"; [ "$SYNC_FAIL" = 0 ]; }
pull(){ curl -sS -q --ftp-method nocwd -o logs/vita_house_latest.log "$FTP//ux0:/data/fnvhouse/log.txt" && cp logs/vita_house_latest.log "logs/vita_house_$(date +%Y%m%d_%H%M%S).log" && echo "log pulled ($(wc -l < logs/vita_house_latest.log) lines)"
  mkdir -p logs/screens/vita; for f in $(curl -sS -q --ftp-method nocwd -l "$FTP//ux0:/data/fnvhouse/shots/" 2>/dev/null); do curl -sS -q --ftp-method nocwd -o "logs/screens/vita/$(date +%Y%m%d_%H%M%S)_$f" "$FTP//ux0:/data/fnvhouse/shots/$f" && echo "shot $f"; done; }
case "${1:-ping}" in
  ping) vc version ;;
  selftest) take; f=$(mktemp); if [ "${2:-on}" = on ]; then up "$f" "ux0:/data/fnvhouse/selftest_on" && echo "selftest ON (next launch logs quest-selftest totals)"; else curl -sS -q --ftp-method nocwd -Q "DELE /ux0:/data/fnvhouse/selftest_on" "$FTP//ux0:/data/" >/dev/null && echo "selftest OFF"; fi; rm -f "$f"; give ;;
  vpk) take; : "${VER:?set VER=N}"; N=$(find fnv-vita/apps/vita-house/src fnv-vita/crates -name "*.rs" -newer dist/fnvhouse.vpk | head -3); if [ -n "$N" ]; then echo "REFUSED: dist/fnvhouse.vpk is older than the sources ($N …) — the last build failed? (c-244)"; exit 1; fi; up dist/fnvhouse.vpk "ux0:/vpk/fnvhouse_v$VER.vpk" && readback_ok dist/fnvhouse.vpk "ux0:/vpk/fnvhouse_v$VER.vpk" && echo "md5 verified" && echo "copied → ux0:vpk/fnvhouse_v$VER.vpk (owner installs in VitaShell)"; give ;;
  install) take; T=$(mktemp -d); unzip -q dist/fnvhouse.vpk -d "$T" || exit 1
    # folders first (the plugin needs MKD; --ftp-create-dirs + nocwd does not create nested dirs), then files
    curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/pkg_fnvhouse" "$FTP//ux0:/data/" >/dev/null 2>&1
    (cd "$T" && find . -mindepth 1 -type d | sort | while read -r d; do curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/pkg_fnvhouse/${d#./}" "$FTP//ux0:/data/" >/dev/null 2>&1; done)
    fails=0; while read -r f; do up "$T/${f#./}" "ux0:/data/pkg_fnvhouse/${f#./}" || fails=$((fails+1)); done < <(cd "$T" && find . -type f); rm -rf "$T"
    [ "$fails" = 0 ] || { echo "upload failed for $fails file(s)"; give; exit 1; }
    vc "quit $TID" >/dev/null; r=$(vc "promote ux0:/data/pkg_fnvhouse"); echo "$r"; case "$r" in *rror*) give; exit 1 ;; esac; echo "installed $TID"
      curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/fnvhouse/voice" "$FTP//ux0:/data/" >/dev/null 2>&1; for f in logs/bake/voice/*.pcm; do [ -f "$f" ] || continue; rs=$(curl -sSI -q --ftp-method nocwd "$FTP//ux0:/data/fnvhouse/voice/$(basename "$f")" 2>/dev/null | awk '/Content-Length/{print $2+0}'); [ "$rs" = "$(stat -c %s "$f")" ] && continue; up "$f" "ux0:/data/fnvhouse/voice/$(basename "$f")" || echo "FAILED $(basename "$f")"; done; echo "voice files synced"; give ;;
  data) take; sync_all; rc=$?; give; exit $rc ;;
  verify) take; VERIFY=1 sync_all; rc=$?; give; exit $rc ;; # c-209: read every file back from the card, re-send mismatches
  run) take; vc "screen on" >/dev/null; vc "quit $TID"; vc "launch $TID"; sleep "${2:-60}"; vc "quit $TID"; sleep 5; vc "screen off" >/dev/null; pull; give ;; # display must be on (vblank); no FTP during a run (it stalls card reads); pull ≥5 s after quit
  cmd) vc "${2:?command}" ;;
  pull) pull ;;
  *) echo "usage: ping|vpk|selftest on|off|install|data|verify|run [s]|cmd '<c>'|pull" ;;
esac
