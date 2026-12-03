package terra.render

import java.awt.image.BufferedImage
import java.io.File
import javax.imageio.ImageIO
import kotlin.math.*
import kotlin.test.Test
import kotlin.time.measureTimedValue

class AlpineDemProbe {
    @Test fun compareAlpineLandforms() {
        val source = File(checkNotNull(System.getenv("TERRA_DEM_PATH")))
        val out = File(checkNotNull(System.getenv("FLIGHT_OUT")))
        val raster = checkNotNull(ImageIO.read(source)).raster
        val size = 481
        val spacing = 64.0 / (size - 1)
        // Central 64 km square of the N46E008 tile in a local equidistant approximation.
        val eastPerPixel = 111.19 * cos(46.5 * PI / 180) / raster.width
        val northPerPixel = 111.19 / raster.height
        fun nearest(xKm: Double, yKm: Double): Double {
            val x = (raster.width / 2.0 + xKm / eastPerPixel).roundToInt()
            val y = (raster.height / 2.0 + yKm / northPerPixel).roundToInt()
            return raster.getSampleDouble(x, y, 0) / 1000
        }
        fun average(x: Double, y: Double, width: Double, samples: Int): Double {
            var sum = 0.0
            for (j in 0 until samples) for (i in 0 until samples) {
                sum += nearest(x + ((i + 0.5) / samples - 0.5) * width, y + ((j + 0.5) / samples - 0.5) * width)
            }
            return sum / (samples * samples)
        }
        val parentIntervals = 16
        val parentSize = parentIntervals + 1
        val parent = DoubleArray(parentSize * parentSize) { i ->
            average((i % parentSize - 8) * 4.0, (i / parentSize - 8) * 4.0, 4.0, 49)
        }
        val reference = DoubleArray(size * size) { i ->
            average((i % size - size / 2) * spacing, (i / size - size / 2) * spacing, spacing, 5)
        }
        val coarse = DoubleArray(reference.size) { i ->
            val x = i % size * spacing / 4
            val y = i / size * spacing / 4
            val ix = floor(x).toInt().coerceAtMost(parentIntervals - 1)
            val iy = floor(y).toInt().coerceAtMost(parentIntervals - 1)
            val a = iy * parentSize + ix
            val north = parent[a] + (parent[a + 1] - parent[a]) * (x - ix)
            val south = parent[a + parentSize] + (parent[a + parentSize + 1] - parent[a + parentSize]) * (x - ix)
            north + (south - north) * (y - iy)
        }
        val rain = DoubleArray(reference.size) { 1.0 }
        val rock = DoubleArray(reference.size) { 0.82 }
        val (old, oldTime) = measureTimedValue { erodeLandscape(size, spacing, coarse, coarse, rain, rock) {} }
        val (implicit, implicitTime) = measureTimedValue { amplifyIncision(size, spacing, coarse, coarse, rain, rock, 4) {} }
        val (valleys, valleyTime) = measureTimedValue { widenChannels(size, spacing, coarse, rain, rock) }
        val (cascade, cascadeTime) = measureTimedValue { multiscaleTerrain(parent, parentSize, 64.0, size, 1.0) }
        println("DEM multiscale ms=${cascadeTime.inWholeMilliseconds}")
        println("DEM spacing=$spacing km solver ms old=${oldTime.inWholeMilliseconds} implicit=${implicitTime.inWholeMilliseconds} valleys=${valleyTime.inWholeMilliseconds}")

        val sheet = BufferedImage(3 * size, 2 * (size + 30) + 53, BufferedImage.TYPE_INT_RGB)
        val canvas = sheet.createGraphics()
        canvas.font = java.awt.Font("SansSerif", java.awt.Font.PLAIN, 17)
        for ((index, pair) in listOf("Copernicus GLO-30" to reference, "4 km means" to coarse,
            "Existing incision" to old.height, "Iterative incision" to implicit.height,
            "Valley widening" to valleys, "Multiscale erosion and mass wasting" to cascade).withIndex()) {
            val image = BufferedImage(size, size, BufferedImage.TYPE_INT_RGB)
            val slope = DoubleArray((size - 2) * (size - 2))
            for (y in 1 until size - 1) for (x in 1 until size - 1) {
                val i = y * size + x
                val z = pair.second
                val dx = (z[i + 1] - z[i - 1]) / (2 * spacing)
                val dy = (z[i + size] - z[i - size]) / (2 * spacing)
                val shade = (0.62 + 0.61 * dx + 0.50 * dy) / sqrt(1 + dx * dx + dy * dy)
                val value = (34 + shade * 191).roundToInt().coerceIn(0, 255)
                image.setRGB(x, y, value * 0x010101)
                slope[(y - 1) * (size - 2) + x - 1] = atan(hypot(dx, dy)) * 180 / PI
            }
            slope.sort()
            val rmse = sqrt(pair.second.indices.sumOf { i -> (pair.second[i] - reference[i]).pow(2) } / reference.size) * 1000
            val meanBias = pair.second.indices.sumOf { i -> pair.second[i] - reference[i] } / reference.size * 1000
            println("DEM ${pair.first} mean bias=$meanBias m slope p50=${slope[slope.size / 2]}° p90=${slope[slope.size * 9 / 10]}° RMSE=${rmse} m")
            val x = index % 3 * size
            val y = index / 3 * (size + 30)
            canvas.color = java.awt.Color(22, 30, 32)
            canvas.fillRect(x, y, size, 30)
            canvas.color = java.awt.Color.WHITE
            canvas.drawString(pair.first, x + 10, y + 22)
            canvas.drawImage(image, x, y + 30, null)
        }
        canvas.font = java.awt.Font("SansSerif", java.awt.Font.PLAIN, 14)
        canvas.color = java.awt.Color.WHITE
        canvas.drawString("Produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018", 10, 2 * (size + 30) + 21)
        canvas.drawString("provided under COPERNICUS by the European Union and ESA; all rights reserved.", 10, 2 * (size + 30) + 41)
        canvas.dispose()
        ImageIO.write(sheet, "png", File(out, "alpine-dem-comparison.png"))
    }
}

/** Spread discharge-limited channel incision into adjacent valley walls. */
private fun widenChannels(size: Int, spacing: Double, initial: DoubleArray, rain: DoubleArray, rock: DoubleArray): DoubleArray {
    val bed = initial.copyOf()
    repeat(3) {
        val (_, receiver, flow, length) = routeLandscape(size, spacing, bed, initial, rain) {}
        val cut = DoubleArray(bed.size)
        for (i in bed.indices) {
            val next = receiver[i]
            if (next < 0 || flow[i] < 0.35) continue
            val gradient = (bed[i] - bed[next]) / length[i]
            if (gradient <= 0.005) continue
            val strength = smoothRange(0.35, 10.0, flow[i])
            val width = 0.22 + 0.50 * strength
            val radius = ceil(width / spacing).toInt()
            val depth = (0.012 + 0.095 * strength) * smoothRange(0.005, 0.13, gradient) * rock[i]
            val ix = i % size
            val iy = i / size
            for (y in maxOf(1, iy - radius)..minOf(size - 2, iy + radius)) {
                for (x in maxOf(1, ix - radius)..minOf(size - 2, ix + radius)) {
                    val delta = hypot((x - ix).toDouble(), (y - iy).toDouble()) * spacing
                    if (delta >= width) continue
                    val cell = y * size + x
                    cut[cell] = max(cut[cell], depth * (1 - smoothRange(0.0, width, delta)))
                }
            }
        }
        for (i in bed.indices) bed[i] -= cut[i]
    }
    return bed
}
