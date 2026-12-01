package terra.render

import kotlin.math.floor
import kotlin.math.min
import kotlin.math.sqrt

/** Rasterizes the intersection of the view and the globe at screen pixel density. */
internal class GlobeViewport private constructor(
    val viewWidth: Double, val viewHeight: Double, val radius: Double,
    val pixelWidth: Int, val pixelHeight: Int, val scale: Double
) {
    val radiusPixels get() = radius * scale
    val left get() = (viewWidth - pixelWidth / scale) * 0.5
    val top get() = (viewHeight - pixelHeight / scale) * 0.5

    fun pointAt(camera: GlobeProjection, x: Double, y: Double) =
        camera.pointAt((x - viewWidth * 0.5) / radius, (y - viewHeight * 0.5) / radius)

    companion object {
        fun fit(width: Double, height: Double, zoom: Double, pixelsPerUnit: Double, preview: Boolean): GlobeViewport {
            val radius = min(width, height) * 0.444 * zoom
            val visibleWidth = min(width, radius * 2.11)
            val visibleHeight = min(height, radius * 2.11)
            val budget = if (preview) 260_000.0 else 2_000_000.0
            val scale = min(pixelsPerUnit, sqrt(budget / (visibleWidth * visibleHeight)))
            return GlobeViewport(width, height, radius,
                floor(visibleWidth * scale).toInt().coerceAtLeast(1),
                floor(visibleHeight * scale).toInt().coerceAtLeast(1), scale)
        }
    }
}
