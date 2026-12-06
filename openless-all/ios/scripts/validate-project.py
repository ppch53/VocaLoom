#!/usr/bin/env python3
"""Static delivery boundaries; not a substitute for iPhone runtime tests."""
import argparse
import json
import plistlib
import re
import struct
import sys
import subprocess
from pathlib import Path

from ios_variant import add_variant_argument

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
add_variant_argument(parser)
args = parser.parse_args()
full = args.variant == "full"

def plist(name):
    with (root / "Config" / name).open("rb") as stream:
        return plistlib.load(stream)

generator = subprocess.check_output(["bash", root / "scripts/resolve-xcodegen.sh"], text=True).strip()
spec_file = "project.yml" if full else "project-sidestore.yml"
spec = json.loads(subprocess.check_output([generator, "dump", "--spec", spec_file, "--type", "json"],
                                         cwd=root, text=True))
targets = spec["targets"]
shipping = {name for name, target in targets.items() if target["type"] in ("application", "app-extension")}
expected = {"VocaLoom", "VocaLoomKeyboard"}
if full:
    expected.add("VocaLoomRecordingWidget")
assert shipping == expected, (shipping, expected)
assert spec["settings"]["base"]["TARGETED_DEVICE_FAMILY"] == "1,2"
app_spec = targets["VocaLoom"]
assert {dependency["target"] for dependency in app_spec["dependencies"] if dependency.get("embed")} == expected - {"VocaLoom"}
assert ("VOCALOOM_RECORDING_WIDGET" in app_spec["settings"]["base"]["SWIFT_ACTIVE_COMPILATION_CONDITIONS"]) == full
assert app_spec["info"]["properties"].get("NSSupportsLiveActivities", False) == full
global_floor = spec["settings"]["base"]["IPHONEOS_DEPLOYMENT_TARGET"]
assert global_floor == spec["options"]["deploymentTarget"]["iOS"] == "18.0"
for name, target in targets.items():
    assert str(target.get("deploymentTarget", global_floor)) == "18.0", f"{name} must require iOS 18.0"
    assert str(target.get("settings", {}).get("base", {}).get("IPHONEOS_DEPLOYMENT_TARGET", global_floor)) == "18.0"
if full:
    widget_target = targets["VocaLoomRecordingWidget"]
    assert widget_target["dependencies"] == [{"package": "OpenLessShared"}], "Widget must depend only on OpenLessShared"
    allowed_widget_sources = {
        "RecordingWidget", "PlatformShared/RecordingActivityIntent.swift",
        "PlatformShared/KeyboardHostIntent.swift", "PlatformShared/SharedContainer.swift",
        "Resources", "Resources/PrivacyInfo.xcprivacy",
    }
    for source in widget_target["sources"]:
        path = source if isinstance(source, str) else source["path"]
        assert path in allowed_widget_sources, f"Unexpected widget source/resource dependency: {path}"
        if path == "Resources":
            assert source.get("includes") == ["en.lproj/**", "zh-Hans.lproj/**"]
    assert widget_target["settings"]["base"]["APPLICATION_EXTENSION_API_ONLY"] is True
