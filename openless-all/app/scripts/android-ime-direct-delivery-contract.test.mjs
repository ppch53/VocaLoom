import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const ime = readFileSync(
  new URL('../android/kotlin/OpenLessImeService.kt', import.meta.url),
  'utf8',
);

const start = ime.indexOf('private fun commitImeText(');
const end = ime.indexOf('override fun onCapsuleStateChanged(', start);
assert.ok(start !== -1 && end > start, 'missing direct commit function');
const commit = ime.slice(start, end);

test('finished dictation writes nonblank text into the active editor', () => {
  assert.match(
    commit,
    /if \(!isInputViewShown \|\| !acceptsDictation\(currentInputEditorInfo\)\) return/,
  );
  assert.match(
    commit,
    /text\.isNotBlank\(\) && runCatching \{\s*currentInputConnection\?\.commitText\(text, 1\) == true\s*\}\.getOrDefault\(false\)/,
  );
  assert.match(commit, /if \(!committed\) setPhase\(Phase\.Idle, if \(text\.isBlank\(\)\)/);
  assert.match(ime, /!isPassword\(editor\)/);
});

test('the voice IME has no clipboard or cloud-note delivery fallback', () => {
  assert.doesNotMatch(
    ime,
    /ClipboardManager|ClipData|OpenLessClipboardHistory|submitCloudNote|CloudNoteDelivery/,
  );
});
