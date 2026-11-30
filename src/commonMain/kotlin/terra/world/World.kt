package terra.world

import kotlin.math.expm1
import kotlin.math.max
import kotlin.math.roundToInt
import terra.MAP_HEIGHT_TILES
import terra.MAP_WIDTH_TILES

/** Why a tile cannot support more cover, kept separate from the cover itself. */
enum class GrowthLimitation { NONE, COLD, WATER, ROCK }

class World(
    val seed: Int,
    val width: Int = MAP_WIDTH_TILES,
    val height: Int = MAP_HEIGHT_TILES,
    internal val settings: TerrainGenerationSettings = TerrainGenerationSettings(),
    val surface: SphericalSurface = CubedSphereSurface.forMapDimensions(width, height)
) {
    private val tileCount = surface.tileCount
    internal val mapProjection = EquirectangularProjection(surface, width, height)
    private val cells = TerrainGenerator(seed, settings, surface).generate()
        .map { Cell(it, classifyPhysicalTerrain(it)) }
        .toTypedArray()
    private val inlandWaterMetres = FloatArray(tileCount)
    private val trees = DoubleArray(tileCount)
    private val grasses = DoubleArray(tileCount) { if (cells[it].terrain == Terrain.OCEAN) 0.0 else 1.0 }
    private val limitations = Array(tileCount) { GrowthLimitation.NONE }

    val seaLevel: Double get() = settings.seaLevel
    var elevationRevision: Long = 0
        private set
    var biomeRevision: Long = 0
        private set

    operator fun get(x: Int, y: Int): Cell = cells[index(x, y)]
    internal fun cellAtSurfaceTile(tile: Int) = cells[tile]
    internal fun isLandTile(tile: Int) = cells[tile].terrain != Terrain.OCEAN

    fun isLand(x: Int, y: Int) = this[x, y].terrain != Terrain.OCEAN

    internal fun inlandWaterDepthMm(tile: Int) = inlandWaterMetres[tile] * 1000.0

    fun elevationMeters(x: Int, y: Int): Double {
        val cell = this[x, y]
        return if (cell.terrain == Terrain.OCEAN) 0.0 else (cell.elevation - seaLevel) * 10_000
    }

    internal fun applyTectonicTerrain(tectonics: TectonicSnapshot) {
        require(tectonics.tileCount == tileCount)
        for (i in cells.indices) {
            val metres = tectonics.elevationAt(i)
            val elevation = seaLevel + metres / 10_000.0
            val terrain = if (tectonics.oceanAt(i)) Terrain.OCEAN else Terrain.PLAINS
            inlandWaterMetres[i] = if (terrain == Terrain.OCEAN) 0f else max(0f, -metres)
            cells[i] = Cell(elevation, terrain)
            trees[i] = 0.0
            grasses[i] = if (terrain == Terrain.OCEAN) 0.0 else 1.0
            limitations[i] = GrowthLimitation.NONE
        }
        elevationRevision++
        biomeRevision++
    }

    /** Annual climate sets carrying capacity; cover takes years to establish or die back. */
    internal fun evolveWeatherCover(years: Double, temperatureC: DoubleArray, waterAvailability: DoubleArray) {
        val forestGrowth = -expm1(-years / 25.0)
        val forestLoss = -expm1(-years / 5.0)
        val grassResponse = -expm1(-years / 3.0)
        for (i in cells.indices) {
            if (!isLandTile(i)) continue
            val warm = smoothstep(temperatureC[i], -8.0, 10.0)
            val moisture = waterAvailability[i].coerceIn(0.0, 1.0)
            val water = smoothstep(moisture, 0.12, 0.55)
            val rock = smoothstep((cells[i].elevation - seaLevel) * 10_000, 2400.0, 4200.0)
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
            val nextTerrain = classifyCover(cells[i], trees[i], grasses[i], moisture, temperatureC[i])
            if (cells[i].terrain != nextTerrain) cells[i] = cells[i].copy(terrain = nextTerrain)
        }
        biomeRevision++
    }

    internal fun copyVegetation(treeCover: DoubleArray, grassCover: DoubleArray) {
        trees.copyInto(treeCover)
        grasses.copyInto(grassCover)
    }

    fun snapshot(generation: Long): WorldSnapshot {
        return WorldSnapshot(
            generation, width, height, surface, mapProjection, biomeRevision, elevationRevision, seaLevel,
            cells.copyOf(), landBiomeSummary(),
            trees.copyOf(), grasses.copyOf(), limitations.copyOf()
        )
    }

    /** Cold limitation is a first-class category: cold wet land must not become desert. */
    private fun classifyCover(cell: Cell, tree: Double, grass: Double, moisture: Double, temperature: Double): Terrain {
        if (cell.terrain == Terrain.OCEAN) return Terrain.OCEAN
        if (cell.elevation > settings.mountainThreshold) return Terrain.MOUNTAINS
        if (temperature < -4.0 || (temperature < 1.0 && tree < 0.12)) return Terrain.TUNDRA

        val wasWoods = cell.terrain == Terrain.WOODS
        val wasDesert = cell.terrain == Terrain.DESERT
        return when {
            tree > if (wasWoods) 0.38 else 0.52 -> Terrain.WOODS
            tree + grass < (if (wasDesert) 0.30 else 0.20) && moisture < 0.45 -> Terrain.DESERT
            moisture < 0.45 || tree + grass < 0.55 -> Terrain.STEPPE
            else -> Terrain.PLAINS
        }
    }

    private fun classifyPhysicalTerrain(elevation: Double): Terrain = when {
        elevation < settings.seaLevel -> Terrain.OCEAN
        else -> Terrain.PLAINS
    }

    /** Single pass keeps the inspector summary cheap as the live map changes. */
    fun landBiomeSummary(): String {
        val areaByTerrain = DoubleArray(Terrain.entries.size)
        var landArea = 0.0
        for (tile in cells.indices) if (cells[tile].terrain != Terrain.OCEAN) {
            val area = surface.areaFraction(tile)
            areaByTerrain[cells[tile].terrain.ordinal] += area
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
