package terra.simulation

import terra.climate.YEAR_SECONDS
import kotlin.math.roundToLong

/** The calendar keeps millisecond resolution even after billions of complete years. */
data class PlanetTime(val years: Long = 0, val millisOfYear: Long = 0) {
    init {
        require(years >= 0 && millisOfYear in 0 until MILLIS_PER_YEAR)
    }

    val secondsOfYear get() = millisOfYear / 1000.0
    val totalSeconds get() = years * YEAR_SECONDS + secondsOfYear

    internal fun advance(seconds: Double): PlanetTime {
        require(seconds.isFinite() && seconds > 0)
        val fraction = seconds % YEAR_SECONDS
        val complete = ((seconds - fraction) / YEAR_SECONDS).roundToLong()
        val remainder = (fraction * 1000).roundToLong() + millisOfYear
        val carry = remainder / MILLIS_PER_YEAR
        require(complete <= Long.MAX_VALUE - years - carry)
        return PlanetTime(years + complete + carry, remainder % MILLIS_PER_YEAR)
    }

    internal fun secondsSince(start: PlanetTime): Double =
        (years - start.years) * YEAR_SECONDS + (millisOfYear - start.millisOfYear) / 1000.0

    companion object {
        internal const val MILLIS_PER_YEAR = 31_536_000_000L

    }
}
