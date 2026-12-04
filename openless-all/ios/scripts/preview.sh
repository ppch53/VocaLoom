#!/bin/bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/scripts/ios-variant.sh"
DERIVED="${OPENLESS_DERIVED_DATA:-$ROOT/DerivedData-$VOCALOOM_IOS_VARIANT}"
DEVICE="${IOS_SIMULATOR_ID:?Set IOS_SIMULATOR_ID to the simulator used for preview}"
mkdir -p "$ROOT/Artifacts"
[ -f "$ROOT/Frameworks/simulator/libOpenLessCore.a" ] || {
  echo 'Missing libOpenLessCore.a; run scripts/build-core.sh simulator.' >&2
  exit 1
}
python3 "$ROOT/scripts/validate-project.py"
bash "$ROOT/scripts/generate-project.sh"
xcrun simctl bootstatus "$DEVICE" -b
# This is a product build, never a test run. No XCTest runner is installed.
xcodebuild -project "$ROOT/$VOCALOOM_PROJECT.xcodeproj" -scheme VocaLoom -configuration Personal \
  -destination "platform=iOS Simulator,id=$DEVICE" -derivedDataPath "$DERIVED" \
  CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM= build
APP="$DERIVED/Build/Products/Personal-iphonesimulator/VocaLoom.app"
python3 "$ROOT/scripts/validate-product.py" "$APP"
BUNDLE=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Info.plist")
xcrun simctl uninstall "$DEVICE" "$BUNDLE.uitests.xctrunner" >/dev/null 2>&1 || true
xcrun simctl install "$DEVICE" "$APP"
INSTALLED=$(xcrun simctl get_app_container "$DEVICE" "$BUNDLE" app)
python3 "$ROOT/scripts/validate-product.py" "$INSTALLED"
xcrun simctl launch --terminate-running-process "$DEVICE" "$BUNDLE"
printf 'Preview installed and launched: %s\n' "$BUNDLE"
