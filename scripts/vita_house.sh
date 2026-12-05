#!/usr/bin/env bash
# vita_house.sh — build / deploy / fetch-log for the Vita house viewer (owner gate U-04). Run from repo root.
#   bash scripts/vita_house.sh build            # bake the house + build dist/fnvhouse.vpk (VPK) — no Vita needed
#   VITA_IP=192.168.x.y bash scripts/vita_house.sh push   # FTP (VitaShell SELECT, port 1337): VPK -> ux0:/data/, vpak -> ux0:/data/fnvhouse/
#   VITA_IP=192.168.x.y bash scripts/vita_house.sh pull   # fetch ux0:data/fnvhouse/log.txt -> logs/vita_house_<ts>.log
#   VER=2 bash scripts/vita_house.sh usb [mount]          # owner mounted ux0 over USB: copy vpk/fnvhouse_v2.vpk + pack
#   bash scripts/vita_house.sh usblog [mount]             # copy ux0:data/fnvhouse/log.txt -> logs/vita_house_latest.log
# Without FTP: copy dist/fnvhouse.vpk + logs/bake/GSDocMitchellHouse.vpak by USB (VitaShell), the .vpak into ux0:data/fnvhouse/.
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT" || exit 1
FTP_PORT="${FTP_PORT:-1337}"; TS="$(date +%Y%m%d_%H%M%S)"; mkdir -p dist logs
PAK=logs/bake/GSDocMitchellHouse.vpak
do_build(){
  (cd fnv-vita && cargo build --release -q && ./target/release/fnv-bake bake >/dev/null && ./target/release/fnv-bake check "../$PAK" >/dev/null) \
    || { echo "bake/check failed"; return 1; }
  (cd fnv-vita/apps/vita-house && cargo vita build vpk --release > /tmp/vita_build_$$.log 2>&1); st=$?
  if [ $st -ne 0 ] && grep -q "segment 1 overlaps" /tmp/vita_build_$$.log; then # c-264: grow ELF_GAP_PAD and rebuild once
    bash scripts/elf_gap_fix.sh
    (cd fnv-vita/apps/vita-house && cargo vita build vpk --release > /tmp/vita_build_$$.log 2>&1); st=$?
  fi
  grep -E '^(warning|error)|Building vpk|ELF_GAP' /tmp/vita_build_$$.log | cut -c1-120; rm -f /tmp/vita_build_$$.log; [ $st -eq 0 ] || { echo "BUILD FAILED (cargo vita exit $st) — dist/fnvhouse.vpk NOT updated"; return 1; }
  # c-220 guard: the exported newlib heap size must be a 4-aligned u32 >= 64 MiB (a misplaced attribute once exported a pad array → abort before main)
  local E=fnv-vita/apps/vita-house/target/armv7-sony-vita-newlibeabihf/release/vita-house.elf A; A=$(arm-vita-eabi-nm "$E" | awk '/ _newlib_heap_size_user$/{print $1}')
  local HV; HV=$(arm-vita-eabi-objdump -s --start-address=0x$A --stop-address=$(printf 0x%x $((0x$A+4))) "$E" | tail -1 | awk '{print $2}')
  HV=$((0x${HV:6:2}${HV:4:2}${HV:2:2}${HV:0:2}))
  if [ -z "$A" ] || [ $((0x$A % 4)) -ne 0 ] || [ "$HV" -lt $((64<<20)) ]; then echo "BUILD FAILED: _newlib_heap_size_user bad (addr=$A value=$HV)"; return 1; fi
  cp fnv-vita/apps/vita-house/target/armv7-sony-vita-newlibeabihf/release/vita-house.vpk dist/fnvhouse.vpk || return 1
  bash scripts/card_manifest.sh >/dev/null  # c-302: start-up data check list
  sha256sum dist/fnvhouse.vpk "$PAK" | cut -c1-16,65-; echo "BUILD OK -> dist/fnvhouse.vpk + $PAK"
}
do_push(){
  : "${VITA_IP:?set VITA_IP=<vita ip>  (VitaShell: SELECT starts FTP and shows the IP)}"
  curl -sS --connect-timeout 5 -T dist/fnvhouse.vpk "ftp://$VITA_IP:$FTP_PORT/ux0:/data/fnvhouse.vpk" && echo "uploaded ux0:data/fnvhouse.vpk (install it with VitaShell)"
  curl -sS --connect-timeout 5 --ftp-create-dirs -T "$PAK" "ftp://$VITA_IP:$FTP_PORT/ux0:/data/fnvhouse/GSDocMitchellHouse.vpak" && echo "uploaded ux0:data/fnvhouse/GSDocMitchellHouse.vpak"
}
do_pull(){
  : "${VITA_IP:?set VITA_IP=<vita ip>}"
  curl -sS --connect-timeout 5 "ftp://$VITA_IP:$FTP_PORT/ux0:/data/fnvhouse/log.txt" -o "logs/vita_house_$TS.log" \
    && { cp "logs/vita_house_$TS.log" logs/vita_house_latest.log; tail -25 logs/vita_house_latest.log; } || echo "no log (did the app run? FTP on?)"
}
# USB (VitaShell USB mode, ux0 mounted at /run/media/$USER/<id>): versioned VPK into vpk/, pack into data/fnvhouse/
usbmnt(){ ls -d /run/media/"$USER"/*/vpk 2>/dev/null | head -1 | xargs -r dirname; }
do_usb(){ M="${2:-$(usbmnt)}"; [ -d "$M/data" ] || { echo "ux0 not mounted"; return 1; }; V="${VER:?set VER=<n> (VPK version)}"
  # card wear (owner, via thunder): copy only changed bytes, keep only the newest VPK version on the card
  mkdir -p "$M/data/fnvhouse"; cp dist/fnvhouse.vpk "$M/vpk/fnvhouse_v$V.vpk" || return 1
  for old in "$M"/vpk/fnvhouse_v*.vpk; do [ "$old" = "$M/vpk/fnvhouse_v$V.vpk" ] || { rm -f "$old"; echo "removed old $(basename "$old")"; }; done
  # v10: every baked cell (SQUARE cycles them) with its .vcol/.spawn/.doors
  for f in logs/bake/{GS,WastelandNV_}*.{vpak,vcol,spawn,doors,items,npcs} logs/bake/*.dialogue logs/bake/quests.qst logs/bake/*.fog ${EXTRA:-}; do if cmp -s "$f" "$M/data/fnvhouse/$(basename "$f")"; then echo "unchanged, not copied: $(basename "$f")"; else cp "$f" "$M/data/fnvhouse/" && echo "copied $(basename "$f")"; fi; done
  sync && echo "copied fnvhouse_v$V.vpk to $M"; }
do_usblog(){ M="${2:-$(usbmnt)}"
  # verify the INSTALLED app is the latest build (v7 test actually ran v6: install had not happened)
  T=$(mktemp -d); unzip -o -q dist/fnvhouse.vpk eboot.bin -d "$T" 2>/dev/null
  if cmp -s "$T/eboot.bin" "$M/app/FNVHOUSE1/eboot.bin"; then echo "installed app = latest build (dist/fnvhouse.vpk)"; else echo "WARNING: installed ux0:app/FNVHOUSE1/eboot.bin differs from the latest build: reinstall the newest vpk/fnvhouse_vN.vpk"; fi; rm -rf "$T"
  # v16: R-button shots: move to logs/screens/vita/ (copy, verify, then delete from the card)
  mkdir -p logs/screens/vita; for s in "$M"/data/fnvhouse/shots/*.bmp; do [ -f "$s" ] || continue; d="logs/screens/vita/${TS}_$(basename "$s")"; cp "$s" "$d" && cmp -s "$s" "$d" && rm -f "$s" && echo "shot -> $d"; done
  cp "$M/data/fnvhouse/log.txt" "logs/vita_house_$TS.log" && cp "logs/vita_house_$TS.log" logs/vita_house_latest.log && tail -30 logs/vita_house_latest.log; }
case "${1:-build}" in build) do_build ;; push) do_push ;; pull) do_pull ;; usb) do_usb "$@" ;; usblog) do_usblog "$@" ;; *) echo "usage: build|push|pull|usb|usblog" ;; esac
