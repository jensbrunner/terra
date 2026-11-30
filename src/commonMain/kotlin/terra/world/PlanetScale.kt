package terra.world

import kotlin.math.PI

/** Shared world units used by spherical climate, terrain and crust processes. */
internal object PlanetScale {
    const val CIRCUMFERENCE = 283.0
    val RADIUS = CIRCUMFERENCE / (2 * PI)
}
