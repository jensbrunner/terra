package terra.world

/** Read-only physical fields indexed by the planetary mesh. */
internal class PhysicalGeography private constructor(private val heights: DoubleArray) {
    constructor(elevation: DoubleArray, seaLevel: Double) :
        this(DoubleArray(elevation.size) { (elevation[it] - seaLevel) * PlanetScale.METRES_PER_TERRAIN_UNIT })

    private val ocean = BooleanArray(heights.size) { heights[it] < 0.0 }

    companion object {
        fun fromMetres(heights: DoubleArray) = PhysicalGeography(heights.copyOf())
    }

    fun heightMetres(tile: Int) = heights[tile]
    fun isOcean(tile: Int) = ocean[tile]

    fun terrainLabel(tile: Int, cover: Terrain, mountainHeight: Double) = when {
        isOcean(tile) -> Terrain.OCEAN
        heightMetres(tile) > mountainHeight -> Terrain.MOUNTAINS
        else -> cover
    }
}
