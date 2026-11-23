package terra.world

import kotlin.math.exp
import kotlin.math.sqrt

/** Cooling makes young oceanic crust sink quickly, then levels off in old basins. */
internal object OceanFloor {
    const val OLD_AGE = 150
    private val cooling = DoubleArray(OLD_AGE + 1) { age ->
        0.146 * (1 - exp((2.0 - sqrt(age + 4.0)) / 5.0))
    }

    fun warmth(age: Int): Double = cooling[OLD_AGE] - cooling[age.coerceIn(0, OLD_AGE)]

    fun subsidence(age: Int): Double =
        if (age in 1..OLD_AGE) cooling[age] - cooling[age - 1] else 0.0
}
