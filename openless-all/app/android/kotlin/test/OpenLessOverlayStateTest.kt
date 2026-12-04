package com.openless.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class OpenLessOverlayStateTest {
    @Test
    fun queuedMeterFramesCannotReleaseProcessingButExplicitRecoveryCan() {
        for (message in listOf(null, "", "  ")) {
            assertTrue(shouldIgnoreOverlayRecordingFrame(true, message))
        }
        assertFalse(shouldIgnoreOverlayRecordingFrame(true, "voice edit capture failed"))
        assertFalse(shouldIgnoreOverlayRecordingFrame(false, null))
    }

    @Test
    fun neverTriggerBlocksOverlayDisplayButOtherModesRemainAvailable() {
        assertFalse(OpenLessAndroidPreferences.shouldDisplayOverlay("com.openless.app", "never"))
        assertTrue(OpenLessAndroidPreferences.shouldDisplayOverlay("com.openless.app", "background"))
        assertTrue(OpenLessAndroidPreferences.shouldDisplayOverlay("com.openless.app", "always"))
        assertTrue(OpenLessAndroidPreferences.shouldDisplayOverlay("com.openless.app", null))
    }

    @Test
    fun vocaloomSuppressesOldGlobalOverlayPreferencesOnNewAndExistingInstalls() {
        for (trigger in listOf(null, "background", "always", "never")) {
            assertFalse(OpenLessAndroidPreferences.shouldDisplayOverlay("com.vocaloom.app", trigger))
        }
    }
}
