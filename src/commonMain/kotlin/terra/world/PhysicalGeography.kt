package terra.world

/** Read-only physical fields indexed by the planetary mesh. */
internal class PhysicalGeography(elevation: DoubleArray, seaLevel: Double) {
    private val heights = DoubleArray(elevation.size) { (elevation[it] - seaLevel) * PlanetScale.METRES_PER_TERRAIN_UNIT }
    private val ocean = BooleanArray(elevation.size) { elevation[it] < seaLevel }

    fun heightMetres(tile: Int) = heights[tile]
    fun isOcean(tile: Int) = ocean[tile]

    fun terrainLabel(tile: Int, cover: Terrain, mountainHeight: Double) = when {
        isOcean(tile) -> Terrain.OCEAN
        heightMetres(tile) > mountainHeight -> Terrain.MOUNTAINS
        else -> cover
    }
}
