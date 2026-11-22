package terra.world

import kotlin.math.*
import kotlin.random.Random
import terra.hydrology.HydrologyTopology

/** Seeded continents, shelves and inherited mountain belts in reference-map coordinates. */
internal class TerrainGenerator(
    seed: Int, private val width: Int, private val height: Int,
    private val settings: TerrainGenerationSettings
) {
    private data class Footprint(
        val x: Double, val y: Double, val u: Double, val v: Double,
        val length: Double, val breadth: Double
    )

    private data class Range(val axis: Footprint, val bend: Double, val relief: Double)

    private val noiseSalt = Random(seed).nextInt()
    private val noise = TerrainNoise(settings)
    private val land = ArrayList<Footprint>()
    private val ranges = ArrayList<Range>()

    init {
        require(width >= 3 && height >= 1)
        require(settings.continentScale > 0 && settings.regionalScale > 0 && settings.detailScale > 0)
        require(settings.continentOctaves > 0 && settings.regionalOctaves > 0 && settings.detailOctaves > 0)
        require(settings.baseElevation in 0.0..1.0 && settings.seaLevel in 0.0..1.0 && settings.mountainThreshold in 0.0..1.0)
        require(listOf(settings.continentScale, settings.regionalScale, settings.detailScale,
            settings.continentStrength, settings.regionalStrength, settings.detailStrength).all { it.isFinite() && it >= 0 })
        require(settings.noisePersistence in 0.0..1.0 && settings.noiseLacunarity.isFinite() && settings.noiseLacunarity >= 1.0)
        require(settings.mountainRelief in 0.0..0.6 && settings.erosionStrength in 0.0..1.0)
        val random = Random(seed xor 0x36ac71)
        val centers = ArrayList<Footprint>()
        val scale = settings.continentScale
        val continentCount = random.nextInt(2, 5)
        val blockScale = scale * sqrt(3.0 / continentCount)
        repeat(continentCount) { continent ->
            val angle = random.nextDouble(2 * PI)
            val length = min(0.46 * REFERENCE_HEIGHT, blockScale * random.nextDouble(0.50, 0.76))
            val breadth = blockScale * random.nextDouble(0.30, 0.46)
            // Frame the first landmass in the atlas. Space the others on the wrapped map.
            val core = List(if (continent == 0) 1 else 12) {
                val x = if (continent == 0) random.nextDouble(0.24, 0.76) else random.nextDouble()
                val y = if (continent == 0) random.nextDouble(0.28, 0.72) else random.nextDouble()
                Footprint(x * REFERENCE_WIDTH, y * REFERENCE_HEIGHT, cos(angle), sin(angle), length, breadth)
            }.maxBy { candidate ->
                centers.minOfOrNull {
                    hypot(periodicDelta(candidate.x - it.x, REFERENCE_WIDTH),
                        periodicDelta(candidate.y - it.y, REFERENCE_HEIGHT))
                } ?: 0.0
            }
            centers += core
            land += core
            val side = if (random.nextBoolean()) 1 else -1
            val along = random.nextDouble(-0.55, 0.55) * core.length
            val across = side * core.breadth * random.nextDouble(0.70, 1.05)
            val lobeAngle = angle + random.nextDouble(-1.4, 1.4)
            land += Footprint(core.x + core.u * along - core.v * across,
                core.y + core.v * along + core.u * across, cos(lobeAngle), sin(lobeAngle),
                core.length * random.nextDouble(0.38, 0.61), core.breadth * random.nextDouble(0.45, 0.72))

            val margin = -side * core.breadth
            ranges += Range(core.copy(x = core.x - core.v * margin * 0.48,
                y = core.y + core.u * margin * 0.48,
                length = core.length * random.nextDouble(0.88, 1.15), breadth = scale * 0.095),
                core.breadth * random.nextDouble(-0.45, 0.45), random.nextDouble(0.85, 1.36))
            ranges += Range(core.copy(x = core.x + core.u * along - core.v * across * 0.52,
                y = core.y + core.v * along + core.u * across * 0.52, u = cos(lobeAngle), v = sin(lobeAngle),
                length = core.length * 0.47, breadth = scale * 0.07),
                -side * core.breadth * 0.24, random.nextDouble(0.28, 0.62))

            val chainStart = random.nextDouble(-0.85, 0.2)
            repeat(random.nextInt(2, 6)) { island ->
                val offset = core.length * (chainStart + island * 0.26)
                val offshore = margin * (1.42 + 0.32 * cos(island.toDouble()))
                val size = scale * random.nextDouble(0.035, 0.095)
                land += Footprint(core.x + core.u * offset - core.v * offshore,
                    core.y + core.v * offset + core.u * offshore, core.u, core.v, size * 1.6, size)
            }
        }
    }

    fun generate(): DoubleArray {
        val elevation = DoubleArray(width * height) { i ->
            sample((i % width + 0.5) * REFERENCE_WIDTH / width, (i / width + 0.5) * REFERENCE_HEIGHT / height)
        }
        if (settings.erosionStrength > 0) erode(elevation)
        return elevation
    }

    private fun sample(x: Double, y: Double): Double {
        val scale = settings.continentScale
        val px = x + scale * 0.38 * noise.periodic(x, y, noiseSalt + 503, 3, scale * 0.75)
        val py = y + scale * 0.38 * noise.periodic(x, y, noiseSalt + 719, 3, scale * 0.75)
        val broad = noise.periodic(x, y, noiseSalt, settings.continentOctaves, scale)
        val regional = noise.periodic(x, y, noiseSalt + 71, settings.regionalOctaves, settings.regionalScale)
        val detail = noise.periodic(x, y, noiseSalt + 191, settings.detailOctaves, settings.detailScale)

        var coast = -1.0
        for (shape in land) {
            val dx = periodicDelta(px - shape.x, REFERENCE_WIDTH)
            val dy = periodicDelta(py - shape.y, REFERENCE_HEIGHT)
            val along = (dx * shape.u + dy * shape.v) / shape.length
            val across = (dy * shape.u - dx * shape.v) / shape.breadth
            coast = max(coast, (1 - sqrt(along * along + across * across)) * min(1.0, shape.breadth / (scale * 0.24)))
        }
        coast += 0.27 * broad + 0.10 * regional
        // Shelf and coastal plain share a gentle gradient, with a steeper drop into the basin.
        val platform = coast.coerceIn(-0.55, 0.60)
        val abyss = ((-coast - 0.13) / 0.60).coerceIn(0.0, 1.0)
        val interior = (coast / 0.34).coerceIn(0.0, 1.0)
        val base = 0.027 + 0.26 * platform - 0.21 * abyss * abyss + 0.06 * abyss * broad

        var belt = 0.0
        for ((axis, bend, relief) in ranges) {
            val dx = periodicDelta(px - axis.x, REFERENCE_WIDTH)
            val dy = periodicDelta(py - axis.y, REFERENCE_HEIGHT)
            val along = (dx * axis.u + dy * axis.v) / axis.length
            val taper = (1.6 * (1 - along * along)).coerceIn(0.0, 1.0)
            if (taper == 0.0) continue
            val across = (dy * axis.u - dx * axis.v - bend * (1 - along * along)) / axis.breadth
            belt = max(belt, relief * taper * exp(-0.7 * across * across))
        }
        val ridge = (1 - abs(regional + 0.22 * detail)).coerceIn(0.0, 1.0).pow(2)
        val uplift = settings.mountainRelief * (settings.continentStrength / 0.56) *
            interior * belt * (0.52 + 0.48 * ridge)
        val roughness = 0.14 + 0.27 * interior + 0.5 * (uplift / 0.25).coerceIn(0.0, 1.0)
        return (settings.baseElevation + settings.continentStrength * base + uplift +
            regional * settings.regionalStrength * roughness + detail * settings.detailStrength * roughness)
            .coerceIn(0.0, 1.0)
    }

    private fun erode(elevation: DoubleArray) {
        val strength = settings.erosionStrength
        val dx = REFERENCE_WIDTH / width
        val dy = REFERENCE_HEIGHT / height
        val delta = DoubleArray(elevation.size)
        // Short conservative talus relaxation: outgoing material is deposited locally.
        repeat(3) {
            delta.fill(0.0)
            for (i in elevation.indices) {
                if (elevation[i] <= settings.seaLevel) continue
                val x = i % width; val y = i / width
                var destination = -1
                var excess = 0.0
                for (oy in -1..1) for (ox in -1..1) {
                    if (ox == 0 && oy == 0) continue
                    val next = worldIndex(x + ox, y + oy, width, height)
                    val distance = sqrt(ox * ox * dx * dx + oy * oy * dy * dy)
                    val drop = elevation[i] - elevation[next] - 0.035 * distance
                    if (drop > excess) { excess = drop; destination = next }
                }
                if (destination >= 0) {
                    // At most eight incoming transfers; <=0.1 keeps this a bounded convex update.
                    val amount = excess * 0.1 * strength
                    delta[i] -= amount; delta[destination] += amount
                }
            }
            for (i in elevation.indices) elevation[i] += delta[i]
        }
        // Reuse proven periodic drainage. This is an incision filter, not simulated rainfall.
        val topology = HydrologyTopology(width, height, elevation,
            BooleanArray(elevation.size) { elevation[it] < settings.seaLevel })
        val original = elevation.copyOf()
        val tileArea = dx * dy
        for (position in topology.processingOrder.indices.reversed()) {
            val i = topology.processingOrder[position]
            val downstream = topology.downstreamIndex[i]
            if (downstream < 0 || original[i] <= settings.seaLevel || original[downstream] >= original[i]) continue
            val ix = i % width; val jx = downstream % width
            val distance = if (ix != jx && i / width != downstream / width) sqrt(dx * dx + dy * dy)
                else if (ix != jx) dx else dy
            val area = topology.upstreamLandTileCount[i] * tileArea
            val coefficient = strength * 0.12 * sqrt(area) / distance
            val target = (original[i] + coefficient * max(settings.seaLevel, elevation[downstream])) / (1 + coefficient)
            elevation[i] = max(settings.seaLevel, max(original[i] - 0.10 * strength, target))
        }
    }

    companion object {
        // Existing slider scales retain their native-map units at any requested raster size.
        const val REFERENCE_WIDTH = 283.0
        const val REFERENCE_HEIGHT = 212.0
    }
}
