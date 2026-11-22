package terra.world

import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.exp
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.random.Random
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.PlatePartition.Point
import terra.world.TerrainGenerator.Companion.REFERENCE_HEIGHT
import terra.world.TerrainGenerator.Companion.REFERENCE_WIDTH

/** Moves a surface partition and samples rigid plate-local terrain through it. */
internal class SharedTectonics(
    private val world: World,
    private val sites: List<CrustPlate> = crustPlates(Random(world.seed xor 0x36ac71)),
    initialOwners: IntArray? = null
) {
    private val width = world.width
    private val height = world.height
    private val count = width * height
    private val topology = PlateTopology(width, height)
    private val owners = IntArray(count)
    private val reliefNoise = DoubleArray(count)
    private val weathering = TerrainWeathering(world, reliefNoise, topology)
    private val surface = DoubleArray(count)
    private val beforeWeather = DoubleArray(count)
    private val local = IntArray(count)
    private val trees = DoubleArray(count)
    private val grasses = DoubleArray(count)
    private val oldTrees = DoubleArray(count)
    private val oldGrasses = DoubleArray(count)
    private val plates = Array(sites.size) { Rock(count) }
    private val active = BooleanArray(sites.size) { true }
    private val materialHoldUntil = DoubleArray(sites.size)
    private val dragAge = DoubleArray(sites.size * sites.size)
    private val polarity = IntArray(dragAge.size) { -1 }
    private val drive = sites.map { Point(it.u * 0.24 * width / REFERENCE_WIDTH, it.v * 0.24 * height / REFERENCE_HEIGHT) }
    private val collisionLength = DoubleArray(dragAge.size)
    private var partition: PlatePartition
    private var publishedPartition: PlatePartition? = null
    private var fronts: List<Front>
    private var contactPositions: Array<PlatePartition.ContactPosition?>
    private var contactOffsets: Array<Point>
    private var pinnedUntil: DoubleArray
    private var lastProposalFailure: String? = null

    var effectiveYears = 0.0
        private set
    var heldSteps = 0
        private set
    var lastHoldReason: String? = null
        private set
    var constrainedMoves = 0
        private set
    var addedRock = 0.0
        private set
    var recycledRock = 0.0
        private set
    var shortenedRock = 0.0
        private set
    var riftedRock = 0.0
        private set
    val plateCount get() = active.count { it }

    private class Rock(count: Int) {
        var offset = Point(0.0, 0.0)
        val kind = ByteArray(count)
        val thickness = DoubleArray(count)
        val birth = DoubleArray(count)
        val relief = DoubleArray(count)
        var continental = 0
        var samples = 0
        val touched = IntArray(count) { -1 }
    }

    private data class Front(val type: PlateBoundary, val normal: Point, val below: Int = -1)
    private data class Edit(val plate: Int, val at: Int, val edge: Int, val entering: Boolean)

    init {
        seedPlateTerrain(world, sites, owners, reliefNoise)
        if (initialOwners != null) initialOwners.copyInto(owners)
        else topology.repair(owners, sites.size)
        partition = PlatePartition.trace(width, height, owners, smooth = initialOwners == null)
        contactPositions = partition.contactPositions()
        contactOffsets = Array(partition.points.size) { Point(0.0, 0.0) }
        pinnedUntil = DoubleArray(partition.points.size)
        for (i in owners.indices) {
            val plate = plates[owners[i]]
            val elevation = world[i % width, i / width].elevation
            val kind = if (elevation >= world.seaLevel - 0.08) CONTINENT else OCEAN
            put(plate, i, kind, if (kind == CONTINENT) 30.0 else 7.0, -40.0, 0.0)
            plate.relief[i] = elevation - height(plate, i, 0.0)
        }
        for (p in plates.indices) active[p] = plates[p].samples > 0
        fronts = classify()
        publish()
    }

    fun advance(years: Double, rainMmPerYear: DoubleArray, drainage: SurfaceWaterSnapshot? = null, speedMultiplier: Double) {
        val end = effectiveYears + years * speedMultiplier
        if (end <= effectiveYears) return
        world.copyVegetation(oldTrees, oldGrasses)
        val oldOffsets = plates.map { it.offset }
        // Keep large direct advances in the same weathering intervals as the normal live clock.
        while (effectiveYears < end) {
            val weatherEnd = minOf(end, effectiveYears + 1_000_000)
            val myr = (weatherEnd - effectiveYears) / 1_000_000
            integrate(myr, effectiveYears / 1_000_000)
            effectiveYears = weatherEnd
            compose()
            if (world.settings.erosionStrength > 0.0) {
                surface.copyInto(beforeWeather)
                weathering.apply(surface, myr, rainMmPerYear, drainage)
                for (i in surface.indices) {
                    val index = local[i]
                    if (index >= 0) plates[owners[i]].relief[index] += surface[i] - beforeWeather[i]
                }
            }
        }
        for (i in owners.indices) {
            val p = owners[i]
            val offset = partition.delta(oldOffsets[p], plates[p].offset)
            val at = local[i]
            val newCrust = at < 0 || plates[p].birth[at] > end / 1_000_000 - years * speedMultiplier / 1_000_000
            trees[i] = if (newCrust) 0.0 else blendCover(oldTrees, i, offset)
            grasses[i] = if (newCrust) 0.0 else blendCover(oldGrasses, i, offset).coerceAtMost(1 - trees[i])
        }
        publish()
        world.applyGeography(surface, trees, grasses)
    }

    private fun blendCover(values: DoubleArray, i: Int, offset: Point): Double {
        val x = i % width - offset.x
        val y = i / width - offset.y
        val ix = floor(x).toInt()
        val iy = floor(y).toInt()
        val fx = x - ix
        val fy = y - iy
        val a = values[worldIndex(ix, iy, width, height)] * (1 - fx) + values[worldIndex(ix + 1, iy, width, height)] * fx
        val b = values[worldIndex(ix, iy + 1, width, height)] * (1 - fx) + values[worldIndex(ix + 1, iy + 1, width, height)] * fx
        return a * (1 - fy) + b * fy
    }

    private fun integrate(myr: Double, now: Double) {
        var remaining = myr
        var time = now
        // At most eight proposals per interval. A failed move cannot postpone weathering.
        repeat(8) {
            if (remaining < 1e-10) return
            closeNarrowOcean()
            val motion = velocities()
            var amount = minOf(remaining, 0.25 / motion.maxOf { it.length() })
            var accepted = false
            for (attempt in 0..3) {
                if (move(amount, time, motion)) {
                    time += amount
                    remaining -= amount
                    accepted = true
                    break
                }
                amount *= 0.5
            }
            if (!accepted) {
                heldSteps++
                lastHoldReason = lastProposalFailure
                return
            }
        }
        if (remaining > 1e-10) {
            heldSteps++
            lastHoldReason = "substep budget"
        }
    }

    private fun move(myr: Double, now: Double, motion: List<Point>): Boolean {
        if (motion.all { it.length() < PlatePartition.EPS }) return true
        val moving = if (materialHoldUntil.any { it > now }) motion.mapIndexed { i, velocity ->
            if (materialHoldUntil[i] > now) Point(0.0, 0.0) else velocity
        } else motion
        if (moving.all { it.length() < PlatePartition.EPS }) return false
        val before = partition
        val dx = DoubleArray(before.points.size)
        val dy = DoubleArray(before.points.size)
        val weight = DoubleArray(before.points.size)
        for ((id, edge) in before.edges.withIndex()) {
            val front = fronts[id]
            val left = moving[edge.left]
            val right = moving[edge.right]
            val midpoint = (left + right) * 0.5
            val velocity = if (front.below < 0) midpoint else {
                val upper = moving[edge.other(front.below)]
                midpoint + front.normal * (upper - midpoint).dot(front.normal)
            }
            val length = before.vector(id).length()
            for (vertex in intArrayOf(edge.a, edge.b)) {
                dx[vertex] += velocity.x * length
                dy[vertex] += velocity.y * length
                weight[vertex] += length
            }
        }
        val contacts = ArrayList<Int>()
        val points = before.points.mapIndexed { i, p ->
            if (weight[i] == 0.0 || pinnedUntil[i] > now) p
            else {
                val contact = contactPositions[i]
                val tension = if (contact == null) Point(0.0, 0.0) else {
                    // Junctions can translate freely. Limit differential drift along the contact.
                    val target = contactOffsets[contact.from] * (1 - contact.fraction) +
                        contactOffsets[contact.to] * contact.fraction
                    val strain = target - contactOffsets[i]
                    strain * minOf(0.24, 0.32 / maxOf(PlatePartition.EPS, strain.length()))
                }
                val offset = (Point(dx[i] / weight[i], dy[i] / weight[i]) + before.rounding(i, moving) + tension) * myr
                before.wrap(p + offset * minOf(1.0, 0.25 / offset.length()))
            }
        }.toMutableList()
        var proposed = PlatePartition(width, height, points.toList(), before.edges, owners.first())
        var valid = proposed.valid(before)
        var constrained = false
        // Dampen pinching edges locally before pinning them. Revalidate the entire embedding.
        val damped = BooleanArray(points.size)
        for (attempt in 0 until 4) {
            if (valid || proposed.conflict.isEmpty()) break
            var changed = false
            for (vertex in proposed.conflict) if (points[vertex] != before.points[vertex]) {
                val original = before.points[vertex]
                if (damped[vertex]) {
                    points[vertex] = original
                    contacts.add(vertex)
                } else {
                    points[vertex] = before.wrap(original + before.delta(original, points[vertex]) * 0.5)
                    damped[vertex] = true
                }
                changed = true
            }
            if (!changed) break
            constrained = true
            proposed = PlatePartition(width, height, points.toList(), before.edges, owners.first())
            valid = proposed.valid(before)
        }
        if (!valid) {
            // Retain constraints learned by a rejected proposal. The half-step retry starts from
            // the same accepted geometry but needn't rediscover the same jam.
            for (vertex in contacts + proposed.conflict.toList()) pinnedUntil[vertex] = now + 3.0
            lastProposalFailure = proposed.validationFailure
            return false
        }
        val offsets = plates.mapIndexed { p, plate -> before.wrap(plate.offset + moving[p] * myr) }
        val edits = crossedSamples(before, proposed, offsets)
        val loses = IntArray(plates.size)
        val gains = IntArray(plates.size)
        val lostContinent = IntArray(plates.size)
        val lostOceanToOther = IntArray(plates.size)
        for (edit in edits) if (edit.entering) gains[edit.plate]++ else {
            loses[edit.plate]++
            if (plates[edit.plate].kind[edit.at] == CONTINENT) lostContinent[edit.plate]++
            else if (fronts[edit.edge].below != edit.plate) lostOceanToOther[edit.plate]++
        }
        val blocked = plates.indices.filter { p ->
            val plate = plates[p]
            lostContinent[p] > 0 && lostContinent[p] == plate.continental ||
                lostOceanToOther[p] > 0 && loses[p] - lostContinent[p] == plate.samples - plate.continental ||
                active[p] && loses[p] > 0 && loses[p] == plate.samples && (gains[p] > 0 || plate.continental > 0)
        }
        if (blocked.isNotEmpty()) {
            // Keep this margin and its material together while unrelated plates keep moving.
            for (p in blocked) materialHoldUntil[p] = now + 3.0
            for (edge in before.edges) if (edge.left in blocked || edge.right in blocked) {
                pinnedUntil[edge.a] = now + 3.0
                pinnedUntil[edge.b] = now + 3.0
            }
            lastProposalFailure = "last same-type sample has no receiving margin"
            return false
        }

        for (edit in edits) if (edit.entering) plates[edit.plate].touched[edit.at] = -2
        for (edit in edits) if (!edit.entering) plates[edit.plate].touched[edit.at] = -3
        for (edit in edits) if (edit.entering) enter(edit, now + myr)
        for (edit in edits) if (!edit.entering) exit(edit, proposed, offsets)
        for (edit in edits) plates[edit.plate].touched[edit.at] = -1
        plates.indices.forEach { plates[it].offset = offsets[it] }
        for (i in points.indices) contactOffsets[i] += before.delta(before.points[i], proposed.points[i])
        partition = proposed
        for (vertex in contacts) pinnedUntil[vertex] = now + 3.0
        if (constrained || moving !== motion) constrainedMoves++
        for (i in dragAge.indices) dragAge[i] = if (collisionLength[i] > 0.0) dragAge[i] + myr else 0.0
        fronts = classify()
        return true
    }

    private fun velocities(): List<Point> {
        collisionLength.fill(0.0)
        val loadX = DoubleArray(plates.size)
        val loadY = DoubleArray(plates.size)
        val length = DoubleArray(plates.size)
        for ((id, edge) in partition.edges.withIndex()) if (fronts[id].type == PlateBoundary.COLLISION) {
            val normal = fronts[id].normal
            val closing = (drive[edge.left] - drive[edge.right]).dot(normal).coerceAtLeast(0.0)
            val pair = pair(edge.left, edge.right)
            val span = partition.vector(id).length()
            collisionLength[pair] += span
            val push = 0.425 * (1 - exp(-dragAge[pair] / 8.0)) * closing * span
            loadX[edge.left] += normal.x * push
            loadY[edge.left] += normal.y * push
            loadX[edge.right] -= normal.x * push
            loadY[edge.right] -= normal.y * push
            length[edge.left] += span
            length[edge.right] += span
        }
        return drive.mapIndexed { p, v ->
            if (!active[p]) Point(0.0, 0.0) else v - Point(loadX[p], loadY[p]) * (1 / maxOf(2.0, length[p]))
        }
    }

    private fun classify(): List<Front> {
        val seen = BooleanArray(polarity.size)
        val result = partition.edges.mapIndexed { id, edge ->
            val normal = partition.normal(id)
            val relative = drive[edge.left] - drive[edge.right]
            val closing = relative.dot(normal)
            if (abs(closing) <= 0.25 * abs(relative.cross(normal))) return@mapIndexed Front(PlateBoundary.TRANSFORM, normal)
            val center = partition.middle(id)
            val a = nearest(edge.left, center - normal * 0.55)
            val b = nearest(edge.right, center + normal * 0.55)
            val left = plates[edge.left]
            val right = plates[edge.right]
            val c = a >= 0 && left.kind[a] == CONTINENT
            val d = b >= 0 && right.kind[b] == CONTINENT
            if (closing < 0) {
                val rift = c && d && maxOf(left.thickness[a], right.thickness[b]) > 12.0
                Front(if (rift) PlateBoundary.RIFT else PlateBoundary.SPREADING, normal)
            } else if (c && d) Front(PlateBoundary.COLLISION, normal)
            else {
                val pair = pair(edge.left, edge.right)
                val below = when {
                    c -> edge.right
                    d -> edge.left
                    else -> {
                        seen[pair] = true
                        if (polarity[pair] < 0) {
                            val ageLeft = if (a >= 0) left.birth[a] else 0.0
                            val ageRight = if (b >= 0) right.birth[b] else 0.0
                            polarity[pair] = when {
                                ageLeft < ageRight -> edge.left
                                ageRight < ageLeft -> edge.right
                                else -> maxOf(edge.left, edge.right)
                            }
                        }
                        polarity[pair]
                    }
                }
                Front(PlateBoundary.SUBDUCTION, normal, below)
            }
        }
        for (i in seen.indices) if (!seen[i]) polarity[i] = -1
        return result
    }

    private fun pair(a: Int, b: Int) = minOf(a, b) * plates.size + maxOf(a, b)

    private fun crossedSamples(before: PlatePartition, after: PlatePartition, offsets: List<Point>): List<Edit> {
        val edits = ArrayList<Edit>()
        for ((id, edge) in before.edges.withIndex()) for (p in intArrayOf(edge.left, edge.right)) {
            val plate = plates[p]
            val a = before.points[edge.a] - plate.offset
            val b = a + before.vector(id)
            val start = after.points[edge.a] - offsets[p]
            val end = after.points[edge.b] - offsets[p]
            val c = a + before.delta(a, start)
            val d = b + before.delta(b, end)
            if ((c - a).length() + (d - b).length() < PlatePartition.EPS) continue
            val x0 = ceil(minOf(a.x, b.x, c.x, d.x) - 0.5 - PlatePartition.EPS).toInt()
            val x1 = floor(maxOf(a.x, b.x, c.x, d.x) - 0.5 + PlatePartition.EPS).toInt()
            val y0 = ceil(minOf(a.y, b.y, c.y, d.y) - 0.5 - PlatePartition.EPS).toInt()
            val y1 = floor(maxOf(a.y, b.y, c.y, d.y) - 0.5 + PlatePartition.EPS).toInt()
            for (y in y0..y1) for (x in x0..x1) {
                val at = worldIndex(x, y, width, height)
                val pos = Point(x + 0.5, y + 0.5) + offsets[p]
                val had = plate.kind[at] != EMPTY
                val has = after.owner(pos.x, pos.y) == p
                if (had == has) continue
                val prior = plate.touched[at]
                if (prior < 0) {
                    plate.touched[at] = edits.size
                    edits += Edit(p, at, id, has)
                } else if (edgeDistance(after, id, pos) < edgeDistance(after, edits[prior].edge, pos)) {
                    edits[prior] = Edit(p, at, id, has)
                }
            }
        }
        for (edit in edits) plates[edit.plate].touched[edit.at] = -1
        return edits
    }

    private fun edgeDistance(shape: PlatePartition, edge: Int, point: Point): Double {
        val direction = shape.vector(edge)
        val offset = shape.delta(shape.points[shape.edges[edge].a], point)
        return (offset - direction * ((offset.dot(direction) / direction.dot(direction)).coerceIn(0.0, 1.0))).length()
    }

    private fun enter(edit: Edit, now: Double) {
        val plate = plates[edit.plate]
        val front = fronts[edit.edge]
        val donor = nearLocal(plate, edit.at % width, edit.at / width,
            if (front.type == PlateBoundary.RIFT) CONTINENT else EMPTY, retainedOnly = true)
        if (front.type == PlateBoundary.SPREADING) {
            val thickness = 7.0
            put(plate, edit.at, OCEAN, thickness, now, 0.012 * reliefNoise[edit.at])
            addedRock += thickness
        } else {
            val source = if (donor >= 0) donor else plate.kind.indices.firstOrNull {
                val kind = plate.kind[it]
                kind != EMPTY && plate.touched[it] != -3 &&
                    (front.type != PlateBoundary.RIFT || kind == CONTINENT)
            } ?: return
            val amount = splitRock(plate, source, edit.at)
            if (front.type == PlateBoundary.RIFT && plate.kind[edit.at] == CONTINENT) riftedRock += amount
        }
    }

    private fun splitRock(plate: Rock, source: Int, target: Int): Double {
        val amount = plate.thickness[source] * 0.5
        put(plate, target, plate.kind[source], amount, plate.birth[source], plate.relief[source])
        plate.thickness[source] -= amount
        return amount
    }

    private fun exit(edit: Edit, proposed: PlatePartition, offsets: List<Point>) {
        val plate = plates[edit.plate]
        val kind = plate.kind[edit.at]
        val thickness = plate.thickness[edit.at]
        val front = fronts[edit.edge]
        if (kind == OCEAN && front.type == PlateBoundary.SUBDUCTION && front.below == edit.plate) {
            recycledRock += thickness
            val edge = proposed.edges[edit.edge]
            val upper = edge.other(edit.plate)
            val inward = front.normal * if (upper == edge.right) 1.0 else -1.0
            val target = proposed.middle(edit.edge) + inward * 2.5 - offsets[upper]
            val receiver = nearLocal(plates[upper], floor(target.x).toInt(), floor(target.y).toInt(), retainedOnly = true)
            if (receiver >= 0) {
                val arc = thickness * (0.18 + 0.15 * maxOf(0.0, reliefNoise[receiver]))
                plates[upper].thickness[receiver] += arc
                addedRock += arc
            }
        } else {
            val x = edit.at % width
            val y = edit.at / width
            val targets = if (kind == CONTINENT && (front.type == PlateBoundary.COLLISION ||
                    front.type == PlateBoundary.SUBDUCTION && front.below == edit.plate)) {
                belt(plate, x, y).also { shortenedRock += thickness }
            } else emptyList()
            if (targets.isNotEmpty()) {
                val share = thickness / targets.size
                for (at in targets) plate.thickness[at] += share
            } else {
                var receiver = nearLocal(plate, x, y, kind, retainedOnly = true)
                if (receiver < 0) receiver = plate.kind.indices.firstOrNull { plate.kind[it] == kind && plate.touched[it] != -3 } ?: -1
                check(receiver >= 0)
                plate.thickness[receiver] += thickness
            }
        }
        put(plate, edit.at, EMPTY, 0.0, 0.0, 0.0)
    }

    private fun belt(plate: Rock, x: Int, y: Int): List<Int> {
        val destinations = ArrayList<Int>(8)
        for (dy in -3..3) for (dx in -3..3) if (dx * dx + dy * dy <= 10) {
            val at = worldIndex(x + dx, y + dy, width, height)
            if (plate.kind[at] == CONTINENT && plate.touched[at] != -3) destinations.add(at)
        }
        return destinations
    }

    private fun put(plate: Rock, at: Int, kind: Byte, thickness: Double, birth: Double, relief: Double) {
        if (plate.kind[at] != EMPTY) plate.samples--
        if (plate.kind[at] == CONTINENT) plate.continental--
        plate.kind[at] = kind
        if (kind != EMPTY) plate.samples++
        if (kind == CONTINENT) plate.continental++
        plate.thickness[at] = thickness
        plate.birth[at] = birth
        plate.relief[at] = relief
    }

    private fun nearest(p: Int, worldPoint: Point): Int {
        val point = worldPoint - plates[p].offset
        return nearLocal(plates[p], floor(point.x).toInt(), floor(point.y).toInt())
    }

    private fun nearLocal(plate: Rock, x: Int, y: Int, kind: Byte = EMPTY, retainedOnly: Boolean = false): Int {
        var best = -1
        var distance = 17
        for (dy in -3..3) for (dx in -3..3) {
            val candidate = dx * dx + dy * dy
            if (candidate >= distance) continue
            val at = worldIndex(x + dx, y + dy, width, height)
            if (plate.kind[at] != EMPTY && (kind == EMPTY || plate.kind[at] == kind) &&
                (!retainedOnly || plate.touched[at] != -3)) {
                best = at
                distance = candidate
                if (candidate == 0) return at
            }
        }
        return best
    }

    private fun height(plate: Rock, i: Int, now: Double): Double {
        val continent = plate.kind[i] == CONTINENT
        val reference = if (continent) 30.0 else 7.0
        val excess = plate.thickness[i] - reference
        val uplift = if (excess > 0) excess / (1 + excess / 65) else excess
        val baseline = if (continent) 0.05 else -0.23 + 0.10 * exp(-(now - plate.birth[i]).coerceAtLeast(0.0) / 50)
        return world.seaLevel + baseline + uplift * if (continent) 0.015 else 0.014
    }

    private fun compose() {
        partition.rasterize(owners)
        val now = effectiveYears / 1_000_000
        for (i in owners.indices) {
            val plate = plates[owners[i]]
            val x = i % width - plate.offset.x
            val y = i / width - plate.offset.y
            val ix = floor(x).toInt()
            val iy = floor(y).toInt()
            val fx = x - ix
            val fy = y - iy
            var sum = 0.0
            var support = 0.0
            var closest = -1
            var weight = -1.0
            for (dy in 0..1) for (dx in 0..1) {
                val at = worldIndex(ix + dx, iy + dy, width, height)
                if (plate.kind[at] == EMPTY) continue
                val w = (if (dx == 0) 1 - fx else fx) * (if (dy == 0) 1 - fy else fy)
                sum += w * (height(plate, at, now) + plate.relief[at])
                support += w
                if (w > weight) { closest = at; weight = w }
            }
            if (support < 1e-8) closest = nearLocal(plate, x.roundToInt(), y.roundToInt())
            local[i] = closest
            surface[i] = when {
                support > 1e-8 -> sum / support
                closest >= 0 -> height(plate, closest, now) + plate.relief[closest]
                else -> world.seaLevel - 0.17
            }
        }
        beforeWeather.fill(0.0)
        for ((id, edge) in partition.edges.withIndex()) {
            val front = fronts[id]
            if (front.below < 0) continue
            val mid = partition.middle(id)
            val side = if (front.below == edge.left) -1.0 else 1.0
            val point = mid + front.normal * side * 0.6
            val i = worldIndex(floor(point.x).toInt(), floor(point.y).toInt(), width, height)
            if (owners[i] == front.below && surface[i] < world.seaLevel) beforeWeather[i] = 0.025
        }
        for (i in surface.indices) surface[i] -= beforeWeather[i]
    }

    private fun publish() {
        val labels = ByteArray(count)
        for (i in owners.indices) {
            val west = topology.west[i]
            val north = topology.north[i]
            val other = when {
                owners[west] != owners[i] -> owners[west]
                owners[north] != owners[i] -> owners[north]
                else -> continue
            }
            val point = Point(i % width + 0.5, i / width + 0.5)
            val edge = partition.nearestEdge(owners[i], other, point)
            if (edge >= 0) labels[i] = fronts[edge].type.ordinal.toByte()
        }
        world.plateIds = owners.copyOf()
        world.plateBoundaries = labels
        if (partition !== publishedPartition) {
            world.plateLines = partition.edges.mapIndexed { i, edge ->
                val a = partition.points[edge.a]
                val b = a + partition.vector(i)
                PlateLine(a.x, a.y, b.x, b.y, fronts[i].type)
            }
            publishedPartition = partition
        }
        world.plateCount = plateCount
        world.movingPlateCount = plates.indices.count { active[it] && drive[it].length() > 0 }
    }

    private fun closeNarrowOcean() {
        for (p in plates.indices) {
            val plate = plates[p]
            if (!active[p] || plate.continental != 0) continue
            val edges = partition.edges.indices.filter { partition.edges[it].left == p || partition.edges[it].right == p }
            if (edges.isEmpty() || plate.samples > edges.size) continue
            val groups = edges.groupBy { partition.edges[it].other(p) }
            if (groups.size != 2 || groups.values.any { rim ->
                    rim.none { fronts[it].below == p } || rim.sumOf { id ->
                        val edge = partition.edges[id]
                        partition.vector(id).length() * (drive[edge.left] - drive[edge.right]).dot(fronts[id].normal)
                    } <= 0.0
                }) continue
            val closed = partition.closeStrip(p, groups.values.first(), groups.values.last()) ?: continue
            for (neighbor in groups.keys) {
                val rim = plates[neighbor]
                for (i in rim.kind.indices) if (rim.kind[i] == EMPTY) {
                    val point = Point(i % width + 0.5, i / width + 0.5) + rim.offset
                    if (partition.owner(point.x, point.y) != p || closed.owner(point.x, point.y) != neighbor) continue
                    val source = nearLocal(rim, i % width, i / width)
                    if (source >= 0) splitRock(rim, source, i)
                }
            }
            for (i in plate.kind.indices) if (plate.kind[i] == OCEAN) {
                recycledRock += plate.thickness[i]
                put(plate, i, EMPTY, 0.0, 0.0, 0.0)
            }
            active[p] = false
            partition = closed
            contactPositions = closed.contactPositions()
            contactOffsets = Array(closed.points.size) { Point(0.0, 0.0) }
            pinnedUntil = DoubleArray(closed.points.size)
            fronts = classify()
        }
    }

    internal fun inventory(): Double = plates.sumOf { it.thickness.sum() }

    internal fun geometryValid() = partition.valid()
    internal fun geometryOwner(x: Double, y: Double) = partition.owner(x, y)

    private companion object {
        const val EMPTY: Byte = 0
        const val OCEAN: Byte = 1
        const val CONTINENT: Byte = 2
    }
}
