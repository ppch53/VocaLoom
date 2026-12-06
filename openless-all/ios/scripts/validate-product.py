#!/usr/bin/env python3
"""Validate the built/installed app, not just its source asset catalog."""
import argparse
import plistlib
import re
import subprocess
import sys
from pathlib import Path

from ios_variant import VARIANTS, add_variant_argument, extension_names

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("app", type=Path)
parser.add_argument("--unsigned-device", action="store_true",
                    help="Inspect an actually unsigned iPhoneOS build; does not verify signed entitlements or installability")
add_variant_argument(parser)
args = parser.parse_args()
app = args.app.resolve()


def require_file(path):
    if not path.is_file() or path.stat().st_size == 0:
        parser.error(f"Missing or empty product file: {path}")


def bundle_info(bundle, assets=True):
    require_file(bundle / "Info.plist")
    with (bundle / "Info.plist").open("rb") as stream:
        info = plistlib.load(stream)
    require_file(bundle / info["CFBundleExecutable"])
    if assets:
        require_file(bundle / "Assets.car")
    return info


def app_groups(bundle, metadata):
    """Use the signed entitlement, or the simulator's actual Mach-O section."""
    if args.unsigned_device:
        if metadata.get("CFBundleSupportedPlatforms") != ["iPhoneOS"]:
            parser.error("--unsigned-device only accepts iPhoneOS bundles")
        signature = subprocess.run(["codesign", "-d", str(bundle)], capture_output=True, text=True)
        if signature.returncode == 0 or "code object is not signed at all" not in signature.stderr:
            parser.error(f"--unsigned-device requires an actually unsigned bundle: {bundle}")
        declared = metadata.get("OLAppGroupIdentifier")
        if not declared or "$" in declared:
            parser.error(f"Missing resolved App Group declaration: {bundle}")
        return [declared]
    signed = subprocess.run(["codesign", "-d", "--entitlements", ":-", str(bundle)],
                            capture_output=True)
    if signed.returncode != 0:
        parser.error(f"Cannot read signed entitlements: {bundle}. For an unsigned iPhoneOS structure check, explicitly use --unsigned-device; it does not verify installation readiness.")
    try:
        entitlements = plistlib.loads(signed.stdout)
    except plistlib.InvalidFileException:
        parser.error(f"Could not read product entitlements: {bundle}")
    groups = entitlements.get("com.apple.security.application-groups")
    if not groups and "iPhoneSimulator" in metadata.get("CFBundleSupportedPlatforms", []):
        # Simulator ad-hoc signatures can be empty; Xcode embeds the effective
        # simulated entitlements in __TEXT,__entitlements instead. Never use a
        # source .entitlements file as a substitute for product evidence.
        result = subprocess.run(["xcrun", "otool", "-X", "-s", "__TEXT", "__entitlements",
                                 str(bundle / metadata["CFBundleExecutable"])],
                                capture_output=True, text=True, check=True)
        data = bytearray()
        for line in result.stdout.splitlines():
            match = re.fullmatch(r"[0-9a-fA-F]+\s+((?:[0-9a-fA-F]{2,8}\s*)+)", line)
            if match:
                for word in match.group(1).split():
                    data.extend(bytes.fromhex(word)[::-1])
        start = data.find(b"<?xml")
        end = data.find(b"</plist>", start)
        if start < 0 or end < 0:
            parser.error(f"Missing simulated product App Group entitlement: {bundle}")
        entitlements = plistlib.loads(data[start:end + len(b"</plist>")])
        groups = entitlements.get("com.apple.security.application-groups")
    expected = metadata.get("OLAppGroupIdentifier")
    candidates = [expected]
    bundle_id = metadata.get("CFBundleIdentifier", "")
    point = metadata.get("NSExtension", {}).get("NSExtensionPointIdentifier")
    suffixes = {"com.apple.keyboard-service": ".keyboard", "com.apple.widgetkit-extension": ".recording"}
    if point is None and bundle_id:
        candidates.append("group." + bundle_id)
    elif point in suffixes and bundle_id.endswith(suffixes[point]):
        candidates.append("group." + bundle_id[:-len(suffixes[point])])
    for key in ("VocaLoomResignedAppGroups", "ALTAppGroups", "AppGroupIdentifiers",
                "AppGroupIdentifier", "com.apple.security.application-groups"):
        value = metadata.get(key)
        if isinstance(value, str):
            candidates.append(value)
        elif isinstance(value, list):
            candidates.extend(value)
    if not expected or "$" in expected or not isinstance(groups, list) or not any(
        isinstance(group, str) and group.startswith("group.") and group in candidates for group in groups
    ):
        parser.error(f"Product has no matching declared or re-signed App Group entitlement: {bundle}")
    keychain_group = metadata.get("OLKeyboardKeychainAccessGroup")
    if keychain_group and not keychain_group.startswith("group."):
        if keychain_group not in entitlements.get("keychain-access-groups", []):
            parser.error(f"Product is missing its keyboard Keychain entitlement: {bundle}")
    return groups


info = bundle_info(app)
for key, pattern in [("CFBundleShortVersionString", r"\d+\.\d+\.\d+"),
                     ("CFBundleVersion", r"[1-9]\d*")]:
    if not re.fullmatch(pattern, str(info.get(key, ""))):
        parser.error(f"Missing or unresolved app version: {key}")
