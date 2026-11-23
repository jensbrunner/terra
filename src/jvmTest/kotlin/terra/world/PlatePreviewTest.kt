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
import kotlin.test.assertTrue

class PlatePreviewTest {
    private enum class Layout { DOMINANT, DISPERSED }

    private class LayoutHistory {
        private var candidate: Layout? = null
        private var since = 0
        private var confirmed: Layout? = null

        fun observe(age: Int, largest: Double, second: Double): Pair<Int, Layout>? {
            val layout = when {
                largest >= 75.0 -> Layout.DOMINANT
                second >= 20.0 -> Layout.DISPERSED
                else -> null
            }
            if (layout != candidate) {
                candidate = layout
                since = age
            }
            if (layout == null || layout == confirmed || age - since < 100) return null
            confirmed = layout
            return since to layout
        }
    }

    @Test fun longRunPreview() {
        val output = File(System.getenv("TERRA_GEOLOGY_PREVIEW") ?: return)
        output.mkdirs()
        val report = File(output, "results.txt")
        val phases = File(output, "layout-phases.csv")
        phases.writeText("seed,terrain,startMyr,confirmedMyr,layout\n")
        report.writeText("Seed, Myr, land %, first %, second %, plates, joins, splits," +
            " continental crust %, exposed continental crust %, largest continental %, second continental %, ridge captures\n")
        val selectedSeeds = System.getenv("TERRA_GEOLOGY_SEEDS")?.split(",")?.map(String::toInt)
        val seeds = selectedSeeds ?: listOf(31742, 42, 123, 7, 17, 101, 271, 9001)
        val duration = System.getenv("TERRA_GEOLOGY_MAX_MYR")?.toInt() ?: 2000
        require(duration > 0)
        val checkpoints = setOf(0, 40, 160, 200, 300, 400, 500, 750, 1000, 1250, 1500, 1750, 2000, duration)
        var sawWeld = false
        var sawFracture = false
        for (seed in seeds) {
            var startingLand = 0
            val world = World(seed)
            val geology = PlateTectonics(world)
            val topology = PlateTopology(world.width, world.height)
            val surfaceHistory = LayoutHistory()
            val continentalHistory = LayoutHistory()
            val rain = DoubleArray(world.width * world.height) { 750.0 + 500.0 * sin(it / world.width * Math.PI / world.height) }
            for (age in 0..duration) {
                if (age > 0) geology.advance(1_000_000.0, rain)
                if (age in checkpoints) image(world, File(output, "$seed-$age.png"))
                if (age % 25 != 0 && age != duration) continue
                val areas = landAreas(world, topology, continentalOnly = false)
                val continentalAreas = landAreas(world, topology, continentalOnly = true)
                val exposed = areas.sum()
                val total = exposed.coerceAtLeast(1)
                val land = exposed * 100.0 / (world.width * world.height)
                val first = (areas.getOrNull(0) ?: 0) * 100.0 / total
                val second = (areas.getOrNull(1) ?: 0) * 100.0 / total
                val worldArea = world.width * world.height
                val crust = world.seafloorAges.count { it < 0 } * 100.0 / worldArea
                val exposedContinental = continentalAreas.sum()
                val continentalTotal = exposedContinental.coerceAtLeast(1)
                val continentalLand = exposedContinental * 100.0 / worldArea
                val largestContinental = (continentalAreas.getOrNull(0) ?: 0) * 100.0 / continentalTotal
                val secondContinental = (continentalAreas.getOrNull(1) ?: 0) * 100.0 / continentalTotal
                report.appendText("$seed,$age,$land,$first,$second,${world.plateCount},${geology.welds},${geology.fractures}," +
                    "$crust,$continentalLand,$largestContinental,$secondContinental,${geology.ridgeCaptures}\n")
                surfaceHistory.observe(age, first, second)?.let { (start, layout) ->
                    phases.appendText("$seed,surface,$start,$age,$layout\n")
                }
                continentalHistory.observe(age, largestContinental, secondContinental)?.let { (start, layout) ->
                    phases.appendText("$seed,continental,$start,$age,$layout\n")
                }
                if (age == 0) startingLand = exposed
                if (selectedSeeds == null) {
                    assertTrue(world.plateCount in 4..8, "Plate count at $seed, $age Myr")
                    assertTrue(exposed >= startingLand * 0.70, "Exposed land fell below 70% at $seed, $age Myr")
                }
            }
            sawWeld = sawWeld || geology.welds > 0
            sawFracture = sawFracture || geology.fractures > 0
        }
        if (selectedSeeds == null) {
            assertTrue(sawWeld, "Expected at least one weld in the benchmark")
            assertTrue(sawFracture, "Expected at least one fracture in the benchmark")
        }
    }

    private fun landAreas(world: World, topology: PlateTopology, continentalOnly: Boolean): List<Int> {
        val land = BooleanArray(world.width * world.height) {
            world.isLand(it % world.width, it / world.width) && (!continentalOnly || world.seafloorAges[it] < 0)
        }
        val queue = IntArray(land.size)
        val areas = ArrayList<Int>()
        for (i in land.indices) if (land[i]) {
            var tail = 1
            var head = 0
            queue[0] = i
            land[i] = false
            while (head < tail) topology.neighbors(queue[head++]) { j ->
                if (land[j]) {
                    land[j] = false
                    queue[tail++] = j
                }
            }
            areas += tail
        }
        return areas.sortedDescending()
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
