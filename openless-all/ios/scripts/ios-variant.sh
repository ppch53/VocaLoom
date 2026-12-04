#!/bin/bash
# Source from an iOS build or test script.
VOCALOOM_IOS_VARIANT="${VOCALOOM_IOS_VARIANT:-full}"
export VOCALOOM_IOS_VARIANT
case "$VOCALOOM_IOS_VARIANT" in
  full) VOCALOOM_PROJECT=VocaLoom; VOCALOOM_SPEC=project.yml ;;
  sidestore) VOCALOOM_PROJECT=VocaLoomSideStore; VOCALOOM_SPEC=project-sidestore.yml ;;
  *) printf 'Unknown VOCALOOM_IOS_VARIANT: %s (expected full or sidestore)\n' "$VOCALOOM_IOS_VARIANT" >&2; exit 2 ;;
esac
