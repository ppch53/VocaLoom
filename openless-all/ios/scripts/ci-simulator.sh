#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/scripts/ios-variant.sh"
family="${1:?Provide iPhone or iPad}"
suite="${2:?Provide app or smoke}"
case "$family" in iPhone|iPad) ;; *) exit 2 ;; esac
: "${OPENLESS_DERIVED_DATA:?Set OPENLESS_DERIVED_DATA for simulator testing}"

runtimes=$(xcrun simctl list runtimes -j)
# Device-specific images can share the same version. Both families use the generic runtime.
runtime=$(jq -er '
  [.runtimes[] | select(.isAvailable and (.identifier | test("[.]iOS-[0-9]+(-[0-9]+)*$")))]
  | sort_by(.version | split(".") | map(tonumber)) | last | .identifier' <<< "$runtimes") || {
  printf 'No available general-purpose iOS Simulator runtime\n' >&2
  exit 1
}
devices=$(xcrun simctl list devices available -j)
type=$(jq -r --arg runtime "$runtime" --arg family "$family" '
  [.devices[$runtime][]? | select(.isAvailable and (.name | startswith($family))) | .deviceTypeIdentifier]
  | first // empty' <<< "$devices")
if [ -z "$type" ]; then
  type=$(jq -r --arg runtime "$runtime" --arg family "$family" '
    [.runtimes[] | select(.identifier == $runtime) | .supportedDeviceTypes[]?
      | select(.name | startswith($family)) | .identifier] | first // empty' <<< "$runtimes")
fi
if [ -z "$type" ]; then
  version=$(jq -er --arg runtime "$runtime" '
    .runtimes[] | select(.identifier == $runtime) | .version | split(".") | map(tonumber)
    | .[0] * 65536 + .[1] * 256 + (.[2] // 0)' <<< "$runtimes")
  type=$(xcrun simctl list devicetypes -j | jq -r --arg family "$family" --argjson version "$version" '
    [.devicetypes[] | select((.name | startswith($family))
      and (.minRuntimeVersion // 0) <= $version and (.maxRuntimeVersion // 4294967295) >= $version)]
    | first | .identifier // empty')
fi
if [ -z "$type" ]; then
  printf 'No compatible %s simulator device type for %s\n' "$family" "$runtime" >&2
  exit 1
fi
printf 'Booting %s on %s\n' "$type" "$runtime"
device=$(xcrun simctl create "VocaLoom-$family-$VOCALOOM_IOS_VARIANT-${GITHUB_RUN_ID:-local}" "$type" "$runtime")
cleanup() {
  xcrun simctl shutdown "$device" || true
  xcrun simctl delete "$device" || true
}
trap cleanup EXIT
xcrun simctl bootstatus "$device" -b

case "$suite" in
  app) test_selector="VocaLoomAppTests" ;;
  smoke) test_selector="VocaLoomUITests/OpenLessUITests/testAdaptiveNavigationSmoke" ;;
  *) exit 2 ;;
esac

xcodebuild -project "$ROOT/$VOCALOOM_PROJECT.xcodeproj" -scheme VocaLoom \
  -destination "platform=iOS Simulator,id=$device" -derivedDataPath "$OPENLESS_DERIVED_DATA" \
  -parallel-testing-enabled NO -only-testing:"$test_selector" \
  CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM= test
