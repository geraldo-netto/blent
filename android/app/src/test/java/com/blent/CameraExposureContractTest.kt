package com.blent

import org.junit.Assert.assertEquals
import org.junit.Test

class CameraExposureContractTest {
    @Test fun t1967_rejectsCentsBeyondAdmittedNativeEndpoints() {
        assertRange(capabilities(2499, 10_000, -4, 4), -99..99)
        assertRange(capabilities(9999, 10_000, -1, 1), -99..99)
        assertRange(capabilities(7, 10, -3, 10), -210..280)
        assertRange(capabilities(4, 1, -1, 1), 0..0)
        assertRange(capabilities(0, 1, -6, 6), 0..0)
    }

    @Test fun t1967_roundsExactMidpointsAwayFromZero() {
        val halfEv = capabilities(1, 2, -6, 6)
        for ((cents, index) in listOf(-125 to -3, -26 to -1, -25 to -1, -24 to 0,
            24 to 0, 25 to 1, 26 to 1, 125 to 3)) {
            assertEquals("$cents cents", index, halfEv.exposureSteps(cents))
        }
        val fractional = capabilities(5, 6, -6, 6)
        assertEquals(-2, fractional.exposureSteps(-125))
        assertEquals(2, fractional.exposureSteps(125))
    }

    private fun assertRange(caps: CameraTuningCapabilities, expected: IntRange) {
        for (cents in -301..301) {
            val accepted = runCatching { caps.exposureSteps(cents) }.isSuccess
            assertEquals("$caps, $cents cents", cents in expected, accepted)
        }
    }

    private fun capabilities(numerator: Int, denominator: Int, minimum: Int, maximum: Int) =
        CameraTuningCapabilities(minimum, maximum, numerator, denominator, false, 1, 1)
}