primary = info.get("CFBundleIcons", {}).get("CFBundlePrimaryIcon", {})
if primary.get("CFBundleIconName") != "AppIcon":
    parser.error("The built Info.plist does not declare the AppIcon primary icon")
icon_files = primary.get("CFBundleIconFiles", [])
if not icon_files:
    parser.error("The built Info.plist has no SpringBoard icon files")
for name in icon_files:
    if not any(app.glob(f"{Path(name).stem}*.png")):
        parser.error(f"The compiled SpringBoard icon is missing: {name}")

if info.get("CFBundleDisplayName") != "VocaLoom" or info.get("UIDeviceFamily") != [1, 2]:
    parser.error("Expected the VocaLoom universal iPhone and iPad product")
schemes = [scheme for item in info.get("CFBundleURLTypes", []) for scheme in item.get("CFBundleURLSchemes", [])]
if "vocaloom-ios" not in schemes or "openless-ios" in schemes:
    parser.error("Expected the VocaLoom URL scheme")
if bool(info.get("NSSupportsLiveActivities", False)) != (args.variant == "full"):
    parser.error("Live Activities are enabled only for Full")

extensions = list((app / "PlugIns").glob("*.appex"))
if {path.name for path in extensions} != extension_names(args.variant):
    parser.error(f"Unexpected embedded extensions for {args.variant}: {', '.join(path.name for path in extensions)}")
identified = {}
expected_extensions = VARIANTS[args.variant]
for extension in extensions:
    metadata = bundle_info(extension, assets=False)
    for key in ["CFBundleShortVersionString", "CFBundleVersion"]:
        if metadata.get(key) != info[key]:
            parser.error(f"Extension version differs from the app: {extension}: {key}")
    point = metadata.get("NSExtension", {}).get("NSExtensionPointIdentifier")
    if point not in expected_extensions or point in identified:
        parser.error(f"Unexpected or duplicate extension point in {extension}: {point}")
    if metadata.get("CFBundleIdentifier") != info["CFBundleIdentifier"] + expected_extensions[point]:
        parser.error(f"Unexpected extension bundle identifier: {extension}")
    identified[point] = (extension, metadata)
keyboard, keyboard_info = identified["com.apple.keyboard-service"]
require_file(keyboard / "Assets.car")
keychain_group = info.get("OLKeyboardKeychainAccessGroup")
if not keychain_group or "$" in keychain_group or keychain_group != keyboard_info.get("OLKeyboardKeychainAccessGroup"):
    parser.error("App and keyboard have no matching keyboard Keychain declaration")
if not keyboard_info.get("NSMicrophoneUsageDescription"):
    parser.error("Keyboard dictation requires a microphone usage description")
groups = set(app_groups(app, info))
for extension, metadata in identified.values():
    groups.intersection_update(app_groups(extension, metadata))
    if "NSSpeechRecognitionUsageDescription" in metadata or (
        extension != keyboard and "NSMicrophoneUsageDescription" in metadata
    ):
        parser.error(f"Unexpected microphone or speech declaration: {extension}")
if not groups:
    parser.error("App and embedded extensions have no common App Group")
for extension, metadata in identified.values():
    extension_natives = [extension / metadata["CFBundleExecutable"], *extension.rglob("*.dylib")]
    for framework in extension.rglob("*.framework"):
        metadata = bundle_info(framework, assets=False)
        extension_natives.append(framework / metadata["CFBundleExecutable"])
    for native in extension_natives:
        symbols = subprocess.check_output(["xcrun", "nm", "-g", str(native)], text=True)
        links = subprocess.check_output(["xcrun", "otool", "-L", str(native)], text=True)
        if re.search(r"\b_?ol_ios_|openless_core|OpenLessCore", symbols + links):
            parser.error(f"An extension linked the native speech Core: {native}")
if "NSSpeechRecognitionUsageDescription" in info:
    parser.error("The cloud-only app must not request access to Apple Speech")
retired_names = {"rime", "prediction"}
retired_runtime = re.compile(r"librime|openlessrime|keyboardkit|onnxruntime|sherpa[-_]onnx|localspeech|sensevoice", re.I)
for path in app.rglob("*"):
    if path.name.lower() in retired_names or retired_runtime.search(path.name) or path.suffix.lower() == ".onnx":
        parser.error(f"Retired keyboard or speech resource in product: {path}")
natives = [app / info["CFBundleExecutable"],
           *(extension / metadata["CFBundleExecutable"] for extension, metadata in identified.values()),
           *app.rglob("*.dylib")]
runtime_symbols = re.compile(r"\b_?(?:OrtGetApiBase|SherpaOnnx[A-Z][A-Za-z0-9_]*|Rime[A-Z][A-Za-z0-9_]*|OLRime[A-Z][A-Za-z0-9_]*|\$s11KeyboardKit\w+)\b")
for native in natives:
    symbols = subprocess.check_output(["xcrun", "nm", "-g", str(native)], text=True)
    links = subprocess.check_output(["xcrun", "otool", "-L", str(native)], text=True)
    if match := runtime_symbols.search(symbols) or retired_runtime.search(links):
        parser.error(f"Retired keyboard or speech runtime in {native}: {match.group().strip()}")
subprocess.run([sys.executable, str(Path(__file__).with_name("validate-deployment.py")),
                "--variant", args.variant, "--app", str(app)], check=True)
print(f"{args.variant} product verified: {info['CFBundleIdentifier']}; iOS 18.0, App Groups, icon and cloud-only runtime")
