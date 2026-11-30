#!/usr/bin/env bash
# llm_extract.sh <answer.md> <dest_root> — writes every "## FILE <path>" + following ```rust/```toml/```bash block
# of a helper answer into <dest_root>/<path>. Prints path + line count. Never writes outside <dest_root>.
set -eu
SRC="$1"; DST="$2"
awk -v dst="$DST" '
  /^## FILE / { path=$3; gsub(/`/, "", path); want=1; next }
  want && /^```/ && !inb { inb=1; next }
  inb && /^```[[:space:]]*$/ { inb=0; want=0; close(out); print out, n; n=0; next }
  inb { if (n==0) { out=dst "/" path; if (path ~ /\.\.\//) { print "refusing path " path > "/dev/stderr"; exit 1 }
                    d=out; sub(/\/[^\/]*$/, "", d); system("mkdir -p \"" d "\"") ; printf "" > out }
        print >> out; n++ }
' "$SRC"
