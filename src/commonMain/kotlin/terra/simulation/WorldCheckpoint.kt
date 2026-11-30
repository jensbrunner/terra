package terra.simulation

import kotlin.math.roundToLong

private const val MILLIS_PER_SECOND = 1000L

internal fun durationMillis(seconds: Double): Long {
    require(seconds.isFinite() && seconds > 0.0 && seconds < Long.MAX_VALUE.toDouble() / MILLIS_PER_SECOND)
    return (seconds * MILLIS_PER_SECOND).roundToLong()
}

/** The seed, settings and elapsed calendar time reproduce the world on load. */
internal data class WorldCheckpoint(val request: WorldRequest, val elapsedMillis: Long) {
    companion object { const val VERSION = 2 }
}
