#!/bin/bash
# apply_fns.sh <answer.md> [default_file.rs] — c-327: apply a complete-function helper answer.
# Walks headings: "## `path.rs`" (or "## path") sets the current file; "### fn name" + the next ```rust block
# = that function. Existing functions are replaced in place (replace_fn.pl); new ones are written to
# $NEWDIR/<name>.rs and listed as NEW for manual placement.
A="$1"; DEF="$2"; NEWDIR=${NEWDIR:-/tmp/claude-1000/s/481256450204/scratchpad/newfns}; mkdir -p "$NEWDIR"
R="$(dirname "$0")/replace_fn.pl"; ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
file="$DEF"; name=""; inb=0; buf=""
while IFS= read -r line || [ -n "$line" ]; do
  if [ $inb = 0 ]; then
    if [[ "$line" =~ ^##[^#].*\`([^\`]+\.rs)\` ]]; then f="${BASH_REMATCH[1]}"; [[ "$f" == fnv-vita/* ]] || f="fnv-vita/$f"; file="$ROOT/$f"; continue; fi
    if [[ "$line" =~ ^###\ .*fn\ ([A-Za-z0-9_]+) ]]; then name="${BASH_REMATCH[1]}"; continue; fi
    if [[ "$line" =~ ^###\ \`([A-Za-z0-9_]+)\` ]]; then name="${BASH_REMATCH[1]}"; continue; fi
    if [[ "$line" =~ ^\`\`\`rust ]] && [ -n "$name" ]; then inb=1; buf=""; continue; fi
  else
    if [[ "$line" =~ ^\`\`\` ]]; then
      inb=0; printf '%s\n' "$buf" > "$NEWDIR/$name.rs"
      if grep -qE "^[[:space:]]*(pub(\([^)]*\))?[[:space:]]+)?fn[[:space:]]+$name\b" "$file" 2>/dev/null; then
        perl "$R" "$file" "$name" "$NEWDIR/$name.rs" | sed "s|$ROOT/||"
      else echo "NEW $name -> $(echo $file | sed "s|$ROOT/||") ($NEWDIR/$name.rs)"; fi
      name=""; continue
    fi
    buf+="$line"$'\n'
  fi
done < "$A"
