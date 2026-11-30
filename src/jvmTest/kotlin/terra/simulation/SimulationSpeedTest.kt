package terra.simulation

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class SimulationSpeedTest {
    @Test fun logarithmicSliderSpansRealtimeThroughMaximumAndRoundTripsPresets() {
        assertEquals(0.0, SimulationSpeed.REALTIME.sliderPosition)
        assertEquals(SimulationSpeed.SLIDER_STEPS, SimulationSpeed.MAX.sliderPosition)
        assertEquals(SimulationSpeed.REALTIME, SimulationSpeed.fromSliderPosition(-10.0))
        assertEquals(SimulationSpeed.MAX, SimulationSpeed.fromSliderPosition(1010.0))

        var previous = -1.0
        for (speed in SimulationSpeed.entries) {
            val position = speed.sliderPosition
            assertTrue(position > previous)
            previous = position
            val roundTrip = SimulationSpeed.fromSliderPosition(position).simulatedSecondsPerRealSecond
            assertEquals(1.0, roundTrip / speed.simulatedSecondsPerRealSecond, 1e-12)
        }
    }
}
