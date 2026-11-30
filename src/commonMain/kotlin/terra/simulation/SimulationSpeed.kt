package terra.simulation

import terra.climate.YEAR_SECONDS
import kotlin.math.exp
import kotlin.math.ln

data class SimulationSpeed(val simulatedSecondsPerRealSecond: Double) {
    init { require(simulatedSecondsPerRealSecond.isFinite() && simulatedSecondsPerRealSecond > 0.0) }

    val isMax get() = simulatedSecondsPerRealSecond == MAX.simulatedSecondsPerRealSecond
    val usesTectonicSteps get() = simulatedSecondsPerRealSecond >= 1_000 * YEAR_SECONDS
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
            rate < 1_000 * YEAR_SECONDS -> "${amount(rate / YEAR_SECONDS)} yr/s"
            rate < 1_000_000 * YEAR_SECONDS -> "${amount(rate / (1_000 * YEAR_SECONDS))} kyr/s"
            else -> "${amount(rate / (1_000_000 * YEAR_SECONDS))} Myr/s"
        }
    }

    companion object {
        const val SLIDER_STEPS = 1000.0

        fun fromSliderPosition(position: Double): SimulationSpeed {
            val normalized = position.coerceIn(0.0, SLIDER_STEPS) / SLIDER_STEPS
            return if (normalized == 1.0) MAX else
                SimulationSpeed(exp(ln(MAX.simulatedSecondsPerRealSecond) * normalized))
        }

        const val MAX_MILLION_YEARS_PER_SECOND = 100.0
        val REALTIME = SimulationSpeed(1.0)
        val ONE_MINUTE = SimulationSpeed(60.0)
        val ONE_HOUR = SimulationSpeed(3600.0)
        val TWELVE_HOURS = SimulationSpeed(12.0 * 3600.0)
        val ONE_DAY = SimulationSpeed(86400.0)
        val ONE_MONTH = SimulationSpeed(365.0 * 86400.0 / 12)
        val ONE_YEAR = SimulationSpeed(YEAR_SECONDS)
        val TEN_YEARS = SimulationSpeed(10.0 * YEAR_SECONDS)
        val HUNDRED_YEARS = SimulationSpeed(100.0 * YEAR_SECONDS)
        val THOUSAND_YEARS = SimulationSpeed(1_000.0 * YEAR_SECONDS)
        val TEN_THOUSAND_YEARS = SimulationSpeed(10_000.0 * YEAR_SECONDS)
        val HUNDRED_THOUSAND_YEARS = SimulationSpeed(100_000.0 * YEAR_SECONDS)
        val ONE_MILLION_YEARS = SimulationSpeed(1_000_000.0 * YEAR_SECONDS)
        val TEN_MILLION_YEARS = SimulationSpeed(10_000_000.0 * YEAR_SECONDS)
        val MAX = SimulationSpeed(MAX_MILLION_YEARS_PER_SECOND * 1_000_000 * YEAR_SECONDS)
        val entries = listOf(REALTIME, ONE_MINUTE, ONE_HOUR, TWELVE_HOURS, ONE_DAY, ONE_MONTH,
            ONE_YEAR, TEN_YEARS, HUNDRED_YEARS, THOUSAND_YEARS, TEN_THOUSAND_YEARS,
            HUNDRED_THOUSAND_YEARS, ONE_MILLION_YEARS, TEN_MILLION_YEARS, MAX)
    }
}
