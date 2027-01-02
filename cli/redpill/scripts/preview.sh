#!/usr/bin/env bash
# Capture real-PTY truecolor screenshots (and MP4 video when ffmpeg is available)
# for visual QA and ongoing redpill development (macOS).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$ROOT/target/preview"
CLIPS_JSON=""
BIN=""
NO_VIDEO=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      [[ $# -ge 2 ]] || { echo "preview.sh: --out requires a value" >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    --clips)
      [[ $# -ge 2 ]] || { echo "preview.sh: --clips requires a value" >&2; exit 2; }
      CLIPS_JSON="$2"
      shift 2
      ;;
    --bin)
      [[ $# -ge 2 ]] || { echo "preview.sh: --bin requires a value" >&2; exit 2; }
      BIN="$2"
      shift 2
      ;;
    --screenshots-only)
      NO_VIDEO=1
      shift
      ;;
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/preview.sh [--out DIR] [--clips FILE.json] [--bin PATH] [--screenshots-only]

Compiles the macOS PTY preview recorder, builds redpill (unless --bin is passed),
and writes PNG screenshots plus preview.mp4 (if ffmpeg is installed) into --out
(default: target/preview).
EOF
      exit 0
      ;;
    *)
      echo "preview.sh: unknown option '$1'" >&2
      exit 2
      ;;
  esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "preview.sh: macOS CoreText/AppKit recorder requires Darwin" >&2
  exit 1
fi

if [[ -z "$BIN" ]]; then
  cargo build --manifest-path "$ROOT/Cargo.toml" --bin redpill
  BIN="$ROOT/target/debug/redpill"
fi

mkdir -p "$ROOT/target"
RECORDER="$ROOT/target/redpill-preview-record"
SRC="$ROOT/scripts/preview-record.swift"
if [[ ! -x "$RECORDER" || "$SRC" -nt "$RECORDER" ]]; then
  swiftc -O -module-cache-path "$ROOT/target/swift-module-cache" "$SRC" -o "$RECORDER"
fi

mkdir -p "$OUT_DIR/screenshots"
TMP_CLIPS=""
trap '[[ -n "$TMP_CLIPS" ]] && rm -f "$TMP_CLIPS"' EXIT

if [[ -z "$CLIPS_JSON" ]]; then
  TMP_CLIPS="$(mktemp "${TMPDIR:-/tmp}/redpill-preview-clips.XXXXXX.json")"
  cat <<'JSON' > "$TMP_CLIPS"
[
  {"name": "01-green", "title": "redpill --color green", "args": ["4s", "--color", "green"], "duration": 2.4, "bg": "#0d0d15", "screenshot_at": 1.9},
  {"name": "02-magenta", "title": "redpill --color magenta", "args": ["4s", "--color", "magenta"], "duration": 2.2, "bg": "#0d0d15", "screenshot_at": 1.8},
  {"name": "03-rainbow", "title": "redpill --rainbow", "args": ["4s", "--rainbow"], "duration": 2.2, "bg": "#0d0d15", "screenshot_at": 1.8},
  {"name": "04-banner", "title": "redpill --color green -M \"Wake up, Neo...\"", "args": ["4s", "--color", "green", "-M", "Wake up, Neo..."], "duration": 2.2, "bg": "#0d0d15", "screenshot_at": 1.8},
  {"name": "05-light-bg", "title": "redpill --color green (light bg)", "args": ["4s", "--color", "green"], "duration": 2.2, "bg": "#f2f2f7", "screenshot_at": 1.8}
]
JSON
  CLIPS_JSON="$TMP_CLIPS"
fi

MP4_OUT="$OUT_DIR/preview.mp4"
if [[ "$NO_VIDEO" -eq 1 ]]; then
  MP4_OUT="-"
fi

"$RECORDER" "$BIN" "$MP4_OUT" "$OUT_DIR/screenshots" "$CLIPS_JSON"
echo "Screenshots: $OUT_DIR/screenshots"
if [[ "$MP4_OUT" != "-" && -f "$MP4_OUT" ]]; then
  echo "Video:       $MP4_OUT"
fi
