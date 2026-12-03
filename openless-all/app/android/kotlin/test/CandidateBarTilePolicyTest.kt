package com.openless.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CandidateBarTilePolicyTest {
    @Test
    fun showsWhenGboardIsVisible() {
        assertTrue(shouldShow())
    }

    @Test
    fun hidesForVocaLoomWithItsIndependentApplicationId() {
        assertFalse(shouldShow(defaultIme = "com.vocaloom.app/com.openless.app.OpenLessImeService"))
    }

    @Test
    fun hidesWhenTheKeyboardIsClosedOrItsBoundsAreInvalid() {
        assertFalse(shouldShow(imeTop = null))
        assertFalse(shouldShow(imeBottom = null))
        assertFalse(shouldShow(imeTop = 1_500, imeBottom = 1_500))
    }

    @Test
    fun hidesForPasswordFieldsAndSensitiveApps() {
        assertFalse(shouldShow(sensitiveOrPassword = true))
    }

    @Test
    fun hidesWhenDisabled() {
        assertFalse(shouldShow(enabled = false))
    }

    @Test
    fun hidesUntilTheDefaultImeIsKnown() {
        assertFalse(shouldShow(defaultIme = null))
        assertFalse(shouldShow(defaultIme = ""))
    }

    @Test
    fun addsInsetsAndSignedOffsetsToTheKeyboardTop() {
        assertEquals(1_532, CandidateBarTilePolicy.computeTileTopPx(1_500, 8, 24, 70, 2_300))
        assertEquals(1_484, CandidateBarTilePolicy.computeTileTopPx(1_500, 8, -24, 70, 2_300))
    }

    @Test
    fun clampsTheTopToTheAvailableScreenArea() {
        assertEquals(70, CandidateBarTilePolicy.computeTileTopPx(90, 8, -40, 70, 2_300))
        assertEquals(2_300, CandidateBarTilePolicy.computeTileTopPx(2_295, 8, 30, 70, 2_300))
    }

    private fun shouldShow(
        enabled: Boolean = true,
        imeTop: Int? = 1_500,
        imeBottom: Int? = 2_400,
        defaultIme: String? = "com.google.android.inputmethod.latin/com.android.inputmethod.latin.LatinIME",
        sensitiveOrPassword: Boolean = false,
    ): Boolean = CandidateBarTilePolicy.shouldShowTile(
        enabled, imeTop, imeBottom, defaultIme, "com.vocaloom.app", sensitiveOrPassword,
    )
}
