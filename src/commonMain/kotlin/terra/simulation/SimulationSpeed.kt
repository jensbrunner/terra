package terra.simulation

import terra.climate.YEAR_SECONDS
import kotlin.math.exp
import kotlin.math.ln

/** A null rate runs one geological step whenever the worker is ready. */
data class SimulationSpeed(val simulatedSecondsPerRealSecond: Double?) {
    init {
        val rate = simulatedSecondsPerRealSecond
        require(rate == null || (rate.isFinite() && rate > 0.0))
    }

    val isDeepTime get() = simulatedSecondsPerRealSecond?.let { it > 10 * YEAR_SECONDS } ?: true
    val sliderPosition: Double get() {
        val rate = simulatedSecondsPerRealSecond ?: return SLIDER_STEPS
        return (ln(rate) / ln(HIGHEST_PACED_RATE) * PACED_SLIDER_END).coerceIn(0.0, PACED_SLIDER_END)
    }

    val label: String get() {
        val rate = simulatedSecondsPerRealSecond ?: return "Max"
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
            rate < YEAR_SECONDS * 1e3 -> "${amount(rate / YEAR_SECONDS)} yr/s"
            rate < YEAR_SECONDS * 1e6 -> "${amount(rate / (YEAR_SECONDS * 1e3))} kyr/s"
            else -> "${amount(rate / (YEAR_SECONDS * 1e6))} Myr/s"
        }
    }

    companion object {
        const val SLIDER_STEPS = 1000.0
        private const val PACED_SLIDER_END = 960.0
        private const val HIGHEST_PACED_RATE = 5_000_000.0 * YEAR_SECONDS

        fun fromSliderPosition(position: Double): SimulationSpeed = when {
            position > PACED_SLIDER_END -> MAX
            position == PACED_SLIDER_END -> FIVE_MEGAYEARS
            else -> SimulationSpeed(exp(ln(HIGHEST_PACED_RATE) * position.coerceAtLeast(0.0) / PACED_SLIDER_END))
        }

        val REALTIME = SimulationSpeed(1.0)
        val ONE_MINUTE = SimulationSpeed(60.0)
        val ONE_HOUR = SimulationSpeed(3600.0)
        val TWELVE_HOURS = SimulationSpeed(12.0 * 3600.0)
        val ONE_DAY = SimulationSpeed(86400.0)
        val ONE_MONTH = SimulationSpeed(365.0 * 86400.0 / 12)
        val ONE_YEAR = SimulationSpeed(YEAR_SECONDS)
        val ORDINARY_LIMIT = SimulationSpeed(10 * YEAR_SECONDS)
        val KILOYEAR = SimulationSpeed(1_000 * YEAR_SECONDS)
        val HUNDRED_KILOYEARS = SimulationSpeed(100_000 * YEAR_SECONDS)
        val MEGAYEAR = SimulationSpeed(1_000_000 * YEAR_SECONDS)
        val FIVE_MEGAYEARS = SimulationSpeed(HIGHEST_PACED_RATE)
        val MAX = SimulationSpeed(null)
        val entries = listOf(REALTIME, ONE_MINUTE, ONE_HOUR, TWELVE_HOURS, ONE_DAY, ONE_MONTH, ONE_YEAR, ORDINARY_LIMIT,
            KILOYEAR, HUNDRED_KILOYEARS, MEGAYEAR, FIVE_MEGAYEARS, MAX)
    }
}
