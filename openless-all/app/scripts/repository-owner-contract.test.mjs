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
  'README.md',
  'README.zh.md',
  'USAGE.md',
  'openless-all/app/src-tauri/src/android/updater_logic.rs',
  'openless-all/app/src-tauri/src/commands/mod.rs',
  'openless-all/app/src-tauri/src/commands/settings.rs',
  'openless-all/app/src-tauri/src/update_policy.rs',
  'openless-all/app/src-tauri/tauri.conf.json',
  'openless-all/app/src/components/AutoUpdate.tsx',
  'openless-all/app/src/components/SettingsModal.tsx',
  'openless-all/app/src/pages/settings/AboutSection.tsx',
  'openless-all/app/scripts/write-vocaloom-update-manifest.mjs',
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
assert.equal(windowsConfig.plugins?.updater, undefined);

const nativeUpdater = await readFile(join(repoRoot, 'openless-all/app/src-tauri/src/android/updater.rs'), 'utf8');
const source = await readFile(join(repoRoot, 'openless-all/app/src-tauri/src/vocaloom_update.rs'), 'utf8');
assert(source.includes('https://github.com/ppch53/VocaLoom/releases/'));
assert(!nativeUpdater.includes('Open-Less/openless'));
assert.match(nativeUpdater, /vocaloom_update::validate_artifact/);
const nativeInstaller = await readFile(join(repoRoot, 'openless-all/app/android/kotlin/OpenLessUpdateInstaller.kt'), 'utf8');
assert.match(nativeInstaller, /APPLICATION_ID = "com\.vocaloom\.app"/);
assert.match(nativeInstaller, /installedSigners == signers\(bundle\)/);
assert.match(nativeInstaller, /context\.packageName}\.vocaloom\.updates/);
const handlers = await readFile(join(repoRoot, 'openless-all/app/src-tauri/src/lib.rs'), 'utf8');
const mobileCommands = handlers.slice(
  handlers.indexOf('macro_rules! app_invoke_handler_mobile'),
  handlers.indexOf('fn run_desktop'),
);
assert.match(mobileCommands, /commands::app_check_update_with_channel/);
assert.match(mobileCommands, /commands::app_download_and_install_android_update/);
console.log('repository-owner-contract.test.mjs passed');
