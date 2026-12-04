import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = fileURLToPath(new URL('../../..', import.meta.url));
const legacyRepo = 'appergb/openless';

const repositoryReferences = [
  '.github/ISSUE_TEMPLATE/config.yml',
  '.github/workflows/android-apk.yml',
  '.github/workflows/release-tauri.yml',
  'Casks/openless.rb',
  'README.md',
  'README.zh.md',
  'USAGE.md',
  'openless-all/app/src-tauri/src/android/updater_logic.rs',
  'openless-all/app/src-tauri/src/commands/mod.rs',
  'openless-all/app/src-tauri/src/commands/settings.rs',
  'openless-all/app/src-tauri/src/update_source.rs',
  'openless-all/app/src-tauri/tauri.conf.json',
  'openless-all/app/src/components/AutoUpdate.tsx',
  'openless-all/app/src/components/SettingsModal.tsx',
  'openless-all/app/src/pages/settings/AboutSection.tsx',
  'openless-all/app/scripts/write-updater-manifest.mjs',
];

for (const relativePath of repositoryReferences) {
  const content = await readFile(join(repoRoot, relativePath), 'utf8');
  assert(
    !content.includes(legacyRepo),
    `${relativePath} still references the pre-transfer repository`,
  );
}

const tauriConfig = JSON.parse(
  await readFile(join(repoRoot, 'openless-all/app/src-tauri/tauri.conf.json'), 'utf8'),
);
const macosConfig = JSON.parse(
  await readFile(join(repoRoot, 'openless-all/app/src-tauri/tauri.macos.conf.json'), 'utf8'),
);
const windowsConfig = JSON.parse(
  await readFile(join(repoRoot, 'openless-all/app/src-tauri/tauri.windows.conf.json'), 'utf8'),
);
assert.equal(tauriConfig.plugins?.updater?.endpoints, undefined);
assert.equal(macosConfig.plugins?.updater?.endpoints, undefined);
const updaterEndpoints = windowsConfig.plugins?.updater?.endpoints;
assert(
  Array.isArray(updaterEndpoints) && updaterEndpoints.length > 0,
  'Windows updater endpoints are missing',
);

// Updater manifests are served by the project CDN, not by the GitHub Release assets. Both
// halves of that arrangement live in different files, so pin them together here: the endpoint
// in tauri.windows.conf.json must come from the same CDN base that `update_source.rs` declares, and it
// must be the Stable path.
const updateSource = await readFile(
  join(repoRoot, 'openless-all/app/src-tauri/src/update_source.rs'),
  'utf8',
);
const cdnBase = /CDN_BASE: &str = "(https:\/\/[^"]+)"/.exec(updateSource)?.[1];
assert(cdnBase, 'update_source.rs must declare the CDN_BASE constant');
assert(
  updateSource.includes('/updates/{path}/latest-'),
  'update_source.rs must derive manifest URLs from the CDN update path',
);
for (const endpoint of updaterEndpoints) {
  assert(
    endpoint.startsWith(`${cdnBase}/updates/stable/latest-`),
    `desktop updater endpoint must point at the CDN Stable manifest: ${endpoint}`,
  );
  assert(
    !endpoint.includes('github.com'),
    `desktop updater endpoint must not read GitHub Release assets: ${endpoint}`,
  );
  assert(
    endpoint.includes('{{target}}') && endpoint.includes('{{arch}}'),
    `desktop updater endpoint must keep the {{target}}/{{arch}} placeholders: ${endpoint}`,
  );
}

const platformTypes = await readFile(
  join(repoRoot, 'openless-all/app/crates/openless-core/src/shared_types.rs'),
  'utf8',
);
const currentPlatform = platformTypes.slice(platformTypes.indexOf('impl PlatformCapabilities'));
const androidCapabilities = /#\[cfg\(target_os = "android"\)\]\s*\{\s*Self \{([^}]+)\}/.exec(
  currentPlatform,
);
assert.match(androidCapabilities?.[1] ?? '', /supports_auto_update: false/);

const platformFallback = await readFile(join(repoRoot, 'openless-all/app/src/lib/platform.ts'), 'utf8');
assert.match(platformFallback, /if \(isAndroid\(\)\) \{\s*return \{[^}]+supportsAutoUpdate: false/);

const handlers = await readFile(join(repoRoot, 'openless-all/app/src-tauri/src/lib.rs'), 'utf8');
const mobileCommands = handlers.slice(
  handlers.indexOf('macro_rules! app_invoke_handler_mobile'),
  handlers.indexOf('fn run_desktop'),
);
assert.match(mobileCommands, /\bcommands::get_platform_capabilities\b/);
assert.doesNotMatch(
  mobileCommands,
  /commands::(?:app_check_update_with_channel|app_download_and_install_android_update|fetch_latest_beta_release)/,
);

console.log('repository-owner-contract.test.mjs passed');
