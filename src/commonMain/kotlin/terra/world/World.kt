package terra.world

import kotlin.math.expm1
import kotlin.math.roundToInt
import terra.MAP_HEIGHT_TILES
import terra.MAP_WIDTH_TILES

/** Why a tile cannot support more cover, kept separate from the cover itself. */
enum class GrowthLimitation { NONE, COLD, WATER, ROCK }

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

    private val tileCount = surface.tileCount
    internal val mapProjection = EquirectangularProjection(surface, width, height)
    private val cover = Array(tileCount) { Terrain.PLAINS }
    private var hasEvolvedCover = false
    private val trees = DoubleArray(tileCount)
    private val grasses = DoubleArray(tileCount) { if (isLandTile(it)) 1.0 else 0.0 }
    private val limitations = Array(tileCount) { GrowthLimitation.NONE }

    val seaLevel: Double get() = settings.seaLevel
    var biomeRevision: Long = 0
        private set
    var geographyRevision: Long = 0
        private set

    internal fun replaceGeography(heightsMetres: DoubleArray) {
        geography = PhysicalGeography.fromMetres(heightsMetres)
        geographyRevision++
        for (tile in cover.indices) if (!isLandTile(tile)) {
            trees[tile] = 0.0
            grasses[tile] = 0.0
            cover[tile] = Terrain.PLAINS
            limitations[tile] = GrowthLimitation.NONE
        }
    }

    operator fun get(x: Int, y: Int): Cell = cellAtSurfaceTile(index(x, y))
    internal fun cellAtSurfaceTile(tile: Int) = Cell(
        seaLevel + heightMetres(tile) / PlanetScale.METRES_PER_TERRAIN_UNIT, terrain(tile))
    internal fun heightMetres(tile: Int) = geography.heightMetres(tile)
    internal fun isLandTile(tile: Int) = !geography.isOcean(tile)

    fun isLand(x: Int, y: Int) = isLandTile(index(x, y))

    fun elevationMeters(x: Int, y: Int): Double {
        val tile = index(x, y)
        return if (isLandTile(tile)) heightMetres(tile) else 0.0
    }

    /** Annual climate sets carrying capacity; cover takes years to establish or die back. */
    internal fun evolveWeatherCover(years: Double, temperatureC: DoubleArray, waterAvailability: DoubleArray) {
        hasEvolvedCover = true
        val forestGrowth = -expm1(-years / 25.0)
        val forestLoss = -expm1(-years / 5.0)
        val grassResponse = -expm1(-years / 3.0)
        for (i in cover.indices) {
            if (!isLandTile(i)) continue
            val warm = smoothstep(temperatureC[i], -8.0, 10.0)
            val moisture = waterAvailability[i].coerceIn(0.0, 1.0)
            val water = smoothstep(moisture, 0.12, 0.55)
            val rock = smoothstep(heightMetres(i), 2400.0, 4200.0)
            val targetTrees = 0.94 * warm * smoothstep(moisture, 0.45, 0.9) * (1 - rock)
            trees[i] += (targetTrees - trees[i]) * if (targetTrees > trees[i]) forestGrowth else forestLoss
            val targetGrass = (1 - trees[i]) * warm * water * (1 - rock)
            grasses[i] += (targetGrass - grasses[i]) * grassResponse
            grasses[i] = grasses[i].coerceIn(0.0, 1 - trees[i])
            limitations[i] = when {
                rock > 0.6 -> GrowthLimitation.ROCK
                warm < 0.25 -> GrowthLimitation.COLD
                water < 0.3 -> GrowthLimitation.WATER
                else -> GrowthLimitation.NONE
            }
            cover[i] = classifyCover(cover[i], trees[i], grasses[i], moisture, temperatureC[i])
        }
        biomeRevision++
    }

    internal fun copyVegetation(treeCover: DoubleArray, grassCover: DoubleArray) {
        trees.copyInto(treeCover)
        grasses.copyInto(grassCover)
    }

    internal fun vegetationState() = VegetationState(
        trees.copyOf(), grasses.copyOf(), cover.copyOf(), limitations.copyOf()
    )

    internal fun restoreVegetation(state: VegetationState) {
        state.trees.copyInto(trees)
        state.grasses.copyInto(grasses)
        state.cover.copyInto(cover)
        state.limitations.copyInto(limitations)
        hasEvolvedCover = true
        biomeRevision++
    }

    fun snapshot(generation: Long): WorldSnapshot {
        return WorldSnapshot(
            generation, seed, width, height, surface, mapProjection, biomeRevision, geographyRevision, seaLevel,
            geography, cover.copyOf(), mountainHeight, landBiomeSummary(),
            trees.copyOf(), grasses.copyOf(), limitations.copyOf()
        )
    }

    /** Cold limitation is a first-class category: cold wet land must not become desert. */
    private fun classifyCover(previous: Terrain, tree: Double, grass: Double, moisture: Double, temperature: Double): Terrain {
        if (temperature < -4.0 || (temperature < 1.0 && tree < 0.12)) return Terrain.TUNDRA

        val wasWoods = previous == Terrain.WOODS
        val wasDesert = previous == Terrain.DESERT
        return when {
            tree > if (wasWoods) 0.38 else 0.52 -> Terrain.WOODS
            tree + grass < (if (wasDesert) 0.30 else 0.20) && moisture < 0.45 -> Terrain.DESERT
            moisture < 0.45 || tree + grass < 0.55 -> Terrain.STEPPE
            else -> Terrain.PLAINS
        }
    }

    private val mountainHeight get() = if (hasEvolvedCover)
        (settings.mountainThreshold - seaLevel) * PlanetScale.METRES_PER_TERRAIN_UNIT else Double.POSITIVE_INFINITY

    private fun terrain(tile: Int) = geography.terrainLabel(tile, cover[tile], mountainHeight)

    /** Single pass keeps the inspector summary cheap as the live map changes. */
    fun landBiomeSummary(): String {
        val areaByTerrain = DoubleArray(Terrain.entries.size)
        var landArea = 0.0
        for (tile in cover.indices) if (isLandTile(tile)) {
            val area = surface.areaFraction(tile)
            areaByTerrain[terrain(tile).ordinal] += area
            landArea += area
        }
        if (landArea == 0.0) return "No land"

        fun percent(terrain: Terrain) = (areaByTerrain[terrain.ordinal] * 100 / landArea).roundToInt()
        return "Plains ${percent(Terrain.PLAINS)}% · Steppe ${percent(Terrain.STEPPE)}% · " +
            "Woods ${percent(Terrain.WOODS)}%\n" +
            "Desert ${percent(Terrain.DESERT)}% · Tundra ${percent(Terrain.TUNDRA)}% · " +
            "Mountains ${percent(Terrain.MOUNTAINS)}%"
    }

    private fun index(x: Int, y: Int) = mapProjection.tileAtPixel(x, y)

    private fun smoothstep(value: Double, edge0: Double, edge1: Double): Double {
        val t = ((value - edge0) / (edge1 - edge0)).coerceIn(0.0, 1.0)
        return t * t * (3 - 2 * t)
    }
}

internal data class VegetationState(
    val trees: DoubleArray, val grasses: DoubleArray, val cover: Array<Terrain>,
    val limitations: Array<GrowthLimitation>
)