assert ".iOS(.v18)" in (root / "Packages/OpenLessShared/Package.swift").read_text()
assert set(spec["packages"]) == {"OpenLessShared"}
app = plist("App-Info.plist" if full else "App-SideStore-Info.plist")
keyboard = plist("Keyboard-Info.plist" if full else "Keyboard-SideStore-Info.plist")
widget = plist("RecordingWidget-Info.plist") if full else None
version = (root / "Config/Version.xcconfig").read_text()
assert re.search(r"^MARKETING_VERSION = \d+\.\d+\.\d+$", version, re.MULTILINE)
assert re.search(r"^CURRENT_PROJECT_VERSION = [1-9]\d*$", version, re.MULTILINE)
assert '#include "Version.xcconfig"' in (root / "Config/Base.xcconfig").read_text()
assert re.search(r"^OL_BUNDLE_ID = com\.vocaloom\.ios$", (root / "Config/Base.xcconfig").read_text(), re.M)
assert re.search(r"^OL_APP_GROUP = group\.com\.vocaloom\.ios$", (root / "Config/Base.xcconfig").read_text(), re.M)
assert app.get("NSSupportsLiveActivities", False) == full
assert app["CFBundleURLTypes"][0]["CFBundleURLSchemes"] == ["vocaloom-ios"]
assert len(app["UISupportedInterfaceOrientations~ipad"]) == 4
for metadata in [app, keyboard] + ([widget] if widget else []):
    assert metadata["CFBundleDisplayName"] == "VocaLoom"
    assert metadata["CFBundleShortVersionString"] == "$(MARKETING_VERSION)"
    assert metadata["CFBundleVersion"] == "$(CURRENT_PROJECT_VERSION)"
assert app["NSMicrophoneUsageDescription"]
assert "NSSpeechRecognitionUsageDescription" not in app
assert app["UIBackgroundModes"] == ["audio"]
extension = keyboard["NSExtension"]
assert extension["NSExtensionPointIdentifier"] == "com.apple.keyboard-service"
assert extension["NSExtensionAttributes"]["RequestsOpenAccess"] is True
assert keyboard["NSMicrophoneUsageDescription"]
assert "NSSpeechRecognitionUsageDescription" not in keyboard
app_entitlements = plist("App.entitlements" if full else "App-SideStore.entitlements")
keyboard_entitlements = plist("Keyboard.entitlements" if full else "Keyboard-SideStore.entitlements")
assert app_entitlements["com.apple.security.application-groups"] == keyboard_entitlements["com.apple.security.application-groups"]
keychain_group = app["OLKeyboardKeychainAccessGroup"]
assert keychain_group == keyboard["OLKeyboardKeychainAccessGroup"]
if full:
    for entitlements in [app_entitlements, keyboard_entitlements]:
        assert entitlements["keychain-access-groups"] == ["$(AppIdentifierPrefix)$(PRODUCT_BUNDLE_IDENTIFIER)", keychain_group]
else:
    assert keychain_group in app_entitlements["com.apple.security.application-groups"]
    assert "keychain-access-groups" not in app_entitlements and "keychain-access-groups" not in keyboard_entitlements
assert targets["VocaLoomKeyboard"]["dependencies"] == [{"package": "OpenLessShared"}]
assert "OpenLessCore" not in targets["VocaLoomKeyboard"]["settings"]["base"]["OTHER_LDFLAGS"]
if widget:
    assert widget["NSExtension"]["NSExtensionPointIdentifier"] == "com.apple.widgetkit-extension"
    assert "NSMicrophoneUsageDescription" not in widget and "NSSpeechRecognitionUsageDescription" not in widget
    assert plist("App.entitlements")["com.apple.security.application-groups"] == plist("RecordingWidget.entitlements")["com.apple.security.application-groups"]
assert json.loads((root / "Resources/KeepAliveCompatibility.json").read_text()) == [], "Do not fabricate device evidence"
for path in (root / "Keyboard").glob("*.swift"):
    text = path.read_text()
    assert "AVAudioEngine" not in text and "SFSpeechRecognizer" not in text
# Widget strings must share the app and keyboard localization inventory.
inventory = json.loads((root / "Resources/LocalizationSources.json").read_text())["entries"]
token = re.compile(r'"(?:\\.|[^"\\])*"')
han = re.compile(r'[\u3400-\u9fff]')
locale_keys = []
for language in ["en", "zh-Hans"]:
    lines = (root / f"Resources/{language}.lproj/Localizable.strings").read_text().splitlines()
    locale_keys.append({json.loads(match.group(1)) for line in lines
                        if (match := re.fullmatch(r'("(?:\\.|[^"\\])*") = ("(?:\\.|[^"\\])*");', line))})
