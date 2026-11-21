#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release --manifest-path mac-sync/Cargo.toml
bin="$HOME/.local/bin/vocaloom-sync"
conf="$HOME/.config/vocaloom-sync/config.toml"
mkdir -p "$(dirname "$bin")" "$(dirname "$conf")" "$HOME/Library/LaunchAgents"
install -m 755 mac-sync/target/release/vocaloom-sync "$bin"
if [ ! -f "$conf" ]; then
    install -m 600 mac-sync/config.example.toml "$conf"
    printf '请填写 %s 后再运行安装脚本。\n' "$conf"
    exit 0
fi
"$bin" test-connection
plist="$HOME/Library/LaunchAgents/com.vocaloom.r2sync.plist"
python3 - "$bin" "$plist" <<'PY'
import pathlib,plistlib,sys
from os import replace
binary, path = sys.argv[1:]
root = pathlib.Path.home() / "Library/Application Support/OpenLess"
files = ["dictionary.json", "correction-rules.json", "style-packs.json"]
doc = {"Label":"com.vocaloom.r2sync","ProgramArguments":[binary,"sync"], "RunAtLoad":True,
       "StartInterval":900,"ThrottleInterval":3,"WatchPaths":[str(root / f) for f in files]}
temp = pathlib.Path(path + ".new")
temp.write_bytes(plistlib.dumps(doc))
replace(temp, path)
PY
domain="gui/$(id -u)"
if launchctl print "$domain/com.vocaloom.r2sync" >/dev/null 2>&1; then
    launchctl bootout "$domain/com.vocaloom.r2sync"
fi
launchctl bootstrap "$domain" "$plist"
