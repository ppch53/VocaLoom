import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import yaml from 'js-yaml';
import vm from 'node:vm';

const workflow = (name) =>
  yaml.load(readFileSync(new URL(`../../../.github/workflows/${name}`, import.meta.url), 'utf8'));
for (const name of ['release-tauri.yml', 'android-apk.yml']) {
  const steps = Object.values(workflow(name).jobs).flatMap((job) => job.steps ?? []);
  const publishers = steps.filter((step) => step.uses?.startsWith('softprops/action-gh-release@'));
  assert.equal(publishers.length, 1, `${name} must have one asset publisher`);
  assert.equal(
    publishers[0].with.draft,
    true,
    `${name}: no channel may publish a partially built release`,
  );
  assert.match(publishers[0].with.prerelease, /OPENLESS_RELEASE_CHANNEL == 'beta'/);
  if (name === 'android-apk.yml') {
    assert.match(publishers[0].with.files, /latest-android-\*\.json/);
  } else {
    assert.match(publishers[0].with.files, /macos\/latest-darwin-\*\.json/);
    assert.doesNotMatch(publishers[0].with.files, /latest-windows/);
  }
  const manifestUploads = steps.filter(
    (step) =>
      step.uses?.startsWith('actions/upload-artifact@') &&
      /latest-(android|darwin)-[^\n]*\.json/.test(step.with?.path ?? ''),
  );
  assert.equal(
    manifestUploads.length,
    1,
    `${name}: exactly one artifact must carry updater manifests`,
  );
}
assert.equal(existsSync(new URL('../../../.github/workflows/sync-homebrew-cask.yml', import.meta.url)), false);
assert.equal(existsSync(new URL('../../../Casks/openless.rb', import.meta.url)), false);

const linux = workflow('check-linux-egui.yml');
const publish = linux.jobs['publish-linux-egui'];
assert.deepEqual(publish.needs, ['test-linux-egui', 'build-linux-egui']);
assert.equal(linux.jobs['test-linux-egui'].needs, undefined, 'testing must remain parallel');
assert.equal(linux.jobs['build-linux-egui'].needs, undefined, 'packaging must remain parallel');
assert.equal(publish.permissions, undefined, 'the reusable job must inherit its caller permission');
assert.equal(publish.env.GH_REPO, '${{ github.repository }}');
assert.equal(publish.env.GH_TOKEN, '${{ github.token }}');
assert.equal(publish.env.RELEASE_TAG, '${{ inputs.release_tag }}');
assert.doesNotMatch(publish.if, /always\(|failure\(|cancelled\(/);
for (const [results, inputs, expected] of [
  [['success', 'success'], { scope: 'full', publish: true, release_tag: 'v2.0.2-tauri' }, true],
  [['failure', 'success'], { scope: 'full', publish: true, release_tag: 'v2.0.2-tauri' }, false],
  [['success', 'failure'], { scope: 'full', publish: true, release_tag: 'v2.0.2-tauri' }, false],
  [['cancelled', 'success'], { scope: 'full', publish: true, release_tag: 'v2.0.2-tauri' }, false],
  [['success', 'skipped'], { scope: 'full', publish: true, release_tag: 'v2.0.2-tauri' }, false],
  [['success', 'success'], { scope: 'none', publish: true, release_tag: 'v2.0.2-tauri' }, false],
  [['success', 'success'], { scope: 'full', publish: false, release_tag: 'v2.0.2-tauri' }, false],
  [['success', 'success'], { scope: 'full', publish: true, release_tag: '' }, false],
]) {
  const enabled =
    results.every((result) => result === 'success') &&
    Boolean(vm.runInNewContext(publish.if, { inputs }));
  assert.equal(enabled, expected, JSON.stringify({ results, inputs }));
}
const downloads = publish.steps.filter((step) => step.uses === 'actions/download-artifact@v8');
assert.deepEqual(
  downloads.map((step) => step.with.name),
  ['openless-linux-egui-x86_64', 'openless-linux-egui-direct-download'],
);
const uploads = linux.jobs['build-linux-egui'].steps.filter((step) =>
  step.uses?.startsWith('actions/upload-artifact@'),
);
for (const step of downloads) {
  assert.ok(uploads.some((upload) => upload.with.name === step.with.name));
  assert.equal(step.with['run-id'], undefined, 'download only this run');
  assert.equal(step.with['github-token'], undefined, 'do not enable cross-run downloads');
}
assert.equal(
  publish.steps.some((step) => step.uses?.startsWith('actions/checkout@')),
  false,
);
for (const [name, job] of Object.entries(linux.jobs)) {
  if (name !== 'publish-linux-egui')
    assert.ok((job.steps ?? []).every((step) => !step.run?.includes('gh release upload')));
}
const attach = publish.steps.find((step) => step.run?.includes('gh release upload'));
assert.match(attach.run, /seq 1 40/);
assert.match(attach.run, /sleep 15/);
assert.match(attach.run, /--clobber/);
console.log('release-publication-contract.test.mjs passed');
