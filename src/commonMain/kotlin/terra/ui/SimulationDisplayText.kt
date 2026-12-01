package terra.ui

import kotlin.math.floor
import terra.climate.YEAR_SECONDS
import terra.simulation.PlanetTime

/** Units and source labels for completed data. Never interpolates the committed calendar. */
internal object SimulationDisplayText {
    fun duration(seconds: Double, year: Double): String {
        val (value, unit) = when {
            seconds >= year * 1e9 -> seconds / (year * 1e9) to "Gyr"
            seconds >= year * 1e6 -> seconds / (year * 1e6) to "Myr"
            seconds >= year * 1e3 -> seconds / (year * 1e3) to "kyr"
            seconds >= year -> seconds / year to "yr"
            seconds >= 86400 -> seconds / 86400 to "d"
            seconds >= 3600 -> seconds / 3600 to "h"
            seconds >= 60 -> seconds / 60 to "min"
            else -> seconds to "s"
        }
        return "${formatNumber(value, if (value == floor(value)) 0 else 2)} $unit"
    }
    fun rate(secondsPerSecond: Double, year: Double) = "${duration(secondsPerSecond, year)}/s"
    private val months = listOf("January", "February", "March", "April", "May", "June",
        "July", "August", "September", "October", "November", "December")
    private val monthDays = intArrayOf(31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31)

    fun date(time: PlanetTime, deepTime: Boolean): String {
        if (deepTime) {
            return when {
                time.years >= 1_000_000_000 -> "${formatNumber(time.years / 1e9, 4)} Gyr"
                time.years >= 1_000_000 -> "${formatNumber(time.years / 1e6, 3)} Myr"
                time.years >= 1_000 -> "${formatNumber(time.years / 1e3, 2)} kyr"
                else -> "${time.years} yr"
            }
        }
        var day = floor(time.secondsOfYear / YEAR_SECONDS * 365 + 1e-9).toInt().coerceIn(0, 364)
        var month = 0
        while (day >= monthDays[month]) { day -= monthDays[month]; month++ }
        val monthName = months[month]
        val yearNumber = time.years + 1
        return "${(day + 1).toString().padStart(2, '0')} $monthName · Year $yearNumber"
    }

    fun clock(seconds: Double): String {
        val hour = floor((seconds % 86400) / 3600).toInt().toString().padStart(2, '0')
        val minute = floor((seconds % 3600) / 60).toInt().toString().padStart(2, '0')
        return "$hour:$minute"
    }
}
