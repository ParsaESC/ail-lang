#!/bin/sh
# AIL v1.0.0 Cross-Platform POSIX Installer (Linux / macOS)
# Usage:
#   ./scripts/install.sh [--from-source] [--verify-sha256 <SHA256SUMS>] [--prefix <dir>]
# Environment:
#   AIL_INSTALL_DIR  Binary install directory (default: $HOME/.local/bin)
#   AIL_HOME         Runtime/stdlib install directory (default: $HOME/.local/share/ail)
set -eu

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)"

INSTALL_DIR="${AIL_INSTALL_DIR:-$HOME/.local/bin}"
SHARE_DIR="${AIL_HOME:-$HOME/.local/share/ail}"
FROM_SOURCE=0
VERIFY_SUMS=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --from-source)
            FROM_SOURCE=1
            shift
            ;;
        --verify-sha256)
            if [ "$#" -lt 2 ]; then
                echo "error: --verify-sha256 requires a SHA256SUMS file path" >&2
                exit 2
            fi
            VERIFY_SUMS="$2"
            shift 2
            ;;
        --prefix)
            if [ "$#" -lt 2 ]; then
                echo "error: --prefix requires a directory path" >&2
                exit 2
            fi
            INSTALL_DIR="$2/bin"
            SHARE_DIR="$2/share/ail"
            shift 2
            ;;
        -h|--help)
            echo "Usage: $0 [--from-source] [--verify-sha256 <SHA256SUMS>] [--prefix <dir>]"
            exit 0
            ;;
        *)
            echo "error: unknown option '$1'" >&2
            exit 2
            ;;
    esac
done

if [ -n "$VERIFY_SUMS" ]; then
    if [ ! -f "$VERIFY_SUMS" ]; then
        echo "error: checksum file not found: $VERIFY_SUMS" >&2
        exit 1
    fi
    if command -v python3 >/dev/null 2>&1 && [ -f "$REPO_ROOT/scripts/gen_checksums.py" ]; then
        python3 -B "$REPO_ROOT/scripts/gen_checksums.py" --verify "$VERIFY_SUMS"
    elif command -v sha256sum >/dev/null 2>&1; then
        (cd "$(dirname -- "$VERIFY_SUMS")" && sha256sum -c "$(basename -- "$VERIFY_SUMS")")
    elif command -v shasum >/dev/null 2>&1; then
        (cd "$(dirname -- "$VERIFY_SUMS")" && shasum -a 256 -c "$(basename -- "$VERIFY_SUMS")")
    else
        echo "error: no SHA-256 verifier (python3, sha256sum, or shasum) found" >&2
        exit 1
    fi
fi

BIN_SRC="$REPO_ROOT/ailc-rs/target/ailc-rs"
if [ "$FROM_SOURCE" -eq 1 ] || [ ! -x "$BIN_SRC" ]; then
    if ! command -v rustc >/dev/null 2>&1; then
        echo "error: rustc is required to build ailc-rs from source (zero cargo needed)" >&2
        exit 1
    fi
    sh "$REPO_ROOT/ailc-rs/build.sh"
fi

mkdir -p "$INSTALL_DIR" "$SHARE_DIR"
cp "$BIN_SRC" "$INSTALL_DIR/ailc-rs"
chmod 755 "$INSTALL_DIR/ailc-rs"

rm -rf "$SHARE_DIR/runtime" "$SHARE_DIR/stdlib"
cp -R "$REPO_ROOT/runtime" "$SHARE_DIR/runtime"
cp -R "$REPO_ROOT/stdlib" "$SHARE_DIR/stdlib"
cp "$REPO_ROOT/AIL_SPEC_MINI.md" "$SHARE_DIR/AIL_SPEC_MINI.md"

echo "Installed ailc-rs -> $INSTALL_DIR/ailc-rs"
echo "Installed runtime, stdlib & AIL_SPEC_MINI.md -> $SHARE_DIR"
echo "Add to PATH if needed: export PATH=\"$INSTALL_DIR:\$PATH\" AIL_RUNTIME_DIR=\"$SHARE_DIR/runtime\""
