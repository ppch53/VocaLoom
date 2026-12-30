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

test('headless Core start and Tauri setup share one serialized Coordinator', () => {
  assert.match(mobile, /static ANDROID_CORE_START_LOCK/);
  const shared = functionBody(mobile, 'fn start_android_core_runtime(');
  assert.match(shared, /ANDROID_CORE_START_LOCK/);
  assert.match(shared, /registered_android_coordinator\(\)/);
  assert.match(shared, /register_android_coordinator/);
  const createPath = shared.slice(shared.indexOf('Arc::new(Coordinator::new())'));
  assert.ok(
    createPath.indexOf('register_android_coordinator') < createPath.indexOf('core_backend.start()'),
    'Coordinator must be registered before start() so a waiter reuses the same instance',
  );
  const setup = functionBody(mobile, '.setup(|app|');
  assert.match(setup, /start_android_core_runtime\(\)/);
  assert.doesNotMatch(
    setup,
    /registered_android_coordinator\(\)\s*\.unwrap_or_else\(\|\| Arc::new\(Coordinator::new\(\)\)\)/,
  );
  const ensure = functionBody(mobile, 'pub fn ensure_android_core_started(');
  assert.match(ensure, /start_android_core_runtime\(\)/);
  assert.doesNotMatch(ensure, /static START_LOCK/);
});

test('settings WebView watchdog finishes the host without killing the IME process', () => {
  assert.doesNotMatch(warmup, /killProcess/);
  assert.doesNotMatch(warmup, /restartProcessAsLastResort/);
  assert.match(warmup, /finishAndRemoveTask\(\)/);
});
