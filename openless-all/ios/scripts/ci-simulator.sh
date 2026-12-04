#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/scripts/ios-variant.sh"
family="${1:?Provide iPhone or iPad}"
suite="${2:?Provide app or smoke}"
case "$family" in iPhone|iPad) ;; *) exit 2 ;; esac
: "${OPENLESS_DERIVED_DATA:?Set OPENLESS_DERIVED_DATA for simulator testing}"

runtimes=$(xcrun simctl list runtimes -j)
runtime=$(jq -er '[.runtimes[] | select(.isAvailable and (.identifier | contains(".iOS-")))]
  | sort_by(.version | split(".") | map(tonumber)) | last | .identifier' <<< "$runtimes")
devices=$(xcrun simctl list devices available -j)
type=$(jq -r --arg runtime "$runtime" --arg family "$family" '
  [.devices[$runtime][]? | select(.isAvailable and (.name | startswith($family))) | .deviceTypeIdentifier]
  | first // empty' <<< "$devices")
if [ -z "$type" ]; then
  type=$(jq -er --arg runtime "$runtime" --arg family "$family" '
    [.runtimes[] | select(.identifier == $runtime) | .supportedDeviceTypes[]?
      | select(.name | startswith($family)) | .identifier] | first' <<< "$runtimes")
fi
device=$(xcrun simctl create "VocaLoom-$family-$VOCALOOM_IOS_VARIANT-${GITHUB_RUN_ID:-local}" "$type" "$runtime")
trap 'xcrun simctl delete "$device"' EXIT

case "$suite" in
  app) test_selector="VocaLoomAppTests" ;;
  smoke) test_selector="VocaLoomUITests/OpenLessUITests/testAdaptiveNavigationSmoke" ;;
  *) exit 2 ;;
esac

xcodebuild -project "$ROOT/$VOCALOOM_PROJECT.xcodeproj" -scheme VocaLoom \
  -destination "platform=iOS Simulator,id=$device" -derivedDataPath "$OPENLESS_DERIVED_DATA" \
  -parallel-testing-enabled NO -only-testing:"$test_selector" \
  CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM= test
