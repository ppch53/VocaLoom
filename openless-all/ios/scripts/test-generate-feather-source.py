#!/usr/bin/env python3
import hashlib
from email.message import Message
from io import BytesIO
from pathlib import Path
import plistlib
import runpy
import tempfile
import unittest
from zipfile import ZipFile


SCRIPT = runpy.run_path(str(Path(__file__).with_name("generate-feather-source.py")))


class SourceTests(unittest.TestCase):
    def make_ipa(self, directory, variant, bundle=None):
        ipa = Path(directory) / f"{variant}.ipa"
        app = {"CFBundleIdentifier": bundle or SCRIPT["BUNDLE_ID"], "MinimumOSVersion": "18.0",
               "CFBundleShortVersionString": "2.0.3", "CFBundleVersion": "14"}
        with ZipFile(ipa, "w") as archive:
            archive.writestr("Payload/VocaLoom.app/Info.plist", plistlib.dumps(app))
            for index, point in enumerate(SCRIPT["VARIANTS"][variant]):
                plugin = {**app, "CFBundleIdentifier": f"{app['CFBundleIdentifier']}.extension{index}",
                          "NSExtension": {"NSExtensionPointIdentifier": point}}
                archive.writestr(f"Payload/VocaLoom.app/PlugIns/Extension{index}.appex/Info.plist",
                                 plistlib.dumps(plugin))
        return ipa

    def source(self, ipa, variant, **options):
        return SCRIPT["make_source"](ipa, variant, "https://updates.example.test/VocaLoom.ipa",
                                     "https://updates.example.test/icon.png", "2026-12-04", "Release notes", **options)

    def test_each_source_contains_the_checked_ipa_metadata(self):
        with tempfile.TemporaryDirectory() as directory:
            sources = set()
            for variant in SCRIPT["VARIANTS"]:
                ipa = self.make_ipa(directory, variant)
                source = self.source(ipa, variant, version="2.0.3", build="14")
                sources.add(source["identifier"])
                app, = source["apps"]
                entry, = app["versions"]
                self.assertEqual(app["bundleIdentifier"], "com.vocaloom.ios")
                self.assertEqual(app["version"], "2.0.3")
                self.assertEqual(app["versionDate"], "2026-12-04")
                self.assertEqual(app["downloadURL"], "https://updates.example.test/VocaLoom.ipa")
                self.assertEqual(app["size"], ipa.stat().st_size)
                self.assertEqual(entry["version"], "2.0.3")
                self.assertEqual(entry["buildVersion"], "14")
                self.assertEqual(entry["size"], ipa.stat().st_size)
                self.assertEqual(entry["sha256"], hashlib.sha256(ipa.read_bytes()).hexdigest())
                self.assertEqual(entry["minOSVersion"], "18.0")
            self.assertEqual(len(sources), 2)

    def test_rejects_wrong_variant_legacy_application_and_mismatched_version(self):
        with tempfile.TemporaryDirectory() as directory:
            ipa = self.make_ipa(directory, "full")
            with self.assertRaisesRegex(ValueError, "extension set"):
                self.source(ipa, "sidestore")
            with self.assertRaisesRegex(ValueError, "does not match"):
                self.source(ipa, "full", build="99")
            legacy = self.make_ipa(directory, "sidestore", "com.vocaloom.mobile")
            with self.assertRaisesRegex(ValueError, "IPA must contain"):
                self.source(legacy, "sidestore")

    def test_rejects_insecure_download_urls(self):
        for url in ("http://example.test/app.ipa", "https://user:pass@example.test/app.ipa"):
            with self.assertRaises(ValueError):
                SCRIPT["https_url"](url)

    def test_deployed_ipa_must_match_content_length_and_sha256(self):
        def response(data, length):
            stream = BytesIO(data)
            stream.status = 200
            stream.headers = Message()
            if length is not None:
                stream.headers["Content-Length"] = str(length)
            return stream

        data = b"IPA fixture"
        entry = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        verify = SCRIPT["verify_download_response"]
        verify(response(data, len(data)), entry)
        with self.assertRaisesRegex(ValueError, "Content-Length"):
            verify(response(data, None), entry)
        with self.assertRaisesRegex(ValueError, "Content-Length"):
            verify(response(data, len(data) + 1), entry)
        with self.assertRaisesRegex(ValueError, "expected length"):
            verify(response(data[1:], len(data)), entry)
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            verify(response(data[::-1], len(data)), entry)


if __name__ == "__main__":
    unittest.main()
