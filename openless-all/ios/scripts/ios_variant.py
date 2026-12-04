"""The two shipping iOS products and their embedded extensions."""

import os

VARIANTS = {
    "full": {
        "com.apple.keyboard-service": ".keyboard",
        "com.apple.widgetkit-extension": ".recording",
    },
    "sidestore": {"com.apple.keyboard-service": ".keyboard"},
}
EXTENSION_NAMES = {
    "com.apple.keyboard-service": "VocaLoomKeyboard.appex",
    "com.apple.widgetkit-extension": "VocaLoomRecordingWidget.appex",
}


def add_variant_argument(parser):
    parser.add_argument("--variant", choices=VARIANTS, default=os.getenv("VOCALOOM_IOS_VARIANT") or "full")


def extension_names(variant):
    return {EXTENSION_NAMES[point] for point in VARIANTS[variant]}
