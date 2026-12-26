#!/bin/sh
# Prints the section of CHANGELOG.md for a version, without its heading. Fails if there is none.
# Use: sh scripts/release-notes.sh 0.9.0 [file]
awk -v heading="## [$1]" '
  index($0, "## [") == 1 { inside = index($0, heading) == 1; next }
  /^\[[^]]*\]: / { next }
  inside { print; if (/[^[:space:]]/) found = 1 }
  END { if (!found) { print "No section " heading " in the changelog" > "/dev/stderr"; exit 1 } }
' "${2:-CHANGELOG.md}"
