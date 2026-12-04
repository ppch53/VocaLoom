import assert from 'node:assert/strict';
import { load } from 'js-yaml';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import {
  ANDROID_ABI_MATRIX,
  parseAndroidAbis,
  toGithubMatrixInclude,
  entryForAbi,
} from './android-abi-matrix.mjs';
import { collectSplitApks } from './collect-android-split-apks.mjs';
import { parseApkBadging, previousAndroidReleaseAsset } from './android-release-version.mjs';

const scriptDir = fileURLToPath(new URL('.', import.meta.url));
const workflowPath = fileURLToPath(
  new URL('../../../.github/workflows/android-apk.yml', import.meta.url),
);

// --- ABI matrix ---
assert.equal(
  parseAndroidAbis('')
    .map((e) => e.abi)
    .join(','),
  'aarch64',
);
assert.equal(parseAndroidAbis('all').length, 4);
assert.equal(
  parseAndroidAbis('aarch64,armv7')
    .map((e) => e.abi)
    .join(','),
  'aarch64,armv7',
);
assert.equal(
  parseAndroidAbis('aarch64 aarch64,armv7')
    .map((e) => e.abi)
    .join(','),
  'aarch64,armv7',
);
assert.throws(() => parseAndroidAbis('riscv'), /Unknown Android ABI/);
assert.equal(entryForAbi('x86_64').gradleAbi, 'x86_64');
assert.equal(toGithubMatrixInclude(ANDROID_ABI_MATRIX)[0].rust_target, 'aarch64-linux-android');

const cli = spawnSync(
  process.execPath,
  [join(scriptDir, 'android-abi-matrix.mjs'), 'parse', 'aarch64'],
  { encoding: 'utf8' },
);
assert.equal(cli.status, 0);
assert.equal(JSON.parse(cli.stdout)[0].gradle_abi, 'arm64-v8a');

// --- collectSplitApks with a minimal zip APK ---
function writeMinimalApk(path, ...abis) {
  const python = process.platform === 'win32' ? 'python' : 'python3';
  const result = spawnSync(
    python,
    [
      '-c',
      `
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], 'w') as apk:
    for abi in sys.argv[2:]:
        apk.writestr('lib/' + abi + '/libdummy.so', b'so')
`,
      path,
      ...abis,
    ],
    { encoding: 'utf8' },
  );
  assert.equal(result.status, 0, result.stderr);
}

const tmp = mkdtempSync(join(tmpdir(), 'openless-apk-collect-'));
try {
  const androidRoot = join(tmp, 'android');
  const outDir = join(tmp, 'out');
  const apkDir = join(androidRoot, 'app', 'build', 'outputs', 'apk', 'release');
  mkdirSync(apkDir, { recursive: true });
  const apk = join(apkDir, 'app-arm64-v8a-release.apk');
  writeMinimalApk(apk, 'arm64-v8a');
  const options = {
    mode: 'release',
    label: 'test',
    expectedGradleAbis: ['arm64-v8a'],
    androidRoot,
    outDir,
    version: '2.0.0-Beta.3+build.20260925',
  };
  const { outputs } = collectSplitApks(options);
  assert.match(
    outputs.arm64_v8a_path.replace(/\\/g, '/'),
    /OpenLess_2\.0\.0-Beta\.3\+build\.20260925_arm64-v8a\.apk$/,
  );
  assert.equal(outputs.arm64_v8a_arch, 'aarch64');
  writeMinimalApk(apk, 'arm64-v8a', 'unexpected-abi');
  assert.throws(() => collectSplitApks(options), /Unknown ABI/);
  writeMinimalApk(apk, 'arm64-v8a', 'x86');
  assert.throws(() => collectSplitApks(options), /expected exactly one ABI/);
  writeMinimalApk(apk, 'arm64-v8a');
  writeFileSync(apk, readFileSync(apk).subarray(0, -22));
  assert.throws(() => collectSplitApks(options), /Invalid APK ZIP/);
  writeMinimalApk(apk, 'arm64-v8a');
  const corrupt = readFileSync(apk);
  corrupt[30 + Buffer.byteLength('lib/arm64-v8a/libdummy.so')] ^= 0xff;
  writeFileSync(apk, corrupt);
  assert.throws(() => collectSplitApks(options), /Invalid APK ZIP/);
  writeMinimalApk(apk, 'x86');
  assert.throws(() => collectSplitApks(options), /Missing split APKs/);
  writeMinimalApk(apk, 'arm64-v8a');
  writeMinimalApk(join(apkDir, 'duplicate.apk'), 'arm64-v8a');
  assert.throws(() => collectSplitApks(options), /Duplicate APKs/);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}

