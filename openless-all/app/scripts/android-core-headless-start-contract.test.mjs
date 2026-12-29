import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const warmup = readFileSync(
  new URL('../android/kotlin/OpenLessBackendWarmupActivity.kt', import.meta.url),
  'utf8',
);
const runtime = readFileSync(
  new URL('../android/kotlin/OpenLessRuntimeService.kt', import.meta.url),
  'utf8',
);
const application = readFileSync(
  new URL('../android/kotlin/OpenLessApplication.kt', import.meta.url),
  'utf8',
);
const native = readFileSync(
  new URL('../android/kotlin/OpenLessNative.kt', import.meta.url),
  'utf8',
);
const mobile = readFileSync(
  new URL('../src-tauri/src/mobile_runtime.rs', import.meta.url),
  'utf8',
);

function functionBody(source, signature) {
  const start = source.indexOf(signature);
  assert.notEqual(start, -1, `missing: ${signature}`);
  const open = source.indexOf('{', start);
  let depth = 0;
  for (let index = open; index < source.length; index++) {
    if (source[index] === '{') depth++;
    if (source[index] === '}') depth--;
    if (depth === 0) return source.slice(open + 1, index);
  }
  assert.fail(`missing closing brace: ${signature}`);
}

test('IME warmup starts Core without launching the Tauri Activity', () => {
  assert.match(native, /nativeEnsureCoreStarted/);
  const ensureBody = functionBody(warmup, 'fun ensureBackendReady(');
  assert.match(ensureBody, /nativeEnsureCoreStarted/);
  assert.doesNotMatch(ensureBody, /startActivity/);
  assert.doesNotMatch(warmup, /fun launchWarmup/);
  assert.match(runtime, /nativeEnsureCoreStarted/);
  assert.match(application, /nativeEnsureCoreStarted/);
  assert.match(mobile, /ensure_android_core_started/);
  assert.match(mobile, /registered_android_coordinator/);
});

test('settings WebView watchdog finishes the host without killing the IME process', () => {
  assert.doesNotMatch(warmup, /killProcess/);
  assert.doesNotMatch(warmup, /restartProcessAsLastResort/);
  assert.match(warmup, /finishAndRemoveTask\(\)/);
});
