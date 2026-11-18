package terra.world

import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.exp
import kotlin.math.expm1
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.random.Random
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.TerrainGenerator.Companion.REFERENCE_HEIGHT
import terra.world.TerrainGenerator.Companion.REFERENCE_WIDTH

/** The grid carries one crust type and one elevation per tile. Plate drift moves whole tiles. */
internal class PlateTectonics(
    private val world: World,
    private val sites: List<CrustPlate> = crustPlates(Random(world.seed xor 0x36ac71))
) {
    private val width = world.width
    private val height = world.height
    private val count = width * height
    private val cellWidth = REFERENCE_WIDTH / width
    private val cellHeight = REFERENCE_HEIGHT / height
    private val contactResponse = -expm1(-0.3 * minOf(cellWidth, cellHeight))
    // Drift is in reference-map tiles per million years, independent of raster resolution.
    private val driveX = DoubleArray(sites.size) { sites[it].u * 0.24 }
    private val driveY = DoubleArray(sites.size) { sites[it].v * 0.24 }
    private val motionX = DoubleArray(sites.size)
    private val motionY = DoubleArray(sites.size)
    private val positionX = DoubleArray(sites.size)
    private val positionY = DoubleArray(sites.size)
    private val contactLength = DoubleArray(sites.size)
    private class CollisionFront {
        var length = 0.0
        var x = 0.0
        var y = 0.0
        var age = 0.0
    }
    private val collisionFronts = Array(sites.size) { p -> Array(sites.size - p - 1) { CollisionFront() } }
    private val topology = PlateTopology(width, height)
    private val east = IntArray(count) { index(it % width + 1, it / width) }
    private val west = IntArray(count) { index(it % width - 1, it / width) }
    private val south = IntArray(count) { index(it % width, it / width + 1) }
    private val north = IntArray(count) { index(it % width, it / width - 1) }
    private val shelf = world.seaLevel - 0.08
    private val riftFloor = world.seaLevel - 0.025
    private val oceanFloor = world.seaLevel - 0.19

    private var owner = IntArray(count)
    private var elevation = DoubleArray(count) { world[it % width, it / width].elevation }
    private var continental = BooleanArray(count) { elevation[it] >= shelf }
    private var vegetationSource = IntArray(count)
    private var nextOwner = IntArray(count)
    private var nextElevation = DoubleArray(count)
    private var nextContinental = BooleanArray(count)
    private var nextSource = IntArray(count)
    private val boundaries = ByteArray(count)
    private enum class Deformation { MOUNTAINS, ARC, TRENCH, RIFT, RIDGE }
    private val contact = ByteArray(count)
    private var effect = arrayOfNulls<Deformation>(count)
    private var rate = DoubleArray(count)
    private var nextEffect = arrayOfNulls<Deformation>(count)
    private var nextRate = DoubleArray(count)
    private val changes = DoubleArray(count)
    private val relief = DoubleArray(count)

    var effectiveYears = 0.0
        private set

    init {
        val noise = TerrainNoise(world.settings)
        val salt = Random(world.seed).nextInt()
        val scale = world.settings.continentScale
        for (i in 0 until count) {
            val x = (i % width + 0.5) * REFERENCE_WIDTH / width
            val y = (i / width + 0.5) * REFERENCE_HEIGHT / height
            val px = x + scale * 0.22 * noise.periodic(x, y, salt + 503, 2, scale * 0.65)
            val py = y + scale * 0.22 * noise.periodic(x, y, salt + 719, 2, scale * 0.65)
            owner[i] = sites.indices.minBy { p ->
                val dx = periodicDelta(px - sites[p].x, REFERENCE_WIDTH)
                val dy = periodicDelta(py - sites[p].y, REFERENCE_HEIGHT)
                dx * dx + dy * dy
            }
            relief[i] = noise.periodic(x, y, salt + 997, 3, 12.0)
        }
        topology.repair(owner, sites.size) { _, _ -> 0.0 }
        markBoundaries()
        publishPlates()
    }

    fun advance(years: Double, rainMmPerYear: DoubleArray, drainage: SurfaceWaterSnapshot? = null, speedMultiplier: Double) {
        val end = effectiveYears + years * speedMultiplier
        for (i in vegetationSource.indices) vegetationSource[i] = i
        // Keep the terrain increment bounded when advancing multiple geological updates at once.
        val steps = ceil((end - effectiveYears) / 1_000_000).toInt().coerceAtLeast(1)
        val start = effectiveYears
        repeat(steps) { step ->
            val next = start + (end - start) * (step + 1) / steps
            val myr = (next - effectiveYears) / 1_000_000
            drift(myr)
            deform(myr)
            erode(myr, rainMmPerYear, drainage)
            effectiveYears = next
        }
        publishPlates()
        world.applyGeography(elevation, vegetationSource)
    }

    private fun drift(myr: Double) {
        updateMotion(myr)
        val shiftX = IntArray(sites.size) { displacement(positionX, it, motionX[it] * myr / cellWidth) }
        val shiftY = IntArray(sites.size) { displacement(positionY, it, motionY[it] * myr / cellHeight) }
        if (sites.indices.all { shiftX[it] == 0 && shiftY[it] == 0 }) return

        nextOwner.fill(-1)
        var overlaps = false
        for (i in 0 until count) {
            val p = owner[i]
            val j = index(i % width + shiftX[p], i / width + shiftY[p])
            if (nextOwner[j] >= 0) overlaps = true
            // Continental crust overrides oceanic crust. Between like tiles keep the higher surface.
            if (nextOwner[j] < 0 || continental[i] && !nextContinental[j] ||
                continental[i] == nextContinental[j] && elevation[i] > nextElevation[j]) {
                nextOwner[j] = p
                nextContinental[j] = continental[i]
                nextElevation[j] = elevation[i]
                nextSource[j] = i
            }
        }
        if (overlaps) for (i in 0 until count) {
            val p = owner[i]
            val j = index(i % width + shiftX[p], i / width + shiftY[p])
            val survivor = nextSource[j]
            if (p == owner[survivor] || transportSpeed(survivor, i) <= 0.0) continue
            val kind = when {
                continental[survivor] && continental[i] -> Deformation.MOUNTAINS
                overridingPlate(survivor, i) == survivor -> Deformation.ARC
                else -> continue
            }
            if (contact[j] == 0.toByte() || kind == Deformation.MOUNTAINS) contact[j] = (kind.ordinal + 1).toByte()
        }
        fillOpenings((shiftX.max() - shiftX.min()).coerceAtLeast(1), (shiftY.max() - shiftY.min()).coerceAtLeast(1))
        // Resolve substep sources to their origins in the last published vegetation map.
        for (i in nextSource.indices) {
            val source = nextSource[i]
            if (source >= 0) nextSource[i] = vegetationSource[source]
        }
        topology.repair(nextOwner, sites.size) { p, i -> if (owner[i] == p) 1.0 else 0.0 }
        owner = nextOwner.also { nextOwner = owner }
        elevation = nextElevation.also { nextElevation = elevation }
        continental = nextContinental.also { nextContinental = continental }
        vegetationSource = nextSource.also { nextSource = vegetationSource }
        markBoundaries()
    }

    private fun fillOpenings(spanX: Int, spanY: Int) {
        val rim = IntArray(4)
        for (i in 0 until count) if (nextOwner[i] < 0) {
            rim[0] = occupiedRim(i, east, spanX)
            rim[1] = occupiedRim(i, west, spanX)
            rim[2] = occupiedRim(i, south, spanY)
            rim[3] = occupiedRim(i, north, spanY)
            var opening = 0.0
            var a = -1
            var b = -1
            for (side in rim.indices) {
                val first = rim[side]
                if (first < 0) continue
                for (other in side + 1 until rim.size) {
                    val second = rim[other]
                    if (second < 0 || nextOwner[first] == nextOwner[second]) continue
                    val speed = -transportSpeed(nextSource[first], nextSource[second])
                    if (speed > opening) {
                        opening = speed
                        a = first
                        b = second
                    }
                }
            }
            if (a >= 0) {
                val rift = nextContinental[a] && nextContinental[b]
                val floor = if (rift) riftFloor else oceanFloor + 0.035 * relief[i]
                val fresh = ((nextElevation[a] + nextElevation[b]) * 0.5 + floor) * 0.5
                nextElevation[i] = if (rift) fresh else minOf(shelf, fresh)
                nextContinental[i] = rift
                nextSource[i] = -1
            } else {
                // A raster hole without a separating rim keeps its previous surface.
                nextElevation[i] = elevation[i]
                nextContinental[i] = continental[i]
                nextSource[i] = i
            }
        }
    }

    private fun occupiedRim(tile: Int, neighbor: IntArray, span: Int): Int {
        var i = tile
        repeat(span) {
            i = neighbor[i]
            if (nextOwner[i] >= 0) return i
        }
        return -1
    }

    private fun displacement(position: DoubleArray, plate: Int, distance: Double): Int {
        val previous = position[plate].roundToInt()
        position[plate] += distance
        return position[plate].roundToInt() - previous
    }

    private fun updateMotion(myr: Double) {
        motionX.fill(0.0)
        motionY.fill(0.0)
        contactLength.fill(0.0)
        val ramp = 8.0 // Million years for a persistent continental collision to build resistance.
        val decayAverage = if (myr > 0.0) -expm1(-myr / ramp) * ramp / myr else 1.0
        for (p in collisionFronts.indices) for ((offset, front) in collisionFronts[p].withIndex()) {
            if (front.length == 0.0) {
                front.age = 0.0
                continue
            }
            val q = p + offset + 1
            // Average resistance over this substep before advancing either plate.
            val fraction = 0.85 * (1 - exp(-front.age / ramp) * decayAverage)
            front.age += myr
            motionX[p] += front.x * fraction
            motionY[p] += front.y * fraction
            motionX[q] -= front.x * fraction
            motionY[q] -= front.y * fraction
            contactLength[p] += front.length
            contactLength[q] += front.length
        }
        for (p in sites.indices) {
            val length = maxOf(contactLength[p], 2 * minOf(cellWidth, cellHeight))
            motionX[p] = driveX[p] - motionX[p] / length
            motionY[p] = driveY[p] - motionY[p] / length
        }
    }

    private fun markBoundaries() {
        boundaries.fill(0)
        rate.fill(0.0)
        effect.fill(null)
        for (fronts in collisionFronts) for (front in fronts) {
            front.length = 0.0
            front.x = 0.0
            front.y = 0.0
        }
        for (i in 0 until count) {
            markEdge(i, east[i], eastward = true)
            markEdge(i, south[i], eastward = false)
        }
        // Widen each belt into its own plate without carrying uplift across the trench.
        repeat(2) {
            for (i in 0 until count) {
                var strongest = rate[i]
                var kind = effect[i]
                topology.neighbors(i) { j ->
                    val spread = rate[j] * 0.55
                    if (spread > strongest && owner[j] == owner[i] && continental[j] == continental[i]) {
                        strongest = spread
                        kind = effect[j]
                    }
                }
                nextRate[i] = strongest
                nextEffect[i] = kind
            }
            rate = nextRate.also { nextRate = rate }
            effect = nextEffect.also { nextEffect = effect }
        }
    }

    private fun markEdge(i: Int, j: Int, eastward: Boolean) {
        val p = owner[i]
        val q = owner[j]
        if (p == q) return
        // The seeded drive keeps building relief where the plates push against the collision.
        val speed = normalSpeed(i, j, driveX[p] - driveX[q], driveY[p] - driveY[q], eastward) { nx, ny, closing ->
            if (closing > 0.0 && continental[i] && continental[j]) {
                val front = collisionFronts[minOf(p, q)][abs(p - q) - 1]
                val length = if (eastward) cellHeight else cellWidth
                val push = (if (p < q) 0.5 else -0.5) * length * closing
                front.length += length
                front.x += push * nx
                front.y += push * ny
            }
        }
        val type = when {
            speed == 0.0 -> PlateBoundary.TRANSFORM
            speed > 0 && continental[i] && continental[j] -> PlateBoundary.COLLISION
            speed > 0 -> PlateBoundary.SUBDUCTION
            continental[i] && continental[j] -> PlateBoundary.RIFT
            else -> PlateBoundary.SPREADING
        }
        if (boundaries[j] == 0.toByte() || type != PlateBoundary.TRANSFORM) boundaries[j] = type.ordinal.toByte()
        when (type) {
            PlateBoundary.COLLISION -> {
                force(i, speed, Deformation.MOUNTAINS)
                force(j, speed, Deformation.MOUNTAINS)
            }
            PlateBoundary.RIFT, PlateBoundary.SPREADING -> {
                force(i, -speed, if (continental[i]) Deformation.RIFT else Deformation.RIDGE)
                force(j, -speed, if (continental[j]) Deformation.RIFT else Deformation.RIDGE)
            }
            PlateBoundary.SUBDUCTION -> {
                val overriding = overridingPlate(i, j)
                force(overriding, speed, Deformation.ARC)
                force(if (overriding == i) j else i, speed, Deformation.TRENCH)
            }
            else -> Unit
        }
    }

    private fun overridingPlate(i: Int, j: Int) =
        if (continental[i] || !continental[j] && owner[i] < owner[j]) i else j

    private fun transportSpeed(i: Int, j: Int): Double {
        val p = owner[i]
        val q = owner[j]
        return normalSpeed(i, j, motionX[p] - motionX[q], motionY[p] - motionY[q])
    }

    private fun plateSide(tile: Int, p: Int, q: Int) = when (owner[tile]) {
        p -> -1
        q -> 1
        else -> 0
    }

    private inline fun normalSpeed(
        i: Int, j: Int, u: Double, v: Double, eastward: Boolean? = null,
        observe: (Double, Double, Double) -> Unit = { _, _, _ -> }
    ): Double {
        val p = owner[i]
        val q = owner[j]
        // Estimate the normal from the plate regions around the edge so diagonal boundaries
        // do not alternate between unrelated tectonic effects at every stair step.
        var nx = (plateSide(east[i], p, q) + plateSide(east[j], p, q) -
            plateSide(west[i], p, q) - plateSide(west[j], p, q)) / cellWidth
        var ny = (plateSide(south[i], p, q) + plateSide(south[j], p, q) -
            plateSide(north[i], p, q) - plateSide(north[j], p, q)) / cellHeight
        if (eastward == null) {
            val dx = periodicDelta((j % width - i % width) * cellWidth, REFERENCE_WIDTH)
            val dy = periodicDelta((j / width - i / width) * cellHeight, REFERENCE_HEIGHT)
            if (nx * dx + ny * dy <= 0.0) return 0.0
        } else if ((if (eastward) nx else ny) <= 0.0) {
            nx = if (eastward) 1.0 else 0.0
            ny = if (eastward) 0.0 else 1.0
        }
        val closing = nx * u + ny * v
        if (abs(closing) <= 0.25 * abs(nx * v - ny * u)) return 0.0
        val length = hypot(nx, ny)
        val speed = closing / length
        observe(nx / length, ny / length, speed)
        return speed
    }

    private fun force(i: Int, speed: Double, kind: Deformation) {
        if (speed > rate[i]) {
            rate[i] = speed
            effect[i] = kind
        }
    }

    private fun deform(myr: Double) {
        val mountainHeight = world.settings.mountainRelief
        for (i in 0 until count) {
            val observed = contact[i].toInt()
            val kind = if (observed == 0) effect[i] ?: continue else Deformation.entries[observed - 1]
            val continuous = if (effect[i] == kind) (rate[i] * myr * 0.3).coerceAtMost(1.0) else 0.0
            val response = if (observed == 0) continuous else maxOf(contactResponse, continuous)
            contact[i] = 0
            val h = elevation[i]
            val target = when (kind) {
                Deformation.MOUNTAINS -> world.seaLevel + mountainHeight * (1.1 + 0.4 * relief[i])
                Deformation.ARC -> world.seaLevel + mountainHeight *
                    (if (continental[i]) 0.72 + 0.4 * relief[i] else 0.6 * relief[i] - 0.04)
                Deformation.TRENCH -> oceanFloor - 0.14
                Deformation.RIFT -> riftFloor
                Deformation.RIDGE -> oceanFloor + 0.05
            }
            val difference = if (kind == Deformation.TRENCH || kind == Deformation.RIFT)
                minOf(0.0, target - h) else maxOf(0.0, target - h)
            elevation[i] += response * difference
        }
    }

    private fun erode(myr: Double, rain: DoubleArray, drainage: SurfaceWaterSnapshot?) {
        val strength = world.settings.erosionStrength
        if (strength == 0.0) return
        changes.fill(0.0)
        for (i in 0 until count) {
            val h = elevation[i]
            if (h <= world.seaLevel) {
                // Spread sediment into lower seabed nearby, softening narrow scars from fresh crust.
                topology.neighbors(i) { j ->
                    if (elevation[j] < h) {
                        val sediment = (h - elevation[j]) * strength * myr * 0.025
                        changes[i] -= sediment
                        changes[j] += sediment
                    }
                }
                continue
            }
            if (rain[i] <= 0.0) continue
            val x = i % width
            val y = i / width
            var next = i
            if (drainage != null && !drainage.isVirtualSpillLink(x, y)) {
                val routed = drainage.downstreamTileIndex(x, y)
                if (routed >= 0 && elevation[routed] < h) next = routed
            }
            if (next == i) topology.neighbors(i) { if (elevation[it] < elevation[next]) next = it }
            if (next == i) continue
            val rate = 0.025 * strength * (rain[i] / 1000).coerceAtMost(2.0)
            val sediment = (h - elevation[next]) * rate * myr
            changes[i] -= sediment
            changes[next] += sediment
        }
        for (i in 0 until count) elevation[i] += changes[i]
    }

    private fun publishPlates() {
        val present = BooleanArray(sites.size)
        for (p in owner) present[p] = true
        world.plateIds = owner.copyOf()
        world.plateBoundaries = boundaries.copyOf()
        world.plateCount = present.count { it }
        world.movingPlateCount = world.plateCount
    }

    private fun index(x: Int, y: Int) = worldIndex(x, y, width, height)
}