for path in sorted((root / "RecordingWidget").rglob("*.swift")):
    text = path.read_text()
    assert all(item not in text for item in ["AVAudioEngine", "SFSpeechRecognizer", "URLSession", "import LocalSpeech", "import OpenLessCore"])
    for number, line in enumerate(text.splitlines(), 1):
        if line.lstrip().startswith("//"):
            continue
        for literal in token.findall(line):
            if han.search(literal) and "\\(" not in literal:
                key = json.loads(literal)
                assert all(key in keys for keys in locale_keys), f"Missing widget localization: {path}:{number}: {key}"
                assert key in inventory, f"Missing widget localization provenance: {key}"
                assert any(ref.startswith(f"{path.relative_to(root)}:") for ref in inventory[key]["callsites"])
brand = root / "Resources/Brand.xcassets/OpenLessBrand.imageset/OpenLessBrand.png"
# The in-product mark must be transparent; SpringBoard uses a separate opaque tile.
if sys.platform == "darwin":
    subprocess.run(["swift", "-e", r"""
import Foundation
import ImageIO
import CoreGraphics
let path = CommandLine.arguments.last!
let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil)!
let image = CGImageSourceCreateImageAtIndex(source, 0, nil)!
let context = CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8,
  bytesPerRow: image.width * 4, space: CGColorSpaceCreateDeviceRGB(),
  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
let bytes = context.data!.assumingMemoryBound(to: UInt8.self)
let count = image.width * image.height
let transparent = (0..<count).filter { bytes[$0 * 4 + 3] == 0 }.count
precondition(transparent > count / 2 && transparent < count, "Brand must retain its mark on actual transparency")
precondition(bytes[3] == 0, "The mark must not bake in a background tile")
""", str(brand)], check=True)
else:
    from PIL import Image

    with Image.open(brand) as image:
        alpha = image.convert("RGBA").getchannel("A")
        transparent = alpha.histogram()[0]
        area = image.width * image.height
        assert area // 2 < transparent < area
        assert alpha.getpixel((0, 0)) == 0
icon_set = root / "Resources/Assets.xcassets/AppIcon.appiconset"
expected_icons = {"default": "AppIcon.png", "dark": "AppIcon-Dark.png", "tinted": "AppIcon-Tinted.png"}
images = json.loads((icon_set / "Contents.json").read_text())["images"]
assert len(images) == len(expected_icons)
for entry in images:
    assert (entry["idiom"], entry["platform"], entry["size"]) == ("universal", "ios", "1024x1024")
    appearances = entry.get("appearances", [])
    assert not appearances or (len(appearances) == 1 and appearances[0]["appearance"] == "luminosity")
    appearance = appearances[0]["value"] if appearances else "default"
    assert entry["filename"] == expected_icons.pop(appearance)
    icon = (icon_set / entry["filename"]).read_bytes()
    assert icon[:8] == b"\x89PNG\r\n\x1a\n"
    width, height, depth, color_type, *_ = struct.unpack(">IIBBBBB", icon[16:29])
    assert (width, height, depth, color_type) == (1024, 1024, 8, 2), "iOS app icon must be opaque 1024px RGB"
    offset = 8
    while offset < len(icon):
        length = struct.unpack(">I", icon[offset:offset + 4])[0]
        assert icon[offset + 4:offset + 8] != b"tRNS", "App icons cannot contain a transparency chunk"
        offset += length + 12
for removed in ("Resources/Rime", "Resources/Prediction", "RimeBridge", "Keyboard/TypingKeyboard.swift"):
    assert not (root / removed).exists(), f"Retired dependency: {removed}"
assert not (root / "Config/Local.xcconfig").exists() or "YOUR_TEAM_ID" not in (root / "Config/Local.xcconfig").read_text()
print(f"{args.variant} project verified: iOS 18.0, iPhone and iPad, expected targets, App Groups and privacy")
