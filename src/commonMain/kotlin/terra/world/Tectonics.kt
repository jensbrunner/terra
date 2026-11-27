package terra.world

import kotlin.math.*
import kotlin.random.Random
import terra.IntHeap
import terra.world.TerrainGenerator.Companion.REFERENCE_HEIGHT
import terra.world.TerrainGenerator.Companion.REFERENCE_WIDTH

enum class PlateBoundary(val label: String) {
    INTERIOR("Plate interior"), RIDGE("Ocean ridge"), TRENCH("Trench"),
    COLLISION("Continental collision"), TRANSFORM("Transform"), RIFT("Continental rift")
}

/** Continuous driving velocity in map tiles per million years, before collision constraints. */
data class PlateDrift(val east: Double, val south: Double)

// Negative ocean dates seed pre-existing seafloor. Continental dates occupy a separate range.
private const val CONTINENT_EPOCH = 10_000
private const val OLD_OCEAN_AGE = 115
private const val SHELF_DEPTH = -650f
// The initial shallow platform becomes continental crust. The slope beyond it remains marine.
private const val INITIAL_CONTINENTAL_DEPTH = -180f
private const val MARINE_BASIN_DEPTH = -1200f
private const val HOTSPOT_RELIEF_LIMIT = 6200f
private const val CONTINENTAL_RIFT_SPREADING_YEARS = 150

// Young seafloor subsides roughly with the square root of its age. Old plates approach
// a finite depth as the lithosphere reaches thermal equilibrium.
private val oceanCoolingDepth = FloatArray(1025) { age ->
    (-2850 - 1900 * sqrt(age / (age + 58.0))).toFloat()
}

class TectonicSnapshot internal constructor(
    val millionYears: Int,
    val plateCount: Int,
    val continentalWelds: Int,
    val seaLevelMetres: Float,
    val width: Int,
    val height: Int,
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
    fun hotspotAgeAt(index: Int) = lastHotspotYear[index].takeIf { it > 0 }?.let { millionYears - it }
    fun driftAt(index: Int) = drift.getValue(owners[index])
}

