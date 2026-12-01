package terra.world

import kotlin.math.expm1
import kotlin.math.roundToInt
import terra.MAP_HEIGHT_TILES
import terra.MAP_WIDTH_TILES

class World internal constructor(
    val seed: Int,
    val width: Int,
    val height: Int,
    internal val settings: TerrainGenerationSettings,
    val surface: IcosphereSurface,
    private var geography: PhysicalGeography
) {
    constructor(
        seed: Int, width: Int = MAP_WIDTH_TILES, height: Int = MAP_HEIGHT_TILES,
        settings: TerrainGenerationSettings = TerrainGenerationSettings(),
        surface: IcosphereSurface = IcosphereSurface.forMapDimensions(width, height)
    ) : this(seed, width, height, settings, surface,
        PhysicalGeography(TerrainGenerator(seed, settings, surface).generate(), settings.seaLevel))

    internal val mapProjection = EquirectangularProjection(surface, width, height)
    private val trees = DoubleArray(surface.tileCount)
    private val grasses = DoubleArray(surface.tileCount)

    val seaLevel: Double get() = settings.seaLevel
    var coverRevision: Long = 0
        private set
    var geographyRevision: Long = 0
        private set

    internal fun replaceGeography(heightsMetres: DoubleArray) {
        geography = PhysicalGeography.fromMetres(heightsMetres)
        geographyRevision++
        for (tile in trees.indices) if (!isLandTile(tile)) {
            trees[tile] = 0.0
            grasses[tile] = 0.0
        }
    }

    operator fun get(x: Int, y: Int) = cellAtSurfaceTile(mapProjection.tileAtPixel(x, y))

    internal fun cellAtSurfaceTile(tile: Int) =
        Cell(seaLevel + heightMetres(tile) / PlanetScale.METRES_PER_TERRAIN_UNIT, !isLandTile(tile))

    internal fun heightMetres(tile: Int) = geography.heightMetres(tile)
    internal fun isLandTile(tile: Int) = !geography.isOcean(tile)

    fun isLand(x: Int, y: Int) = isLandTile(mapProjection.tileAtPixel(x, y))

    fun elevationMeters(x: Int, y: Int) = heightMetres(mapProjection.tileAtPixel(x, y)).coerceAtLeast(0.0)

    /** Response to growing-season heat in degree-days, winter cold, and the fraction of ET demand met. */
    internal fun evolveCover(years: Double, degreeDays: DoubleArray, winter: DoubleArray, water: DoubleArray,
                             groundedIce: DoubleArray, rooting: DoubleArray) {
        val forestGrowth = -expm1(-years / 25)
        val forestLoss = -expm1(-years / 5)
        val grassResponse = -expm1(-years / 3)
        for (tile in trees.indices) {
            if (!isLandTile(tile)) continue
            val exposed = 1 - groundedIce[tile]
            val warmth = smoothstep(degreeDays[tile], 230.0, 1400.0) * smoothstep(winter[tile], -43.0, -22.0)
            val moisture = smoothstep(water[tile], 0.10, 0.72)
            val targetTrees = 0.95 * warmth * moisture * rooting[tile] * exposed
            trees[tile] += (targetTrees - trees[tile]) * if (targetTrees > trees[tile]) forestGrowth else forestLoss
            trees[tile] = trees[tile].coerceAtMost(exposed)
            val grassSpace = exposed - trees[tile]
            val targetGrass = grassSpace * smoothstep(degreeDays[tile], 0.0, 520.0) *
                smoothstep(water[tile], 0.055, 0.42) * rooting[tile]
            grasses[tile] = (grasses[tile] + (targetGrass - grasses[tile]) * grassResponse).coerceIn(0.0, grassSpace)
        }
        coverRevision++
    }

    internal fun copyVegetation(treeCover: DoubleArray, grassCover: DoubleArray) {
        trees.copyInto(treeCover)
        grasses.copyInto(grassCover)
    }

    internal fun vegetationState() = VegetationState(trees.copyOf(), grasses.copyOf())

    internal fun restoreVegetation(state: VegetationState) {
        state.trees.copyInto(trees)
        state.grasses.copyInto(grasses)
        coverRevision++
    }

    fun snapshot(generation: Long) = WorldSnapshot(
        generation, seed, width, height, surface, mapProjection, coverRevision, geographyRevision, seaLevel,
        geography, trees.copyOf(), grasses.copyOf(), landCoverSummary()
    )

    private fun landCoverSummary(): String {
        var land = 0.0
        var tree = 0.0
        var grass = 0.0
        for (tile in trees.indices) if (isLandTile(tile)) {
            val area = surface.areaFraction(tile)
            land += area
            tree += area * trees[tile]
            grass += area * grasses[tile]
        }
        if (land == 0.0) return "No land"
        fun percent(area: Double) = (100 * area / land).roundToInt()
        return "Land cover · Trees ${percent(tree)}% · Grass ${percent(grass)}%\n" +
            "Unvegetated ${percent(land - tree - grass)}%"
    }

    private fun smoothstep(value: Double, low: Double, high: Double): Double {
        val t = ((value - low) / (high - low)).coerceIn(0.0, 1.0)
        return t * t * (3 - 2 * t)
    }
}

data class Cell(val elevation: Double, val ocean: Boolean)

internal data class VegetationState(val trees: DoubleArray, val grasses: DoubleArray)
