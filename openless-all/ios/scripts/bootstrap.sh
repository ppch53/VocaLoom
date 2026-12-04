#!/bin/bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$ROOT/.build-tools"
checkout() {
  local url="$1" dir="$2" commit="$3"
  if [ ! -d "$dir/.git" ]; then git init "$dir"; git -C "$dir" remote add origin "$url"; fi
  if ! git -C "$dir" cat-file -e "$commit^{commit}" 2>/dev/null; then git -C "$dir" fetch --depth 1 origin "$commit"; fi
  test "$(git -C "$dir" rev-parse HEAD 2>/dev/null || true)" = "$commit" || git -C "$dir" checkout --detach "$commit"
}
checkout https://github.com/yonaskolb/XcodeGen.git "$ROOT/.build-tools/XcodeGen" 21ac9944b0ab546a07422dbed86f33dd2ebd76f8
swift build --package-path "$ROOT/.build-tools/XcodeGen" -c release
rustup toolchain install 1.99.0 --profile minimal
rustup target add --toolchain 1.99.0 aarch64-apple-ios aarch64-apple-ios-sim
python3 "$ROOT/scripts/prepare-core.py"
echo "Dependencies ready. Run scripts/build-core.sh."
