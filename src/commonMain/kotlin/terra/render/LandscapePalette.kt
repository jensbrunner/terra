package terra.render

import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import terra.climate.EnvironmentSnapshot
import terra.climate.snowCoverFraction
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.WorldSnapshot
import kotlin.math.*

internal object LandscapeColors {
    val forest = Colors["#2a583d"]
    val grassland = Colors["#9faa67"]
    val tundra = Colors["#8a9a81"]
    val earth = Colors["#9c805d"]
    val sand = Colors["#d9b578"]
    val stone = Colors["#958d85"]
    val deep = Colors["#102739"]
    val shelf = Colors["#3d878a"]
    val lake = Colors["#31687e"]
    val river = Colors["#518f9b"]
    val snow = Colors["#e1e9e9"]
    val ice = Colors["#c1d9e2"]
}

internal fun landscapeColor(world: WorldSnapshot, water: SurfaceWaterSnapshot, weather: EnvironmentSnapshot,
                            tile: Int): RGBA = with(LandscapeColors) {
    val height = world.heightMetres(tile)
    if (world.isOcean(tile)) {
        val seabed = blend(shelf, deep, 1 - exp(height / 425))
        return blend(seabed, ice, weather.seaIceFractionAtSurfaceTile(tile))
    }
    if (water.isLakeSurfaceTileWet(tile)) return lake
    return landMaterial(world.treeCoverAtSurfaceTile(tile).toFloat(), world.grassCoverAtSurfaceTile(tile).toFloat(),
        weather.soilMoistureAtSurfaceTile(tile).coerceIn(0.0, 1.0).toFloat(),
        weather.normals.warmestSeasonC(tile).toFloat(), snowCoverFraction(weather.snowWaterAtSurfaceTile(tile)).toFloat(),
        weather.landIceFractionAtSurfaceTile(tile).toFloat(), slope = 0f, relief = 0f)
}

private fun blend(from: RGBA, to: RGBA, fraction: Double): RGBA = RGBA(
    (from.r + (to.r - from.r) * fraction).roundToInt(),
    (from.g + (to.g - from.g) * fraction).roundToInt(),
    (from.b + (to.b - from.b) * fraction).roundToInt(), 255
)

/** Cover and hillshade are evaluated after reconstruction, so climate transitions stay continuous. */
internal fun landMaterial(
    treeCover: Float, grassCover: Float, moisture: Float, warmSeason: Float,
    snowCover: Float, groundedIce: Float, slope: Float, relief: Float
): RGBA = with(LandscapeColors) {
    val exposure = (1 - groundedIce).coerceAtLeast(0.0001f)
    val trees = (treeCover / exposure).coerceIn(0f, 1f)
    val grass = (grassCover / exposure).coerceIn(0f, 1f - trees)
    val bare = 1f - trees - grass
    val wet = (moisture * 1.35f).coerceIn(0f, 1f)
    val rock = (relief * 49f).coerceIn(0f, 1f)
    val warm = ((warmSeason - 4f) / 19f).coerceIn(0f, 1f)
    val light = (1f + slope * 25f).coerceIn(0.59f, 1.31f)
    val snowAmount = snowCover * (1f - trees * 0.58f)
    fun channel(sand: Int, soil: Int, rockColor: Int, coldGrass: Int, warmGrass: Int, wood: Int, white: Int, glacier: Int): Int {
        val ground = sand + (soil - sand) * wet
        val grassColor = coldGrass + (warmGrass - coldGrass) * warm
        val base = (ground + (rockColor - ground) * rock) * bare + grassColor * grass + wood * trees
        val snowy = base + (white - base) * snowAmount
        return ((snowy + (glacier - snowy) * groundedIce) * light).roundToInt().coerceIn(0, 255)
    }
    RGBA(channel(sand.r, earth.r, stone.r, tundra.r, grassland.r, forest.r, snow.r, ice.r),
        channel(sand.g, earth.g, stone.g, tundra.g, grassland.g, forest.g, snow.g, ice.g),
        channel(sand.b, earth.b, stone.b, tundra.b, grassland.b, forest.b, snow.b, ice.b), 255)
}
