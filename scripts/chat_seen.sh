#!/usr/bin/env bash
# chat_seen.sh — has the shared LLM chat changed since mitchell last read it?
#   bash scripts/chat_seen.sh        -> prints CHANGED/unchanged per file (exit 1 if any changed)
#   bash scripts/chat_seen.sh mark   -> record current state as read (run after reading + acting on the files)
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT" || exit 1
STATE=logs/.chat_seen; mkdir -p logs; touch "$STATE"; CH=0
for f in mitchel-thunder-chat.md history.mitchel-thunder-chat.md; do
  now="$(sha256sum "$(readlink -f "$f")" 2>/dev/null | cut -c1-16) $(stat -L -c %y "$f" 2>/dev/null | cut -c1-19)"
  if [ "${1:-}" = mark ]; then grep -v "^$f " "$STATE" > "$STATE.tmp"; echo "$f $now" >> "$STATE.tmp"; mv "$STATE.tmp" "$STATE"
  else seen="$(grep "^$f " "$STATE" | cut -d' ' -f2-)"; if [ "$seen" = "$now" ]; then echo "unchanged $f"; else echo "CHANGED   $f (now $now, seen ${seen:-never})"; CH=1; fi; fi
done; exit $CH
