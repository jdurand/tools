#!/bin/sh
# Drive install-release.sh against a local fake GitHub. No network.
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKDIR="$(mktemp -d "${TMPDIR:-/tmp}/redpill-install-test.XXXXXX")"
server_pid=""
trap 'kill "$server_pid" 2>/dev/null || true; rm -rf "$WORKDIR"' EXIT

BIN="$ROOT/target/release/redpill"
if [ ! -x "$BIN" ]; then
  BIN="$ROOT/target/debug/redpill"
fi
if [ ! -x "$BIN" ]; then
  echo "build redpill before running this test" >&2
  exit 1
fi

os=$(uname -s)
arch=$(uname -m)
case "$os:$arch" in
  Linux:x86_64) triple=x86_64-unknown-linux-gnu ;;
  Linux:aarch64|Linux:arm64) triple=aarch64-unknown-linux-gnu ;;
  Darwin:arm64|Darwin:aarch64) triple=aarch64-apple-darwin ;;
  Darwin:x86_64) triple=x86_64-apple-darwin ;;
  *) echo "unsupported host $os/$arch" >&2; exit 1 ;;
esac

stage="$WORKDIR/stage"
mkdir -p "$stage"
cp "$BIN" "$stage/redpill"
archive="redpill-v0.1.0-${triple}.tar.gz"
tar -C "$stage" -czf "$WORKDIR/$archive" redpill
if command -v sha256sum >/dev/null 2>&1; then
  digest=$(sha256sum "$WORKDIR/$archive" | awk '{print $1}')
else
  digest=$(shasum -a 256 "$WORKDIR/$archive" | awk '{print $1}')
fi
printf '%s  %s\n' "$digest" "$archive" > "$WORKDIR/SHA256SUMS"

cat <<'PY' > "$WORKDIR/server.py"
import json, os, socketserver, sys
from http.server import BaseHTTPRequestHandler, HTTPServer

root, archive = sys.argv[1], sys.argv[2]
port_file = os.path.join(root, "port")

class FastHTTPServer(HTTPServer):
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name = "127.0.0.1"
        self.server_port = self.server_address[1]

class H(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass
    def do_GET(self):
        if self.path.startswith("/repos/"):
            body = json.dumps([{
                "tag_name": "redpill-v0.1.0",
                "draft": False,
                "prerelease": False,
                "assets": [],
            }]).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        name = self.path.rsplit("/", 1)[-1]
        path = os.path.join(root, name)
        if self.path.startswith("/download/") and name in (archive, "SHA256SUMS") and os.path.isfile(path):
            data = open(path, "rb").read()
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        self.send_response(404)
        self.end_headers()

httpd = FastHTTPServer(("127.0.0.1", 0), H)
with open(port_file, "w") as fh:
    fh.write(str(httpd.server_address[1]))
    fh.flush()
httpd.serve_forever()
PY
python3 "$WORKDIR/server.py" "$WORKDIR" "$archive" &
server_pid=$!

i=0
while [ ! -s "$WORKDIR/port" ] && [ "$i" -lt 50 ]; do
  sleep 0.1
  i=$((i + 1))
done
port=$(cat "$WORKDIR/port")

PREFIX="$WORKDIR/prefix" \
REDPILL_GITHUB_API="http://127.0.0.1:$port" \
REDPILL_GITHUB_DOWNLOAD="http://127.0.0.1:$port/download" \
  sh "$ROOT/install-release.sh"

test -x "$WORKDIR/prefix/redpill"
test -L "$WORKDIR/prefix/matrix-nap"
test -L "$WORKDIR/prefix/powernap"
test "$(readlink "$WORKDIR/prefix/matrix-nap")" = "redpill"
test "$(readlink "$WORKDIR/prefix/powernap")" = "redpill"
"$WORKDIR/prefix/redpill" --version | grep -q "redpill"
"$WORKDIR/prefix/matrix-nap" --help | grep -q "matrix-nap —"
"$WORKDIR/prefix/powernap" --help | grep -q "powernap —"

# Reject symlink-to-directory alias destination.
mkdir -p "$WORKDIR/badprefix/some-dir"
ln -s "$WORKDIR/badprefix/some-dir" "$WORKDIR/badprefix/matrix-nap"
if PREFIX="$WORKDIR/badprefix" \
   REDPILL_GITHUB_API="http://127.0.0.1:$port" \
   REDPILL_GITHUB_DOWNLOAD="http://127.0.0.1:$port/download" \
   sh "$ROOT/install-release.sh" >/dev/null 2>&1; then
  echo "FAIL: expected symlink-to-directory alias destination to fail" >&2
  exit 1
fi

echo "redpill install-release.sh test passed"
