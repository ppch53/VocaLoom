#!/usr/bin/env python3
"""Create an AltStore Classic and Feather source from a finished VocaLoom IPA."""

import argparse
from datetime import date, datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
from urllib.parse import urlsplit
from zipfile import BadZipFile, ZipFile


BUNDLE_ID = "com.vocaloom.ios"
MIN_OS = "18.0"
KEYBOARD = "com.apple.keyboard-service"
WIDGET = "com.apple.widgetkit-extension"
VARIANTS = {"full": (KEYBOARD, WIDGET), "sidestore": (KEYBOARD,)}


def https_url(value):
    url = urlsplit(value)
    if (url.scheme != "https" or not url.hostname or url.username is not None
            or url.password is not None or url.fragment or any(char.isspace() for char in value)):
        raise ValueError("Source, icon and IPA URLs must use HTTPS without credentials or fragments")
    return value


def read_plist(archive, path):
    entry = archive.getinfo(path)
    if entry.file_size > 1024 * 1024:
        raise ValueError(f"Oversized Info.plist in IPA: {path}")
    data = plistlib.loads(archive.read(entry))
    if not isinstance(data, dict):
        raise ValueError(f"Invalid Info.plist in IPA: {path}")
    return data


def read_ipa(ipa, variant):
    with ZipFile(ipa) as archive:
        names = archive.namelist()
        if len(names) != len(set(names)):
            raise ValueError("IPA contains duplicate archive entries")
        apps = [name for name in names if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", name)]
        if len(apps) != 1:
            raise ValueError("IPA must contain exactly one app in Payload")
        app = read_plist(archive, apps[0])
        if app.get("CFBundleIdentifier") != BUNDLE_ID or app.get("MinimumOSVersion") != MIN_OS:
            raise ValueError(f"IPA must contain {BUNDLE_ID} with minimum iOS {MIN_OS}")
        version = app.get("CFBundleShortVersionString")
        build = app.get("CFBundleVersion")
        if not isinstance(version, str) or not re.fullmatch(r"\d+\.\d+\.\d+", version):
            raise ValueError("IPA version must contain three numeric components")
        if not isinstance(build, str) or not re.fullmatch(r"[1-9]\d*(?:\.\d+){0,2}", build):
            raise ValueError("IPA contains an invalid CFBundleVersion")
        prefix = apps[0].removesuffix("Info.plist") + "PlugIns/"
        plugins = [name for name in names if name.startswith(prefix)
                   and re.fullmatch(r"[^/]+\.appex/Info\.plist", name[len(prefix):])]
        points = []
        for path in plugins:
            plugin = read_plist(archive, path)
            identifier = plugin.get("CFBundleIdentifier", "")
            if (not isinstance(identifier, str) or not identifier.startswith(BUNDLE_ID + ".")
                    or plugin.get("MinimumOSVersion") != MIN_OS
                    or plugin.get("CFBundleShortVersionString") != version
                    or plugin.get("CFBundleVersion") != build):
                raise ValueError(f"IPA extension metadata does not match the host app: {path}")
            extension = plugin.get("NSExtension")
            point = extension.get("NSExtensionPointIdentifier") if isinstance(extension, dict) else None
            if not isinstance(point, str):
                raise ValueError(f"IPA extension has no extension point: {path}")
            points.append(point)
        if sorted(points) != sorted(VARIANTS[variant]):
            raise ValueError(f"IPA extension set does not match the {variant} variant")
    return version, build


def make_source(ipa, variant, download_url, icon_url, release_date, notes, version=None, build=None):
    download_url = https_url(download_url)
    icon_url = https_url(icon_url)
    actual_version, actual_build = read_ipa(ipa, variant)
    if (version is not None and version != actual_version) or (build is not None and build != actual_build):
        raise ValueError("Requested version or build does not match the IPA")
    with ipa.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
        size = os.fstat(stream.fileno()).st_size
    label = "Full" if variant == "full" else "SideStore"
    return {
        "name": f"VocaLoom {label}",
        "identifier": f"{BUNDLE_ID}.source.{variant}",
        "apps": [{
            "name": "VocaLoom",
            "bundleIdentifier": BUNDLE_ID,
            "developerName": "VocaLoom",
            "localizedDescription": "VocaLoom cloud voice keyboard for iPhone and iPad.",
            "iconURL": icon_url,
            "versions": [{
                "version": actual_version,
                "buildVersion": actual_build,
                "date": date.fromisoformat(release_date).isoformat(),
                "localizedDescription": notes,
                "downloadURL": download_url,
                "size": size,
                "sha256": digest,
                "minOSVersion": MIN_OS,
            }],
        }],
        "news": [],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ipa", type=Path, required=True)
    parser.add_argument("--variant", choices=VARIANTS, required=True)
    parser.add_argument("--download-url", required=True)
    parser.add_argument("--icon-url", required=True)
    parser.add_argument("--date", default=datetime.now(timezone.utc).date().isoformat())
    parser.add_argument("--notes", default="VocaLoom update")
    parser.add_argument("--version")
    parser.add_argument("--build")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    output = args.output or Path(f"vocaloom-ios-{args.variant}-source.json")
    try:
        source = make_source(args.ipa, args.variant, args.download_url, args.icon_url,
                             args.date, args.notes, args.version, args.build)
        output.write_text(json.dumps(source, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    except (OSError, BadZipFile, plistlib.InvalidFileException, ValueError, TypeError) as error:
        parser.exit(1, f"Cannot generate VocaLoom source: {error}\n")


if __name__ == "__main__":
    main()
