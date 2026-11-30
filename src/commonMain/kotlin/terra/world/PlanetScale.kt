package terra.world

import kotlin.math.PI

/** Shared world units used by spherical climate and terrain processes. */
internal object PlanetScale {
    const val DEFAULT_FACE_SIZE = 50
    const val RADIUS_METRES = 6_371_000.0
    const val SURFACE_SQUARE_METRES = 4 * PI * RADIUS_METRES * RADIUS_METRES
    const val METRES_PER_TERRAIN_UNIT = 10_000.0
    const val CIRCUMFERENCE = 283.0
    val RADIUS = CIRCUMFERENCE / (2 * PI)
}
