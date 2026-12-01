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
pull(){ curl -sS -q --ftp-method nocwd -o logs/vita_house_latest.log "$FTP//ux0:/data/fnvhouse/log.txt" && cp logs/vita_house_latest.log "logs/vita_house_$(date +%Y%m%d_%H%M%S).log" && echo "log pulled ($(wc -l < logs/vita_house_latest.log) lines)"
  mkdir -p logs/screens/vita; for f in $(curl -sS -q --ftp-method nocwd -l "$FTP//ux0:/data/fnvhouse/shots/" 2>/dev/null); do curl -sS -q --ftp-method nocwd -o "logs/screens/vita/$(date +%Y%m%d_%H%M%S)_$f" "$FTP//ux0:/data/fnvhouse/shots/$f" && echo "shot $f"; done; }
case "${1:-ping}" in
  ping) vc version ;;
  selftest) take; f=$(mktemp); if [ "${2:-on}" = on ]; then up "$f" "ux0:/data/fnvhouse/selftest_on" && echo "selftest ON (next launch logs quest-selftest totals)"; else curl -sS -q --ftp-method nocwd -Q "DELE /ux0:/data/fnvhouse/selftest_on" "$FTP//ux0:/data/" >/dev/null && echo "selftest OFF"; fi; rm -f "$f"; give ;;
  vpk) take; : "${VER:?set VER=N}"; up dist/fnvhouse.vpk "ux0:/vpk/fnvhouse_v$VER.vpk" && echo "copied → ux0:vpk/fnvhouse_v$VER.vpk (owner installs in VitaShell)"; give ;;
  install) take; T=$(mktemp -d); unzip -q dist/fnvhouse.vpk -d "$T" || exit 1
    # folders first (the plugin needs MKD; --ftp-create-dirs + nocwd does not create nested dirs), then files
    curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/pkg_fnvhouse" "$FTP//ux0:/data/" >/dev/null 2>&1
    (cd "$T" && find . -mindepth 1 -type d | sort | while read -r d; do curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/pkg_fnvhouse/${d#./}" "$FTP//ux0:/data/" >/dev/null 2>&1; done)
    fails=0; while read -r f; do up "$T/${f#./}" "ux0:/data/pkg_fnvhouse/${f#./}" || fails=$((fails+1)); done < <(cd "$T" && find . -type f); rm -rf "$T"
    [ "$fails" = 0 ] || { echo "upload failed for $fails file(s)"; give; exit 1; }
    vc "quit $TID" >/dev/null; r=$(vc "promote ux0:/data/pkg_fnvhouse"); echo "$r"; case "$r" in *rror*) give; exit 1 ;; esac; echo "installed $TID"
      curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/fnvhouse/voice" "$FTP//ux0:/data/" >/dev/null 2>&1; for f in logs/bake/voice/*.pcm; do [ -f "$f" ] || continue; rs=$(curl -sSI -q --ftp-method nocwd "$FTP//ux0:/data/fnvhouse/voice/$(basename "$f")" 2>/dev/null | awk '/Content-Length/{print $2+0}'); [ "$rs" = "$(stat -c %s "$f")" ] && continue; up "$f" "ux0:/data/fnvhouse/voice/$(basename "$f")" || echo "FAILED $(basename "$f")"; done; echo "voice files synced"; give ;;
  data) take; for f in logs/bake/{GS,WastelandNV}*.{vpak,vcol,spawn,doors,fog,items,npcs,act1,nav,dyn} logs/bake/*.dialogue logs/bake/quests.qst logs/bake/quests.qpk logs/bake/cmdtable.ct1 logs/bake/items.it1 logs/bake/gmst.gms1 logs/bake/packages.pk1 logs/bake/actors.av1; do [ -f "$f" ] || continue
      rs=$(curl -sSI -q --ftp-method nocwd "$FTP//ux0:/data/fnvhouse/$(basename "$f")" 2>/dev/null | awk '/Content-Length/{print $2+0}')
      # c-167: same size is not same content (a rebake moves vertices, not bytes): skip only when size AND the md5 we last sent match
      sum=$(md5sum "$f" | cut -c1-32); [ "$rs" = "$(stat -c %s "$f")" ] && grep -qx "$sum $(basename "$f")" logs/.vita_sent.md5 2>/dev/null && continue
      up "$f" "ux0:/data/fnvhouse/$(basename "$f")" && { echo "uploaded $(basename "$f")"; grep -v " $(basename "$f")$" logs/.vita_sent.md5 2>/dev/null > logs/.vita_sent.tmp; echo "$sum $(basename "$f")" >> logs/.vita_sent.tmp; mv logs/.vita_sent.tmp logs/.vita_sent.md5; }; done
      curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/fnvhouse/voice" "$FTP//ux0:/data/" >/dev/null 2>&1; for f in logs/bake/voice/*.pcm; do [ -f "$f" ] || continue; rs=$(curl -sSI -q --ftp-method nocwd "$FTP//ux0:/data/fnvhouse/voice/$(basename "$f")" 2>/dev/null | awk '/Content-Length/{print $2+0}'); [ "$rs" = "$(stat -c %s "$f")" ] && continue; up "$f" "ux0:/data/fnvhouse/voice/$(basename "$f")" || echo "FAILED $(basename "$f")"; done; echo "voice files synced"; curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/fnvhouse/ui" "$FTP//ux0:/data/" >/dev/null 2>&1; for f in logs/bake/ui/*.vfn logs/bake/ui/hud_main_menu.vui; do [ -f "$f" ] && { up "$f" "ux0:/data/fnvhouse/ui/$(basename "$f")" || echo "FAILED $(basename "$f")"; }; done; for d in $(cd logs/bake/ui && find menus -type d); do curl -sS -q --ftp-method nocwd -Q "MKD /ux0:/data/fnvhouse/ui/$d" "$FTP//ux0:/data/" >/dev/null 2>&1; done; for f in $(cd logs/bake/ui && find menus -name "*.xml"); do up "logs/bake/ui/$f" "ux0:/data/fnvhouse/ui/$f" || echo "FAILED $f"; done; echo "ui files synced (c-164, menus c-194)"; give ;;
  run) take; vc "screen on" >/dev/null; vc "quit $TID"; vc "launch $TID"; sleep "${2:-60}"; vc "quit $TID"; sleep 5; vc "screen off" >/dev/null; pull; give ;; # display must be on (vblank); no FTP during a run (it stalls card reads); pull ≥5 s after quit
  cmd) vc "${2:?command}" ;;
  pull) pull ;;
  *) echo "usage: ping|vpk|selftest on|off|install|data|run [s]|cmd '<c>'|pull" ;;
esac