/** One step is one million years. Continental material travels as discrete, conserved parcels. */
internal class Tectonics(
    private val width: Int,
    private val height: Int,
    private val seed: Int,
    initialElevation: FloatArray
) {
    private class Plate(
        val id: Int, var angle: Double, val speed: Double, var changeAt: Int, var riftAfter: Int
    ) {
        var x = 0.0
        var y = 0.0
        var dx = 0
        var dy = 0
        var vx = 0.0
        var vy = 0.0
        var target = angle
        var spreadingUntil = 0
        var assemblyAfter = 0
        var assemblyAngle: Double? = null
        var riftPartner = -1
        var sinkingUntil = 0
        var overridingPlate = -1
        var slabParent = -1
    }

    private data class Rift(val axis: Int, val warp: IntArray, val seam: Int, val split: Int, val wrappedContacts: Int, val cost: Double)

    private data class PlateComponent(val start: Int, val end: Int, val original: Int, var owner: Int = -1) {
        val size get() = end - start
    }

    private class Hotspot(val tiles: IntArray, val weights: FloatArray, val period: Int, val phase: Int)

    private class Crust(size: Int) {
        val owner = IntArray(size)
        val birth = IntArray(size)
        // For continents this is height relative to the starting datum. For ocean floor it is local roughness.
        val relief = FloatArray(size)
        val base = FloatArray(size)
        val weakness = ByteArray(size)
        val deformation = FloatArray(size)
        val rockTexture = FloatArray(size)
        val sediment = FloatArray(size)
        val lastHotspotYear = IntArray(size)
        val sedimentary = SedimentaryRock(size)

        fun copy(from: Crust, source: Int, target: Int) {
            owner[target] = from.owner[source]
            birth[target] = from.birth[source]
            relief[target] = from.relief[source]
            base[target] = from.base[source]
            weakness[target] = from.weakness[source]
            deformation[target] = from.deformation[source]
            rockTexture[target] = from.rockTexture[source]
            sediment[target] = from.sediment[source]
            lastHotspotYear[target] = from.lastHotspotYear[source]
            sedimentary.copy(from.sedimentary, source, target)
        }
    }

    private val size = width * height
    private val xScale = width / REFERENCE_WIDTH
    private val yScale = height / REFERENCE_HEIGHT
    private val random = Random(seed xor 0x7ec701c)
    private val plateLimit = min(18, size)
    private val plates = arrayOfNulls<Plate>(plateLimit)
    private var nextId = 1
    private var crust = Crust(size)
    private var moved = Crust(size)
    private val adjacent = IntArray(size * 4)
    private val sedimentTransport = SedimentTransport(adjacent, width, height, xScale, yScale)
    private val routedBurial = FloatArray(size)
    private var sedimentWaterline = 0f
    private val queue = IntArray(size)
    private val componentAt = IntArray(size)
    private val oceanRiftCost = DoubleArray(size)
    private val oceanRiftFrontier = IntHeap(size) { a, b ->
        val comparison = oceanRiftCost[a].compareTo(oceanRiftCost[b])
        comparison < 0 || (comparison == 0 && a < b)
    }
    private val oceanRiftWeakness = FloatArray(size)
    private val continentTargets = IntArray(size)
    private val displacedShelf = IntArray(size)
    private val squeezed = IntArray(size)
    private val jam = IntArray(plates.size * plates.size)
    private val polarity = IntArray(jam.size) { -1 }
    private val polarityVotes = IntArray(jam.size)
    private var nextOceanRift = 75
    private val terrainNoise = TerrainNoise(TerrainGenerationSettings())
    private val marked = BooleanArray(size)
    private val boundary = ByteArray(size)
    private val trenchDepth = FloatArray(size)
    private val uplift = FloatArray(size)
    private val compression = FloatArray(size)
    private val squeezedPressure = FloatArray(size)
    private val collisionNormalX = DoubleArray(jam.size)
    private val collisionNormalY = DoubleArray(jam.size)
    private val upliftDistance = ByteArray(size)
    private val nearestContinent = IntArray(size)
    private val assemblyDistance = IntArray(jam.size)
    private val assemblyFrom = IntArray(jam.size)
    private val assemblyTo = IntArray(jam.size)
    private val nextRelief = FloatArray(size)
    private val shelfInfluence = FloatArray(size)
    private val nextShelfInfluence = FloatArray(size)
    private val areas = IntArray(plates.size)
    private val oldOcean = IntArray(plates.size)
    private val continents = IntArray(plates.size)
    private val contact = IntArray(plates.size * plates.size)
    private val contactDuration = IntArray(contact.size)
    private val slabPullX = DoubleArray(plates.size)
    private val slabPullY = DoubleArray(plates.size)
    private val oceanVolume: Double
    private val hotspots: List<Hotspot>

    var millionYears = 0
        private set
    var oceanCreated = 0L
        private set
    var oceanRecycled = 0L
        private set
    var weatheredSediment = 0.0
        private set
    var reworkedSediment = 0.0
        private set
    var metamorphosedSediment = 0.0
        private set
    var subductedSediment = 0.0
        private set
    var rifts = 0
        private set
    var welds = 0
        private set
    var continentalWelds = 0
        private set
    var continentalRifts = 0
        private set
    var oceanicSlabInitiations = 0
        private set

    init {
        for (i in 0 until size) {
            val x = i % width
            val y = i / width
            adjacent[i * 4] = worldIndex(x + 1, y, width, height)
            adjacent[i * 4 + 1] = worldIndex(x, y + 1, width, height)
            adjacent[i * 4 + 2] = worldIndex(x - 1, y, width, height)
            adjacent[i * 4 + 3] = worldIndex(x, y - 1, width, height)
            oceanRiftWeakness[i] = terrainNoise.periodic(x / xScale, y / yScale, seed xor 0x2fa1, 2, 31.0).toFloat()
        }
        val count = min(11, size)
        val sites = ArrayList<Int>(count)
        repeat(count) { id ->
            val site = (0 until 16).map { random.nextInt(size) }.maxBy { tile ->
                sites.minOfOrNull { distanceSquared(tile, it) } ?: 0
            }
            sites += site
            plates[id] = newPlate(random.nextDouble(2 * PI))
        }
        val siteX = DoubleArray(count) { (sites[it] % width + 0.5) / xScale }
        val siteY = DoubleArray(count) { (sites[it] / width + 0.5) / yScale }
        for (i in 0 until size) {
            val x = (i % width + 0.5) / xScale
            val y = (i / width + 0.5) / yScale
            // Broad, periodic bends give the inherited margins continuous arcs across the map seam.
            val warpedX = wrapPosition(x + 16 * terrainNoise.periodic(x, y, seed xor 0x58b7, 1, 45.0), REFERENCE_WIDTH)
            val warpedY = wrapPosition(y + 16 * terrainNoise.periodic(x, y, seed xor 0x17cf, 1, 45.0), REFERENCE_HEIGHT)
            crust.owner[i] = sites.indices.minBy { index ->
                val xDistance = abs(warpedX - siteX[index])
                val yDistance = abs(warpedY - siteY[index])
                val dx = min(xDistance, REFERENCE_WIDTH - xDistance)
                val dy = min(yDistance, REFERENCE_HEIGHT - yDistance)
                dx * dx + dy * dy
            }
            val continental = initialElevation[i] >= INITIAL_CONTINENTAL_DEPTH
            crust.birth[i] = if (continental) -CONTINENT_EPOCH - random.nextInt(700, 2200) else 0
            crust.relief[i] = if (continental) initialElevation[i] else roughness(i)
            val height = initialElevation[i]
            crust.base[i] = if (height <= 0f) height else 2200f * height / (3400f + height)
            if (continental) {
                crust.rockTexture[i] = terrainNoise.periodic(x, y, seed xor 0x5f1d, 3, 8.0).toFloat()
            }
        }
        // Keep a continental block and its shelf together on their most common plate.
        val footprint = IntArray(count)
        for (i in 0 until size) {
            if (marked[i] || crust.birth[i] >= 0) continue
            footprint.fill(0)
            var end = 1
            var highest = i
            queue[0] = i
            marked[i] = true
            var head = 0
            while (head < end) {
                val tile = queue[head++]
                footprint[crust.owner[tile]]++
                if (initialElevation[tile] > initialElevation[highest]) highest = tile
                for (edge in tile * 4 until tile * 4 + 4) {
                    val neighbor = adjacent[edge]
                    if (!marked[neighbor] && crust.birth[neighbor] < 0) {
                        marked[neighbor] = true
                        queue[end++] = neighbor
                    }
                }
            }
            val plate = footprint.indices.maxBy { footprint[it] }
            val age = crust.birth[highest]
            for (index in 0 until end) {
                crust.owner[queue[index]] = plate
                crust.birth[queue[index]] = age
            }
        }
        extendStartingShelf(initialElevation)
        countPlates()
        reconnectPlates()
        readBoundaries()
        seedOceanAges()
        countPlates()
        polarity.fill(-1)
        readBoundaries()
        val initialSurface = solidSurface()
        settleShorelines(initialSurface)
        oceanVolume = initialSurface.sumOf { max(0.0, -it.toDouble()) }
        hotspots = seedHotspots(initialSurface)
    }

    private fun seedHotspots(surface: FloatArray): List<Hotspot> {
        val sourceRandom = Random(seed xor 0x33a410)
        val deepOcean = surface.indices.filter { surface[it] < -2700f && !isContinental(crust.birth[it]) }
        if (deepOcean.isEmpty()) return emptyList()
        val sites = mutableListOf<Int>()
        val sources = mutableListOf<Hotspot>()
        repeat(5) {
            val center = List(32) { deepOcean[sourceRandom.nextInt(deepOcean.size)] }
                .maxBy { site -> sites.minOfOrNull { distanceSquared(it, site) } ?: 0 }
            if (center in sites) return@repeat
            sites.add(center)
            val radius = sourceRandom.nextDouble(2.5, 3.8)
            val tiles = mutableListOf<Int>()
            val weights = mutableListOf<Float>()
            for (tile in surface.indices) {
                val dx = periodicDelta((tile % width - center % width).toDouble(), width.toDouble()) / xScale
                val dy = periodicDelta((tile / width - center / width).toDouble(), height.toDouble()) / yScale
                val weight = 1.0 - (dx * dx + dy * dy) / (radius * radius)
                if (weight <= 0.0) continue
                tiles.add(tile)
                weights.add((weight * weight).toFloat())
            }
            val period = sourceRandom.nextInt(35, 56)
            sources.add(Hotspot(tiles.toIntArray(), weights.toFloatArray(), period, sourceRandom.nextInt(period)))
        }
        return sources
    }

    private fun seedOceanAges() {
        // Follow spreading within each plate. Diagonal steps have their physical length,
        // and older crust can abut a young basin across a fault without sharing its age.
        val oldAge = 180.0
        oceanRiftCost.fill(oldAge)
        marked.fill(false)
        var tail = 0
        for (tile in 0 until size) if (boundary[tile] == PlateBoundary.RIDGE.ordinal.toByte() && !isContinental(crust.birth[tile])) {
            oceanRiftCost[tile] = 0.0
            marked[tile] = true
            queue[tail++] = tile
        }
        val eastAge = 4.0 / xScale
        val southAge = 4.0 / yScale
        val diagonalAge = hypot(eastAge, southAge)
        var head = 0
        while (head < tail) {
            val tile = queue[head++ % size]
            marked[tile] = false
            val owner = crust.owner[tile]
            val edge = tile * 4
            fun canSpread(next: Int) = crust.owner[next] == owner && !isContinental(crust.birth[next])
            fun spread(next: Int, step: Double) {
                val age = oceanRiftCost[tile] + step
                if (!canSpread(next) || age >= oceanRiftCost[next]) return
                oceanRiftCost[next] = age
                if (!marked[next]) {
                    marked[next] = true
                    queue[tail++ % size] = next
                }
            }
            for (direction in 0..3) spread(adjacent[edge + direction], if (direction % 2 == 0) eastAge else southAge)
            for (vertical in 1..3 step 2) {
                val northOrSouth = adjacent[edge + vertical]
                for (horizontal in 0..2 step 2) {
                    if (canSpread(northOrSouth) || canSpread(adjacent[edge + horizontal])) {
                        spread(adjacent[northOrSouth * 4 + horizontal], diagonalAge)
                    }
                }
            }
        }
        for (tile in 0 until size) if (!isContinental(crust.birth[tile])) {
            crust.birth[tile] = -oceanRiftCost[tile].roundToInt()
        }
    }

    private fun extendStartingShelf(elevation: FloatArray) {
        var tail = 0
        for (tile in elevation.indices) if (marked[tile]) {
            queue[tail++] = tile
            componentAt[tile] = 0
        }
        val shelfWidth = max(1, (14 * min(xScale, yScale)).roundToInt())
        var head = 0
        while (head < tail) {
            val tile = queue[head++]
            val distance = componentAt[tile]
            if (distance >= shelfWidth) continue
            for (edge in tile * 4 until tile * 4 + 4) {
                val neighbor = adjacent[edge]
                if (marked[neighbor] || elevation[neighbor] < -950f + 420f * oceanRiftWeakness[neighbor]) continue
                marked[neighbor] = true
                crust.owner[neighbor] = crust.owner[tile]
                componentAt[neighbor] = distance + 1
                queue[tail++] = neighbor
            }
        }
    }

    private fun newPlate(angle: Double, oceanic: Boolean = false): Plate = Plate(
        nextId++, angle, random.nextDouble(0.19, 0.49),
        millionYears + random.nextInt(70, 145), millionYears + 110
    ).also { setHeadingVelocity(it, oceanic) }

    private fun setHeadingVelocity(plate: Plate, oceanic: Boolean = false) {
        val speed = plate.speed * if (oceanic) 1.45 else 1.0
        plate.vx = cos(plate.angle) * speed * xScale
        plate.vy = sin(plate.angle) * speed * yScale
    }

    fun step() {
        millionYears++
        if (millionYears % 18 == 1) steerContinents()
        for ((slot, plate) in plates.withIndex()) {
            if (plate == null) continue
            if (millionYears == plate.changeAt) {
                val turn = random.nextDouble(0.65, 1.95)
                plate.target += if (random.nextBoolean()) turn else -turn
                plate.changeAt += random.nextInt(55, 135)
            }
            plate.angle += periodicDelta(plate.target - plate.angle, 2 * PI) * 0.042
            val pull = if (millionYears < plate.spreadingUntil) 0.0 else
                0.20 / max(24.0, hypot(slabPullX[slot], slabPullY[slot]))
            val speed = if (continents[slot] == 0) plate.speed * 1.45 else plate.speed
            var vx = cos(plate.angle) * speed + pull * slabPullX[slot]
            var vy = sin(plate.angle) * speed + pull * slabPullY[slot]
            if (millionYears < plate.sinkingUntil) {
                val overriding = plates.firstOrNull { it?.id == plate.overridingPlate }
                val x = cos(plate.angle)
                val y = sin(plate.angle)
                val closing = (vx - (overriding?.vx ?: 0.0) / xScale) * x +
                    (vy - (overriding?.vy ?: 0.0) / yScale) * y
                val correction = max(0.0, 0.52 - closing)
                vx += correction * x
                vy += correction * y
            }
            plate.assemblyAngle?.let { angle ->
                val x = cos(angle)
                val y = sin(angle)
                // Slab retreat closes the basin along its normal. The plates keep their own
                // along-margin drift, so convergence can also be oblique.
                val correction = max(0.0, 0.25 + 0.24 * plate.speed - (vx * x + vy * y))
                vx += correction * x
                vy += correction * y
            }
            plate.vx = vx * xScale
            plate.vy = vy * yScale
        }
        resistContinentalCollisions()
        for (plate in plates) {
            if (plate == null) continue
            plate.x += plate.vx
            plate.y += plate.vy
            plate.dx = plate.x.roundToInt()
            plate.dy = plate.y.roundToInt()
            plate.x -= plate.dx
            plate.y -= plate.dy
        }
        constrainContinentalMotion()
        moveCrust()
        if (millionYears % 3 == 0) smoothOceanBoundaries()
        countPlates()
        readBoundaries()
        // Grid motion can hit a corner without creating an edge contact. It still shortens crust.
        for (source in 0 until size) if (squeezed[source] >= 0) {
            val plate = plates[squeezed[source]] ?: continue
            val tile = destination(source, plate)
            if (!isContinental(crust.birth[tile])) continue
            compression[tile] = max(compression[tile], squeezedPressure[source])
        }
        spreadUplift(uplift, 5)
        spreadUplift(compression, 8)
        eruptHotspots()
        evolveRelief()
        if (millionYears % 24 == 0) {
            val surface = solidSurface()
            sedimentWaterline = seaLevelFor(surface)
            sedimentTransport.route(surface, crust.sediment, crust.sedimentary.thickness, sedimentWaterline, routedBurial,
                marineTiles(surface, sedimentWaterline))
            for (tile in routedBurial.indices) crust.sedimentary.bury(tile, routedBurial[tile], millionYears)
        }
        if (millionYears % 6 == 0) reorganize()
    }

    private fun eruptHotspots() {
        for (source in hotspots) {
            val phase = (millionYears + source.phase) % source.period
            if (phase >= 15) continue
            val magma = (1450 * sin(PI * (phase + 0.5) / 15)).toFloat()
            for (i in source.tiles.indices) {
                val tile = source.tiles[i]
                if (isContinental(crust.birth[tile])) continue
                val added = min(HOTSPOT_RELIEF_LIMIT - crust.relief[tile], magma * source.weights[i])
                if (added <= 0f) continue
                crust.relief[tile] += added
                if (added >= 80f) crust.lastHotspotYear[tile] = millionYears
            }
        }
    }

    /** Sustained convergence closes basins between major continental margins. */
    private fun steerContinents() {
        for (plate in plates) plate?.assemblyAngle = null
        val minimum = max(8, size / 55)
        if (plates.indices.count { continents[it] >= minimum && plates[it]!!.assemblyAfter <= millionYears } < 2) return

        nearestContinent.fill(-1)
        assemblyDistance.fill(Int.MAX_VALUE)
        var head = 0
        var end = 0
        // Multi-source search finds opposing shores, including at the map seams.
        for (tile in 0 until size) {
            val owner = crust.owner[tile]
            if (continents[owner] < minimum || !isContinental(crust.birth[tile]) ||
                crust.base[tile] < 15f || plates[owner]!!.assemblyAfter > millionYears) continue
            nearestContinent[tile] = tile
            queue[end++] = tile
        }
        while (head < end) {
            val tile = queue[head++]
            val source = nearestContinent[tile]
            val owner = crust.owner[source]
            for (edge in tile * 4 until tile * 4 + 4) {
                val next = adjacent[edge]
                val other = nearestContinent[next]
                if (other < 0) {
                    nearestContinent[next] = source
                    queue[end++] = next
                } else {
                    val otherOwner = crust.owner[other]
                    if (otherOwner == owner) continue
                    val pair = pairIndex(owner, otherOwner)
                    val distance = distanceSquared(source, other)
                    if (distance < assemblyDistance[pair]) {
                        assemblyDistance[pair] = distance
                        assemblyFrom[pair] = source
                        assemblyTo[pair] = other
                    }
                }
            }
        }
        // Pair each continent once, closing the nearest basins first.
        for (pair in assemblyDistance.indices.filter { assemblyDistance[it] < Int.MAX_VALUE }
            .sortedBy { assemblyDistance[it] }) {
            val from = assemblyFrom[pair]
            val to = assemblyTo[pair]
            val a = plates[crust.owner[from]]!!
            val b = plates[crust.owner[to]]!!
            if (a.assemblyAngle != null || b.assemblyAngle != null) continue
            val dx = periodicDelta((to % width - from % width).toDouble(), width.toDouble()) / xScale
            val dy = periodicDelta((to / width - from / width).toDouble(), height.toDouble()) / yScale
            val angle = atan2(dy, dx)
            a.assemblyAngle = angle
            b.assemblyAngle = angle + PI
        }
    }

    private fun spreadUplift(pressureField: FloatArray, widthInReferenceTiles: Int) {
        upliftDistance.fill(0)
        var head = 0
        var end = 0
        val beltWidth = (widthInReferenceTiles * min(xScale, yScale)).roundToInt().coerceIn(2, 24)
        for (tile in 0 until size) if (pressureField[tile] > 0f && isContinental(crust.birth[tile])) {
            upliftDistance[tile] = 1
            queue[end++] = tile
        }
        while (head < end) {
            val tile = queue[head++]
            val distance = upliftDistance[tile].toInt()
            val pressure = pressureField[tile]
            // Retain an inland crest and taper into foothills at the back of the belt.
            val inland = (distance - 1f) / beltWidth
            pressureField[tile] = pressure * (0.32f + 3.4f * inland) * (1f - inland)
            if (distance == beltWidth) continue
            for (edge in tile * 4 until tile * 4 + 4) {
                val neighbor = adjacent[edge]
                if (upliftDistance[neighbor] != 0.toByte() || !isContinental(crust.birth[neighbor])) continue
                pressureField[neighbor] = pressure
                upliftDistance[neighbor] = (distance + 1).toByte()
                queue[end++] = neighbor
            }
        }
    }

    private fun evolveRelief() {
        var newlyWeathered = 0.0
        var reworked = 0.0
        var metamorphosed = 0.0
        for (i in 0 until size) {
            val relief = crust.relief[i]
            val continental = isContinental(crust.birth[i])
            val sediment = crust.sediment[i]
            // Compaction and burial remove material from the mobile surface layer.
            val buried = sediment * 0.006f + max(0f, sediment - 900f) * 0.018f
            val weathered: Float
            if (continental) {
                val excess = relief - crust.base[i]
                val root = crust.deformation[i]
                val erosion = (excess - root) * 0.008f + max(0f, relief - 3200f) * 0.022f
                weathered = if (erosion > 0f && relief + sedimentCover(i) >= sedimentWaterline) erosion else 0f
                val shelf = crust.base[i] < 0f
                val strength = if (shelf) 0.42f else (0.74f + crust.base[i] / 1700f).coerceAtMost(1.34f)
                val pressure = uplift[i] + compression[i] * strength
                // Thick continental roots support old ranges. Thin shelves retain less uplift.
                val rootLimit = if (shelf) 650f else 5000f
                crust.deformation[i] = root + compression[i] * 0.27f * (1 - root / rootLimit) - root / 1750f
                // Spread eroded relief into adjoining continental terrain without flattening the old substrate.
                var slope = 0f
                for (edge in i * 4 until i * 4 + 4) {
                    val neighbor = adjacent[edge]
                    if (isContinental(crust.birth[neighbor])) {
                        slope += crust.relief[neighbor] - crust.base[neighbor] - excess
                    }
                }
                nextRelief[i] = relief + pressure * (1f - relief.coerceIn(0f, 6000f) / 6000f) - erosion + 0.030f * slope
            } else {
                val erosion = max(0f, relief - 120f) * 0.011f
                weathered = if (erosion > 0f && relief + coolingElevation(i) + sedimentCover(i) >= sedimentWaterline) erosion else 0f
                nextRelief[i] = relief + uplift[i] - erosion
            }
            val excavated = crust.sedimentary.remove(i, weathered)
            if (excavated > 0f) {
                // The erosion term already lowers the profile. Account for the cover it removes.
                val remainingRock = crust.sedimentary.thickness[i]
                nextRelief[i] += sedimentaryRelief(remainingRock + excavated) - sedimentaryRelief(remainingRock)
            }
            if (!continental) {
                val reliefLimit = if (crust.lastHotspotYear[i] > 0) HOTSPOT_RELIEF_LIMIT else 4400f
                nextRelief[i] = min(nextRelief[i], reliefLimit)
            }
            val remaining = sediment + weathered - buried
            crust.sediment[i] = min(remaining, MOBILE_SEDIMENT_LIMIT)
            crust.sedimentary.bury(i, buried + (remaining - crust.sediment[i]), millionYears)
            newlyWeathered += weathered - excavated
            reworked += excavated
            metamorphosed += crust.sedimentary.metamorphose(i, compression[i])
        }
        weatheredSediment += newlyWeathered
        reworkedSediment += reworked
        metamorphosedSediment += metamorphosed
        nextRelief.copyInto(crust.relief)
    }

    /** Prevents continental overlap while leaving boundary-parallel motion free. */
    private fun constrainContinentalMotion() {
        squeezed.fill(-1)
        squeezedPressure.fill(0f)
        for (i in jam.indices) if (jam[i] > 0) jam[i]--
        do {
            var blocked = false
            continentTargets.fill(-1)
            for (i in 0 until size) if (isContinental(crust.birth[i])) {
                val slot = crust.owner[i]
                val plate = plates[slot]!!
                val target = destination(i, plate)
                val otherTile = continentTargets[target]
                if (otherTile >= 0) {
                    val other = crust.owner[otherTile]
                    if (plate.riftPartner == plates[other]!!.id && millionYears < plate.spreadingUntil) continue
                    val pair = pairIndex(slot, other)
                    val neighbor = plates[other]!!
                    val east = periodicDelta((otherTile % width - i % width).toDouble(), width.toDouble()) / xScale
                    val south = periodicDelta((otherTile / width - i / width).toDouble(), height.toDouble()) / yScale
                    val distance = hypot(east, south)
                    if (distance == 0.0) continue
                    val nx = east / distance
                    val ny = south / distance
                    val closing = max(0.0,
                        ((plate.vx - neighbor.vx) / xScale) * nx + ((plate.vy - neighbor.vy) / yScale) * ny)
                    if (closing == 0.0) {
                        // A side-swipe can alias two tiles to one raster cell. Let moveCrust
                        // resolve that contact instead of stopping either plate.
                        continue
                    }
                    squeezed[i] = slot
                    squeezed[otherTile] = other
                    jam[pair] = min(60, jam[pair] + 4)
                    val jamBoost = if (jam[pair] > 8) 180f else 0f
                    val pressure = (closing * 720).toFloat() + jamBoost
                    squeezedPressure[i] = max(squeezedPressure[i], pressure)
                    squeezedPressure[otherTile] = max(squeezedPressure[otherTile], pressure)

                    val xClosing = (plate.dx - neighbor.dx) * nx
                    val yClosing = (plate.dy - neighbor.dy) * ny
                    if (xClosing == 0.0 && yClosing == 0.0) continue
                    if (abs(xClosing) >= abs(yClosing)) {
                        if (plate.dx * nx > -neighbor.dx * nx) plate.dx = 0 else neighbor.dx = 0
                    } else {
                        if (plate.dy * ny > -neighbor.dy * ny) plate.dy = 0 else neighbor.dy = 0
                    }
                    blocked = true
                    break
                }
                continentTargets[target] = i
            }
        } while (blocked)
    }

    private fun destination(i: Int, plate: Plate): Int {
        if (plate.dx == 0 && plate.dy == 0) return i
        return worldIndex(i % width + plate.dx, i / width + plate.dy, width, height)
    }

    private fun pairIndex(a: Int, b: Int) = min(a, b) * plates.size + max(a, b)

    private fun moveCrust() {
        moved.owner.fill(-1)
        var displaced = 0
        for (i in 0 until size) {
            val slot = crust.owner[i]
            val dest = destination(i, plates[slot]!!)
            val other = moved.owner[dest]
            if (other < 0) {
                moved.copy(crust, i, dest)
                continue
            }
            val firstLand = isContinental(crust.birth[i])
            val secondLand = isContinental(moved.birth[dest])
            if (firstLand && secondLand) {
                if (crust.relief[i] > moved.relief[dest]) {
                    displacedShelf[displaced++] = continentTargets[dest]
                    moved.copy(crust, i, dest)
                    continentTargets[dest] = i
                } else displacedShelf[displaced++] = i
                continue
            }
            val sinking = sinkingSide(slot, other)
            if (firstLand || (!secondLand && when (sinking) {
                    slot -> false
                    other -> true
                    else -> crust.owner[dest] == slot
                })) {
                subductedSediment += moved.sediment[dest] + moved.sedimentary.thickness[dest]
                moved.copy(crust, i, dest)
            } else subductedSediment += crust.sediment[i] + crust.sedimentary.thickness[i]
            oceanRecycled++
        }
        for (index in 0 until displaced) {
            val source = displacedShelf[index]
            val target = destination(source, plates[crust.owner[source]]!!)
            val deposit = shelfDeposit(target, crust.owner[source])
            if (moved.owner[deposit] >= 0) {
                oceanRecycled++
                subductedSediment += moved.sediment[deposit] + moved.sedimentary.thickness[deposit]
            }
            moved.copy(crust, source, deposit)
            // Accreted material becomes part of the shelf. Carrying its old land elevation
            // into the new location would raise a row of narrow artificial peninsulas.
            moved.base[deposit] = min(-180f, moved.base[deposit])
            moved.relief[deposit] = min(moved.base[deposit], moved.relief[deposit])
            moved.deformation[deposit] = 0f
        }
        // Diverging footprints leave room for new basalt. The previous owner keeps the ridge
        // beside the same plate instead of alternating ownership along a staircase.
        for (tile in 0 until size) if (moved.owner[tile] < 0) {
            val formerOwner = crust.owner[tile]
            val plate = plates[formerOwner]!!
            // A sinking fragment has no ridge of its own. New crust in its wake joins the surrounding plate.
            var wakeOwner = formerOwner
            if (plate.sinkingUntil > millionYears) {
                for (edge in tile * 4 until tile * 4 + 4) {
                    val neighbor = crust.owner[adjacent[edge]]
                    val flank = plates[neighbor]!!
                    if (flank.sinkingUntil > millionYears) continue
                    if (flank.id == plate.slabParent) {
                        wakeOwner = neighbor
                        break
                    }
                    if (wakeOwner == formerOwner) wakeOwner = neighbor
                }
            }
            moved.owner[tile] = wakeOwner
            moved.birth[tile] = millionYears
            moved.relief[tile] = roughness(tile)
            moved.weakness[tile] = 0
            moved.deformation[tile] = 0f
            moved.sediment[tile] = 0f
            moved.lastHotspotYear[tile] = 0
            moved.sedimentary.thickness[tile] = 0f
            moved.sedimentary.meanBurialYear[tile] = 0f
            oceanCreated++
        }
        val previous = crust
        crust = moved
        moved = previous
    }

    private fun shelfDeposit(target: Int, owner: Int): Int {
        val x = target % width
        val y = target / width
        for (radius in 1..max(width, height)) {
            var best = -1
            var support = -1
            for (dy in -radius..radius) for (dx in -radius..radius) {
                if (max(abs(dx), abs(dy)) != radius) continue
                val tile = worldIndex(x + dx, y + dy, width, height)
                if (moved.owner[tile] >= 0 && isContinental(moved.birth[tile])) continue
                var neighbors = 0
                for (edge in tile * 4 until tile * 4 + 4) {
                    val neighbor = adjacent[edge]
                    if (moved.owner[neighbor] == owner && isContinental(moved.birth[neighbor])) neighbors++
                }
                if (neighbors > support) {
                    support = neighbors
                    best = tile
                }
            }
            if (best >= 0) return best
        }
        error("Continental shelf has no space to deform")
    }

    /** Remove oceanic slivers introduced by rounding motion onto the tile grid. */
    private fun smoothOceanBoundaries() {
        crust.owner.copyInto(moved.owner)
        for (i in 0 until size) {
            if (isContinental(crust.birth[i])) continue
            val start = i * 4
            val a = crust.owner[adjacent[start]]
            val b = crust.owner[adjacent[start + 1]]
            val c = crust.owner[adjacent[start + 2]]
            val d = crust.owner[adjacent[start + 3]]
            moved.owner[i] = when {
                a == b && (a == c || a == d) -> a
                c == d && (c == a || c == b) -> c
                else -> crust.owner[i]
            }
        }
        moved.owner.copyInto(crust.owner)
    }

    private fun countPlates() {
        oldOcean.fill(0)
        areas.fill(0)
        continents.fill(0)
        for (i in 0 until size) {
            val owner = crust.owner[i]
            areas[owner]++
            if (isContinental(crust.birth[i])) continents[owner]++
            else if (millionYears - crust.birth[i] >= OLD_OCEAN_AGE) oldOcean[owner]++
        }
        for (slot in plates.indices) if (areas[slot] == 0 && plates[slot] != null) {
            plates[slot] = null
            for (other in plates.indices) {
                val pair = pairIndex(slot, other)
                contactDuration[pair] = 0
                jam[pair] = 0
                polarity[pair] = -1
            }
        }
    }

    private fun resistContinentalCollisions() {
        for (a in 0 until plates.size) for (b in a + 1 until plates.size) {
            val pair = pairIndex(a, b)
            if (contact[pair] == 0) continue
            val first = plates[a] ?: continue
            val second = plates[b] ?: continue
            val nx = collisionNormalX[pair]
            val ny = collisionNormalY[pair]
            val normalLength = hypot(nx, ny)
            if (normalLength < 0.1) continue
            val east = nx / normalLength
            val south = ny / normalLength
            val closing = ((first.vx - second.vx) / xScale) * east +
                ((first.vy - second.vy) / yScale) * south
            if (closing <= 0.0) continue

            // Long-lived jamming increases resistance, but never locks the boundary.
            val resistance = 0.08 + 0.12 * jam[pair] / 60.0
            val correction = closing * resistance * 0.5
            first.vx -= correction * east * xScale
            first.vy -= correction * south * yScale
            second.vx += correction * east * xScale
            second.vy += correction * south * yScale
        }
    }

    private fun readBoundaries() {
        boundary.fill(0)
        trenchDepth.fill(0f)
        uplift.fill(0f)
        compression.fill(0f)
        contact.fill(0)
        polarityVotes.fill(0)
        slabPullX.fill(0.0)
        slabPullY.fill(0.0)
        collisionNormalX.fill(0.0)
        collisionNormalY.fill(0.0)
        for (i in 0 until size) {
            val a = crust.owner[i]
            val first = plates[a]!!
            val landA = isContinental(crust.birth[i])
            for (direction in 0..1) {
                val j = adjacent[i * 4 + direction]
                val b = crust.owner[j]
                if (a == b) continue
                val second = plates[b]!!
                // Read convergence in map coordinates, where the boundary normal is measured.
                val vx = (first.vx - second.vx) / xScale
                val vy = (first.vy - second.vy) / yScale
                // A diagonal margin crosses both kinds of grid face. Estimate its normal
                // from the same plate pair on either side of the contact.
                val acrossX = plateBoundaryGradient(crust.owner, adjacent, i, j, 0)
                val acrossY = plateBoundaryGradient(crust.owner, adjacent, i, j, 1)
                val gx = (if (direction == 0) max(2, acrossX) else acrossX) * xScale
                val gy = (if (direction == 1) max(2, acrossY) else acrossY) * yScale
                val length = sqrt(gx * gx + gy * gy)
                val nx = gx / length
                val ny = gy / length
                val normal = vx * nx + vy * ny
                val landB = isContinental(crust.birth[j])
                when {
                    normal < -0.095 -> {
                        val type = if (landA && landB) PlateBoundary.RIFT else PlateBoundary.RIDGE
                        markBoundary(i, type)
                        markBoundary(j, type)
                    }
                    normal < 0.095 -> {
                        markBoundary(i, PlateBoundary.TRANSFORM)
                        markBoundary(j, PlateBoundary.TRANSFORM)
                    }
                    landA && landB -> {
                        markBoundary(i, PlateBoundary.COLLISION)
                        markBoundary(j, PlateBoundary.COLLISION)
                        val pair = pairIndex(a, b)
                        contact[pair]++
                        val orientation = if (a < b) 1.0 else -1.0
                        collisionNormalX[pair] += nx * orientation
                        collisionNormalY[pair] += ny * orientation
                        val pressure = (normal * 720 + if (jam[pair] > 8) 180 else 0).toFloat()
                        compression[i] = max(compression[i], pressure)
                        compression[j] = max(compression[j], pressure)
                    }
                    else -> {
                        val pair = pairIndex(a, b)
                        if (!landA && !landB) {
                            val older = if (crust.birth[i] <= crust.birth[j]) a else b
                            polarityVotes[pair] += if (older == min(a, b)) 1 else -1
                        }
                        val decided = sinkingSide(a, b)
                        val firstSinks = !landA && (landB || decided == a || (decided < 0 && crust.birth[i] < crust.birth[j]))
                        val sinking = if (firstSinks) a else b
                        val upper = if (firstSinks) j else i
                        // The projection weights count a diagonal margin once over its staircase.
                        val faceWeight = if (direction == 0) nx else ny
                        val pull = (if (firstSinks) normal else -normal) * faceWeight
                        slabPullX[sinking] += nx * pull
                        slabPullY[sinking] += ny * pull
                        val trench = if (firstSinks) i else j
                        markBoundary(trench, PlateBoundary.TRENCH)
                        trenchDepth[trench] = max(trenchDepth[trench], (normal * 1900).toFloat().coerceAtMost(1700f))
                        val pressure = (normal * if (isContinental(crust.birth[upper])) 78 else 24).toFloat()
                        uplift[upper] = max(uplift[upper], pressure)
                    }
                }
            }
        }
        for (pair in polarity.indices) {
            val vote = polarityVotes[pair]
            if (abs(vote) >= 4 && (polarity[pair] < 0 || millionYears % 24 == 0)) {
                polarity[pair] = if (vote > 0) pair / plates.size else pair % plates.size
            }
        }
    }

    private fun sinkingSide(a: Int, b: Int): Int {
        val firstSinks = plates[a]!!.sinkingUntil > millionYears
        val secondSinks = plates[b]!!.sinkingUntil > millionYears
        return if (firstSinks == secondSinks) polarity[pairIndex(a, b)] else if (firstSinks) a else b
    }

    private fun markBoundary(tile: Int, type: PlateBoundary) {
        val existing = PlateBoundary.entries[boundary[tile].toInt()]
        if (existing == PlateBoundary.INTERIOR || existing == PlateBoundary.TRANSFORM || type == PlateBoundary.COLLISION) {
            boundary[tile] = type.ordinal.toByte()
        }
    }

    private fun reorganize() {
        if (millionYears % 24 == 0) reconnectPlates()
        for (a in plates.indices) for (b in a + 1 until plates.size) {
            val pair = a * plates.size + b
            contactDuration[pair] = if (contact[pair] >= max(2, min(width, height) / 50) || jam[pair] >= 12)
                contactDuration[pair] + 6 else max(0, contactDuration[pair] - 6)
        }
        val live = areas.count { it > 0 }
        val tiny = plates.indices.firstOrNull { areas[it] in 1..max(2, size / 700) && plates[it]!!.sinkingUntil <= millionYears }
        if (tiny != null && live > 2) {
            val neighbors = IntArray(plates.size)
            for (tile in 0 until size) if (crust.owner[tile] == tiny) {
                for (edge in tile * 4 until tile * 4 + 4) neighbors[crust.owner[adjacent[edge]]]++
            }
            neighbors[tiny] = 0
            join(neighbors.indices.maxBy { neighbors[it] }, tiny, false)
        } else if (live > 1) {
            val pair = contactDuration.indices.filter {
                val a = it / plates.size
                val b = it % plates.size
                val large = min(continents[a], continents[b]) >= max(8, size / 55)
                contactDuration[it] >= if (large) 48 else 24
            }.maxByOrNull { contactDuration[it] + jam[it] }
            if (pair != null) {
                val a = pair / plates.size
                val b = pair % plates.size
                if (continents[a] >= continents[b]) join(a, b, true) else join(b, a, true)
            }
        }
        val free = plates.indexOfFirst { it == null }
        val active = areas.count { it > 0 }
        val sinking = plates.count { it != null && it.sinkingUntil > millionYears }
        if (millionYears % 18 == 0 && free >= 0 && active < 16 && sinking < 2 && initiateOldSlab(free)) return
        if (free < 0 || active - sinking >= 14) return

        // An old basin can acquire a new ridge even while the continents are locked in collision.
        if (millionYears >= nextOceanRift) {
            val candidate = plates.indices.sortedByDescending { if (areas[it] > size * 0.46) areas[it] else oldOcean[it] / 2 }
                .firstOrNull { oldOcean[it] >= max(6, size / 45) && openOceanRift(it, free) }
            if (candidate != null) {
                nextOceanRift = millionYears + if (active < 9) 18 else 42
                return
            }
            nextOceanRift = millionYears + 18
        }

        val candidate = plates.indices.filter {
            val plate = plates[it]
            plate != null && millionYears >= plate.riftAfter && continents[it] >= max(8, size / 14)
        }.maxByOrNull { continents[it] } ?: return
        if (!riftContinent(candidate, free)) plates[candidate]!!.riftAfter = millionYears + 36
    }

    private fun initiateOldSlab(slot: Int): Boolean {
        // Break an old ocean patch along a weak margin. Its new plate dives under the
        // neighboring crust using the ordinary motion, subduction and spreading rules.
        var anchor = -1
        var neighbor = -1
        var best = 0f
        for (tile in 0 until size) {
            val age = millionYears - crust.birth[tile]
            if (age < 320 || isContinental(crust.birth[tile]) || crust.relief[tile] >= 2200f ||
                plates[crust.owner[tile]]!!.sinkingUntil > millionYears) continue
            for (edge in tile * 4 until tile * 4 + 4) {
                val next = adjacent[edge]
                if (plates[crust.owner[next]]!!.sinkingUntil > millionYears) continue
                val continental = isContinental(crust.birth[next])
                if (!continental && crust.birth[next] - crust.birth[tile] < 150) continue
                val adjacentPlate = crust.owner[next] != crust.owner[tile]
                val score = age + 65f * oceanRiftWeakness[tile] + if (continental || adjacentPlate) 130f else 0f
                if (score <= best) continue
                anchor = tile
                neighbor = next
                best = score
            }
        }
        if (anchor < 0) return false

        val parent = crust.owner[anchor]
        val dx = periodicDelta((neighbor % width - anchor % width).toDouble(), width.toDouble()) / xScale
        val dy = periodicDelta((neighbor / width - anchor / width).toDouble(), height.toDouble()) / yScale
        plates[slot] = newPlate(atan2(dy, dx), oceanic = true).also {
            it.sinkingUntil = millionYears + 66
            it.changeAt = it.sinkingUntil
            it.overridingPlate = plates[crust.owner[neighbor]]!!.id
            it.slabParent = plates[parent]!!.id
        }

        var tail = 1
        queue[0] = anchor
        crust.owner[anchor] = slot
        var head = 0
        val slabSize = max(1, size / 280)
        while (head < tail && tail < slabSize) {
            val tile = queue[head++]
            for (edge in tile * 4 until tile * 4 + 4) {
                val next = adjacent[edge]
                if (crust.owner[next] != parent || isContinental(crust.birth[next]) ||
                    millionYears - crust.birth[next] < 250 || crust.relief[next] >= 2200f) continue
                crust.owner[next] = slot
                queue[tail++] = next
                if (tail == slabSize) break
            }
        }
        oceanicSlabInitiations++
        countPlates()
        readBoundaries()
        return true
    }

    private fun join(keep: Int, remove: Int, collision: Boolean) {
        if (collision) {
            val substantial = max(6, size / 45)
            val receivingContinent = continents[keep]
            val joined = weldMargin(keep, remove)
            if (joined >= substantial && receivingContinent >= substantial) {
                plates[keep]!!.riftAfter = millionYears + 120
                plates[keep]!!.assemblyAfter = millionYears + 120
                continentalWelds++
            }
            if (joined > 0) welds++
        } else {
            for (tile in 0 until size) if (crust.owner[tile] == remove) crust.owner[tile] = keep
        }
        for (slot in listOf(keep, remove)) {
            plates[slot]!!.assemblyAngle = null
            for (other in plates.indices) {
                val pair = pairIndex(slot, other)
                contactDuration[pair] = 0
                jam[pair] = 0
                polarity[pair] = -1
            }
        }
        countPlates()
        readBoundaries()
    }

    /** Accrete the continental crust touching this suture. The oceanic remainder keeps moving. */
    private fun weldMargin(keep: Int, remove: Int): Int {
        var tail = 0
        for (tile in 0 until size) {
            if (crust.owner[tile] != remove || !isContinental(crust.birth[tile])) continue
            val x = tile % width
            val y = tile / width
            contact@ for (dy in -1..1) for (dx in -1..1) {
                val neighbor = worldIndex(x + dx, y + dy, width, height)
                if (crust.owner[neighbor] != keep || !isContinental(crust.birth[neighbor])) continue
                crust.weakness[tile] = 1
                crust.weakness[neighbor] = 1
                queue[tail++] = tile
                break@contact
            }
        }

        for (index in 0 until tail) crust.owner[queue[index]] = keep
        var head = 0
        while (head < tail) {
            val tile = queue[head++]
            for (edge in tile * 4 until tile * 4 + 4) {
                val neighbor = adjacent[edge]
                if (crust.owner[neighbor] != remove || !isContinental(crust.birth[neighbor])) continue
                crust.owner[neighbor] = keep
                queue[tail++] = neighbor
            }
        }

        // Keep a tile of the adjacent shelf with the joined crust. This also bridges
        // corner contacts on the grid without reassigning a distant ocean basin.
        for (index in 0 until tail) {
            val tile = queue[index]
            for (edge in tile * 4 until tile * 4 + 4) {
                val neighbor = adjacent[edge]
                if (crust.owner[neighbor] == remove && !isContinental(crust.birth[neighbor])) {
                    crust.owner[neighbor] = keep
                }
            }
        }
        return tail
    }

    /** Reassign detached fragments as connected regions, preserving their crust and age. */
    private fun reconnectPlates() {
        componentAt.fill(-1)
        val largest = arrayOfNulls<PlateComponent>(plates.size)
        val components = ArrayList<PlateComponent>()
        var tail = 0
        for (tile in 0 until size) {
            if (componentAt[tile] >= 0) continue
            val owner = crust.owner[tile]
            val start = tail
            var head = start
            val component = components.size
            queue[tail++] = tile
            componentAt[tile] = component
            while (head < tail) {
                val current = queue[head++]
                for (edge in current * 4 until current * 4 + 4) {
                    val neighbor = adjacent[edge]
                    if (componentAt[neighbor] >= 0 || crust.owner[neighbor] != owner) continue
                    componentAt[neighbor] = component
                    queue[tail++] = neighbor
                }
            }
            val region = PlateComponent(start, tail, owner)
            components += region
            if (region.size > (largest[owner]?.size ?: 0)) largest[owner] = region
        }

        val frontier = ArrayDeque<PlateComponent>()
        for (region in largest.filterNotNull()) {
            region.owner = region.original
            frontier.addLast(region)
        }
        if (frontier.size == components.size) return
        var available = 14 - frontier.size
        for (region in components.sortedByDescending { it.size }) {
            if (available <= 0 || region.size < max(8, size / 48)) break
            if (region.owner >= 0) continue
            val slot = plates.indexOfFirst { it == null }
            if (slot < 0) break
            val old = plates[region.original]!!
            plates[slot] = newPlate(old.angle + random.nextDouble(-0.9, 0.9))
            region.owner = slot
            frontier.addLast(region)
            available--
        }
        while (frontier.isNotEmpty()) {
            val region = frontier.removeFirst()
            for (index in region.start until region.end) {
                val tile = queue[index]
                crust.owner[tile] = region.owner
                for (edge in tile * 4 until tile * 4 + 4) {
                    val next = components[componentAt[adjacent[edge]]]
                    if (next.owner >= 0) continue
                    next.owner = region.owner
                    frontier.addLast(next)
                }
            }
        }
        countPlates()
        readBoundaries()
    }

    private fun openOceanRift(parent: Int, child: Int): Boolean {
        val normalSize = max(6, min(size / 11, areas[parent] / 3))
        val basinSize = min(areas[parent] / 3, (areas[parent] - continents[parent]) * 2 / 3)
        repeat(5) { attempt ->
            val wanted = if (areas[parent] > size * 0.46 && attempt < 3) max(normalSize, basinSize) else normalSize
            val start = (0 until 72).map { random.nextInt(size) }
                .filter { crust.owner[it] == parent && !isContinental(crust.birth[it]) }
                .maxByOrNull { min(380, millionYears - crust.birth[it]) } ?: return@repeat
            val direction = random.nextDouble(2 * PI)
            val u = cos(direction)
            val v = sin(direction)
            val x = start % width
            val y = start / width
            fun cost(tile: Int): Double {
                val dx = periodicDelta((tile % width - x).toDouble(), width.toDouble()) / xScale
                val dy = periodicDelta((tile / width - y).toDouble(), height.toDouble()) / yScale
                val along = dx * u + dy * v
                val across = dy * u - dx * v
                return (along * along + 2.15 * across * across) * (1.0 + 0.58 * oceanRiftWeakness[tile])
            }

            // A connected frontier grows preferentially along an irregular basin, rather than
            // stopping at a fixed number of Manhattan steps from the seed.
            marked.fill(false)
            marked[start] = true
            oceanRiftCost[start] = 0.0
            oceanRiftFrontier.clear()
            oceanRiftFrontier.add(start)
            var end = 0
            var old = 0
            while (oceanRiftFrontier.isNotEmpty() && end < wanted) {
                val tile = oceanRiftFrontier.removeMin()
                queue[end++] = tile
                if (millionYears - crust.birth[tile] >= OLD_OCEAN_AGE) old++
                for (edge in tile * 4 until tile * 4 + 4) {
                    val neighbor = adjacent[edge]
                    if (marked[neighbor] || crust.owner[neighbor] != parent || isContinental(crust.birth[neighbor])) continue
                    marked[neighbor] = true
                    oceanRiftCost[neighbor] = cost(neighbor)
                    oceanRiftFrontier.add(neighbor)
                }
            }
            if (end < wanted || old < wanted / 4) return@repeat
            val original = plates[parent]!!
            val turn = random.nextDouble(0.95, PI)
            val angle = original.angle + if (random.nextBoolean()) turn else -turn
            plates[child] = newPlate(angle, oceanic = true)
            for (index in 0 until end) crust.owner[queue[index]] = child
            rifts++
            countPlates()
            readBoundaries()
            return true
        }
        return false
    }

    private fun riftContinent(parent: Int, child: Int): Boolean {
        val rift = findContinentalRift(parent, fallback = false)
            ?: findContinentalRift(parent, fallback = true)
            ?: return false

        val angle = if (rift.axis == 0) 0.0 else PI / 2
        val retained = plates[parent]!!
        retained.angle = angle + PI
        retained.target = retained.angle
        setHeadingVelocity(retained)
        retained.changeAt = millionYears + CONTINENTAL_RIFT_SPREADING_YEARS
        retained.riftAfter = millionYears + 720
        retained.spreadingUntil = millionYears + CONTINENTAL_RIFT_SPREADING_YEARS
        retained.assemblyAfter = millionYears + 175
        retained.assemblyAngle = null
        plates[child] = newPlate(angle).also {
            it.changeAt = millionYears + CONTINENTAL_RIFT_SPREADING_YEARS
            it.riftAfter = millionYears + 720
            it.spreadingUntil = millionYears + CONTINENTAL_RIFT_SPREADING_YEARS
            it.assemblyAfter = millionYears + 175
            retained.riftPartner = if (rift.wrappedContacts > 0) it.id else -1
            it.riftPartner = if (rift.wrappedContacts > 0) retained.id else -1
        }
        val neckWidth = max(2, (8 * min(xScale, yScale)).roundToInt())
        for (tile in 0 until size) if (crust.owner[tile] == parent) {
            val offset = riftOffset(tile, rift)
            if (offset >= rift.split) crust.owner[tile] = child
            val distance = abs(offset + 0.5f - rift.split)
            if (distance < neckWidth && isContinental(crust.birth[tile])) {
                val stretch = 1f - distance / neckWidth
                val thinning = 380f * stretch * stretch
                crust.deformation[tile] = max(-520f, crust.deformation[tile] - thinning)
                crust.relief[tile] -= thinning
                if (distance < 1f) crust.weakness[tile] = 1
            }
        }
        continentalRifts++
        rifts++
        countPlates()
        readBoundaries()
        return true
    }

    private fun findContinentalRift(parent: Int, fallback: Boolean): Rift? {
        val candidates = (0..1).flatMap { axis ->
            (0..2).flatMap { profile -> riftCandidates(parent, axis, profile, fallback) }
        }.sortedWith(compareBy<Rift> { it.wrappedContacts > 0 }.thenBy { it.cost })
        return candidates.firstOrNull { splitsTwoLandmasses(parent, it, 92) }
            ?: candidates.firstOrNull { splitsTwoLandmasses(parent, it, 70) }
    }

    private fun riftCandidates(parent: Int, axis: Int, profile: Int, fallback: Boolean): List<Rift> {
        val period = if (axis == 0) width else height
        val crossPeriod = if (axis == 0) height else width
        val salt = seed xor (millionYears * 997 + profile * 0x45d9)
        val phase = (salt and 1023) * (2 * PI / 1024)
        val lateral = ((salt ushr 10) and 255) / 256.0
        val warp = IntArray(crossPeriod) {
            val fraction = it.toDouble() / crossPeriod
            if (fallback) {
                val angle = 2 * PI * fraction + (seed % 360) * PI / 180 + millionYears * 0.008 + profile * 2.09
                (period * (0.11 * sin(angle) + 0.037 * sin(2 * angle + profile) + 0.018 * cos(4 * angle))).roundToInt()
            } else {
                val x = (if (axis == 0) lateral else fraction) * REFERENCE_WIDTH
                val y = (if (axis == 0) fraction else lateral) * REFERENCE_HEIGHT
                val regional = terrainNoise.periodic(x, y, salt, 2, 54.0)
                val bays = terrainNoise.periodic(x, y, salt xor 0x1821, 2, 13.0)
                val bend = sin(2 * PI * fraction + phase)
                (period * (0.12 * bend + 0.14 * regional + 0.022 * bays)).roundToInt()
            }
        }
        val area = IntArray(period)
        val land = IntArray(period)
        val crossings = IntArray(period)
        val dryCrossings = IntArray(period)
        val resistance = DoubleArray(period)
        for (tile in 0 until size) if (crust.owner[tile] == parent) {
            val across = if (axis == 0) tile / width else tile % width
            val along = if (axis == 0) tile % width else tile / width
            val coordinate = along + warp[across]
            val bin = wrapIndex(coordinate, period)
            val continental = isContinental(crust.birth[tile])
            area[bin]++
            if (continental) land[bin]++
            for (direction in 0..1) {
                val neighbor = adjacent[tile * 4 + direction]
                if (crust.owner[neighbor] != parent) continue
                val delta = if (direction == axis) 1 else warp[(across + 1) % crossPeriod] - warp[across]
                val crossesLand = continental && isContinental(crust.birth[neighbor])
                val weak = crust.weakness[tile] != 0.toByte() || crust.weakness[neighbor] != 0.toByte()
                for (edge in min(coordinate, coordinate + delta) + 1..max(coordinate, coordinate + delta)) {
                    val index = wrapIndex(edge, period)
                    if (crossesLand) {
                        crossings[index]++
                        if (min(crust.base[tile], crust.base[neighbor]) >= 220f) dryCrossings[index]++
                        resistance[index] += if (weak) 2.0 else
                            7.0 + (max(0f, crust.base[tile]) + max(0f, crust.base[neighbor])) / 250.0
                    } else resistance[index] += 0.4
                }
            }
        }
        val bestAtCut = arrayOfNulls<Rift>(period)
        val minWidth = max(2, min(width, height) / 20)
        val minArea = max(2, size / 36)
        val minContinent = continents[parent] / 3
        // Prefer open water at the wrapped end. A thin underwater shelf can shorten there.
        for (seam in 0 until period) {
            if (crossings[seam] > max(4, min(width, height) / 4)) continue
            val coast = land[seam] + land[wrapIndex(seam - 1, period)]
            var areaA = 0
            var landA = 0
            for (offset in 1 until period) {
                val edge = (seam + offset) % period
                val before = wrapIndex(edge - 1, period)
                areaA += area[before]
                landA += land[before]
                if (crossings[edge] < minWidth || min(areaA, areas[parent] - areaA) < minArea ||
                    min(landA, continents[parent] - landA) < minContinent) continue
                val cost = resistance[edge] + resistance[seam] + crossings[seam] * 22 + dryCrossings[seam] * 12 + coast * 1.3 +
                    abs(2 * landA - continents[parent]) * 0.035
                val best = bestAtCut[edge]
                if (best == null || (crossings[seam] == 0 && best.wrappedContacts > 0) ||
                    ((crossings[seam] > 0) == (best.wrappedContacts > 0) && cost < best.cost)) {
                    bestAtCut[edge] = Rift(axis, warp, seam, offset, crossings[seam], cost)
                }
            }
        }
        return bestAtCut.filterNotNull().sortedWith(compareBy<Rift> { it.wrappedContacts > 0 }.thenBy { it.cost }).take(4)
    }

    private fun splitsTwoLandmasses(parent: Int, rift: Rift, coherentPercent: Int): Boolean {
        val side = ByteArray(size)
        val totals = IntArray(3)
        val largest = IntArray(3)
        val fragments = IntArray(3)
        for (tile in 0 until size) if (crust.owner[tile] == parent && isContinental(crust.birth[tile])) {
            val bank = if (riftOffset(tile, rift) < rift.split) 1 else 2
            side[tile] = bank.toByte()
            totals[bank]++
        }
        for (tile in 0 until size) {
            val bank = side[tile]
            if (bank == 0.toByte()) continue
            var head = 0
            var end = 1
            queue[0] = tile
            side[tile] = 0
            while (head < end) {
                val next = queue[head++]
                for (edge in next * 4 until next * 4 + 4) {
                    val neighbor = adjacent[edge]
                    if (side[neighbor] == bank) {
                        side[neighbor] = 0
                        queue[end++] = neighbor
                    }
                }
            }
            largest[bank.toInt()] = max(largest[bank.toInt()], end)
            if (end <= max(2, size / 1700)) fragments[bank.toInt()] += end
        }
        // A rift should create two substantial bodies with few loose pieces.
        return (1..2).all {
            largest[it] * 100 >= totals[it] * coherentPercent && fragments[it] * 100 <= totals[it] * 5
        }
    }

    private fun riftOffset(tile: Int, rift: Rift): Int = if (rift.axis == 0)
        wrapIndex(tile % width + rift.warp[tile / width] - rift.seam, width)
    else wrapIndex(tile / width + rift.warp[tile % width] - rift.seam, height)

    fun snapshot(): TectonicSnapshot {
        val ids = IntArray(size) { plates[crust.owner[it]]!!.id }
        val surface = solidSurface()
        val waterline = seaLevelFor(surface)
        for (tile in surface.indices) surface[tile] -= waterline
        settleShorelines(surface)
        // Smoothing the shore relocates the boundary slightly. Balance the final water volume.
        val correction = seaLevelFor(surface)
        for (tile in surface.indices) surface[tile] -= correction
        return TectonicSnapshot(millionYears, areas.count { it > 0 }, continentalWelds, waterline + correction,
            width, height, ids, crust.birth.copyOf(), surface, marineTiles(surface),
            crust.sediment.copyOf(), crust.sedimentary.thickness.copyOf(),
            crust.sedimentary.meanBurialYear.copyOf(), boundary.copyOf(), crust.lastHotspotYear.copyOf(),
            plates.filterNotNull().associate { it.id to PlateDrift(it.vx, it.vy) })
    }

    private fun marineTiles(surface: FloatArray, waterline: Float = 0f): BooleanArray {
        val marine = BooleanArray(size)
        var deepest = 0
        var tail = 0
        for (tile in surface.indices) {
            if (surface[tile] < surface[deepest]) deepest = tile
            // Separate deep ocean basins can survive the closing of a continental strait.
            if (surface[tile] < waterline + MARINE_BASIN_DEPTH && !isContinental(crust.birth[tile])) {
                marine[tile] = true
                queue[tail++] = tile
            }
        }
        if (tail == 0 && surface[deepest] < waterline) {
            marine[deepest] = true
            queue[tail++] = deepest
        }
        var head = 0
        while (head < tail) {
            val tile = queue[head++]
            val edge = tile * 4
            val north = adjacent[edge + 3] * 4
            val south = adjacent[edge + 1] * 4
            for (direction in 0..7) {
                val neighbor = when (direction) {
                    4 -> adjacent[north]
                    5 -> adjacent[north + 2]
                    6 -> adjacent[south]
                    7 -> adjacent[south + 2]
                    else -> adjacent[edge + direction]
                }
                if (marine[neighbor] || surface[neighbor] >= waterline) continue
                marine[neighbor] = true
                queue[tail++] = neighbor
            }
        }
        return marine
    }

    private fun solidSurface(): FloatArray {
        val surface = FloatArray(size) { tile ->
            if (isContinental(crust.birth[tile])) {
                val relief = crust.relief[tile]
                // Folded rock makes peaks and valleys within a raised belt, and travels with the plate.
                relief + crust.rockTexture[tile] * (relief - 900f).coerceIn(0f, 2100f) * 0.36f
            } else {
                coolingElevation(tile) + crust.relief[tile]
            }
        }
        for (tile in surface.indices) {
            if (isContinental(crust.birth[tile])) continue
            val start = tile * 4
            val east = adjacent[start]
            val south = adjacent[start + 1]
            val west = adjacent[start + 2]
            val north = adjacent[start + 3]
            // Flexure creates a trough across the margin instead of a one-cell depth step.
            val orthogonal = trenchDepth[east] + trenchDepth[south] + trenchDepth[west] + trenchDepth[north]
            val diagonal = trenchDepth[adjacent[north * 4]] + trenchDepth[adjacent[north * 4 + 2]] +
                trenchDepth[adjacent[south * 4]] + trenchDepth[adjacent[south * 4 + 2]]
            surface[tile] -= 0.34f * trenchDepth[tile] + 0.115f * orthogonal + 0.05f * diagonal
            // Submarine deposits grade into the surrounding seabed along with the basement relief.
            surface[tile] += sedimentCover(tile)
        }
        shapeSeafloor(surface)
        for (tile in surface.indices) if (isContinental(crust.birth[tile])) surface[tile] += sedimentCover(tile)
        return surface
    }

    private fun sedimentCover(tile: Int) = crust.sediment[tile] * SEDIMENT_SURFACE_FRACTION +
        sedimentaryRelief(crust.sedimentary.thickness[tile])

    private fun coolingElevation(tile: Int): Float = oceanCoolingDepth[(millionYears - crust.birth[tile]).coerceAtMost(oceanCoolingDepth.lastIndex)]

    /** Raised or subsided basins displace water. Each tile has the same area. */
    private fun seaLevelFor(surface: FloatArray): Float {
        if (oceanVolume == 0.0) return min(0f, surface.min())
        // Start with every tile submerged. The volume is piecewise linear with a slope
        // given by the number of submerged tiles, so each step approaches from above.
        var level = surface.max().toDouble() + max(0.001, oceanVolume / size)
        repeat(30) {
            var volume = 0.0
            var submerged = 0
            for (elevation in surface) if (elevation < level) {
                volume += level - elevation
                submerged++
            }
            val correction = (volume - oceanVolume) / submerged
            level -= correction
            if (abs(correction) < 0.001) return level.toFloat()
        }
        return level.toFloat()
    }

    private fun settleShorelines(surface: FloatArray) {
        // Low shores exchange sediment across a tile-width of coast. Preserve steep terrain
        // and through-channels, including diagonal channels with a substantial bed.
        repeat(2) {
            for (tile in 0 until size) {
                val height = surface[tile]
                nextRelief[tile] = height
                if (height > 430f) continue
                val edge = tile * 4
                val east = adjacent[edge]
                val south = adjacent[edge + 1]
                val west = adjacent[edge + 2]
                val north = adjacent[edge + 3]
                val land = height >= 0f
                val e = (surface[east] >= 0f) == land
                val s = (surface[south] >= 0f) == land
                val w = (surface[west] >= 0f) == land
                val n = (surface[north] >= 0f) == land
                if (e && w || n && s) continue

                val ne = surface[adjacent[north * 4]]
                val nw = surface[adjacent[north * 4 + 2]]
                val se = surface[adjacent[south * 4]]
                val sw = surface[adjacent[south * 4 + 2]]
                if (height < -180f && ((ne < -180f && sw < -180f) || (nw < -180f && se < -180f))) continue
                if (height < -430f) {
                    // A single ocean cell enclosed by dry land is a depression in its shelf.
                    if (!e && !s && !w && !n && ne >= 0f && nw >= 0f && se >= 0f && sw >= 0f) {
                        nextRelief[tile] = 0f
                    }
                    continue
                }
                val orthogonal = surface[east].coerceIn(-320f, 320f) + surface[south].coerceIn(-320f, 320f) +
                    surface[west].coerceIn(-320f, 320f) + surface[north].coerceIn(-320f, 320f)
                val diagonal = ne.coerceIn(-320f, 320f) + nw.coerceIn(-320f, 320f) +
                    se.coerceIn(-320f, 320f) + sw.coerceIn(-320f, 320f)
                nextRelief[tile] = height * 0.22f + (2 * orthogonal + diagonal) * 0.065f
            }
            nextRelief.copyInto(surface)
        }
    }

    private fun shapeSeafloor(surface: FloatArray) {
        // Diffuse the influence of the continental shelf separately from seafloor relief.
        // Taking the highest neighbor used to imprint straight terraces at fixed depths.
        var shelf = shelfInfluence
        var nextShelf = nextShelfInfluence
        for (tile in 0 until size) {
            shelf[tile] = if (isContinental(crust.birth[tile])) {
                0.7f + 0.3f * ((surface[tile] + 1200f) / 1200f).coerceIn(0f, 1f)
            } else 0f
        }
        repeat(5) {
            for (tile in 0 until size) {
                val elevation = surface[tile]
                nextRelief[tile] = elevation
                nextShelf[tile] = shelf[tile]
                if (isContinental(crust.birth[tile])) continue
                val start = tile * 4
                val south = adjacent[start + 1]
                val north = adjacent[start + 3]
                var slope = 0f
                var influence = 0.04f * shelf[tile]
                val deep = elevation < SHELF_DEPTH
                for (edge in start until start + 4) {
                    val neighbor = adjacent[edge]
                    influence += 0.16f * shelf[neighbor]
                    if (deep && surface[neighbor] < SHELF_DEPTH && !isContinental(crust.birth[neighbor])) {
                        slope += (surface[neighbor] - elevation) * 0.13f
                    }
                }
                for (corner in 0..3) {
                    val row = if (corner < 2) north else south
                    val neighbor = adjacent[row * 4 + (corner % 2) * 2]
                    influence += 0.08f * shelf[neighbor]
                    if (deep && surface[neighbor] < SHELF_DEPTH && !isContinental(crust.birth[neighbor])) {
                        slope += (surface[neighbor] - elevation) * 0.045f
                    }
                }
                nextRelief[tile] = elevation + slope
                nextShelf[tile] = influence
            }
            nextRelief.copyInto(surface)
            val previousShelf = shelf
            shelf = nextShelf
            nextShelf = previousShelf
        }
        for (tile in 0 until size) {
            val influence = shelf[tile]
            if (surface[tile] >= SHELF_DEPTH || influence <= 0f || isContinental(crust.birth[tile])) continue
            val weight = sqrt(influence) * (1.18f - 0.18f * influence)
            surface[tile] += (SHELF_DEPTH - surface[tile]) * weight
        }
        // Blend the steepest steps that remain at the shelf break.
        repeat(2) {
            for (tile in surface.indices) {
                val depth = surface[tile]
                nextRelief[tile] = depth
                if (shelf[tile] <= 0f || depth >= 0f || isContinental(crust.birth[tile])) continue
                var slope = 0f
                for (edge in tile * 4 until tile * 4 + 4) {
                    val neighbor = adjacent[edge]
                    val change = min(-100f, surface[neighbor]) - depth
                    slope += change - change.coerceIn(-780f, 780f)
                }
                nextRelief[tile] += 0.23f * slope
            }
            nextRelief.copyInto(surface)
        }
    }

    private fun distanceSquared(a: Int, b: Int): Int {
        val dx = abs(a % width - b % width)
        val dy = abs(a / width - b / width)
        val x = min(dx, width - dx)
        val y = min(dy, height - dy)
        return x * x + y * y
    }

    private fun roughness(tile: Int): Float {
        val hash = ((tile xor (millionYears * 0x1f123bb5)) * 0x45d9f3b).rotateLeft(13) * 0x45d9f3b
        return ((hash ushr 24) - 128) * 1.25f
    }

    private fun isContinental(birth: Int) = birth < -CONTINENT_EPOCH
}

/** Sobel derivative of the two contacting owners, summed on both sides of a raster face. */
internal fun plateBoundaryGradient(owners: IntArray, adjacent: IntArray, first: Int, second: Int, axis: Int): Int {
    val a = owners[first]
    val b = owners[second]
    val tangent = 1 - axis
    fun side(tile: Int) = when (owners[tile]) {
        a -> -1
        b -> 1
        else -> 0
    }
    fun strip(tile: Int): Int {
        val start = tile * 4
        return 2 * side(tile) + side(adjacent[start + tangent]) + side(adjacent[start + tangent + 2])
    }
    return strip(adjacent[first * 4 + axis]) - strip(adjacent[first * 4 + axis + 2]) +
        strip(adjacent[second * 4 + axis]) - strip(adjacent[second * 4 + axis + 2])
}
