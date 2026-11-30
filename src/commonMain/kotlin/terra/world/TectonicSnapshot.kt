package terra.world

import kotlin.math.roundToInt

enum class PlateBoundary(val label: String) {
    INTERIOR("Plate interior"), RIDGE("Ocean ridge"), TRENCH("Trench"),
    COLLISION("Continental collision"), TRANSFORM("Transform"), RIFT("Continental rift")
}

/** Continuous driving velocity in map tiles per million years, before collision constraints. */
data class PlateDrift(val east: Double, val south: Double)

internal const val CONTINENT_EPOCH = 10_000

/** Immutable, tile-indexed geology published to the UI and renderers. */
class TectonicSnapshot internal constructor(
    val millionYears: Int,
    val plateCount: Int,
    val continentalWelds: Int,
    val seaLevelMetres: Float,
    val surface: SphericalSurface,
    private val owners: IntArray,
    private val birth: IntArray,
    private val heightMeters: FloatArray,
    private val ocean: BooleanArray,
    private val sedimentMetres: FloatArray,
    private val sedimentaryMetres: FloatArray,
    private val meanSedimentBurialYear: FloatArray,
    private val boundaries: ByteArray,
    private val lastHotspotYear: IntArray,
    private val drift: Map<Int, PlateDrift>
) {
    val tileCount get() = heightMeters.size
    fun plateAt(index: Int) = owners[index]
    fun continentalAt(index: Int) = birth[index] < -CONTINENT_EPOCH
    fun crustAgeAt(index: Int) = millionYears - birth[index] - if (continentalAt(index)) CONTINENT_EPOCH else 0
    fun elevationAt(index: Int) = heightMeters[index]
    fun oceanAt(index: Int) = ocean[index]
    fun sedimentAt(index: Int) = sedimentMetres[index]
    fun sedimentaryRockAt(index: Int) = sedimentaryMetres[index]
    fun meanBurialAgeAt(index: Int) = if (sedimentaryMetres[index] > 0f)
        (millionYears - meanSedimentBurialYear[index]).roundToInt() else null
    fun boundaryAt(index: Int) = PlateBoundary.entries[boundaries[index].toInt()]
    fun hotspotAgeAt(index: Int) = lastHotspotYear[index].takeIf { it >= 0 }?.let { millionYears - it }
    fun driftAt(index: Int) = drift.getValue(owners[index])
}
