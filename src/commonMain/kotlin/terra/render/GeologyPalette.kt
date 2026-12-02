package terra.render

import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import terra.world.PlateBoundary
import kotlin.math.roundToInt

internal enum class GeologyLayer { PLATES, SEAFLOOR_AGE }

internal fun plateColor(id: Int, isOcean: Boolean): RGBA {
    val hue = (id * 0.618033988749895 + 0.1) % 1.0 * 6
    val sector = hue.toInt()
    val channels = PLATE_HUES[sector]
    val low = if (isOcean) 48 else 95
    val spread = if (isOcean) 78 else 112
    fun channel(i: Int): Int {
        val weight = when (channels[i]) {
            5 -> 1.0
            0 -> 0.0
            else -> if (sector % 2 == 0) hue - sector else 1 + sector - hue
        }
        return low + (spread * weight).roundToInt()
    }
    return RGBA(channel(0), channel(1), channel(2), 255)
}

internal fun boundaryColor(kind: PlateBoundary): RGBA = when (kind) {
    PlateBoundary.SPREADING -> Colors["#7cf1dd"]
    PlateBoundary.SUBDUCTION -> Colors["#f17a74"]
    PlateBoundary.COLLISION -> Colors["#ffcd79"]
    PlateBoundary.TRANSFORM, PlateBoundary.INTERIOR -> Colors["#c4c9da"]
}

internal fun seafloorAgeColor(ageMyr: Double): RGBA = interpolatePalette(ageMyr / 180, ageColors)

internal val missingGeology = Colors["#434956"].value

private val ageColors = listOf("#ffe38a", "#ed966e", "#b96287", "#645c9b", "#2b4369")

private val PLATE_HUES = arrayOf(
    intArrayOf(5, 3, 0), intArrayOf(3, 5, 0), intArrayOf(0, 5, 3),
    intArrayOf(0, 3, 5), intArrayOf(3, 0, 5), intArrayOf(5, 0, 3)
)
