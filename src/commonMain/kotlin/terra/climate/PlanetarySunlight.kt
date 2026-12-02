package terra.climate

import kotlin.math.PI
import kotlin.math.acos
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin
import kotlin.math.sqrt
import terra.world.EquirectangularProjection
import terra.world.IcosphereSurface
import terra.world.Vector3

/** Shared by physics and tile presentation. Geometry is cached; updating the clock allocates nothing. */
class PlanetarySunlight(
    width: Int,
    height: Int,
    private val surface: IcosphereSurface
) {
    private val mapProjection = EquirectangularProjection(surface, width, height)
    private val unitX = DoubleArray(surface.tileCount)
    private val unitY = DoubleArray(surface.tileCount)
    private val unitZ = DoubleArray(surface.tileCount)
    private var sinDeclination = 0.0
    private var cosDeclination = 1.0
    private var sinRotation = 0.0
    private var cosRotation = 1.0
    private var lastSeconds = Double.NaN

    init {
        require(width > 0 && height > 0)
        for (tile in 0 until surface.tileCount) {
            val coordinate = surface.coordinate(tile)
            val latitudeCos = cos(coordinate.latitudeRadians)
            unitX[tile] = latitudeCos * cos(coordinate.longitudeRadians)
            unitY[tile] = latitudeCos * sin(coordinate.longitudeRadians)
            unitZ[tile] = sin(coordinate.latitudeRadians)
        }
        update(0.0)
    }

    fun update(seconds: Double) {
        require(seconds.isFinite() && seconds >= 0)
        if (seconds == lastSeconds) return
        sinDeclination = solarDeclinationSine(seconds)
        cosDeclination = sqrt(max(0.0, 1 - sinDeclination * sinDeclination))
        val rotation = 2 * PI * ((seconds / DAY_SECONDS) % 1.0)
        sinRotation = sin(rotation)
        cosRotation = cos(rotation)
        lastSeconds = seconds
    }

    fun cosineZenith(x: Int, y: Int): Double {
        val tile = mapProjection.tileAtPixel(x, y)
        return cosineZenithAtSurfaceTile(tile)
    }

    internal fun cosineZenithAtSurfaceTile(tile: Int): Double = unitZ[tile] * sinDeclination +
        cosDeclination * (unitX[tile] * cosRotation - unitY[tile] * sinRotation)

    internal fun direction() = Vector3(cosDeclination * cosRotation, -cosDeclination * sinRotation, sinDeclination)

    fun inputFactor(x: Int, y: Int): Double = max(0.0, cosineZenith(x, y))

    /** Diurnal mean of the same cosine-zenith geometry; independent of longitude/rotation. */
    fun dailyMeanInputFactor(y: Int): Double {
        val latitude = PI / 2 - PI * (y + 0.5) / mapProjection.height
        return dailyMeanSunlight(sin(latitude), cos(latitude), sinDeclination)
    }

    /** Smooth visual twilight around the horizon, independent of shortwave intensity. */
    fun nightOpacity(x: Int, y: Int): Double {
        return nightOpacityAtSurfaceTile(mapProjection.tileAtPixel(x, y))
    }

    internal fun nightOpacityAtSurfaceTile(tile: Int): Double {
        val daylight = ((cosineZenithAtSurfaceTile(tile) + 0.1) / 0.2).coerceIn(0.0, 1.0)
        return 0.65 * (1 - daylight * daylight * (3 - 2 * daylight))
    }

}


internal fun solarDeclinationSine(seconds: Double) = sin(23.44 * PI / 180.0) * solarSeason(seconds)

internal fun dailyMeanSunlight(sinLatitude: Double, cosLatitude: Double, declinationSine: Double): Double {
    val a = sinLatitude * declinationSine
    val b = cosLatitude * sqrt(max(0.0, 1 - declinationSine * declinationSine))
    if (b <= 1e-15) return max(0.0, a)
    val sunset = acos((-a / b).coerceIn(-1.0, 1.0))
    return max(0.0, (sunset * a + b * sin(sunset)) / PI)
}