// --- workflow contract (#1103) ---
const workflow = readFileSync(workflowPath, 'utf8');
const parsed = load(workflow);
// This private Mac repository builds other platforms only on release tags or manual dispatch.
assert.deepEqual(Object.keys(parsed.on).sort(), ['push', 'workflow_dispatch']);
assert.equal(parsed.on.push.branches, undefined);
assert.deepEqual(parsed.on.push.tags, ['v*-android']);
assert.equal(typeof parsed.concurrency.group, 'string');
assert.equal(parsed.jobs['build-android-apk'].steps[0].with.submodules, false);
assert.equal(parsed.on.workflow_dispatch.inputs.signed_debug.type, 'boolean');
for (const job of Object.values(parsed.jobs)) {
  for (const step of job.steps ?? []) {
    if (!step.run) continue;
    // The workflow's interpolations are GitHub expressions, not shell syntax.
    const script = step.run.replace(/\$\{\{[\s\S]*?\}\}/g, 'fixture');
    const checked = spawnSync('bash', ['-n'], { input: script, encoding: 'utf8' });
    assert.equal(checked.status, 0, `${step.name}: ${checked.stderr}`);
    assert.doesNotMatch(checked.stderr, /here-document/, step.name);
  }
}
assert.match(workflow, /prefix-key:\s*v1-rust-android-1103/);
assert.doesNotMatch(workflow, /Free disk before artifact upload/);
assert.doesNotMatch(workflow, /rm -rf src-tauri\/target/);
assert.doesNotMatch(workflow, /rm -rf ~\/\.cargo\/registry/);
assert.doesNotMatch(workflow, /rm -rf ~\/\.gradle\/caches/);
assert.match(workflow, /abis:/);
assert.match(workflow, /default:\s*['"]aarch64['"]/);
assert.match(workflow, /fast_profile:/);
assert.match(workflow, /signed_debug:/);
assert.match(workflow, /signing=signed-debug/);
assert.match(workflow, /mode == 'release' \|\| needs\.plan\.outputs\.signing == 'signed-debug'/);
assert.match(workflow, /strategy:[\s\S]*matrix:/);
assert.match(workflow, /OPENLESS_ANDROID_TARGETS/);
assert.match(workflow, /CARGO_PROFILE_RELEASE_LTO/);
assert.match(workflow, /first ABI may compile twice|android-studio-script/);
assert.match(workflow, /publish-android-release/);
assert.match(workflow, /download-artifact/);
assert.match(workflow, /write-vocaloom-update-manifest\.mjs/);
assert.match(workflow, /VocaLoom_\*\.apk/);
assert.match(workflow, /apksigner/);
assert.match(workflow, /Rust cache/);

const steps = parsed.jobs['publish-android-release'].steps;
const verify = steps.find((step) => step.name === 'Sign, verify and write VocaLoom Android update manifests');
assert.ok(verify.run.indexOf('sign-android-apks.mjs') < verify.run.indexOf('write-vocaloom-update-manifest.mjs'));
assert.match(verify.run, /arm64-v8a:aarch64 armeabi-v7a:armv7 x86:i686 x86_64:x86_64/);
assert.match(verify.run, /"\$aapt" "\$previous_code"/);
assert.match(verify.run, /releases\/assets\/\$asset_id/);
assert.throws(() => parseApkBadging("package: name='com.openless.app' versionCode='2000003' versionName='2.0.2'"), /VocaLoom APK/);
const release = (id, tag, date, draft = false, apk = true) => ({
  tag_name: tag, published_at: date, draft, assets: apk ? [{ id, name: `VocaLoom_${tag}_arm64-v8a.apk` }] : [],
});
assert.equal(previousAndroidReleaseAsset([
  release(1, 'previous', '2026-10-01'),
  release(2, 'current', '2026-12-01'),
  release(3, 'draft', '2026-11-01', true),
  release(4, 'desktop', '2026-10-15', false, false),
  release(5, 'older', '2026-09-01'),
], 'current'), 1);
assert.equal(previousAndroidReleaseAsset([], 'current'), '');
const runtime = readFileSync(new URL('../src-tauri/src/android/updater.rs', import.meta.url), 'utf8');
assert.doesNotMatch(runtime, /CARGO_PKG_VERSION/);
assert.match(runtime, /installedRelease/);
assert.match(runtime, /manifest\.version_code <= current_code/);
const publisher = steps.find((step) => step.uses?.startsWith('softprops/action-gh-release@'));
const uploaded = steps.find((step) => step.with?.name === 'vocaloom-android-updater');
const globs = (paths) => paths.trim().split(/\r?\n/).map((path) => path.slice(path.lastIndexOf('/') + 1));
const expectedAssets = ['VocaLoom_*.apk', 'VocaLoom_*.apk.sig', 'latest-android-*.json'];
assert.deepEqual(globs(publisher.with.files), expectedAssets);
assert.deepEqual(globs(uploaded.with.path), expectedAssets);

console.log('android-apk-workflow-contract checks passed');
