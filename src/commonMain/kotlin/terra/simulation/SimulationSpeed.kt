package terra.simulation

import kotlin.math.ln
import kotlin.math.pow
import terra.climate.YEAR_SECONDS

data class SimulationSpeed private constructor(val simulatedSecondsPerRealSecond: Double) {
    internal val sliderPosition get() = ln(simulatedSecondsPerRealSecond) / ln(FASTEST_FIXED_RATE)

    companion object {
        private const val FASTEST_FIXED_RATE = 50 * YEAR_SECONDS
        val ONE_YEAR = SimulationSpeed(YEAR_SECONDS)
        val MAX = SimulationSpeed(Double.POSITIVE_INFINITY)

        internal fun fromSlider(position: Double) =
            SimulationSpeed(FASTEST_FIXED_RATE.pow(position.coerceIn(0.0, 1.0)))
    }
}
