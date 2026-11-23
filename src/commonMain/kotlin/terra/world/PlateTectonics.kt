package terra.world

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.sin
import kotlin.math.sqrt
import kotlin.random.Random

/** Rigid plate drift with deformation and renewal where material meets or separates. */
internal class PlateTectonics(
    private val world: World,
    initialOwners: IntArray? = null,
    initialDrifts: List<Drift>? = null
) {
    internal data class Drift(val x: Double, val y: Double)
    private class Plate(var drive: Drift, var reorganized: Int) {
        var drift = drive
        var pullX = 0.0
        var pullY = 0.0
        var pushX = 0.0
        var pushY = 0.0
        var retreatX = 0.0
        var retreatY = 0.0
        var mantleX = 0.0
        var mantleY = 0.0
        var oceanAge = OceanFloor.OLD_AGE.toDouble()
        var reactionX = 0.0
        var reactionY = 0.0
        var stressXX = 0.0
        var stressXY = 0.0
        var stressYY = 0.0
        var extension = 0
        var x = 0.0
        var y = 0.0
        var strain = 0.0
        var rift: Rift? = null

        fun stress(facing: Drift, force: Double) {
            stressXX += force * facing.x * facing.x
            stressXY += force * facing.x * facing.y
            stressYY += force * facing.y * facing.y
        }
    }
    private class Rift(val episode: Int, var x: Double, var y: Double, val normal: Drift, val cut: Double) {
        var awaitingSplit = false
    }

    private class Grid(count: Int) {
        val owner = IntArray(count)
        val material = LongArray(count) { it.toLong() }
        val continent = BooleanArray(count)
        val elevation = DoubleArray(count)
        val bend = DoubleArray(count)
        val volcanicLoad = DoubleArray(count)
        val arcThickness = DoubleArray(count)
        val riftHeat = DoubleArray(count)
        val crustalRelief = DoubleArray(count)
        val born = IntArray(count) { -OceanFloor.OLD_AGE }
        val weakness = DoubleArray(count)
        val riftEpisode = IntArray(count)
        val riftDistance = DoubleArray(count)
        val trees = DoubleArray(count)
        val grass = DoubleArray(count)

        fun copyTile(from: Grid, source: Int, target: Int) {
            owner[target] = from.owner[source]
            material[target] = from.material[source]
            continent[target] = from.continent[source]
            elevation[target] = from.elevation[source]
            bend[target] = from.bend[source]
            volcanicLoad[target] = from.volcanicLoad[source]
            arcThickness[target] = from.arcThickness[source]
            riftHeat[target] = from.riftHeat[source]
            crustalRelief[target] = from.crustalRelief[source]
            born[target] = from.born[source]
            weakness[target] = from.weakness[source]
            riftEpisode[target] = from.riftEpisode[source]
            riftDistance[target] = from.riftDistance[source]
            trees[target] = from.trees[source]
            grass[target] = from.grass[source]
        }
    }
    private data class Contact(val first: Int, val second: Int)
    private class Subduction(val upper: Int, val started: Int, var lastSeen: Int = started)
    private class RidgeShare(var owner: Int, var step: Int)
    private class RidgeActivity(var quiet: Int = 0, var compressed: Int = 0, var span: Double = 0.0)
    private data class Accretion(val plate: Int, val convergence: Double)
    private class Compression {
        var sum = 0.0
        var closingEdges = 0
        val edges = ArrayList<Int>()
        var x = 0.0
        var y = 0.0
    }

    internal class Collision {
        var shortening = 0.0
            private set
        var loading = 0.0
        var normalX = 0.0
        var normalY = 0.0
        private var duration = 0
        var lastSeen = 0

        val canWeld get() = duration >= 85 && shortening >= 16.0

        fun interrupt(myr: Int) {
            duration = (duration - myr).coerceAtLeast(0)
        }

        fun recordFront(sutureRate: Double?) {
            // A connected suture can mature during a pause without gaining shortening.
            if (sutureRate != null) {
                duration++
                shortening += sutureRate
            } else {
                interrupt(1)
                shortening *= 0.985
            }
        }
    }

    private val width = world.width
    private val height = world.height
    private val count = width * height
    private val sx = width / TerrainGenerator.REFERENCE_WIDTH
    private val sy = height / TerrainGenerator.REFERENCE_HEIGHT
    private val sea = world.seaLevel
    private val topology = PlateTopology(width, height)
    private val riftNeighborLimit = 2 * maxOf(1 / sx, 1 / sy) + 16
    private val riftGeometry = RiftGeometry(topology, riftNeighborLimit)
    private var nextRift = 1
    private val relief = DoubleArray(count)
    private val riftShape = DoubleArray(count)
    private val magmaSupply = DoubleArray(count)
    private val hotspotFlux = if (initialOwners == null) seedHotspots() else DoubleArray(count)
    private val mantleFlow = if (initialDrifts == null) seedMantleFlow() else null
    private val weathering = TerrainWeathering(world, relief, topology)
    private val random = Random(world.seed xor 0x719c3)
    private val plates = linkedMapOf<Int, Plate>()
    private val minPlates = minOf(4, count)
    private val maxPlates = minOf(8, count)
    private var nextPlate = 0
    private var nextMaterial = count.toLong()
    private var grid = Grid(count)
    private var next = Grid(count)
    private val donors = IntArray(count)
    private val destinations = IntArray(count)
    private val blockedCrust = IntArray(count) { -1 }
    private val queue = IntArray(count)
    private val collisionEdges = BooleanArray(2 * count)
    private val collisionRates = DoubleArray(2 * count)
    private val collisionX = DoubleArray(2 * count)
    private val collisionY = DoubleArray(2 * count)
    private val compression = mutableMapOf<Contact, Collision>()
    private val subduction = mutableMapOf<Contact, Subduction>()
    private val normalMotion = mutableSetOf<Contact>()
    private val ridgeShares = mutableMapOf<Contact, RidgeShare>()
    private val ridgeActivity = mutableMapOf<Contact, RidgeActivity>()
    private val smoothedOwners = IntArray(count)
    private val disturbed = BooleanArray(count)
    private val uplift = DoubleArray(count)
    private val stretching = DoubleArray(count)
    private data class RiftOffset(val x: Int, val y: Int, val taper: Double)
    private val riftShoulder = buildList {
        for (y in -ceil(5 * sy).toInt()..ceil(5 * sy).toInt()) {
            for (x in -ceil(5 * sx).toInt()..ceil(5 * sx).toInt()) {
                val taper = 1 - hypot(x / sx, y / sy) / 5
                if (taper > 0) add(RiftOffset(x, y, taper * taper))
            }
        }
    }
    private val volcanic = DoubleArray(count)
    private val trenches = TrenchRelief(width, height, sx, sy)
    private val surface = DoubleArray(count)
    private var spread = DoubleArray(count)
    private var scratch = DoubleArray(count)
    private var tick = 0

    var effectiveYears = 0.0
        private set
    var welds = 0
        private set
    var fractures = 0
        private set
    var ridgeCaptures = 0
        private set

    init {
        val noise = TerrainNoise(world.settings)
        for (i in 0 until count) {
            val z = world[i % width, i / width].elevation
            grid.elevation[i] = z
            grid.continent[i] = z >= sea - 0.065
            val x = (i % width) / sx
            val y = (i / width) / sy
            relief[i] = noise.periodic(x, y, world.seed xor 0x159a, 2, 13.0)
            riftShape[i] = 12 * noise.periodic(x, y, world.seed xor 0x719c3, 1, 35.0)
            val fertility = ((noise.periodic(x, y, world.seed xor 0x58831, 2, 8.0) + 0.15) / 0.52).coerceIn(0.0, 1.0)
            magmaSupply[i] = 0.07 + 0.93 * fertility * fertility * (3.0 - 2.0 * fertility)
        }
        val number = initialDrifts?.size ?: minOf(6, count)
        repeat(number) { id ->
            val angle = random.nextDouble(2 * PI)
            val speed = random.nextDouble(0.16, 0.34)
            plates[nextPlate++] = Plate(initialDrifts?.get(id) ?: Drift(cos(angle) * speed, sin(angle) * speed), 0)
        }
        if (initialOwners != null) {
            initialOwners.copyInto(grid.owner)
        } else {
            seedPlates(number, noise)
            seedOceanAges()
        }
        publish()
    }

    private fun seedPlates(number: Int, noise: TerrainNoise) {
        val sites = mutableListOf(random.nextInt(count))
        while (sites.size < number) {
            sites += (0 until count).maxBy { i -> sites.minOf { distance(i, it) } }
        }
        for (i in 0 until count) {
            val x = i % width / sx
            val y = i / width / sy
            val dx = 19 * noise.periodic(x, y, world.seed xor 0x465c, 2, 40.0)
            val dy = 19 * noise.periodic(x, y, world.seed xor 0x2c82, 2, 40.0)
            grid.owner[i] = sites.indices.minBy { id -> distance(i, sites[id], dx, dy) }
        }
        for ((id, i) in sites.withIndex()) grid.owner[i] = id
    }

    private fun seedMantleFlow(): Pair<DoubleArray, DoubleArray> {
        val noise = TerrainNoise(world.settings)
        val potential = DoubleArray(count) { i ->
            noise.periodic((i % width) / sx, (i / width) / sy, world.seed xor 0x50a7d, 1, 65.0)
        }
        val flowX = DoubleArray(count)
        val flowY = DoubleArray(count)
        for (i in 0 until count) {
            // Follow broad, wrapped circulation cells rather than a clock.
            val x = 12 * sy * (potential[topology.south[i]] - potential[topology.north[i]])
            val y = 12 * sx * (potential[topology.west[i]] - potential[topology.east[i]])
            val scale = 0.22 / maxOf(0.22, hypot(x, y))
            flowX[i] = x * scale
            flowY[i] = y * scale
        }
        return flowX to flowY
    }

    private fun seedHotspots(): DoubleArray {
        val random = Random(world.seed xor 0x63d81)
        val centers = ArrayList<Int>(3)
        repeat(96) {
            if (centers.size < 3) {
                val tile = random.nextInt(count)
                if (world[tile % width, tile / width].elevation < sea - 0.09 &&
                    centers.none { distance(it, tile) < 52 * 52 }) centers += tile
            }
        }
        return DoubleArray(count) { tile ->
            centers.maxOfOrNull { center ->
                val falloff = (1 - sqrt(distance(center, tile)) / 4.5).coerceAtLeast(0.0)
                0.66 * falloff * (2 - falloff)
            } ?: 0.0
        }
    }

    private fun seedOceanAges() {
        val ages = IntArray(count) { OceanFloor.OLD_AGE }
        val bands = Array(OceanFloor.OLD_AGE) { ArrayDeque<Int>() }
        val xCost = ceil(1 / (0.20 * sx)).toInt()
        val yCost = ceil(1 / (0.20 * sy)).toInt()
        val diagonalCost = ceil(hypot(1 / sx, 1 / sy) / 0.20).toInt()
        fun seed(i: Int, j: Int, horizontal: Boolean) {
            if (grid.continent[i] || grid.continent[j] || !spreading(i, j, horizontal)) return
            for (tile in intArrayOf(i, j)) if (ages[tile] != 12) {
                ages[tile] = 12
                bands[12].addLast(tile)
            }
        }
        for (i in 0 until count) {
            seed(i, topology.east[i], true)
            seed(i, topology.south[i], false)
        }
        for ((age, band) in bands.withIndex()) while (band.isNotEmpty()) {
            val i = band.removeFirst()
            if (ages[i] != age) continue
            fun visit(j: Int, cost: Int) {
                val next = age + cost
                if (next >= ages[j] || grid.continent[j] || grid.owner[j] != grid.owner[i]) return
                ages[j] = next
                bands[next].addLast(j)
            }
            visit(topology.east[i], xCost)
            visit(topology.west[i], xCost)
            visit(topology.north[i], yCost)
            visit(topology.south[i], yCost)
            visit(topology.north[topology.east[i]], diagonalCost)
            visit(topology.south[topology.east[i]], diagonalCost)
            visit(topology.north[topology.west[i]], diagonalCost)
            visit(topology.south[topology.west[i]], diagonalCost)
        }
        val oceanAreas = IntArray(nextPlate)
        val totalAge = DoubleArray(nextPlate)
        for (i in 0 until count) if (!grid.continent[i]) {
            val id = grid.owner[i]
            oceanAreas[id]++
            totalAge[id] += ages[i].toDouble()
            grid.born[i] = -ages[i]
            val room = (sea - 0.085 - grid.elevation[i]).coerceAtLeast(0.0)
            grid.elevation[i] += minOf(room, OceanFloor.warmth(ages[i]))
        }
        for ((id, plate) in plates) plate.oceanAge = totalAge[id] / oceanAreas[id].coerceAtLeast(1)
        world.seedBathymetry(grid.elevation)
    }

    private fun distance(a: Int, b: Int, dx: Double = 0.0, dy: Double = 0.0): Double {
        val x = periodicDelta((a % width - b % width) / sx + dx, TerrainGenerator.REFERENCE_WIDTH)
        val y = periodicDelta((a / width - b / width) / sy + dy, TerrainGenerator.REFERENCE_HEIGHT)
        return x * x + y * y
    }

    fun advance(years: Double, rain: DoubleArray) {
        effectiveYears += years
        val target = (effectiveYears / 1_000_000).toInt()
        if (tick >= target) return
        world.copyVegetation(grid.trees, grid.grass)
        while (tick < target) {
            tick++
            move()
            deform()
            if (tick % 10 == 0) fracture()
            for (i in 0 until count) surface[i] = grid.elevation[i] + grid.bend[i]
            if (world.settings.erosionStrength > 0.0) {
                weathering.apply(surface, 0.45, rain)
                for (i in 0 until count) grid.elevation[i] = surface[i] - grid.bend[i]
            }
            for (i in 0 until count) if (surface[i] < sea) {
                grid.trees[i] = 0.0
                grid.grass[i] = 0.0
            }
        }
        publish()
        world.applyGeography(surface, grid.trees, grid.grass)
    }

    private fun move() {
        val dx = IntArray(nextPlate)
        val dy = IntArray(nextPlate)
        for ((id, plate) in plates) {
            plate.x += (plate.drift.x - plate.reactionX) * sx
            plate.y += (plate.drift.y - plate.reactionY) * sy
            dx[id] = tileStep(plate.x)
            dy[id] = tileStep(plate.y)
            plate.x -= dx[id]
            plate.y -= dy[id]
        }
        if (dx.all { it == 0 } && dy.all { it == 0 }) return
        val areas = IntArray(nextPlate)
        val held = BooleanArray(nextPlate)
        val minimum = minOf(minPlates, plates.size)
        while (true) {
            if (!placeDonors(dx, dy)) return
            held.fill(false)
            areas.fill(0)
            recoverBlockedCrust(held)
            for ((tile, from) in donors.withIndex()) if (from >= 0) {
                val owner = grid.owner[from]
                areas[owner]++
                if (from != tile) held[owner] = false
            }
            if (plates.keys.count { areas[it] > 0 } >= minimum) break

            // Hold the last remnant and the motions overrunning it. The rest of
            // the map can still move while this contact waits for a plate split.
            val remnant = grid.owner.firstOrNull { areas[it] == 0 } ?: return
            dx[remnant] = 0
            dy[remnant] = 0
            for (i in 0 until count) if (grid.owner[i] == remnant) {
                val claimant = donors[destinations[i]]
                if (claimant >= 0) {
                    val neighbor = grid.owner[claimant]
                    dx[neighbor] = 0
                    dy[neighbor] = 0
                }
            }
            if (dx.all { it == 0 } && dy.all { it == 0 }) return
        }
        for ((id, plate) in plates) if (held[id]) {
            // Save an entirely blocked step so both axes can advance together.
            plate.x = (plate.x + dx[id]).coerceIn(-2.0, 2.0)
            plate.y = (plate.y + dy[id]).coerceIn(-2.0, 2.0)
        }

        var tail = 0
        for (i in 0 until count) {
            if (donors[i] >= 0) {
                next.copyTile(grid, donors[i], i)
                queue[tail++] = i
            } else {
                next.owner[i] = -1
            }
        }
        // Evaluate the whole gap against the same footprint, independent of scan order.
        val votes = IntArray(nextPlate)
        for (i in 0 until count) if (donors[i] < 0) {
            votes.fill(0)
            var continentalNeighbors = 0
            var oldOcean = -1
            var oldDistance = 3
            for (oy in -1..1) for (ox in -1..1) if (ox != 0 || oy != 0) {
                val j = worldIndex(i % width + ox, i / width + oy, width, height)
                val from = donors[j]
                if (from < 0) continue
                votes[grid.owner[from]] += if (ox == 0 || oy == 0) 2 else 1
                if (grid.continent[from]) {
                    continentalNeighbors++
                } else if (ox * ox + oy * oy < oldDistance) {
                    oldOcean = from
                    oldDistance = ox * ox + oy * oy
                }
            }
            val previous = grid.owner[i]
            var supported = votes.indices.maxBy { votes[it] * 2 + if (it == previous) 1 else 0 }
            if (votes[supported] > 0) {
                val fresh = nearSpreading(i)
                if (fresh && continentalNeighbors == 0) {
                    supported = shareRidge(supported, votes, donors[topology.west[i]], donors[topology.east[i]])
                    supported = shareRidge(supported, votes, donors[topology.north[i]], donors[topology.south[i]])
                }
                makeOcean(i, supported, continentalNeighbors * 0.005, fresh, oldOcean)
                queue[tail++] = i
            }
        }
        // A wider gap inherits the nearest assigned part of the spreading boundary.
        var head = 0
        while (head < tail) {
            val i = queue[head++]
            topology.neighbors(i) { j ->
                if (next.owner[j] < 0) {
                    makeOcean(j, next.owner[i], 0.0, nearSpreading(j), -1)
                    queue[tail++] = j
                }
            }
        }
        val old = grid
        grid = next
        next = old
        plates.keys.retainAll(areas.indices.filter { areas[it] > 0 }.toSet())
        ridgeShares.keys.removeAll { it.first !in plates || it.second !in plates }
        for ((id, plate) in plates) plate.rift?.let {
            it.x = wrapPosition(it.x + dx[id], width.toDouble())
            it.y = wrapPosition(it.y + dy[id], height.toDouble())
        }
        smoothBoundaries()
        relaxDisturbedRelief()
    }

    private fun placeDonors(dx: IntArray, dy: IntArray): Boolean {
        val stopX = BooleanArray(nextPlate)
        val stopY = BooleanArray(nextPlate)
        for (attempt in 0..2) {
            donors.fill(-1)
            disturbed.fill(false)
            stopX.fill(false)
            stopY.fill(false)
            for (i in 0 until count) {
                val id = grid.owner[i]
                val x = when (dx[id]) {
                    -2 -> topology.west[topology.west[i]]
                    -1 -> topology.west[i]
                    1 -> topology.east[i]
                    2 -> topology.east[topology.east[i]]
                    else -> i
                }
                val to = when (dy[id]) {
                    -2 -> topology.north[topology.north[x]]
                    -1 -> topology.north[x]
                    1 -> topology.south[x]
                    2 -> topology.south[topology.south[x]]
                    else -> x
                }
                destinations[i] = to
                val old = donors[to]
                if (old >= 0) {
                    disturbed[to] = true
                    if (attempt < 2 && grid.continent[i] && grid.continent[old]) {
                        val other = grid.owner[old]
                        val pair = Contact(minOf(id, other), maxOf(id, other))
                        val collision = compression[pair]
                        if (collision != null && collision.loading >= 3.9) {
                            val side = if (id < other) 1.0 else -1.0
                            resistStep(id, dx, dy, side * collision.normalX, side * collision.normalY, stopX, stopY)
                            resistStep(other, dx, dy, -side * collision.normalX, -side * collision.normalY, stopX, stopY)
                        }
                    }
                }
                if (old < 0 || overrides(i, old)) donors[to] = i
            }
            if (stopX.none { it } && stopY.none { it }) break
            for (id in plates.keys) {
                if (stopX[id]) dx[id] = 0
                if (stopY[id]) dy[id] = 0
            }
            if (dx.all { it == 0 } && dy.all { it == 0 }) return false
        }
        // An obstructed continent can stay at its trailing edge. A one-tile shear
        // conflict should not erase land and lay new ocean in the vacancy it left.
        for (i in 0 until count) if (grid.continent[i] && donors[i] < 0) {
            val winner = donors[destinations[i]]
            if (winner >= 0 && winner != i && grid.continent[winner]) donors[i] = i
        }
        for (i in 0 until count) if (donors[i] < 0 && !grid.continent[i] && donors[destinations[i]] != i &&
            !nearSpreading(i)) donors[i] = i
        return true
    }

    private fun recoverBlockedCrust(held: BooleanArray) {
        if (donors.none { it < 0 }) return
        blockedCrust.fill(-1)
        for (i in 0 until count) {
            val winner = donors[destinations[i]]
            if (winner >= 0 && grid.owner[i] != grid.owner[winner] &&
                (grid.continent[i] && grid.continent[winner] || againstTransform(i, grid.owner[winner]))) {
                blockedCrust[i] = grid.owner[winner]
            }
        }
        for (from in donors) if (from >= 0) blockedCrust[from] = -1

        val continentalReach = maxOf(5, ceil(14 * maxOf(sx, sy)).toInt())
        for (i in 0 until count) {
            val b = blockedCrust[i]
            if (b < 0) continue
            val a = grid.owner[i]
            val sliding = !grid.continent[i] || againstTransform(i, b)
            // Keep repairs local where the same pair also opens or converges.
            val limit = when {
                !sliding -> continentalReach
                Contact(minOf(a, b), maxOf(a, b)) !in normalMotion -> count
                else -> 5
            }
            var tile = i
            var size = 0
            var continuousContinent = true
            // Follow the row of incoming cells to its vacancy. At a collision,
            // a short row of buoyant crust can hold instead of being overwritten.
            while (donors[tile] >= 0 && size < limit) {
                if (!grid.continent[tile]) continuousContinent = false
                if (!sliding && size >= 5 && !continuousContinent) break
                val incoming = donors[tile]
                if (incoming == tile || grid.owner[incoming] != grid.owner[tile] &&
                    (!sliding || !againstTransform(incoming, grid.owner[tile]))) break
                queue[size++] = tile
                tile = incoming
            }
            if (donors[tile] >= 0) continue
            if (!sliding && size > 5 && !grid.continent[tile]) continue
            if ((sliding || !grid.continent[tile]) && nearSpreading(tile)) continue
            for (j in 0 until size) {
                val original = queue[j]
                donors[original] = original
                if (sliding) held[grid.owner[original]] = true
            }
            donors[tile] = tile
            if (sliding) held[grid.owner[tile]] = true
        }
    }

    private fun againstTransform(i: Int, other: Int): Boolean {
        val drift = plates.getValue(grid.owner[i]).drift
        val neighbor = plates.getValue(other).drift
        val dx = drift.x - neighbor.x
        val dy = drift.y - neighbor.y
        var touches = false
        topology.neighbors(i) { j ->
            if (grid.owner[j] == other) {
                touches = true
                val horizontal = j == topology.east[i] || j == topology.west[i]
                val forward = if (horizontal) j == topology.east[i] else j == topology.south[i]
                val normal = if (forward) boundaryNormal(i, j, horizontal) else boundaryNormal(j, i, horizontal)
                if (boundary(i, j, dx * normal.x + dy * normal.y, dx * normal.y - dy * normal.x) !=
                    PlateBoundary.TRANSFORM) {
                    return false
                }
            }
        }
        return touches
    }

    private fun shareRidge(supported: Int, votes: IntArray, before: Int, after: Int): Int {
        if (before < 0 || after < 0) return supported
        val a = grid.owner[before]
        val b = grid.owner[after]
        if (a == b || supported != a && supported != b || votes[a] != votes[b]) return supported
        val pair = Contact(minOf(a, b), maxOf(a, b))
        // An odd strip cannot be split on the raster. Let both flanks get an
        // equal share over successive openings without alternating along the ridge.
        val share = ridgeShares.getOrPut(pair) { RidgeShare(supported, tick) }
        if (share.step != tick) {
            share.owner = if (share.owner == a) b else a
            share.step = tick
        }
        return share.owner
    }

    private fun resistStep(id: Int, dx: IntArray, dy: IntArray, nx: Double, ny: Double,
        stopX: BooleanArray, stopY: BooleanArray) {
        val x = dx[id] * nx / sx
        val y = dy[id] * ny / sy
        // Resist the inward component at a mature continental front and keep the slide.
        if (x + y <= 1e-9) return
        if (x > y) stopX[id] = true else stopY[id] = true
    }

    private fun tileStep(displacement: Double): Int = when {
        displacement >= 2.0 - 1e-9 -> 2
        displacement <= -2.0 + 1e-9 -> -2
        displacement >= 1.0 - 1e-9 -> 1
        displacement <= -1.0 + 1e-9 -> -1
        else -> 0
    }

    private fun spreading(i: Int, j: Int, horizontal: Boolean): Boolean {
        if (grid.owner[i] == grid.owner[j]) return false
        val a = plates.getValue(grid.owner[i]).drift
        val b = plates.getValue(grid.owner[j]).drift
        val facing = boundaryNormal(i, j, horizontal)
        val normal = (a.x - b.x) * facing.x + (a.y - b.y) * facing.y
        val shear = (a.x - b.x) * facing.y - (a.y - b.y) * facing.x
        return normal < -maxOf(0.035, abs(shear) * 0.45)
    }

    private fun nearSpreading(i: Int): Boolean {
        fun onAxis(j: Int): Boolean = spreading(j, topology.east[j], true) ||
            spreading(topology.west[j], j, true) || spreading(j, topology.south[j], false) ||
            spreading(topology.north[j], j, false)
        if (onAxis(i)) return true
        topology.neighbors(i) { if (onAxis(it)) return true }
        return false
    }

    private fun makeOcean(i: Int, plate: Int, shelf: Double, fresh: Boolean, neighbor: Int) {
        next.owner[i] = plate
        next.material[i] = nextMaterial++
        next.continent[i] = false
        next.born[i] = when {
            fresh -> tick
            neighbor >= 0 -> grid.born[neighbor]
            else -> tick - OceanFloor.OLD_AGE
        }
        next.elevation[i] = when {
            fresh -> sea - 0.105 + shelf + 0.018 * relief[i]
            neighbor >= 0 -> minOf(sea - 0.065, grid.elevation[neighbor])
            else -> sea - 0.18 + 0.018 * relief[i]
        }
        next.bend[i] = 0.0
        next.volcanicLoad[i] = 0.0
        next.arcThickness[i] = 0.0
        next.riftHeat[i] = 0.0
        next.crustalRelief[i] = 0.0
        next.weakness[i] = 0.0
        next.riftEpisode[i] = 0
        next.trees[i] = 0.0
        next.grass[i] = 0.0
        disturbed[i] = true
    }

    private fun smoothBoundaries() {
        if (width < 5 || height < 5 || plates.size < 2) return
        val votes = IntArray(nextPlate)
        val retained = IntArray(nextPlate)
        val before = IntArray(nextPlate)
        repeat(2) {
            grid.owner.copyInto(smoothedOwners)
            retained.fill(0)
            before.fill(0)
            for (i in 0 until count) {
                val own = grid.owner[i]
                before[own]++
                var edge = false
                topology.neighbors(i) { if (grid.owner[it] != own) edge = true }
                if (!edge) {
                    retained[own]++
                    continue
                }
                votes.fill(0)
                for (oy in -2..2) for (ox in -2..2) {
                    val j = worldIndex(i % width + ox, i / width + oy, width, height)
                    votes[grid.owner[j]]++
                }
                var best = own
                topology.neighbors(i) { j ->
                    val candidate = grid.owner[j]
                    if (votes[candidate] > votes[best]) best = candidate
                }
                if (votes[best] >= 16 && votes[own] <= 9) smoothedOwners[i] = best
                if (smoothedOwners[i] == own) retained[own]++
            }
            for (i in 0 until count) {
                val own = grid.owner[i]
                if (own != smoothedOwners[i] && retained[own] >= minOf(before[own], 4)) {
                    grid.owner[i] = smoothedOwners[i]
                    disturbed[i] = true
                }
            }
        }
    }

    private fun relaxDisturbedRelief() {
        grid.elevation.copyInto(scratch)
        for (i in 0 until count) if (disturbed[i]) {
            val height = scratch[i]
            var change = 0.0
            topology.neighbors(i) { j ->
                if (grid.continent[i] == grid.continent[j]) change += (scratch[j] - height).coerceIn(-0.12, 0.12)
            }
            grid.elevation[i] += change * 0.12
        }
    }

    private fun overrides(a: Int, b: Int): Boolean {
        if (grid.continent[a] != grid.continent[b]) return grid.continent[a]
        val first = grid.owner[a]
        val second = grid.owner[b]
        if (grid.continent[a]) return first < second
        val pair = Contact(minOf(first, second), maxOf(first, second))
        val margin = subduction[pair]
        if (margin != null) return first == margin.upper
        return grid.born[a] > grid.born[b] || grid.born[a] == grid.born[b] && first < second
    }

    private fun subductionUpper(i: Int, j: Int): Int {
        if (grid.continent[i] || grid.continent[j]) return if (grid.continent[i]) i else j
        val a = grid.owner[i]
        val b = grid.owner[j]
        val pair = Contact(minOf(a, b), maxOf(a, b))
        val margin = subduction.getOrPut(pair) {
            val ageA = plates.getValue(a).oceanAge
            val ageB = plates.getValue(b).oceanAge
            val upper = when {
                ageA + 1.0 < ageB -> a
                ageB + 1.0 < ageA -> b
                else -> pair.first
            }
            Subduction(upper, tick)
        }
        margin.lastSeen = tick
        return if (margin.upper == a) i else j
    }

    private fun boundaryNormal(i: Int, j: Int, horizontal: Boolean): Drift {
        val a = grid.owner[i]
        val b = grid.owner[j]
        fun side(k: Int) = when (grid.owner[k]) { a -> -1; b -> 1; else -> 0 }
        val x = side(topology.east[i]) - side(topology.west[i]) +
            side(topology.east[j]) - side(topology.west[j])
        val y = side(topology.south[i]) - side(topology.north[i]) +
            side(topology.south[j]) - side(topology.north[j])
        val length = hypot(x * sx, y * sy)
        if (length == 0.0 || (if (horizontal) x else y) <= 0) {
            return if (horizontal) Drift(1.0, 0.0) else Drift(0.0, 1.0)
        }
        return Drift(x * sx / length, y * sy / length)
    }

    private fun boundary(i: Int, j: Int, normal: Double, shear: Double): PlateBoundary = when {
        abs(normal) < maxOf(0.035, abs(shear) * 0.45) -> PlateBoundary.TRANSFORM
        normal > 0 && grid.continent[i] && grid.continent[j] -> PlateBoundary.COLLISION
        normal > 0 -> PlateBoundary.SUBDUCTION
        grid.continent[i] && grid.continent[j] -> PlateBoundary.RIFT
        else -> PlateBoundary.SPREADING
    }

    private fun deform() {
        uplift.fill(0.0)
        stretching.fill(0.0)
        volcanic.fill(0.0)
        trenches.clear()
        normalMotion.clear()
        val contacts = linkedMapOf<Contact, Compression>()
        val accretions = mutableMapOf<Int, Accretion>()
        val quietRidges = mutableMapOf<Contact, Double>()
        val slabX = DoubleArray(nextPlate)
        val slabY = DoubleArray(nextPlate)
        val trenchLength = DoubleArray(nextPlate)
        val ridgeX = DoubleArray(nextPlate)
        val ridgeY = DoubleArray(nextPlate)
        val rollbackX = DoubleArray(nextPlate)
        val rollbackY = DoubleArray(nextPlate)
        val freshWarmth = OceanFloor.warmth(0)
        val trackStress = tick % 10 == 0
        val current = mantleFlow.takeIf { trackStress }
        val currentX = DoubleArray(nextPlate)
        val currentY = DoubleArray(nextPlate)
        for (ridge in ridgeActivity.values) ridge.span = 0.0
        if (trackStress) for (plate in plates.values) {
            plate.stressXX = 0.0
            plate.stressXY = 0.0
            plate.stressYY = 0.0
        }
        subduction.entries.removeAll { tick - it.value.lastSeen > 18 ||
            it.key.first !in plates || it.key.second !in plates }
        fun shape(i: Int, j: Int, horizontal: Boolean) {
            if (grid.owner[i] == grid.owner[j]) return
            val left = grid.owner[i]
            val right = grid.owner[j]
            val leftPlate = plates.getValue(left)
            val rightPlate = plates.getValue(right)
            val a = leftPlate.drift
            val b = rightPlate.drift
            val facing = boundaryNormal(i, j, horizontal)
            val normal = (a.x - b.x) * facing.x + (a.y - b.y) * facing.y
            val shear = (a.x - b.x) * facing.y - (a.y - b.y) * facing.x
            val length = if (horizontal) 1 / sy else 1 / sx
            val kind = boundary(i, j, normal, shear)
            val pair = Contact(minOf(left, right), maxOf(left, right))
            if (kind != PlateBoundary.TRANSFORM) normalMotion += pair
            val resting = kind == PlateBoundary.TRANSFORM && grid.continent[i] && grid.continent[j] &&
                normal >= -0.020 && abs(shear) < 0.065 && (compression[pair]?.shortening ?: 0.0) > 0.0
            if (kind == PlateBoundary.COLLISION || resting) {
                val front = contacts.getOrPut(pair) { Compression() }
                val closure = if (resting) 0.0 else normal
                if (!resting) front.closingEdges++
                val edge = i * 2 + if (horizontal) 0 else 1
                val directed = if (left < right) closure else -closure
                front.edges += edge
                front.sum += closure
                collisionRates[edge] = closure
                collisionX[edge] = directed * facing.x
                collisionY[edge] = directed * facing.y
                front.x += collisionX[edge]
                front.y += collisionY[edge]
            }
            when (kind) {
                PlateBoundary.COLLISION -> {
                    if (trackStress) {
                        val resistance = -length * (normal / 0.20).coerceAtMost(1.0)
                        leftPlate.stress(facing, resistance)
                        rightPlate.stress(facing, resistance)
                    }
                    val thickening = ((compression[pair]?.loading ?: 0.0) / 4.0).coerceIn(0.0, 1.0)
                    val growth = normal * (1 - 0.65 * thickening)
                    uplift[i] = maxOf(uplift[i], growth * if (left < right) 1.0 else 0.62)
                    uplift[j] = maxOf(uplift[j], growth * if (right < left) 1.0 else 0.62)
                }
                PlateBoundary.SUBDUCTION -> {
                    val upper = subductionUpper(i, j)
                    val lower = if (upper == i) j else i
                    if (grid.continent[upper] && grid.arcThickness[lower] >= 0.20 &&
                        grid.elevation[lower] > sea - 0.09 && normal >= 0.07 &&
                        normal > (accretions[lower]?.convergence ?: 0.0)) {
                        accretions[lower] = Accretion(grid.owner[upper], normal)
                    }
                    val polarity = if (lower == i) 1.0 else -1.0
                    val slab = grid.owner[lower]
                    trenchLength[slab] += length
                    val weight = length * (0.28 + 0.72 * (oceanAge(lower) / 120.0).coerceAtMost(1.0))
                    slabX[slab] += polarity * facing.x * weight
                    slabY[slab] += polarity * facing.y * weight
                    val overriding = grid.owner[upper]
                    val margin = subduction[Contact(minOf(left, right), maxOf(left, right))]
                    val maturity = if (!grid.continent[upper] && margin != null) {
                        ((tick - margin.started - 35) / 50.0).coerceIn(0.0, 1.0)
                    } else 0.0
                    val retreat = maturity * weight * (normal / 0.20).coerceAtMost(1.0)
                    rollbackX[overriding] -= polarity * facing.x * retreat
                    rollbackY[overriding] -= polarity * facing.y * retreat
                    if (trackStress) {
                        plates.getValue(slab).stress(facing, weight * (normal / 0.20).coerceAtMost(1.0))
                        plates.getValue(overriding).stress(facing, 0.25 * retreat)
                    }
                    trenches.bend(lower, -polarity * facing.x, -polarity * facing.y, normal, grid.owner, grid.continent)
                    val side = if (upper == i) -1 else 1
                    var arc = upper
                    for (d in 1..3) {
                        val x = upper % width + (facing.x * side * d).toInt()
                        val y = upper / width + (facing.y * side * d).toInt()
                        val tile = worldIndex(x, y, width, height)
                        if (grid.owner[tile] != grid.owner[upper]) break
                        arc = tile
                    }
                    if (grid.continent[arc]) {
                        volcanic[arc] = maxOf(volcanic[arc], normal * (0.30 + 1.2 * relief[arc]).coerceIn(0.04, 0.9))
                    } else {
                        val flux = normal * magmaSupply[arc]
                        volcanic[arc] = maxOf(volcanic[arc], flux)
                        topology.neighbors(arc) { j ->
                            if (grid.owner[j] == grid.owner[arc] && !grid.continent[j]) {
                                volcanic[j] = maxOf(volcanic[j], flux * 0.54)
                            }
                        }
                    }
                }
                PlateBoundary.RIFT -> {
                    stretchMargin(i, -normal)
                    stretchMargin(j, -normal)
                }
                PlateBoundary.SPREADING -> {
                    if (!grid.continent[i] && !grid.continent[j]) {
                        ridgeActivity.getOrPut(Contact(minOf(left, right), maxOf(left, right))) { RidgeActivity() }.span += length
                        val opening = (-normal / 0.16).coerceAtMost(1.0)
                        // New crust can occupy just one side of the rasterized ridge axis.
                        val age = tick - maxOf(grid.born[i], grid.born[j])
                        val weight = length * opening * OceanFloor.warmth(age) / freshWarmth
                        ridgeX[left] -= facing.x * weight
                        ridgeY[left] -= facing.y * weight
                        ridgeX[right] += facing.x * weight
                        ridgeY[right] += facing.y * weight
                        if (trackStress) {
                            leftPlate.stress(facing, -0.30 * weight)
                            rightPlate.stress(facing, -0.30 * weight)
                        }
                    } else {
                        val shoulder = if (grid.continent[i]) i else j
                        val floor = if (shoulder == i) j else i
                        val opening = (1 - oceanAge(floor) / 35).coerceAtLeast(0.0)
                        if (opening > 0) stretchMargin(shoulder, -normal * opening * 0.42)
                    }
                }
                PlateBoundary.TRANSFORM -> {
                    if (!grid.continent[i] && !grid.continent[j] && hypot(a.x - b.x, a.y - b.y) < 0.065) {
                        val pair = Contact(minOf(left, right), maxOf(left, right))
                        if (pair in ridgeActivity) quietRidges[pair] = (quietRidges[pair] ?: 0.0) + length
                    }
                }
                else -> Unit
            }
        }
        for (i in 0 until count) {
            shape(i, topology.east[i], true)
            shape(i, topology.south[i], false)
        }
        uplift.copyInto(spread)
        if (contacts.isNotEmpty()) {
            repeat((8 * minOf(sx, sy)).toInt().coerceAtLeast(3)) {
                for (i in 0 until count) {
                    var force = spread[i]
                    // Continental shortening builds a belt in continental crust, including its shelves.
                    // The adjacent abyssal floor gets its own relief from spreading and volcanism.
                    if (grid.continent[i]) topology.neighbors(i) { j ->
                        if (grid.owner[i] == grid.owner[j]) force = maxOf(force, spread[j] * 0.83)
                    }
                    scratch[i] = force
                }
                val old = spread
                spread = scratch
                scratch = old
            }
        }
        val areas = IntArray(nextPlate)
        val oceanAreas = IntArray(nextPlate)
        val ages = DoubleArray(nextPlate)
        for (i in 0 until count) {
            val id = grid.owner[i]
            areas[id]++
            if (current != null) {
                currentX[id] += current.first[i]
                currentY[id] += current.second[i]
            }
            if (!grid.continent[i]) {
                oceanAreas[id]++
                val age = tick - grid.born[i]
                ages[id] += age.coerceAtMost(OceanFloor.OLD_AGE).toDouble()
                grid.elevation[i] -= OceanFloor.subsidence(age)
                grid.bend[i] = trenches.deflection(i, grid.bend[i], grid.elevation[i], sea)
                buildOceanVolcano(i, age)
            } else {
                if (stretching[i] > 0.0) thinRift(i, minOf(0.012, stretching[i] * 0.025), sea - 0.105)
                val cooling = 0.027 * grid.riftHeat[i]
                grid.riftHeat[i] -= cooling
                grid.elevation[i] -= cooling
            }
            val height = grid.elevation[i] - sea
            val headroom = (1.0 - height / 0.66).coerceIn(0.0, 1.0)
            val collisional = spread[i] * (0.086 + 0.034 * relief[i]) * headroom
            val arc = if (grid.continent[i]) volcanic[i] * 0.040 else 0.0
            grid.elevation[i] += collisional + arc * headroom
            grid.crustalRelief[i] = minOf(grid.crustalRelief[i] + collisional, (height + collisional - 0.12).coerceAtLeast(0.0))
        }
        relaxMountainBelts()
        for ((tile, accretion) in accretions) {
            val old = grid.owner[tile]
            if (areas[old] <= 1) continue
            // A thick, shallow arc can be scraped off and stay on the continental margin.
            areas[old]--
            areas[accretion.plate]++
            grid.owner[tile] = accretion.plate
            grid.continent[tile] = true
            grid.elevation[tile] += grid.bend[tile]
            grid.bend[tile] = 0.0
            grid.volcanicLoad[tile] = 0.0
            grid.weakness[tile] = maxOf(grid.weakness[tile], 0.65)
        }
        for ((id, plate) in plates) {
            plate.oceanAge = ages[id] / oceanAreas[id].coerceAtLeast(1)
            // A trench pulls the downgoing plate. Inertia and basal drag limit the response.
            val area = areas[id] / (sx * sy)
            val drag = 24.0 + 0.45 * sqrt(area)
            val scale = 0.12 / maxOf(drag, hypot(slabX[id], slabY[id]))
            plate.pullX += (slabX[id] * scale - plate.pullX) * 0.045
            plate.pullY += (slabY[id] * scale - plate.pullY) * 0.045
            // Raised, warm seafloor pushes away from its ridge on both sides.
            val ridgeScale = 0.065 / maxOf(drag, hypot(ridgeX[id], ridgeY[id]))
            plate.pushX += (ridgeX[id] * ridgeScale - plate.pushX) * 0.045
            plate.pushY += (ridgeY[id] * ridgeScale - plate.pushY) * 0.045
            // Sinking slabs can retreat oceanward and stretch the plate behind the trench.
            val retreatScale = 0.045 / maxOf(drag, hypot(rollbackX[id], rollbackY[id]))
            plate.retreatX += (rollbackX[id] * retreatScale - plate.retreatX) * 0.027
            plate.retreatY += (rollbackY[id] * retreatScale - plate.retreatY) * 0.027
            if (current != null && areas[id] > 0) {
                plate.mantleX += (currentX[id] / areas[id] - plate.mantleX) * 0.18
                plate.mantleY += (currentY[id] / areas[id] - plate.mantleY) * 0.18
            }
        }
        join(contacts, areas)
        captureRidgeRemnant(quietRidges, areas, oceanAreas, trenchLength)
        for (plate in plates.values) {
            plate.drift = Drift(plate.drive.x + plate.pullX + plate.pushX + plate.retreatX + plate.mantleX,
                plate.drive.y + plate.pullY + plate.pushY + plate.retreatY + plate.mantleY)
        }
    }

    private fun relaxMountainBelts() {
        scratch.fill(0.0)
        fun spreadOut(i: Int, j: Int, rate: Double) {
            if (!grid.continent[i] || !grid.continent[j]) return
            val high = if (grid.elevation[i] > grid.elevation[j]) i else j
            val low = if (high == i) j else i
            val free = (1 - spread[high] / 0.055).coerceAtLeast(0.0)
            val gradient = (grid.elevation[high] - grid.elevation[low] - 0.018).coerceAtLeast(0.0)
            val flow = rate * free * minOf(grid.crustalRelief[high], gradient)
            scratch[high] -= flow
            scratch[low] += flow
        }

        // Thickened crust spreads slowly into the foreland once shortening eases.
        val eastRate = 0.022 * (sx * sx).coerceAtMost(1.0)
        val southRate = 0.022 * (sy * sy).coerceAtMost(1.0)
        for (i in 0 until count) {
            spreadOut(i, topology.east[i], eastRate)
            spreadOut(i, topology.south[i], southRate)
        }
        for (i in 0 until count) {
            grid.elevation[i] += scratch[i]
            grid.crustalRelief[i] += scratch[i]
        }
    }

    private fun stretchMargin(edge: Int, opening: Double) {
        val x = edge % width
        val y = edge / width
        val owner = grid.owner[edge]
        for (offset in riftShoulder) {
            val i = worldIndex(x + offset.x, y + offset.y, width, height)
            if (grid.continent[i] && grid.owner[i] == owner) {
                stretching[i] = maxOf(stretching[i], opening * offset.taper)
            }
        }
    }

    private fun thinRift(i: Int, thinning: Double, floor: Double) {
        // Stretched crust sags immediately, then sinks farther as it cools.
        val subsidence = minOf(thinning, (grid.elevation[i] - grid.riftHeat[i] - floor).coerceAtLeast(0.0))
        grid.elevation[i] -= 0.62 * subsidence
        grid.riftHeat[i] += 0.38 * subsidence
    }

    private fun buildOceanVolcano(i: Int, age: Int) {
        // Hotspots stay in the mantle as their volcanic edifices move with the plate.
        val flux = maxOf(volcanic[i], hotspotFlux[i])
        if (flux == 0.0 && grid.volcanicLoad[i] == 0.0) return
        val ceiling = sea - 0.19 + 0.52 * (flux / 0.38).coerceAtMost(1.0)
        val buildup = 0.055 * flux * ((ceiling - grid.elevation[i]) / 0.35).coerceIn(0.0, 1.0)
        grid.arcThickness[i] = (grid.arcThickness[i] + buildup).coerceAtMost(0.55)
        // The edifice loads the crust long after eruptions stop. Young oceanic
        // lithosphere bends more locally, so shallow peaks can settle below sea level.
        val yielding = 0.62 + 0.16 * (1 - age / 110.0).coerceIn(0.0, 1.0)
        grid.volcanicLoad[i] += buildup * yielding
        val settlement = grid.volcanicLoad[i] * 0.020
        grid.volcanicLoad[i] -= settlement
        grid.elevation[i] += buildup - settlement
    }

    private fun oceanAge(i: Int) = (tick - grid.born[i]).toDouble()

    private fun join(contacts: Map<Contact, Compression>, areas: IntArray) {
        for (plate in plates.values) {
            plate.reactionX = 0.0
            plate.reactionY = 0.0
        }
        compression.entries.removeAll { tick - it.value.lastSeen > 12 }
        for ((pair, load) in contacts) {
            val a = plates[pair.first] ?: continue
            val b = plates[pair.second] ?: continue
            val length = hypot(load.x, load.y)
            val rate = load.sum / load.closingEdges.coerceAtLeast(1)
            val history = compression.getOrPut(pair) { Collision() }
            val gap = tick - history.lastSeen
            if (gap > 1) {
                history.interrupt(gap)
                history.loading = (history.loading - (gap - 1) * 0.15).coerceAtLeast(0.0)
            }
            history.lastSeen = tick
            val active = length > 1e-9
            if (active) {
                history.loading = (history.loading + rate).coerceAtMost(4.0)
                history.normalX = load.x / length
                history.normalY = load.y / length
            } else {
                history.loading = (history.loading - 0.05).coerceAtLeast(0.0)
            }
            val nx = history.normalX
            val ny = history.normalY
            val normal = if (active) ((a.drift.x - b.drift.x) * nx + (a.drift.y - b.drift.y) * ny)
                .coerceAtLeast(0.0) else 0.0

            val areaA = areas[pair.first]
            val areaB = areas[pair.second]
            val widthA = sqrt(areaA / (sx * sy))
            val widthB = sqrt(areaB / (sx * sy))
            val plateWidth = minOf(widthA, widthB)
            val sutureRate = continuousFrontRate(load.edges, maxOf(12.0, 0.16 * plateWidth))
            history.recordFront(sutureRate)

            // Crust thickens under continued convergence while continental motion slows.
            // Narrow contacts can resist local shortening without being eligible to weld.
            val resistance = (history.loading / 4.0).coerceAtMost(0.98) * normal
            // The same mountain belt deflects a smaller plate more readily.
            val shareA = widthB / (widthA + widthB)
            val resistanceA = resistance * shareA
            val resistanceB = resistance * (1 - shareA)
            a.reactionX += nx * resistanceA
            a.reactionY += ny * resistanceA
            b.reactionX -= nx * resistanceB
            b.reactionY -= ny * resistanceB

            if (!history.canWeld || plates.size <= minPlates ||
                tick - a.reorganized < 125 || tick - b.reorganized < 125) continue
            for (edge in load.edges) {
                val i = edge / 2
                val j = if (edge % 2 == 0) topology.east[i] else topology.south[i]
                grid.weakness[i] = 1.0
                grid.weakness[j] = 1.0
            }
            mergePlates(pair.first, pair.second, areas)
            compression.remove(pair)
            welds++
        }
    }

    private fun captureRidgeRemnant(
        quietRidges: Map<Contact, Double>, areas: IntArray, oceanAreas: IntArray, trenchLength: DoubleArray
    ) {
        ridgeActivity.keys.removeAll { it.first !in plates || it.second !in plates }
        for ((pair, history) in ridgeActivity) {
            val remnant = if (areas[pair.first] < areas[pair.second]) pair.first else pair.second
            val neighbor = if (remnant == pair.first) pair.second else pair.first
            val size = areas[remnant]
            val width = sqrt(size / (sx * sy))
            val inactive = pair !in normalMotion && (quietRidges[pair] ?: 0.0) >= maxOf(12.0, 0.25 * width)
            history.quiet = if (inactive) history.quiet + 1 else 0
            val facingBoundaries = minOf(history.span, trenchLength[remnant])
            val narrow = facingBoundaries >= 12 && size / (sx * sy) < 20 * facingBoundaries
            history.compressed = if (narrow) history.compressed + 1 else 0
            if (history.quiet < 120 && history.compressed < 25) continue
            if (plates.size <= minPlates || size > 0.08 * count || oceanAreas[remnant] < 0.85 * size ||
                tick - plates.getValue(remnant).reorganized < 180 ||
                tick - plates.getValue(neighbor).reorganized < 180) continue
            // An idle ridge, or a ridge closing in on a trench, can lose its last fragment.
            mergePlates(neighbor, remnant, areas)
            ridgeCaptures++
            break
        }
    }

    private fun mergePlates(keep: Int, remove: Int, areas: IntArray) {
        val a = plates.getValue(keep)
        val b = plates.getValue(remove)
        val areaA = areas[keep]
        val areaB = areas[remove]
        val total = areaA + areaB
        areas[keep] = total
        a.drive = Drift((a.drive.x * areaA + b.drive.x * areaB) / total, (a.drive.y * areaA + b.drive.y * areaB) / total)
        a.pullX = (a.pullX * areaA + b.pullX * areaB) / total
        a.pullY = (a.pullY * areaA + b.pullY * areaB) / total
        a.pushX = (a.pushX * areaA + b.pushX * areaB) / total
        a.pushY = (a.pushY * areaA + b.pushY * areaB) / total
        a.retreatX = (a.retreatX * areaA + b.retreatX * areaB) / total
        a.retreatY = (a.retreatY * areaA + b.retreatY * areaB) / total
        a.mantleX = (a.mantleX * areaA + b.mantleX * areaB) / total
        a.mantleY = (a.mantleY * areaA + b.mantleY * areaB) / total
        a.reactionX = 0.0
        a.reactionY = 0.0
        a.reorganized = tick
        a.strain = 0.0
        a.extension = 0
        a.rift = null
        for (i in 0 until count) if (grid.owner[i] == remove) grid.owner[i] = keep
        plates.remove(remove)
    }

    private fun continuousFrontRate(edges: List<Int>, minimum: Double): Double? {
        if (edges.size * maxOf(1 / sx, 1 / sy) < minimum) return null
        for (edge in edges) collisionEdges[edge] = true
        var totalLength = 0.0
        var longest = 0.0
        var shortening = 0.0
        for (first in edges) {
            if (!collisionEdges[first]) continue
            var head = 0
            var tail = 1
            var length = 0.0
            var closure = 0.0
            var x = 0.0
            var y = 0.0
            queue[0] = first
            collisionEdges[first] = false

            fun visit(edge: Int) {
                if (!collisionEdges[edge]) return
                collisionEdges[edge] = false
                queue[tail++] = edge
            }

            fun visitVertex(vertex: Int) {
                val west = topology.west[vertex]
                val north = topology.north[vertex]
                val corner = topology.north[west]
                visit(west * 2)
                visit(corner * 2)
                visit(north * 2 + 1)
                visit(corner * 2 + 1)
            }

            while (head < tail) {
                val edge = queue[head++]
                val i = edge / 2
                val horizontal = edge % 2 == 0
                val span = if (horizontal) 1 / sy else 1 / sx
                length += span
                closure += collisionRates[edge] * span
                x += collisionX[edge] * span
                y += collisionY[edge] * span
                visitVertex(if (horizontal) topology.east[i] else topology.south[i])
                visitVertex(topology.east[topology.south[i]])
            }
            totalLength += length
            if (length > longest && hypot(x, y) >= 0.70 * closure) {
                longest = length
                shortening = closure
            }
        }
        // The suture must span a substantial part of this collision and of the smaller plate.
        return if (longest >= maxOf(minimum, 0.35 * totalLength)) shortening / longest else null
    }

    private fun fracture() {
        val areas = IntArray(nextPlate)
        for (id in grid.owner) areas[id]++
        for ((id, plate) in plates.entries.toList()) {
            if (areas[id] < maxOf(16, count / 8) || tick - plate.reorganized < 150) continue
            // Boundary forces act against distributed drag. Their principal tensile
            // direction opens a rift, while compression across that axis arrests it.
            val angle = 0.5 * atan2(2 * plate.stressXY, plate.stressXX - plate.stressYY)
            val normal = plate.rift?.normal ?: Drift(cos(angle), if (height < 3) 0.0 else sin(angle))
            val tension = plate.stressXX * normal.x * normal.x + 2 * plate.stressXY * normal.x * normal.y +
                plate.stressYY * normal.y * normal.y
            val pull = (tension / (18 + 0.60 * sqrt(areas[id] / (sx * sy)))).coerceIn(0.0, 1.0)
            plate.strain = (plate.strain + (pull - 0.20) * 10).coerceAtLeast(0.0)
            plate.extension = if (pull > 0.20) plate.extension + 10 else 0
            if (plate.extension == 0) plate.rift = null
            if (plate.strain < 20 || plate.extension < 30) continue
            val tiles = grid.owner.indices.filter { grid.owner[it] == id }
            val rift = plate.rift ?: startRift(tiles, center(id, true), center(id, false), normal)
                ?.also { plate.rift = it } ?: continue
            val canSplit = plates.size < maxPlates
            // Until the shoulders can separate, extension remains slow.
            val extensionRate = if (canSplit) pull else 0.28 * pull
            var corridorWeight = 0.0
            var weakened = 0.0
            for (i in tiles) {
                if (grid.riftEpisode[i] != rift.episode) {
                    grid.riftEpisode[i] = rift.episode
                    grid.riftDistance[i] = riftOffset(i, rift.x, rift.y, rift.normal) - rift.cut
                }
                val taper = (1.0 - abs(grid.riftDistance[i]) / 4.0).coerceAtLeast(0.0)
                if (taper == 0.0) continue
                if (!rift.awaitingSplit) {
                    val thinning = extensionRate * taper
                    // Aborted rifts can keep a weak crustal seam and a subsided valley.
                    val ease = if (grid.continent[i]) 1.0 else 0.45 + 0.40 *
                        (OceanFloor.warmth(tick - grid.born[i]) / OceanFloor.warmth(0))
                    grid.weakness[i] = (grid.weakness[i] + 0.075 * thinning * ease).coerceAtMost(1.0)
                    if (grid.continent[i]) thinRift(i, 0.025 * thinning, sea - 0.07)
                }
                corridorWeight += taper
                weakened += taper * grid.weakness[i]
            }
            // Persistent loading can start a valley, but rupture requires a weakened corridor.
            val ready = plate.strain >= 55 && plate.extension >= 90 && corridorWeight > 0.0 &&
                weakened >= 0.43 * corridorWeight
            // A rift can develop at the plate limit. Once ready, it holds its
            // shape until rupture is possible instead of thinning indefinitely.
            rift.awaitingSplit = ready && !canSplit
            if (!ready || !canSplit) continue
            val far = riftGeometry.daughter(tiles, grid.owner, grid.riftDistance) ?: continue
            val child = nextPlate++
            val old = plate.drive
            val farShare = far.size.toDouble() / tiles.size
            fun daughter(direction: Double): Plate {
                val drive = Drift(old.x + direction * rift.normal.x, old.y + direction * rift.normal.y)
                return Plate(drive, tick).also {
                    it.pullX = plate.pullX
                    it.pullY = plate.pullY
                    it.pushX = plate.pushX
                    it.pushY = plate.pushY
                    it.retreatX = plate.retreatX
                    it.retreatY = plate.retreatY
                    it.mantleX = plate.mantleX
                    it.mantleY = plate.mantleY
                    it.drift = Drift(drive.x + it.pullX + it.pushX + it.retreatX + it.mantleX,
                        drive.y + it.pullY + it.pushY + it.retreatY + it.mantleY)
                    it.oceanAge = plate.oceanAge
                    it.x = plate.x
                    it.y = plate.y
                }
            }
            plates[id] = daughter(-0.24 * farShare)
            plates[child] = daughter(0.24 * (1 - farShare))
            for (i in far) grid.owner[i] = child
            disturbed.fill(false)
            smoothBoundaries()
            relaxDisturbedRelief()
            fractures++
        }
    }

    private fun startRift(tiles: List<Int>, centerX: Double, centerY: Double, normal: Drift): Rift? {
        var chosen = 0.0
        var direction = normal
        var best = Double.NEGATIVE_INFINITY
        val offsets = DoubleArray(tiles.size)
        // Inherited weaknesses can deflect the valley, but only a viable path can separate two plates.
        for (turn in listOf(0.0, -0.32, 0.32)) {
            val axis = Drift(normal.x * cos(turn) - normal.y * sin(turn), normal.x * sin(turn) + normal.y * cos(turn))
            for ((index, tile) in tiles.withIndex()) offsets[index] = riftOffset(tile, centerX, centerY, axis)
            val cuts = (listOf(0.0, -12.0, 12.0) + riftGeometry.inheritedCuts(tiles, offsets, grid.weakness)).distinct()
            for (cut in cuts) {
                var far = 0
                var weak = 0.0
                for ((index, tile) in tiles.withIndex()) {
                    val offset = offsets[index] - cut
                    if (offset > 0) far++
                    val taper = (1.0 - abs(offset) / 4.0).coerceAtLeast(0.0)
                    weak += (grid.weakness[tile] + if (grid.continent[tile]) 0.12 else 0.0) * taper
                    grid.riftDistance[tile] = offset
                }
                val score = weak - 8 * abs(turn) - 0.05 * abs(cut)
                if (score <= best || minOf(far, tiles.size - far) < tiles.size / 5 ||
                    riftGeometry.daughter(tiles, grid.owner, grid.riftDistance) == null) continue
                best = score
                chosen = cut
                direction = axis
            }
        }
        return if (best.isFinite()) Rift(nextRift++, centerX, centerY, direction, chosen) else null
    }

    private fun riftOffset(i: Int, centerX: Double, centerY: Double, normal: Drift): Double {
        val x = periodicDelta(i % width - centerX, width.toDouble()) / sx
        val y = periodicDelta(i / width - centerY, height.toDouble()) / sy
        return x * normal.x + y * normal.y + riftShape[i]
    }

    private fun center(id: Int, horizontal: Boolean): Double {
        val period = if (horizontal) width else height
        val factor = 2 * PI / period
        var sine = 0.0
        var cosine = 0.0
        for (i in 0 until count) if (grid.owner[i] == id) {
            val angle = (if (horizontal) i % width else i / width) * factor
            sine += sin(angle)
            cosine += cos(angle)
        }
        return atan2(sine, cosine) / factor
    }

    private fun publish() {
        val labels = ByteArray(count)
        val eastKinds = ByteArray(count)
        val southKinds = ByteArray(count)
        val priority = listOf(PlateBoundary.NONE, PlateBoundary.TRANSFORM, PlateBoundary.SPREADING,
            PlateBoundary.RIFT, PlateBoundary.SUBDUCTION, PlateBoundary.COLLISION)
        val activeRifts = IntArray(nextPlate)
        for ((id, plate) in plates) activeRifts[id] = plate.rift?.episode ?: 0
        fun mark(i: Int, j: Int, horizontal: Boolean): Byte {
            val first = grid.owner[i]
            val second = grid.owner[j]
            val kind = if (first == second) {
                val episode = activeRifts[first]
                if (episode == 0 || grid.riftEpisode[i] != episode || grid.riftEpisode[j] != episode ||
                    !grid.continent[i] || !grid.continent[j]) return 0
                val a = grid.riftDistance[i]
                val b = grid.riftDistance[j]
                if ((a > 0.0) == (b > 0.0) || abs(a - b) > riftNeighborLimit) return 0
                PlateBoundary.RIFT
            } else {
                val a = plates.getValue(first).drift
                val b = plates.getValue(second).drift
                val facing = boundaryNormal(i, j, horizontal)
                val normal = (a.x - b.x) * facing.x + (a.y - b.y) * facing.y
                val shear = (a.x - b.x) * facing.y - (a.y - b.y) * facing.x
                boundary(i, j, normal, shear).also {
                    if (tick == 0 && it != PlateBoundary.TRANSFORM) {
                        normalMotion += Contact(minOf(first, second), maxOf(first, second))
                    }
                }
            }
            if (priority.indexOf(kind) > priority.indexOf(PlateBoundary.entries[labels[i].toInt()])) labels[i] = kind.ordinal.toByte()
            if (priority.indexOf(kind) > priority.indexOf(PlateBoundary.entries[labels[j].toInt()])) labels[j] = kind.ordinal.toByte()
            return kind.ordinal.toByte()
        }
        for (i in 0 until count) {
            eastKinds[i] = mark(i, topology.east[i], true)
            southKinds[i] = mark(i, topology.south[i], false)
        }
        world.plateIds = grid.owner.copyOf()
        world.crustIds = grid.material.copyOf()
        world.seafloorAges = IntArray(count) { i -> if (grid.continent[i]) -1 else tick - grid.born[i] }
        world.plateBoundaries = labels
        val lines = plateContours(topology, eastKinds, southKinds)
        if (world.plateLines != lines) world.plateLines = lines
        world.plateCount = plates.size
        world.movingPlateCount = plates.values.count {
            abs(it.drift.x - it.reactionX) + abs(it.drift.y - it.reactionY) > 0.002
        }
    }
}
