package com.crayen.rtspcamera

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SettingsTest {
    @Test
    fun portAllowlistRejectsReservedAndPrivilegedPorts() {
        assertTrue(Settings.isPortAllowed(8554))
        assertTrue(Settings.isPortAllowed(1024))
        assertTrue(Settings.isPortAllowed(65535))
        assertFalse(Settings.isPortAllowed(554))
        assertFalse(Settings.isPortAllowed(1023))
        assertFalse(Settings.isPortAllowed(65536))
        assertFalse(Settings.isPortAllowed(2020))
        assertFalse(Settings.isPortAllowed(8000))
        assertFalse(Settings.isPortAllowed(8080))
    }

    @Test
    fun streamKeyIgnoresRuntimeOnlySettings() {
        val base = Settings(
            uuid = "00000000-0000-0000-0000-000000000001",
            name = "Camera",
            username = "admin",
            password = "secret",
        )
        val toggled = base.copy(
            lens = Lens.FRONT,
            torch = true,
            keepScreenOn = true,
            standbyWhenIdle = false,
        )
        assertEquals(base.stream, toggled.stream)
        assertNotEquals(base.stream, base.copy(port = 9554).stream)
        assertNotEquals(base.stream, base.copy(resolution = Resolution.FULL_HD).stream)
        assertNotEquals(base.stream, base.copy(microphone = false).stream)
    }
}
