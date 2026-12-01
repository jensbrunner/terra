package terra.simulation

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class SimulationSpeedTest {
    @Test fun logarithmicSliderSpansRealtimeThroughMaximumAndRoundTripsPresets() {
        assertEquals(0.0, SimulationSpeed.REALTIME.sliderPosition)
        assertEquals(SimulationSpeed.SLIDER_STEPS, SimulationSpeed.MAX.sliderPosition)
        assertEquals(SimulationSpeed.REALTIME, SimulationSpeed.fromSliderPosition(-10.0))
        assertEquals(SimulationSpeed.MAX, SimulationSpeed.fromSliderPosition(1010.0))
        assertEquals("Max", SimulationSpeed.MAX.label)
        assertTrue(SimulationSpeed.MAX.isDeepTime)
        assertEquals("5 Myr/s", SimulationSpeed.FIVE_MEGAYEARS.label)
        assertEquals(SimulationSpeed.MAX,
            SimulationSpeed.fromSliderPosition((SimulationSpeed.FIVE_MEGAYEARS.sliderPosition + SimulationSpeed.SLIDER_STEPS) / 2))

        var previous = -1.0
        for (speed in SimulationSpeed.entries) {
            val position = speed.sliderPosition
            assertTrue(position > previous)
            previous = position
            val rate = speed.simulatedSecondsPerRealSecond
            val roundTrip = SimulationSpeed.fromSliderPosition(position).simulatedSecondsPerRealSecond
            if (rate == null) assertNull(roundTrip)
            else assertEquals(1.0, assertNotNull(roundTrip) / rate, 1e-12)
        }
    }
}
