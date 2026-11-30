package terra.render

import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import kotlin.math.roundToInt

internal object ElevationPalette {
    const val LIMIT_METRES = 6000f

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
