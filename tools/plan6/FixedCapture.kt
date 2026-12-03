package terra

import java.awt.image.BufferedImage
import java.io.File
import javax.imageio.ImageIO
import korlibs.korge.view.View
import korlibs.korge.view.renderToBitmap
import korlibs.math.geom.Rectangle
import kotlin.math.abs

internal suspend fun View.captureFixedFrame(path: String): BufferedImage {
    val bitmap = renderToBitmap(region = Rectangle(0, 0, 1080, 760))
    val image = BufferedImage(bitmap.width, bitmap.height, BufferedImage.TYPE_INT_RGB)
    for (y in 0 until bitmap.height) for (x in 0 until bitmap.width) {
        val rgba = bitmap.getRgba(x, y)
        image.setRGB(x, y, (rgba.r shl 16) or (rgba.g shl 8) or rgba.b)
    }
    ImageIO.write(image, "png", File(path))
    return image
}

internal fun compareFlightFrames(label: String, earlier: BufferedImage, later: BufferedImage) {
    val count = earlier.width * earlier.height
    var changed = 0
    var error = 0L
    for (y in 0 until earlier.height) for (x in 0 until earlier.width) {
        val a = earlier.getRGB(x, y)
        val b = later.getRGB(x, y)
        if (a != b) changed++
        for (shift in 0..16 step 8) {
            error += abs(((a shr shift) and 255) - ((b shr shift) and 255))
        }
    }
    println("FLIGHT $label different pixels=$changed/$count mean RGB channel difference=${error / (3.0 * count)}")
}
