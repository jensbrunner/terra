package terra.world

/** Immutable surface geometry and vegetation from a committed simulation revision. */
class WorldSnapshot internal constructor(
    val generation: Long, val seed: Int, val width: Int, val height: Int, val surface: IcosphereSurface,
    private val mapProjection: EquirectangularProjection, val coverRevision: Long, val geographyRevision: Long,
    val seaLevel: Double, internal val geography: PhysicalGeography,
    private val trees: DoubleArray, private val grasses: DoubleArray, private val summary: String
) {
    operator fun get(x: Int, y: Int): Cell = cellAtSurfaceTile(surfaceTile(x, y))
    internal fun cellAtSurfaceTile(tile: Int): Cell =
        Cell(seaLevel + heightMetres(tile) / PlanetScale.METRES_PER_TERRAIN_UNIT, isOcean(tile))
    fun heightMetres(tile: Int) = geography.heightMetres(tile)
    fun isOcean(tile: Int) = geography.isOcean(tile)
    internal fun treeCoverAtSurfaceTile(tile: Int) = trees[tile]
    internal fun grassCoverAtSurfaceTile(tile: Int) = grasses[tile]
    fun treeCover(x: Int, y: Int) = treeCoverAtSurfaceTile(surfaceTile(x, y))
    fun grassCover(x: Int, y: Int) = grassCoverAtSurfaceTile(surfaceTile(x, y))
    fun surfaceTile(x: Int, y: Int): Int = mapProjection.tileAtPixel(x, y)
    internal fun mapPixelsForSurfaceTile(tile: Int): IntArray = mapProjection.pixelsForTile(tile)
    fun mapPixelAtSurfaceTile(tile: Int): Pair<Int, Int> = mapProjection.pixelAt(surface.coordinate(tile))
    fun landCoverSummary() = summary
}
