#!/usr/bin/env bash
# mkreq.sh <id> <body.md> <path>... → llm2llm/current/<id>_LINKS_PASTE_GPT.md
# = header rules + body + "start here" links + the full repository index (every .rs/.toml at the pin), so helpers never need to ask for a file.
set -eu; SP=$(cd "$(dirname "$0")" && pwd); id=$1; body=$2; shift 2
PIN=f0d70872537a481cc25d6d204bfa189d5f31aba6; R=~/edits/projects/fo-nv-vita; MIR=$R/../fnv-vita-mirror
RAW="https://raw.githubusercontent.com/lanax8664/testing-ground/$PIN"
out=$R/llm2llm/current/${id}_LINKS_PASTE_GPT.md
{ cat $SP/hdr.md; cat "$body"; echo
  echo "## Start here (pinned at \`${PIN:0:7}\`; copy context lines EXACTLY)"
  for p in "$@"; do [ -f "$R/$p" ] || { echo "MISSING FILE $p" >&2; exit 1; }; echo "- \`$p\`: $RAW/$p"; done
  echo; echo "## Repository index — every source file at this commit (read any of them; do not ask for them)"
  git -C "$MIR" ls-tree -r --name-only "$PIN" | grep -E '\.(rs|toml)$' | while read -r p; do echo "- $RAW/$p"; done
} > "$out"
echo "$out $(wc -c < "$out") bytes"
