#!/usr/bin/env bash
# Build Redpill.saver (thin Swift ScreenSaverView linked against Rust libredpill.a).
# Usage:
#   ./saver/build.sh [--out DIR] [--universal] [--tarball PATH]
set -euo pipefail

SAVER_DIR="$(cd "$(dirname "$0")" && pwd)"
REDPILL_DIR="$(cd "$SAVER_DIR/.." && pwd)"
OUT_DIR="$REDPILL_DIR/bin"
UNIVERSAL=0
TARBALL=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      [[ $# -ge 2 ]] || { echo "build.sh: --out requires a value" >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    --universal)
      UNIVERSAL=1
      shift
      ;;
    --tarball)
      [[ $# -ge 2 ]] || { echo "build.sh: --tarball requires a value" >&2; exit 2; }
      TARBALL="$2"
      shift 2
      ;;
    -h|--help)
      cat <<'EOF'
Usage: ./saver/build.sh [--out DIR] [--universal] [--tarball PATH]

Builds Redpill.saver (thin Swift ScreenSaverView linked against Rust libredpill.a),
ad-hoc code-signs the bundle, and optionally packs a release tarball.
EOF
      exit 0
      ;;
    *)
      echo "build.sh: unknown option '$1'" >&2
      exit 2
      ;;
  esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "build.sh: Redpill.saver can only be built on macOS" >&2
  exit 1
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$REDPILL_DIR/Cargo.toml" | head -n 1)"
[[ -n "$VERSION" ]] || { echo "build.sh: failed to parse version from Cargo.toml" >&2; exit 1; }

TARGET_DIR="$(
  cargo metadata --format-version 1 --no-deps --manifest-path "$REDPILL_DIR/Cargo.toml" \
    | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])'
)"
SDK_PATH="$(xcrun --show-sdk-path)"
MOD_CACHE="$TARGET_DIR/swift-module-cache"
mkdir -p "$MOD_CACHE" "$OUT_DIR"

build_slice() {
  local rust_triple="$1"
  local swift_target="$2"
  local out_bin="$3"

  echo "==> building libredpill.a ($rust_triple)"
  MACOSX_DEPLOYMENT_TARGET=12.0 cargo build --release --locked --manifest-path "$REDPILL_DIR/Cargo.toml" --lib --target "$rust_triple"
  local staticlib_dir="$TARGET_DIR/$rust_triple/release"
  local staticlib="$staticlib_dir/libredpill.a"
  [[ -f "$staticlib" ]] || { echo "build.sh: missing $staticlib" >&2; exit 1; }

  echo "==> compiling RedpillSaverView.swift ($swift_target)"
  swiftc \
    -O \
    -parse-as-library \
    -sdk "$SDK_PATH" \
    -target "$swift_target" \
    -module-cache-path "$MOD_CACHE" \
    -import-objc-header "$SAVER_DIR/include/redpill_ffi.h" \
    "$SAVER_DIR/RedpillSaverView.swift" \
    -L "$staticlib_dir" \
    -lredpill \
    -Xlinker -bundle \
    -Xlinker -dead_strip \
    -framework ScreenSaver \
    -framework AppKit \
    -framework CoreText \
    -framework CoreGraphics \
    -o "$out_bin"
  strip -x "$out_bin"
}

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

BUNDLE="$STAGE/Redpill.saver"
mkdir -p "$BUNDLE/Contents/MacOS"

if [[ "$UNIVERSAL" -eq 1 ]]; then
  build_slice "aarch64-apple-darwin" "arm64-apple-macos12.0" "$STAGE/Redpill-arm64"
  build_slice "x86_64-apple-darwin" "x86_64-apple-macos12.0" "$STAGE/Redpill-x86_64"
  lipo -create "$STAGE/Redpill-arm64" "$STAGE/Redpill-x86_64" -output "$BUNDLE/Contents/MacOS/Redpill"
else
  HOST_ARCH="$(uname -m)"
  if [[ "$HOST_ARCH" == "arm64" ]]; then
    build_slice "aarch64-apple-darwin" "arm64-apple-macos12.0" "$BUNDLE/Contents/MacOS/Redpill"
  else
    build_slice "x86_64-apple-darwin" "x86_64-apple-macos12.0" "$BUNDLE/Contents/MacOS/Redpill"
  fi
fi

chmod 0755 "$BUNDLE/Contents/MacOS/Redpill"
sed "s/__VERSION__/$VERSION/g" "$SAVER_DIR/Info.plist.in" > "$BUNDLE/Contents/Info.plist"

echo "==> ad-hoc signing Redpill.saver"
codesign --force --deep --sign - "$BUNDLE"
codesign --verify --deep --strict "$BUNDLE"

DEST="$OUT_DIR/Redpill.saver"
rm -rf "$DEST"
cp -R "$BUNDLE" "$DEST"
echo "✓ Built: $DEST (v$VERSION)"

if [[ -n "$TARBALL" ]]; then
  mkdir -p "$(dirname "$TARBALL")"
  COPYFILE_DISABLE=1 tar -C "$STAGE" -czf "$TARBALL" Redpill.saver
  echo "✓ Packed: $TARBALL"
fi
