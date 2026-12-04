import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const config = readFileSync(new URL('../src-tauri/src/vocaloom_update.rs', import.meta.url), 'utf8');
const updater = readFileSync(new URL('../src-tauri/src/android/updater.rs', import.meta.url), 'utf8');
assert.match(config, /option_env!\("VOCALOOM_UPDATER_PUBKEY"\)/);
assert.match(updater, /verify_updater_signature\(&bytes, &signature, public_key\)/);
assert.doesNotMatch(updater, /UPDATER_PUBKEY_B64|Open-Less|aeoform/);
console.log('VocaLoom Android update uses its injected signing key');
