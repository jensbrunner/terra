package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import terra.world.PlateBoundary
import terra.world.TectonicSnapshot
import kotlin.math.roundToInt

internal enum class TectonicLayer(val label: String) { ELEVATION("Elevation"), PLATES("Plates"), AGE("Crust age") }

private val boundaryColors = listOf("#000000", "#55e6e0", "#ff9476", "#ffe8a0", "#bbcef7", "#ed8ce2").map { Colors[it] }
internal fun plateBoundaryColor(boundary: PlateBoundary): RGBA = boundaryColors[boundary.ordinal]

internal class TectonicMap(width: Int, height: Int) {
    val bitmap = Bitmap32(width, height)
    private var lastSnapshot: TectonicSnapshot? = null
    private var lastLayer = TectonicLayer.ELEVATION
    private val plates = listOf("#459489", "#bd884f", "#6e86c2", "#a66b9d", "#7f9c56", "#c26f64",
        "#688aa0", "#ad9a61", "#806dab", "#448ba2", "#ae785c", "#8ca271",
        "#9693bd", "#9d765c", "#559d87", "#bc739c", "#9eac6b", "#8277bc")
        .map { Colors[it] }
    private val plateColors = mutableMapOf<Int, Int>()
    private val ocean = Colors["#081d35"]
    private val ancient = Colors["#ba9477"]
    private val young = Colors["#fbe7a1"]
    private val aged = Colors["#2a426f"]
    private val continental = Colors["#53415b"]
    private val width = width
    private val height = height

    fun show(snapshot: TectonicSnapshot, layer: TectonicLayer) {
        if (snapshot === lastSnapshot && layer == lastLayer) return
        lastSnapshot = snapshot
        lastLayer = layer
        if (layer == TectonicLayer.PLATES) assignPlateColors(snapshot)
        bitmap.lock {
            for (i in 0 until width * height) {
                val z = snapshot.elevationAt(i)
                val color = when (layer) {
                    TectonicLayer.ELEVATION -> ElevationPalette.color(z)
                    TectonicLayer.PLATES -> {
                        val color = plates[plateColors.getValue(snapshot.plateAt(i))]
                        val edge = snapshot.boundaryAt(i)
                        when {
                            edge != PlateBoundary.INTERIOR -> mix(color, plateBoundaryColor(edge), 0.85f)
                            snapshot.oceanAt(i) -> mix(ocean, color, 0.86f)
                            else -> color
                        }
                    }
                    TectonicLayer.AGE -> if (snapshot.continentalAt(i))
                        mix(continental, ancient, (snapshot.crustAgeAt(i) - 700) / 3200f)
                    else mix(young, aged, snapshot.crustAgeAt(i) / 180f)
                }
                bitmap.ints[i] = if (layer == TectonicLayer.ELEVATION) {
                    val x = i % width
                    val y = i / width
                    val west = snapshot.elevationAt(y * width + (x + width - 1) % width)
                    val east = snapshot.elevationAt(y * width + (x + 1) % width)
                    val north = snapshot.elevationAt((y + height - 1) % height * width + x)
                    val south = snapshot.elevationAt((y + 1) % height * width + x)
                    // Use same-side samples so the coastal height jump never becomes a shadow stripe.
                    val dx = sameSide(east, z) - sameSide(west, z)
                    val dy = sameSide(south, z) - sameSide(north, z)
                    val light = ((dx + dy * 0.8f) / (if (z >= 0f) 2800f else 4800f)).coerceIn(-0.25f, 0.20f)
                    mix(color, if (light < 0f) ElevationPalette.shadow else ElevationPalette.light,
                        kotlin.math.abs(light)).value
                } else color.value
            }
        }
    }

    private fun assignPlateColors(snapshot: TectonicSnapshot) {
        val active = (0 until width * height).mapTo(mutableSetOf(), snapshot::plateAt)
        plateColors.keys.retainAll(active)
        val taken = BooleanArray(plates.size)
        for (index in plateColors.values) taken[index] = true
        for (id in active.sorted()) {
            if (id in plateColors) continue
            val index = taken.indexOfFirst { !it }
            plateColors[id] = index
            taken[index] = true
        }
    }

    private fun sameSide(sample: Float, center: Float) = if ((sample < 0f) == (center < 0f)) sample else center
}

internal object ElevationPalette {
    const val LIMIT_METRES = 6000f
    val light = Colors["#fff7e3"]
    val shadow = Colors["#172539"]

    private val seafloor = listOf(
        -LIMIT_METRES to "#0d213d", -4200f to "#234b73", -2400f to "#35789c",
        -650f to "#54a5b5", 0f to "#8bcdca"
    ).map { (metres, color) -> metres to Colors[color] }
    private val land = listOf(
        0f to "#a7bd87", 450f to "#b8c68d", 1300f to "#d1c08a",
        2450f to "#b28e65", 3400f to "#8e736f", 4550f to "#c2b4aa", LIMIT_METRES to "#fff8ec"
    ).map { (metres, color) -> metres to Colors[color] }

    fun color(metres: Float): RGBA {
        val stops = if (metres < 0f) seafloor else land
        val value = metres.coerceIn(stops.first().first, stops.last().first)
        var upper = 1
        while (value > stops[upper].first) upper++
        val (lowMetres, lowColor) = stops[upper - 1]
        val (highMetres, highColor) = stops[upper]
        return mix(lowColor, highColor, (value - lowMetres) / (highMetres - lowMetres))
    }
}

private fun mix(a: RGBA, b: RGBA, t: Float): RGBA {
    val amount = t.coerceIn(0f, 1f)
    return RGBA(
        (a.r + (b.r - a.r) * amount).roundToInt(),
        (a.g + (b.g - a.g) * amount).roundToInt(),
        (a.b + (b.b - a.b) * amount).roundToInt(), 255
    )
}
