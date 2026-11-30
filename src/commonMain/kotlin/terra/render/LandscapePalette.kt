package terra.render

import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import terra.climate.EnvironmentSnapshot
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.SphericalSurface
import terra.world.SurfaceDirection
import terra.world.Vector3
import terra.world.WorldSnapshot
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.sin

internal object LandscapeColors {
    val forest = Colors["#326b50"]
    val grass = Colors["#a6ab66"]
    val sand = Colors["#d5a56a"]
    val tundra = Colors["#879b8b"]
    val stone = Colors["#96877b"]
    val snow = Colors["#edf0e5"]
    val deep = Colors["#10243d"]
    val ocean = Colors["#23556f"]
    val shelf = Colors["#508891"]
    val lake = Colors["#468caa"]
    val river = Colors["#87c0d7"]
}

/** The texture of the terrain comes from continuous cover, bathymetry and the local elevation gradient. */
internal class LandscapePalette(private val surface: SphericalSurface) {
    val positions = Array(surface.tileCount) { tile ->
        val (longitude, latitude) = surface.coordinate(tile)
        val horizontal = cos(latitude)
        Vector3(horizontal * cos(longitude), horizontal * sin(longitude), sin(latitude))
    }
    private val albedo = IntArray(surface.tileCount)
    private val relief = Array(surface.tileCount) { Vector3(0.0, 0.0, 0.0) }
    private val elevationColors = IntArray(surface.tileCount)
    private var previousWorld: WorldSnapshot? = null
    private var previousWater: SurfaceWaterSnapshot? = null
    private val wet = BooleanArray(surface.tileCount)

    fun isWater(tile: Int) = wet[tile]

    fun update(world: WorldSnapshot, weather: EnvironmentSnapshot, water: SurfaceWaterSnapshot) {
        if (previousWorld === world && previousWater === water) return
        val terrainChanged = previousWorld?.geography !== world.geography
        previousWorld = world
        previousWater = water
        for (tile in albedo.indices) {
            val height = world.heightMetres(tile)
            if (terrainChanged) {
                relief[tile] = reliefNormal(world, tile) - positions[tile]
                elevationColors[tile] = ElevationPalette.color(height.toFloat()).value
            }
            val ocean = world.isOcean(tile)
            val lake = water.isLakeSurfaceTileWet(tile)
            wet[tile] = ocean || lake
            albedo[tile] = when {
                ocean -> oceanColor(-height)
                lake -> LandscapeColors.lake
                else -> landColor(tile, height, world, weather)
            }.value
        }
    }

    private fun oceanColor(depth: Double) = with(LandscapeColors) {
        if (depth < 1800) colorMix(shelf, ocean, smooth(0.0, 1800.0, depth))
        else colorMix(ocean, deep, smooth(1800.0, 5600.0, depth))
    }

    private fun landColor(tile: Int, height: Double, world: WorldSnapshot, weather: EnvironmentSnapshot) = with(LandscapeColors) {
        val temperature = weather.normals.annualTemperatureC(tile)
        val grassCover = world.grassCoverAtSurfaceTile(tile)
        val treeCover = world.treeCoverAtSurfaceTile(tile)
        val ground = colorMix(sand, tundra, 1 - smooth(-6.0, 14.0, temperature))
        val plants = colorMix(colorMix(ground, grass, grassCover), forest, treeCover)
        val rockCover = maxOf(smooth(1400.0, 3950.0, height) * 0.90,
            smooth(0.14, 0.54, relief[tile].length()) * 0.52)
        val highland = colorMix(plants, stone, rockCover)
        val snowCover = maxOf(smooth(32.0, 440.0, weather.snowWaterAtSurfaceTile(tile)),
            smooth(2300.0, 5600.0, height) * (1 - smooth(-3.0, 9.0, temperature)))
        colorMix(highland, snow, snowCover)
    }

    fun shade(light: Vector3, destination: IntArray, world: WorldSnapshot, showElevation: Boolean) {
        for (tile in albedo.indices) {
            val base = if (showElevation) elevationColors[tile] else albedo[tile]
            val reliefStrength = if (world.isOcean(tile)) 0.66 else 1.0
            val shift = (relief[tile].dot(light) * reliefStrength * 188).toInt()
            val tint = RGBA(base)
            destination[tile] = RGBA(
                (tint.r + shift).coerceIn(0, 255),
                (tint.g + shift).coerceIn(0, 255),
                (tint.b + shift).coerceIn(0, 255)
            ).value
        }
    }

    private fun reliefNormal(world: WorldSnapshot, tile: Int): Vector3 {
        val origin = positions[tile]
        // Use a tangent basis that stays well-conditioned across cube seams and at the poles.
        val reference = if (abs(origin.z) < 0.9) Vector3(0.0, 0.0, 1.0) else Vector3(1.0, 0.0, 0.0)
        val east = reference.cross(origin).normalized()
        val north = origin.cross(east)
        val height = world.heightMetres(tile)
        var xx = 0.0
        var yy = 0.0
        var xy = 0.0
        var xh = 0.0
        var yh = 0.0
        for (direction in SurfaceDirection.entries) {
            val neighbor = surface.neighbor(tile, direction)
            val delta = positions[neighbor] - origin
            val x = delta.dot(east)
            val y = delta.dot(north)
            val drop = (world.heightMetres(neighbor) - height).coerceIn(-1450.0, 1450.0)
            xx += x * x
            yy += y * y
            xy += x * y
            xh += x * drop
            yh += y * drop
        }
        val determinant = xx * yy - xy * xy
        if (determinant < 1e-15) return origin
        val gradient = east * ((yy * xh - xy * yh) / determinant) + north * ((xx * yh - xy * xh) / determinant)
        return (origin - gradient * 0.000018).normalized()
    }
}

private fun smooth(low: Double, high: Double, value: Double): Double {
    val t = ((value - low) / (high - low)).coerceIn(0.0, 1.0)
    return t * t * (3 - 2 * t)
}

private fun colorMix(a: RGBA, b: RGBA, amount: Double): RGBA =
    RGBA((a.r + (b.r - a.r) * amount + 0.5).toInt(),
        (a.g + (b.g - a.g) * amount + 0.5).toInt(),
        (a.b + (b.b - a.b) * amount + 0.5).toInt())
