#!/usr/bin/env bash
# Classify changed repo paths into CI test targets.
# Reads newline-separated file paths from stdin (or --files "a,b,c") and prints
# key=true|false lines suitable for $GITHUB_OUTPUT.
set -euo pipefail

files=""
if [ "${1:-}" = "--files" ]; then
  files="$(printf '%s\n' "${2:-}" | tr ',' '\n')"
else
  files="$(cat)"
fi

scripts=false
lib_update=false
redpill=false
mux=false

while IFS= read -r path; do
  [ -n "$path" ] || continue
  case "$path" in
    .github/workflows/ci.yml|.github/scripts/ci-targets.sh)
      scripts=true
      lib_update=true
      redpill=true
      mux=true
      ;;
    .github/*|release-please-config.json|.release-please-manifest.json)
      scripts=true
      ;;
    lib/update/*)
      lib_update=true
      redpill=true
      mux=true
      ;;
    cli/redpill/*)
      redpill=true
      ;;
    cli/mux/*)
      mux=true
      ;;
  esac
done <<< "$files"

printf 'scripts=%s\n' "$scripts"
printf 'lib_update=%s\n' "$lib_update"
printf 'redpill=%s\n' "$redpill"
printf 'mux=%s\n' "$mux"
