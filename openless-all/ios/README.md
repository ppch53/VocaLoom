# VocaLoom for iPhone and iPad

VocaLoom requires iOS or iPadOS 18.0. The main app owns audio capture and cloud processing. Its voice keyboard provides recording, style selection, insertion, undo, delete, and Return. The Globe key switches back to the system keyboard for typing.

| Variant | Bundles | Distribution |
| --- | --- | --- |
| Full | VocaLoom, VocaLoomKeyboard, VocaLoomRecordingWidget | Personal P12 signing |
| SideStore | VocaLoom, VocaLoomKeyboard | SideStore free-account signing |

Both variants use the shared version in `Config/Version.xcconfig`. The default Bundle ID is `com.vocaloom.ios`, the App Group is `group.com.vocaloom.ios`, and the URL scheme is `vocaloom-ios`.

## Build and verify

Use an Apple silicon Mac with Xcode 27.2, Git, Python 3, and Rustup. Bootstrap builds the pinned XcodeGen and installs Rust 1.99.0 and its iOS targets.

```sh
cd openless-all/ios
bash scripts/bootstrap.sh
bash scripts/build-core.sh all
python3 scripts/collect-rust-licenses.py

export VOCALOOM_IOS_VARIANT=full # or sidestore
bash scripts/generate-project.sh
python3 scripts/validate-project.py
bash scripts/build.sh simulator Debug unsigned
bash scripts/build.sh device Release unsigned
python3 scripts/package-ipa.py \
  "DerivedData-$VOCALOOM_IOS_VARIANT/Build/Products/Release-iphoneos/VocaLoom.app" \
  "Artifacts/VocaLoom-$VOCALOOM_IOS_VARIANT-unsigned.ipa"
```

Packaging checks the selected variant's extensions, deployment floors, resources, archive contents, and executable permissions. Copy `Config/Local.xcconfig.example` to `Config/Local.xcconfig` for Xcode-managed signing, then set the team, Bundle ID, and App Group. For either signing path, the containing app and embedded extensions need a common authorized App Group.

`project-common.yml` defines the shared targets. `project.yml` adds the Full recording widget and generates the checked-in project. `project-sidestore.yml` generates the separate SideStore project. `OPENLESS_DERIVED_DATA` and `OPENLESS_XCODEGEN_BIN` override the build directory and generator.

```sh
bash scripts/test.sh unit
python3 scripts/test-interface-resources.py
IOS_SIMULATOR_ID=<dedicated-simulator-id> bash scripts/test.sh ui
```

`scripts/prepare-core.py` builds an isolated copy of `openless-all/app/crates/openless-core` for iOS and applies `CoreHost/Patches/ios-input-contracts.patch` to that copy. The desktop and Android source stays in `openless-all/app/`. Preserve `Resources/Licenses/` when distributing an app.

## Enable voice input

1. Open VocaLoom and configure a provider under **Cloud services and models**.
2. In Settings, go to **General → Keyboard → Keyboards → Add New Keyboard → VocaLoom**.
3. Enable **Allow Full Access**, then try the keyboard in the app's editor. Tap or hold to record, swipe up to cancel, and use the Globe key to return to the system keyboard.

Background availability uses experimental PiP. Automatic recording is off by default and requires explicit opt-in, an active audio session, Full Access, and a regular focused field. If the signed App Group is unavailable, the keyboard displays a connection message and the main app can still record and copy a result. The keyboard validates insertion against its current target and records a receipt to prevent replay.
