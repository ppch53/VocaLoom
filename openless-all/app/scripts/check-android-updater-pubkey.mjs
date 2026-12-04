import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

function read(relativePath) {
  return readFileSync(new URL(`../${relativePath}`, import.meta.url), 'utf8');
}

const policy = read('src-tauri/src/update_policy.rs');
const handlers = read('src-tauri/src/commands/settings.rs');
const android = read('src-tauri/src/android/updater.rs');
const windows = JSON.parse(read('src-tauri/tauri.windows.conf.json'));
const permissions = JSON.parse(read('src-tauri/capabilities/default.json'));
const macPermissions = JSON.parse(read('src-tauri/capabilities/macos-updater.json'));
const desktopWorkflow = read('../../.github/workflows/release-tauri.yml');
const macBuild = read('scripts/build-mac.sh');

assert.match(policy, /option_env!\("VOCALOOM_UPDATER_PUBKEY"\)/);
assert.match(handlers, /update_policy::current_route/);
assert.match(handlers, /\.pubkey\(public_key\)/);
assert.doesNotMatch(handlers, /releases\.atom|update_source::/);
assert.match(android, /update_policy::public_key/);
assert.match(android, /parse_updater_public_key\(public_key\)/);
assert.match(android, /\.verify_stream\(&signature\)/);
assert.match(android, /verifier\s*\.finalize\(\)[\s\S]*temporary_path\s*\.persist\(&dest\)/);
assert.doesNotMatch(android, /UPDATER_PUBKEY_B64|Open-Less|aeoform/);
assert.equal(windows.plugins?.updater, undefined);
assert.ok(permissions.permissions.every((permission) => !permission.startsWith('updater:')));
assert.deepEqual(macPermissions.platforms, ['macOS']);
assert.deepEqual(macPermissions.permissions, ['updater:allow-download', 'updater:allow-install']);
assert.doesNotMatch(desktopWorkflow, /write-updater-manifest|OPENLESS_UPDATE_CDN_BASE_URL|secrets\.TAURI_SIGNING_PRIVATE_KEY/);
assert.match(macBuild, /pubkey: process\.env\.VOCALOOM_UPDATER_PUBKEY\.trim\(\)/);
console.log('VocaLoom signed updater policy checks passed');
