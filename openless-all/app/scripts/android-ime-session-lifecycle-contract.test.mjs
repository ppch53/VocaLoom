import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const ime = readFileSync(
  new URL('../android/kotlin/OpenLessImeService.kt', import.meta.url),
  'utf8',
);

function body(signature) {
  const start = ime.indexOf(signature);
  assert.notEqual(start, -1, `missing: ${signature}`);
  const open = ime.indexOf('{', start);
  let depth = 0;
  for (let index = open; index < ime.length; index++) {
    if (ime[index] === '{') depth++;
    if (ime[index] === '}') depth--;
    if (depth === 0) return ime.slice(open + 1, index);
  }
  assert.fail(`missing closing brace: ${signature}`);
}

test('editor changes and IME teardown cancel dictation before the host callback', () => {
  for (const callback of ['onStartInput', 'onFinishInputView', 'onFinishInput', 'onDestroy']) {
    const lifecycle = body(`override fun ${callback}(`);
    assert.match(lifecycle, /^\s*cancelImeSession\(\)/);
    assert.ok(lifecycle.includes(`super.${callback}(`));
  }
  const cancel = body('private fun cancelImeSession()');
  assert.match(cancel, /handler\.removeCallbacks\(autoStart\)/);
  assert.match(
    cancel,
    /if \(requestId != 0L\) sendImeCommand\("cancel"\)\s*requestId = 0L\s*sessionId = null\s*setPhase\(Phase\.Idle\)/,
  );
});

test('completion can only commit once for the active request and session', () => {
  const event = body('private fun onImeSessionEvent(');
  const requestGuard = 'if (requestId == 0L || event.optLong("requestId") != requestId) return';
  assert.ok(event.includes(requestGuard));
  assert.ok(event.indexOf(requestGuard) < event.indexOf('when (event.optString("kind"))'));
  const completed = event.slice(event.indexOf('"completed" ->'), event.indexOf('"error" ->'));
  assert.match(
    completed,
    /if \(sessionId == null \|\| event\.optString\("sessionId"\) != sessionId\) return\s*requestId = 0L\s*sessionId = null\s*setPhase\(Phase\.Idle\)\s*commitImeText\(event\.optString\("text"\)\)/,
  );
});

test('tapping stop while start is still pending defers the stop until acknowledgement', () => {
  const stop = body('private fun stopDictation()');
  assert.match(stop, /setPhase\(Phase\.Processing\)/);
  assert.match(stop, /if \(sessionId != null && !sendImeCommand\("stop"\)\) failDictation\(\)/);
  const event = body('private fun onImeSessionEvent(');
  const started = event.slice(event.indexOf('"started" ->'), event.indexOf('"completed" ->'));
  assert.match(started, /sessionId = event\.optString\("sessionId"\).takeIf \{ it.isNotBlank\(\) \}/);
  assert.match(started, /phase == Phase\.Processing && !sendImeCommand\("stop"\)/);
});
