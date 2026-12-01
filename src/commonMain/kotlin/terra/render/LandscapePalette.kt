package terra.render

import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import terra.climate.EnvironmentSnapshot
import terra.climate.snowCoverFraction
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.WorldSnapshot
import kotlin.math.*

internal object LandscapeColors {
    val forest = Colors["#285942"]
    val grassland = Colors["#9faa67"]
    val tundra = Colors["#8a9a81"]
    val earth = Colors["#a7936e"]
    val sand = Colors["#d9b578"]
    val stone = Colors["#958d85"]
    val deep = Colors["#173951"]
    val shelf = Colors["#589c97"]
    val lake = Colors["#438caa"]
    val river = Colors["#6cabbc"]
    val snow = Colors["#e1e9e9"]
    val ice = Colors["#c1d9e2"]
}

internal fun landscapeColor(world: WorldSnapshot, water: SurfaceWaterSnapshot, weather: EnvironmentSnapshot,
                            tile: Int): RGBA = with(LandscapeColors) {
    val height = world.heightMetres(tile)
    if (world.isOcean(tile)) {
        val seabed = blend(shelf, deep, 1 - exp(height / 760))
        return blend(seabed, ice, weather.seaIceFractionAtSurfaceTile(tile))
    }
    if (water.isLakeSurfaceTileWet(tile)) return blend(lake, ice, weather.snowFractionAtSurfaceTile(tile) * 0.70)

    val center = world.surface.unitPosition(tile)
    var gradient = 0.0
    var relief = 0.0
    for (edge in 0..2) {
        val other = world.surface.neighbor(tile, edge)
        val point = world.surface.unitPosition(other)
        val difference = world.heightMetres(other).coerceAtLeast(0.0) - height
        val chord = (point - center).length()
        val slope = difference / chord
        val sideLight = (point.z - center.z + 0.6 * (center.x * point.y - center.y * point.x)) / chord
        gradient += slope * sideLight
        relief += abs(slope)
    }
    val grounded = weather.landIceFractionAtSurfaceTile(tile)
    val exposed = 1 - grounded
    val plants = if (exposed > 0) (world.treeCoverAtSurfaceTile(tile) / exposed).coerceAtMost(1.0) else 0.0
    val herbaceous = if (exposed > 0) (world.grassCoverAtSurfaceTile(tile) / exposed).coerceAtMost(1 - plants) else 0.0
    val rock = (relief / 1_000_000).coerceIn(0.0, 1.0)
    val soil = blend(sand, earth, (weather.soilMoistureAtSurfaceTile(tile) * 1.5).coerceIn(0.0, 1.0))
    val bare = blend(soil, stone, 0.12 + 0.88 * rock)
    val grass = blend(tundra, grassland, ((weather.normals.warmestSeasonC(tile) - 5) / 17).coerceIn(0.0, 1.0))
    var color = blend(bare, grass, if (plants < 1) herbaceous / (1 - plants) else 0.0)
    color = blend(color, forest, plants)
    val snowFraction = snowCoverFraction(weather.snowWaterAtSurfaceTile(tile)) * (1 - 0.55 * plants)
    color = blend(blend(color, snow, snowFraction), ice, grounded)

    val light = 1.0 + (gradient / 740_000).coerceIn(-0.35, 0.24)
    RGBA((color.r * light).roundToInt().coerceAtMost(255), (color.g * light).roundToInt().coerceAtMost(255),
        (color.b * light).roundToInt().coerceAtMost(255), 255)
}

private fun blend(from: RGBA, to: RGBA, fraction: Double): RGBA = RGBA(
    (from.r + (to.r - from.r) * fraction).roundToInt(),
    (from.g + (to.g - from.g) * fraction).roundToInt(),
    (from.b + (to.b - from.b) * fraction).roundToInt(), 255
)
