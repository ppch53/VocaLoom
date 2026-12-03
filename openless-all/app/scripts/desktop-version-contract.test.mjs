import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const app = new URL('../', import.meta.url);
const read = async (path) => (await readFile(new URL(path, app), 'utf8')).replace(/\r\n/g, '\n');
const pkg = JSON.parse(await read('package.json'));
const version = pkg.version;
assert.ok(
  typeof version === 'string' && version.length > 0,
  'package.json declares the desktop version',
);
const lock = JSON.parse(await read('package-lock.json'));
const tauri = JSON.parse(await read('src-tauri/tauri.conf.json'));
const cargo = await read('src-tauri/Cargo.toml');
const cargoLock = await read('src-tauri/Cargo.lock');

for (const actual of [lock.version, lock.packages[''].version, tauri.version]) {
  assert.equal(
    actual,
    version,
    'desktop manifests must match package.json, including prerelease and build metadata',
  );
}
assert.equal(cargo.match(/^version = "([^"]+)"/m)?.[1], version);
assert.equal(
  cargoLock.match(/\[\[package\]\]\nname = "openless"\nversion = "([^"]+)"/)?.[1],
  version,
);
console.log('desktop-version-contract.test.mjs passed: ' + version);
