import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const source = readFileSync(
  new URL('../android/kotlin/OpenLessImeService.kt', import.meta.url),
  'utf8',
);
test('a mic tap cancels pending auto-start and toggles recording', () => {
  assert.match(
    source,
    /mic = VoiceKey\(\).apply \{\s*setOnClickListener \{\s*handler\.removeCallbacks\(autoStart\)\s*if \(phase == Phase\.Recording\) stopDictation\(\) else startDictation\(\)/,
  );
  assert.match(
    source,
    /isEnabled = canSpeak && phase != Phase\.Processing/,
  );
});

test('only a completed single-pointer horizontal swipe switches the keyboard', () => {
  const panel = source.slice(
    source.indexOf('private inner class SwipePanel'),
    source.indexOf('private inner class BrandMark'),
  );
  assert.match(
    panel,
    /singlePointer && abs\(event\.x - startX\) >= threshold && abs\(event\.x - startX\) > abs\(event\.y - startY\)/,
  );
  assert.match(
    panel,
    /MotionEvent\.ACTION_DOWN -> \{\s*startX = event\.x\s*startY = event\.y\s*singlePointer = true/,
  );
  assert.match(panel, /MotionEvent\.ACTION_MOVE -> if \(horizontal\(event, slop\)\) return true/);
  assert.match(
    panel,
    /MotionEvent\.ACTION_UP -> \{\s*if \(horizontal\(event, voiceDp\(72\)\)\) switchToTypingKeyboard\(\)\s*singlePointer = false/,
  );
  assert.match(panel, /MotionEvent\.ACTION_POINTER_DOWN, MotionEvent\.ACTION_CANCEL -> singlePointer = false/);
});

test('backspace repeats only while pressed and clears its timer on release or cancellation', () => {
  const backspace = source.slice(
    source.indexOf('private fun deleteKey('),
    source.indexOf('private fun switchToTypingKeyboard('),
  );
  assert.match(backspace, /key\([^\n]+::deleteBackward\)/);
  assert.match(backspace, /if \(!isPressed \|\| !isAttachedToWindow\) return/);
  assert.match(
    backspace,
    /MotionEvent\.ACTION_UP \|\| event\.actionMasked == MotionEvent\.ACTION_CANCEL\) \{\s*removeCallbacks\(repeat\)/,
  );
});
