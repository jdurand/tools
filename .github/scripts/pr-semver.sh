#!/usr/bin/env bash
# Check or rewrite a PR title so the squash commit on main is Conventional.
# Usage:
#   pr-semver.sh check  --title TITLE --labels CSV [--files CSV]
#   pr-semver.sh rewrite --title TITLE --labels CSV
# Labels are comma-separated. Files are optional; when given, PRs that touch
# neither cli/mux nor lib/update are skipped.
set -euo pipefail

MODE="${1:-}"
shift || true

TITLE=""
LABELS=""
FILES=""

while [ $# -gt 0 ]; do
  case "$1" in
    --title) TITLE="${2:-}"; shift 2 ;;
    --labels) LABELS="${2:-}"; shift 2 ;;
    --files) FILES="${2:-}"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

die() { printf '%s\n' "$*" >&2; exit 1; }

has_label() {
  local want="$1"
  local IFS=','
  local label
  for label in $LABELS; do
    label="$(printf '%s' "$label" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
    if [ "$label" = "$want" ]; then
      return 0
    fi
  done
  return 1
}

touches_cli() {
  if [ -z "$FILES" ]; then
    return 0
  fi
  local IFS=','
  local file
  for file in $FILES; do
    file="$(printf '%s' "$file" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
    case "$file" in
      cli/mux|cli/mux/*|cli/redpill|cli/redpill/*|lib/update|lib/update/*) return 0 ;;
    esac
  done
  return 1
}

detect_scope() {
  local has_mux=0 has_redpill=0
  local IFS=','
  local file
  for file in $FILES; do
    file="$(printf '%s' "$file" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
    case "$file" in
      cli/mux|cli/mux/*) has_mux=1 ;;
      cli/redpill|cli/redpill/*) has_redpill=1 ;;
    esac
  done
  if [ "$has_redpill" -eq 1 ] && [ "$has_mux" -eq 0 ]; then
    printf 'redpill\n'
  else
    printf 'mux\n'
  fi
}

conventional_re='^(feat|fix|perf|refactor|docs|chore|ci|build|test)(\([A-Za-z0-9._/-]+\))?!?: .+'

is_conventional() {
  printf '%s\n' "$TITLE" | grep -Eq "$conventional_re"
}

strip_tool_prefix() {
  local t="$1"
  local scope="$2"
  case "$t" in
    "${scope}: "*|"${scope}:"*) printf '%s\n' "${t#"${scope}":}" | sed 's/^[[:space:]]*//' ;;
    mux:\ *|mux:*) printf '%s\n' "${t#mux:}" | sed 's/^[[:space:]]*//' ;;
    redpill:\ *|redpill:*) printf '%s\n' "${t#redpill:}" | sed 's/^[[:space:]]*//' ;;
    *) printf '%s\n' "$t" ;;
  esac
}

rewrite_title() {
  local kind="$1"
  local scope
  scope="$(detect_scope)"
  local desc
  if is_conventional; then
    # Keep an already Conventional title and its scope if present, forcing the type to match the label.
    local existing_scope
    existing_scope="$(printf '%s\n' "$TITLE" | sed -nE 's/^[a-z]+\(([^)]+)\)!?: .+/\1/p')"
    if [ -n "$existing_scope" ]; then
      scope="$existing_scope"
    fi
    desc="$(printf '%s\n' "$TITLE" | sed -E 's/^[a-z]+(\([^)]+\))?!?: //')"
  else
    desc="$(strip_tool_prefix "$TITLE" "$scope")"
  fi
  [ -n "$desc" ] || die "PR title is empty after rewrite"
  printf '%s(%s): %s\n' "$kind" "$scope" "$desc"
}

if [ "$MODE" != "check" ] && [ "$MODE" != "rewrite" ]; then
  die "usage: pr-semver.sh check|rewrite --title TITLE --labels CSV [--files CSV]"
fi

[ -n "$TITLE" ] || die "missing --title"

if ! touches_cli; then
  echo "skip: PR does not touch cli/mux, cli/redpill, or lib/update"
  exit 0
fi

if printf '%s\n' "$TITLE" | grep -Eq '^[a-z]+(\([^)]+\))?!: '; then
  die "breaking titles (type!:) are not allowed. Major bumps are Jim's manual decision (release-as or make release ALLOW_MAJOR=1)."
fi

if has_label "semver:major"; then
  die "semver:major is not allowed. Major bumps are Jim's manual decision (release-as or make release ALLOW_MAJOR=1)."
fi

minor=0
patch=0
has_label "semver:minor" && minor=1
has_label "semver:patch" && patch=1

if [ "$minor" -eq 1 ] && [ "$patch" -eq 1 ]; then
  die "use only one of semver:minor or semver:patch"
fi

if [ "$MODE" = "rewrite" ]; then
  if [ "$minor" -eq 1 ]; then
    rewrite_title feat
    exit 0
  fi
  if [ "$patch" -eq 1 ]; then
    rewrite_title fix
    exit 0
  fi
  printf '%s\n' "$TITLE"
  exit 0
fi

if [ "$minor" -eq 1 ] || [ "$patch" -eq 1 ]; then
  if [ "$minor" -eq 1 ]; then
    expected="$(rewrite_title feat)"
  else
    expected="$(rewrite_title fix)"
  fi
  if [ "$TITLE" != "$expected" ]; then
    die "PR title should be '$expected' to match the semver label (squash commit must be Conventional)"
  fi
  echo "ok: title matches semver label"
  exit 0
fi

if is_conventional; then
  echo "ok: Conventional Commit title"
  exit 0
fi

die "PR title must be Conventional Commits (feat/fix/perf/refactor/docs/chore/ci/build/test, optional scope), or add label semver:minor / semver:patch. Example: feat(mux): add picker filter"
