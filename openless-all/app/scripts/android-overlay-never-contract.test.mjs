import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const source = (name) =>
  readFileSync(new URL(`../android/kotlin/${name}.kt`, import.meta.url), 'utf8');
const accessibility = source('OpenLessAccessibilityService');
const overlay = source('OpenLessOverlayService');
const preferences = source('OpenLessAndroidPreferences');

assert.match(preferences, /VOCALOOM_APP_ID = "com\.vocaloom\.app"/);
assert.match(preferences, /packageName != VOCALOOM_APP_ID && trigger != "never"/);

assert.match(
  accessibility,
  /private fun refreshVocabularyCard\(\)\s*\{\s*refreshLearnedBadge\(\)\s*val request = \+\+vocabularyCardRequest\s*if \(!OpenLessAndroidPreferences\.overlayDisplayAllowed\(this\)\)\s*\{\s*hideVocabularyCard\(\)\s*return\s*\}\s*requestVocabulary\("pending"\)/,
  'Disabling overlays must invalidate old replies and hide the card without waiting for pending-suggestion IPC',
);
assert.match(
  accessibility,
  /private fun showVocabularyCard\(json: String\)\s*\{\s*hideVocabularyCard\(\)\s*if \(!OpenLessAndroidPreferences\.overlayDisplayAllowed\(this\)\) return/,
  'Every vocabulary card render, including delayed IPC replies, must hide the old card and honor never before creating a new one',
);
assert.match(
  overlay,
  /private fun hideOverlay\(\)[\s\S]*?clearAllOverlayRoots\(\)[\s\S]*?if \(!overlayDisplayAllowed\(\)\)\s*\{\s*OpenLessAccessibilityService\.sendVocabularyCommand\("refresh"\)/,
  'Hiding overlays in never mode must also refresh cards in the accessibility process',
);
assert.match(
  accessibility,
  /internal fun sendVocabularyCommand\([\s\S]*?ACTION_VOCABULARY[\s\S]*?context\.sendBroadcast\(intent\)/,
  'The overlay service must reuse the cross-process vocabulary command',
);
assert.match(
  accessibility,
  /"refresh" -> service\.refreshVocabularyCard\(\)/,
  'The accessibility process must refresh the card after a preference change',
);
const hideCard = accessibility.slice(
  accessibility.indexOf('private fun hideVocabularyCard()'),
  accessibility.indexOf('private fun showVocabularyCard('),
);
const badgePlacement = accessibility.slice(
  accessibility.indexOf('private fun learnedBadgePlacement()'),
  accessibility.indexOf('private fun requestLegacyBadgeInsets()'),
);
assert.doesNotMatch(hideCard, /hideLearnedBadge|badgeRequest/);
assert.doesNotMatch(badgePlacement, /overlayDisplayAllowed|canDrawOverlays/);
assert.match(
  badgePlacement,
  /vocabularyLearningEnabled\(this\)[\s\S]*?isKeyguardLocked[\s\S]*?isVisible\(WindowInsets\.Type\.statusBars\(\)\)/,
  'The learned badge applies its own consent, lock-screen and status-bar checks',
);
assert.match(
  accessibility,
  /private fun updateKeyboardOverlayState\(\)\s*\{\s*val imeBounds = findInputMethodBounds\(\)\s*updateCandidateBarSwitchTile\(imeBounds\)\s*if \(!OpenLessAndroidPreferences\.overlayDisplayAllowed/,
  'The candidate-bar switch is independent of the legacy floating button',
);

console.log('android overlay never contract tests passed');
