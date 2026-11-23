package terra.world

/** Published cells are immutable; the backing array is never shared with a mutable World. */
class WorldSnapshot internal constructor(
    val generation: Long, val width: Int, val height: Int, val biomeRevision: Long,
    val geographyRevision: Long, val seaLevel: Double, private val plateIds: IntArray,
    val plateCount: Int, val movingPlateCount: Int, private val crustIds: LongArray,
    private val seafloorAges: IntArray, private val plateBoundaries: ByteArray,
    internal val plateLines: List<PlateLine>,
    private val cells: Array<Cell>, private val summary: String, private val terrainChanges: IntArray,
    private val trees: DoubleArray,
    private val grasses: DoubleArray,
    private val limitations: Array<GrowthLimitation>
) {
    operator fun get(x: Int, y: Int): Cell = cells[worldIndex(x, y, width, height)]
    fun plateId(x: Int, y: Int) = plateIds[worldIndex(x, y, width, height)]
    /** Stable within a world generation, even when the material changes plate. */
    fun crustId(x: Int, y: Int): Long = crustIds[worldIndex(x, y, width, height)]

    private val crustLocations by lazy {
        buildMap(crustIds.size) { for ((tile, id) in crustIds.withIndex()) put(id, tile) }
    }

    /** The current position of a crust tile, or null after it is consumed. */
    fun locateCrust(id: Long): Pair<Int, Int>? = crustLocations[id]?.let { it % width to it / width }

    /** Age of the oceanic crust underneath this tile, including uplifted islands. */
    fun seafloorAgeMyr(x: Int, y: Int): Int? = seafloorAges[worldIndex(x, y, width, height)].takeIf { it >= 0 }

    fun plateBoundary(x: Int, y: Int) = PlateBoundary.entries[plateBoundaries[worldIndex(x, y, width, height)].toInt()]
    fun treeCover(x: Int, y: Int): Double = trees[worldIndex(x, y, width, height)]
    fun grassCover(x: Int, y: Int): Double = grasses[worldIndex(x, y, width, height)]
    fun bareCover(x: Int, y: Int): Double = 1 - treeCover(x, y) - grassCover(x, y)
    fun growthLimitation(x: Int, y: Int): GrowthLimitation = limitations[worldIndex(x, y, width, height)]
    // Cumulative since generation, so dropping intermediate publications cannot lose dirty tiles.
    val changedTerrainCount: Int get() = terrainChanges.size
    fun changedTerrainIndex(index: Int): Int = terrainChanges[index]
    fun landBiomeSummary(): String = summary
}

internal data class PlateLine(val x1: Double, val y1: Double, val x2: Double, val y2: Double, val kind: PlateBoundary)

enum class PlateBoundary(val label: String) {
    NONE("Interior"), COLLISION("Collision"), SUBDUCTION("Subduction"), SPREADING("Spreading"), RIFT("Rift"), TRANSFORM("Transform")
}
