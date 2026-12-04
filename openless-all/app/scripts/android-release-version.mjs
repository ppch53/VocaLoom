import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

// The first signed delivery APK can already be installed without a GitHub Release.
const firstDeliveryVersionCode = 2000003;
const applicationId = 'com.vocaloom.app';

export function androidReleaseVersion() {
  const config = JSON.parse(readFileSync(
    new URL('../src-tauri/tauri.android.conf.json', import.meta.url), 'utf8',
  ));
  const versionCode = config.bundle.android.versionCode;
  if (typeof config.version !== 'string' || !Number.isInteger(versionCode) || versionCode <= 0) {
    throw new Error('Android requires an explicit version and positive versionCode');
  }
  return { version: config.version, versionCode };
}

export function parseApkBadging(badging) {
  const packageLine = badging.split(/\r?\n/).find((line) => line.startsWith('package: '));
  const identity = /^package: name='([^']+)' versionCode='([1-9]\d*)' versionName='([^']+)'(?: |$)/
    .exec(packageLine ?? '');
  if (!identity || identity[1] !== applicationId || !Number.isSafeInteger(Number(identity[2]))) {
    throw new Error('Expected VocaLoom APK package name, versionName and versionCode');
  }
  return { version: identity[3], versionCode: Number(identity[2]) };
}

export function apkReleaseVersion(aapt, path) {
  return parseApkBadging(execFileSync(aapt, ['dump', 'badging', path], { encoding: 'utf8' }));
}

export function verifyAndroidReleaseVersion(version, apk, previousVersionCode) {
  const expected = androidReleaseVersion();
  if (version !== expected.version || apk.version !== version || apk.versionCode !== expected.versionCode) {
    throw new Error(`APK version ${apk.version}/${apk.versionCode} must match the Android release ${expected.version}/${expected.versionCode} and its manifest`);
  }
  if (!Number.isSafeInteger(previousVersionCode) || previousVersionCode < firstDeliveryVersionCode
      || apk.versionCode <= previousVersionCode) {
    throw new Error('APK versionCode must be greater than the previous Android release');
  }
  return apk.versionCode;
}

export function previousAndroidReleaseAsset(releases, releaseTag) {
  const previous = releases
    .filter((release) => !release.draft && release.published_at && release.tag_name !== releaseTag)
    .map((release) => ({
      publishedAt: release.published_at,
      apk: release.assets.find(({ name }) => /^VocaLoom_.+_(?:arm64-v8a|armeabi-v7a|x86|x86_64)\.apk$/.test(name)),
    }))
    .filter(({ apk }) => apk)
    .sort((a, b) => b.publishedAt.localeCompare(a.publishedAt))[0];
  return previous?.apk.id ?? '';
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [command = 'version', ...args] = process.argv.slice(2);
  switch (command) {
    case 'version':
      console.log(androidReleaseVersion().version);
      break;
    case 'previous-asset':
      console.log(previousAndroidReleaseAsset(JSON.parse(readFileSync(args[0], 'utf8')).flat(), args[1]));
      break;
    case 'previous-code':
      console.log(args.length === 0 ? firstDeliveryVersionCode :
        Math.max(firstDeliveryVersionCode, apkReleaseVersion(args[0], args[1]).versionCode));
      break;
    default:
      throw new Error('Expected version, previous-asset or previous-code');
  }
}
