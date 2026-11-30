package terra.world

/** Shortest signed difference between angular or projected periodic values. */
internal fun periodicDelta(value: Double, period: Double): Double =
    ((value + period * 0.5) % period + period) % period - period * 0.5
