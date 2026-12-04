#!/bin/bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/scripts/ios-variant.sh"
GENERATOR="$(bash "$ROOT/scripts/resolve-xcodegen.sh")"
cd "$ROOT"
exec "$GENERATOR" generate --spec "$VOCALOOM_SPEC" "$@"
