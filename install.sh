#!/bin/sh
# AIL from-source installer (Python-free since v2).
# Delegates to scripts/install.sh; see it for options.
set -eu
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
exec sh "$ROOT/scripts/install.sh" --from-source "$@"
