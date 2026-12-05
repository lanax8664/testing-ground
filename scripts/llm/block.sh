#!/bin/bash
# block.sh <answer.md> <N> : print the Nth fenced code block (1-based) of a helper answer (c-322).
awk -v want="$2" '/^```/ { if (inb) { inb=0; if (n==want) exit; next } else { inb=1; n++; next } } inb && n==want' "$1"
