package terra.simulation

import terra.climate.YEAR_SECONDS
import kotlin.math.exp
import kotlin.math.ln

data class SimulationSpeed(val simulatedSecondsPerRealSecond: Double) {
    init { require(simulatedSecondsPerRealSecond.isFinite() && simulatedSecondsPerRealSecond > 0.0) }

    val isMax get() = simulatedSecondsPerRealSecond == MAX.simulatedSecondsPerRealSecond
    val sliderPosition: Double get() = if (isMax) SLIDER_STEPS else
        (ln(simulatedSecondsPerRealSecond) / ln(MAX.simulatedSecondsPerRealSecond) * SLIDER_STEPS)
            .coerceIn(0.0, SLIDER_STEPS)

    val label: String get() {
        val rate = simulatedSecondsPerRealSecond
        fun amount(value: Double): String {
            val tenths = (value * 10).toLong()
            return if (value >= 100 || tenths % 10L == 0L) (tenths / 10).toString()
            else "${tenths / 10}.${tenths % 10}"
        }
        return when {
            rate <= 1.0 -> "Realtime"
            rate < 60 -> "${amount(rate)}×"
            rate < 3600 -> "${amount(rate / 60)} min/s"
            rate < 86400 -> "${amount(rate / 3600)} hr/s"
            rate < YEAR_SECONDS -> "${amount(rate / 86400)} days/s"
            else -> "${amount(rate / YEAR_SECONDS)} yr/s"
        }
    }

    companion object {
        const val SLIDER_STEPS = 1000.0

        fun fromSliderPosition(position: Double): SimulationSpeed {
            val normalized = position.coerceIn(0.0, SLIDER_STEPS) / SLIDER_STEPS
            return if (normalized == 1.0) MAX else
                SimulationSpeed(exp(ln(MAX.simulatedSecondsPerRealSecond) * normalized))
        }

        const val MAX_YEARS_PER_SECOND = 10.0
        val REALTIME = SimulationSpeed(1.0)
        val ONE_MINUTE = SimulationSpeed(60.0)
        val ONE_HOUR = SimulationSpeed(3600.0)
        val TWELVE_HOURS = SimulationSpeed(12.0 * 3600.0)
        val ONE_DAY = SimulationSpeed(86400.0)
        val ONE_MONTH = SimulationSpeed(365.0 * 86400.0 / 12)
        val ONE_YEAR = SimulationSpeed(YEAR_SECONDS)
        val MAX = SimulationSpeed(MAX_YEARS_PER_SECOND * YEAR_SECONDS)
        val entries = listOf(REALTIME, ONE_MINUTE, ONE_HOUR, TWELVE_HOURS, ONE_DAY, ONE_MONTH, ONE_YEAR, MAX)
    }
}
