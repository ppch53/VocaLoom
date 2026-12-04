import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { writeUpdateManifest } from './write-vocaloom-update-manifest.mjs';
import { androidReleaseVersion, parseApkBadging } from './android-release-version.mjs';

const temp = await mkdtemp(join(tmpdir(), 'vocaloom-update-'));
try {
  const signature = Buffer.from('untrusted comment: test fixture').toString('base64');
  for (const [target, name] of [
    ['android', 'VocaLoom-arm64-release.apk'],
    ['darwin', 'VocaLoom_aarch64.app.tar.gz'],
  ]) {
    const artifact = join(temp, name);
    await writeFile(artifact, 'test package');
    await writeFile(`${artifact}.sig`, signature);
    const isAndroid = target === 'android';
    const { version, versionCode } = androidReleaseVersion();
    const config = {
      target, arch: 'aarch64', artifact,
      version: isAndroid ? version : '2.0.3-private.1',
      tag: isAndroid ? `v${version}-android` : 'v2.0.3-private.1-tauri',
      android: isAndroid ? {
        apk: parseApkBadging(`package: name='com.vocaloom.app' versionCode='${versionCode}' versionName='${version}' compileSdkVersion='35'\n`),
        previousVersionCode: versionCode - 1,
      } : undefined,
    };
    const output = await writeUpdateManifest(config);
    assert.equal(basename(output), `latest-${target}-aarch64.json`);
    const manifest = JSON.parse(await readFile(output, 'utf8'));
    assert.equal(manifest.url, `https://github.com/ppch53/VocaLoom/releases/download/${config.tag}/${name}`);
    assert.equal(manifest.signature, signature);
    if (isAndroid) {
      assert.equal(manifest.version, version);
      assert.equal(manifest.versionCode, versionCode);
      await assert.rejects(writeUpdateManifest({ ...config, android: undefined }), /Expected aapt/);
      for (const apk of [{ version: '2.0.2', versionCode }, { version, versionCode: versionCode + 1 }]) {
        await assert.rejects(writeUpdateManifest({ ...config, android: { ...config.android, apk } }), /must match/);
      }
      await assert.rejects(writeUpdateManifest({
        ...config, android: { ...config.android, previousVersionCode: versionCode },
      }), /greater than the previous/);
    } else {
      assert.equal(manifest.versionCode, undefined);
    }
    await writeUpdateManifest({ ...config, mirror: 'https://updates.example.test/releases' });
    assert.equal(JSON.parse(await readFile(output, 'utf8')).url, `https://updates.example.test/releases/${config.tag}/${name}`);
    await assert.rejects(writeUpdateManifest({ ...config, tag: 'v2.0.2-android' }), /must match/);
    await assert.rejects(writeUpdateManifest({ ...config, mirror: 'http://updates.example.test' }), /HTTPS/);
  }
} finally {
  await rm(temp, { recursive: true, force: true });
}
