package terra.world

/** Published cells are immutable; the backing array is never shared with a mutable World. */
class WorldSnapshot internal constructor(
    val generation: Long, val width: Int, val height: Int, val surface: SphericalSurface,
    private val mapProjection: EquirectangularProjection, val biomeRevision: Long,
    val elevationRevision: Long, val seaLevel: Double,
    private val cells: Array<Cell>, private val summary: String,
    private val trees: DoubleArray,
    private val grasses: DoubleArray,
    private val limitations: Array<GrowthLimitation>
) {
    operator fun get(x: Int, y: Int): Cell = cells[surfaceTile(x, y)]
    internal fun cellAtSurfaceTile(tile: Int): Cell = cells[tile]
    internal fun forEachChangedTerrainTile(previous: WorldSnapshot, action: (Int) -> Unit) {
        require(previous.generation == generation && previous.surface.tileCount == surface.tileCount)
        for (tile in cells.indices) {
            if (cells[tile].terrain != previous.cells[tile].terrain) action(tile)
        }
    }
    internal fun treeCoverAtSurfaceTile(tile: Int) = trees[tile]
    internal fun grassCoverAtSurfaceTile(tile: Int) = grasses[tile]
    internal fun growthLimitationAtSurfaceTile(tile: Int) = limitations[tile]
    fun treeCover(x: Int, y: Int): Double = treeCoverAtSurfaceTile(surfaceTile(x, y))
    fun grassCover(x: Int, y: Int): Double = grassCoverAtSurfaceTile(surfaceTile(x, y))
    fun bareCover(x: Int, y: Int): Double = 1 - treeCover(x, y) - grassCover(x, y)
    fun growthLimitation(x: Int, y: Int): GrowthLimitation = growthLimitationAtSurfaceTile(surfaceTile(x, y))
    fun surfaceTile(x: Int, y: Int): Int = mapProjection.tileAtPixel(x, y)
    internal fun mapPixelsForSurfaceTile(tile: Int): IntArray = mapProjection.pixelsForTile(tile)
    fun mapPixelAtSurfaceTile(tile: Int): Pair<Int, Int> = mapProjection.pixelAt(surface.coordinate(tile))
    fun landBiomeSummary(): String = summary
}
