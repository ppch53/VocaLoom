#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
out="${1:-$PWD/.build-output/VocaLoom.ipa}"
case "$out" in /*) ;; *) out="$PWD/$out" ;; esac
mkdir -p "$(dirname "$out")"
xcodegen generate
xcodebuild -scheme VocaLoom -configuration Release -destination 'generic/platform=iOS' \
  -derivedDataPath .build-output/device CODE_SIGNING_ALLOWED=NO build
app="$PWD/.build-output/device/Build/Products/Release-iphoneos/VocaLoom.app"
stage=$(mktemp -d "${TMPDIR:-/tmp}/vocaloom-ipa.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/Payload"
ditto "$app" "$stage/Payload/VocaLoom.app"
python3 - "$stage/Payload/VocaLoom.app" <<'PY'
import pathlib, plistlib, sys
app = pathlib.Path(sys.argv[1])
info = plistlib.loads((app / "Info.plist").read_bytes())
assert not list(app.rglob("*.appex")), "Unexpected app extension"
assert sorted(info["UIDeviceFamily"]) == [1, 2]
assert info["MinimumOSVersion"] == "26.0"
assert (app / "Metadata.appintents").is_dir()
assert not list(app.glob("*.entitlements"))
PY
(cd "$stage" && /usr/bin/zip -q -r "$stage/VocaLoom.ipa" Payload)
mv "$stage/VocaLoom.ipa" "$out"
printf '%s\n' "$out"
