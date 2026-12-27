#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
echo "Building AIL native runtime (libailrt.a)..."
make -C "$ROOT" build-runtime
chmod +x "$ROOT/bin/ail"
echo "AIL v1.0.0 ready! Add to PATH:"
echo "  export PATH="$ROOT/bin:\$PATH""
"$ROOT/bin/ail" info
