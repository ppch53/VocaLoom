package com.openless.app

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VocaLoomSwitchBridgeTest {
    @After
    fun resetArm() {
        VocaLoomSwitchBridge.clearAutoRecordArm()
    }

    @Test
    fun consumesArmOnceWithinDefaultWindow() {
        VocaLoomSwitchBridge.armAutoRecordOnNextShow(nowMs = 1_000L)

        assertTrue(VocaLoomSwitchBridge.consumeAutoRecordArm(nowMs = 3_799L))
        assertFalse(VocaLoomSwitchBridge.consumeAutoRecordArm(nowMs = 3_799L))
    }

    @Test
    fun armExpiresAtWindowDeadline() {
        VocaLoomSwitchBridge.armAutoRecordOnNextShow(windowMs = 200L, nowMs = 1_000L)

        assertFalse(VocaLoomSwitchBridge.consumeAutoRecordArm(nowMs = 1_200L))
    }

    @Test
    fun clearsArmBeforeConsumption() {
        VocaLoomSwitchBridge.armAutoRecordOnNextShow(nowMs = 1_000L)
        VocaLoomSwitchBridge.clearAutoRecordArm()

        assertFalse(VocaLoomSwitchBridge.consumeAutoRecordArm(nowMs = 1_001L))
    }

    @Test
    fun clampsCandidateTileOffset() {
        assertEquals(-16, VocaLoomSwitchBridge.clampCandidateTileYOffsetDp(-17))
        assertEquals(-16, VocaLoomSwitchBridge.clampCandidateTileYOffsetDp(-16))
        assertEquals(0, VocaLoomSwitchBridge.clampCandidateTileYOffsetDp(0))
        assertEquals(28, VocaLoomSwitchBridge.clampCandidateTileYOffsetDp(28))
        assertEquals(28, VocaLoomSwitchBridge.clampCandidateTileYOffsetDp(29))
    }
}
