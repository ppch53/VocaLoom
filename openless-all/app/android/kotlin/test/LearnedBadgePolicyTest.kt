package com.openless.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LearnedBadgePolicyTest {
    @Test
    fun selectsTwoNewestLiveUniqueEntries() {
        val selected = LearnedBadgePolicy.select(
            """[
                {"dictionaryId":"older","phrase":"Older","expiresAtMs":300},
                {"dictionaryId":"expired","phrase":"Expired","expiresAtMs":100},
                {"dictionaryId":"one","phrase":"VocaLoom","expiresAtMs":400},
                {"dictionaryId":"two","phrase":"Shizuku","expiresAtMs":400},
                {"dictionaryId":"two","phrase":"Shizuku","expiresAtMs":450}
            ]""",
            100,
        )
        assertEquals(listOf("two", "one"), selected.map { it.dictionaryId })
        assertEquals("Shizuku · VocaLoom", LearnedBadgePolicy.terms(selected))
    }

    @Test
    fun ignoresInvalidAndExpiredEntries() {
        assertTrue(LearnedBadgePolicy.select("broken", 100).isEmpty())
        assertTrue(LearnedBadgePolicy.select(
            """[null,[],{"dictionaryId":"","phrase":"x","expiresAtMs":200},
                {"dictionaryId":"old","phrase":"x","expiresAtMs":100}]""",
            100,
        ).isEmpty())
    }

    @Test
    fun normalizesLineBreaksAndEllipsizesWithoutSplittingUnicode() {
        val notices = LearnedBadgePolicy.select(
            """[{"dictionaryId":"one","phrase":"  👍👍👍👍👍👍👍👍👍👍👍   line\nend","expiresAtMs":200}]""",
            100,
        )
        assertEquals("👍👍👍👍👍👍👍👍👍…", LearnedBadgePolicy.terms(notices))
    }

    @Test
    fun centersVerticallyAndStaysInTheFirstHalf() {
        assertEquals(LearnedBadgePolicy.Placement(76, 3, 104), place(screenWidth = 360))
        assertNull(place(statusHeight = 0))
        assertEquals(
            LearnedBadgePolicy.Placement(76, 0, 104),
            LearnedBadgePolicy.place(360, 24, 32, 76, 112, 42, 4, emptyList()),
        )
    }

    @Test
    fun avoidsBothCenterAndLeftCutouts() {
        val center = LearnedBadgePolicy.Cutout(160, 195)
        val left = LearnedBadgePolicy.Cutout(14, 61)
        assertEquals(LearnedBadgePolicy.Placement(76, 3, 80), place(cutouts = listOf(center)))
        assertEquals(LearnedBadgePolicy.Placement(141, 3, 64), place(410, cutouts = listOf(left)))
        assertNull(place(cutouts = listOf(center, left)))
    }

    private fun place(
        screenWidth: Int = 360,
        statusHeight: Int = 26,
        cutouts: List<LearnedBadgePolicy.Cutout> = emptyList(),
    ) = LearnedBadgePolicy.place(screenWidth, statusHeight, 20, 76, 112, 42, 4, cutouts)
}
