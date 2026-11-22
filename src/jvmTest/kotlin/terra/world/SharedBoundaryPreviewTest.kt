package terra.world

import java.awt.BasicStroke
import java.awt.Color
import java.awt.RenderingHints
import java.awt.geom.Line2D
import java.awt.image.BufferedImage
import java.io.File
import javax.imageio.ImageIO
import kotlin.math.sin
import kotlin.test.Test

class SharedBoundaryPreviewTest {
    @Test fun boundedPreview() {
        val output = File(System.getenv("TERRA_SHARED_PREVIEW") ?: return)
        output.mkdirs()
        val report = File(output, "results.txt")
        report.writeText("")
        val seeds = System.getenv("TERRA_SHARED_PREVIEW_SEED")?.toInt()?.let { listOf(it) } ?: listOf(31742, 42, 123)
        for (seed in seeds) {
            val world = World(seed)
            val geology = SharedTectonics(world)
            val rain = DoubleArray(world.width * world.height) { 750.0 + 500.0 * sin(it / world.width * Math.PI / world.height) }
            val ticks = ArrayList<Double>()
            var spent = 0.0
            val checkpoints = listOf(40, 160, 500)
            for (age in 1..checkpoints.last()) {
                if (spent >= 12.0) {
                    report.appendText("$seed stopped after ${age - 1} Myr, missed ${checkpoints.filter { it >= age }}\n")
                    break
                }
                val start = System.nanoTime()
                geology.advance(100.0, rain, speedMultiplier = 10000.0)
                val seconds = (System.nanoTime() - start) / 1e9
                spent += seconds
                ticks += seconds * 1000
                if (age in checkpoints) {
                    val recent = ticks.takeLast(60).sorted()
                    report.appendText("$seed $age Myr, median ${recent[recent.size / 2]} ms, held ${geology.heldSteps} (${geology.lastHoldReason}), plates ${geology.plateCount}, constrained ${geology.constrainedMoves}\n")
                    image(world, File(output, "$seed-$age.png"))
                }
            }
        }
    }

    private fun image(world: World, file: File) {
        val colors = listOf(0xfff1d0, 0xf39d76, 0xcf8ad8, 0x5ed4d0, 0xe5ca6e, 0x8eafe8)
        val snap = world.snapshot(0)
        val scale = 3
        val w = world.width
        val hgt = world.height
        val image = BufferedImage(w * 2 * scale, hgt * scale, BufferedImage.TYPE_INT_RGB)
        val graphics = image.createGraphics()
        for (y in 0 until world.height) for (x in 0 until world.width) {
            val h = world[x,y].elevation - world.seaLevel
            val t = if (h < 0) (-h / 0.34).coerceIn(0.0, 1.0) else (h / 0.40).coerceIn(0.0, 1.0)
            val shade = (1.0 + 2 * (world[x - 1, y].elevation - world[x + 1, y].elevation) +
                world[x, y + 1].elevation - world[x, y - 1].elevation).coerceIn(0.75, 1.1)
            val rgb = if (h < 0) doubleArrayOf(48 - 44*t, 139-122*t, 170-116*t)
                else doubleArrayOf(62+180*t,125+110*t,48+184*t)
            graphics.color = Color((rgb[0]*shade).toInt().coerceAtMost(255),
                (rgb[1]*shade).toInt().coerceAtMost(255), (rgb[2]*shade).toInt().coerceAtMost(255))
            graphics.fillRect(x * scale, y * scale, scale, scale)
            graphics.fillRect((x + w) * scale, y * scale, scale, scale)
        }
        graphics.translate(w * scale, 0)
        graphics.scale(scale.toDouble(), scale.toDouble())
        graphics.clipRect(0, 0, w, hgt)
        graphics.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON)
        graphics.stroke = BasicStroke(0.30f, BasicStroke.CAP_ROUND, BasicStroke.JOIN_ROUND)
        for (line in snap.plateLines) {
            graphics.color = Color(colors[line.kind.ordinal])
            for (dx in -w..w step w) for (dy in -hgt..hgt step hgt) {
                graphics.draw(Line2D.Double(line.x1 + dx, line.y1 + dy, line.x2 + dx, line.y2 + dy))
            }
        }
        graphics.dispose()
        ImageIO.write(image, "png", file)
    }
}
