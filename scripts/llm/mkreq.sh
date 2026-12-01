#!/usr/bin/env bash
# mkreq.sh <id> <body.md> <path>... → llm2llm/current/<id>_LINKS_PASTE_GPT.md (header + body + pinned links)
set -eu; SP=$(cd "$(dirname "$0")" && pwd); id=$1; body=$2; shift 2
PIN=62a84fb10db9b8160c907240e02b06f174db9e4c; R=~/edits/projects/fo-nv-vita
out=$R/llm2llm/current/${id}_LINKS_PASTE_GPT.md
{ cat $SP/hdr.md; cat "$body"; echo; echo "## Our code (public, read-only, pinned at \`${PIN:0:7}\`; copy context lines EXACTLY; read anything else yourself: \`https://raw.githubusercontent.com/lanax8664/testing-ground/$PIN/<path>\`)"
  for p in "$@"; do [ -f "$R/$p" ] || { echo "MISSING FILE $p" >&2; exit 1; }; echo "- \`$p\`: https://raw.githubusercontent.com/lanax8664/testing-ground/$PIN/$p"; done; } > "$out"
echo "$out $(wc -c < "$out") bytes"
