import { readFile, writeFile } from 'node:fs/promises';
import { basename, dirname, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { apkReleaseVersion, verifyAndroidReleaseVersion } from './android-release-version.mjs';

const releaseBase = 'https://github.com/ppch53/VocaLoom/releases/download';
const platformFiles = {
  darwin: { extension: '.app.tar.gz', arches: ['aarch64', 'x86_64'] },
  android: { extension: '.apk', arches: ['aarch64', 'armv7', 'i686', 'x86_64'] },
};

export async function writeUpdateManifest({ target, arch, artifact, version, tag, notes, mirror, android }) {
  const platform = platformFiles[target];
  if (!platform?.arches.includes(arch)) throw new Error('Unsupported VocaLoom update target');
  const versionPattern = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;
  if (!versionPattern.test(version)) throw new Error('Update version must use semantic versioning');
  const suffixes = target === 'android' ? ['android'] : ['tauri', 'mac'];
  if (!suffixes.some((suffix) => tag === `v${version}-${suffix}`)) {
    throw new Error('The release tag must match the package version');
  }

  const name = basename(artifact);
  if (!name.startsWith('VocaLoom') || !name.endsWith(platform.extension)) {
    throw new Error('Update artifact must be a VocaLoom package');
  }
  const signature = (await readFile(`${artifact}.sig`, 'utf8')).trim();
  if (!Buffer.from(signature, 'base64').toString('utf8').startsWith('untrusted comment: ')) {
    throw new Error('Expected a Tauri updater signature next to the package');
  }
  const base = mirror ? new URL(mirror) : new URL(releaseBase);
  if (base.protocol !== 'https:' || base.username || base.password || base.search || base.hash) {
    throw new Error('The update artifact base must be an HTTPS URL without credentials or parameters');
  }
  const url = `${base.href.replace(/\/$/, '')}/${encodeURIComponent(tag)}/${encodeURIComponent(name)}`;
  const manifest = { version, url, signature, notes: notes ?? '' };
  if (target === 'android') {
    if (!android) throw new Error('Expected aapt metadata and the previous Android versionCode');
    manifest.versionCode = verifyAndroidReleaseVersion(version, android.apk, android.previousVersionCode);
  }
  const output = join(dirname(artifact), `latest-${target}-${arch}.json`);
  await writeFile(output, `${JSON.stringify(manifest, null, 2)}\n`, 'utf8');
  return output;
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [target, arch, artifact, version, tag, aapt, previousVersionCode] = process.argv.slice(2);
  if (!target || !arch || !artifact || !version || !tag) {
    throw new Error('Usage: write-vocaloom-update-manifest.mjs TARGET ARCH ARTIFACT VERSION TAG [AAPT PREVIOUS_VERSION_CODE]');
  }
  console.log(await writeUpdateManifest({
    target, arch, artifact, version, tag,
    android: target === 'android' && aapt ? {
      apk: apkReleaseVersion(aapt, artifact),
      previousVersionCode: Number(previousVersionCode),
    } : undefined,
    mirror: process.env.VOCALOOM_UPDATE_ARTIFACT_BASE_URL,
    notes: process.env.VOCALOOM_UPDATE_NOTES,
  }));
}
