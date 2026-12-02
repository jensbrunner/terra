package terra.world

import terra.hydrology.HydrologyTopology
import kotlin.math.*
import kotlin.random.Random

/**
 * Plates carry their own triangular mesh footprints. A column moves by rotating its reference frame.
 * Interaction edits only overlapping or newly exposed margins. The globe samples those footprints
 * for presentation, runoff and boundary forces.
 */
internal class Tectonics(
    private val surface: IcosphereSurface,
    private val stepYears: Long,
    private val seed: Int,
    initialContinental: DoubleArray,
    initialHeight: (Int) -> Double,
    state: TectonicState? = null
) {
    private val count = surface.tileCount
    private val meanSpacing = sqrt(4 * PI / count)
    private val area = DoubleArray(count) { surface.areaFraction(it) * count }
    private val stride = surface.edgeNeighborCount
    private val neighbors = IntArray(count * stride) { surface.neighbor(it / stride, it % stride) }
    private val position = Array(count, surface::unitPosition)
    private val sampleTiles = IntArray(IcosphereSurface.MAX_SAMPLES)
    private val sampleWeights = DoubleArray(IcosphereSurface.MAX_SAMPLES)
    private val dt = stepYears / 1e6
    private val meanCellArea = PlanetScale.SURFACE_SQUARE_METRES / count
    // The diffusion time across one cell scales with its area.
    private val sedimentSpreadMyr = 12.0 * (IcosphereSurface.tileCount(IcosphereSurface.DEFAULT_FREQUENCY).toDouble() / count)
    private val erosionSteps = (2.0 / dt).roundToLong()
    private var tick = state?.tick ?: 0
    private val myr get() = tick * dt
    val nextStepYear get() = (tick + 1) * stepYears
    private val plates = state?.plates?.map(::copyPlate)?.toMutableList() ?: initialize(initialContinental, initialHeight)
    private var nextPlateId = state?.nextPlateId ?: (1 + plates.maxOf { it.id })
    private val owner = IntArray(count)
    private val local = IntArray(count)
    private val covered = BooleanArray(count)
    private val queue = IntArray(count)
    private val transportQueue = IntArray(count)
    private val visited = IntArray(count)
    private var visit = 0
    private val priority = DoubleArray(count)
    private val boundary = Array(count) { PlateBoundary.INTERIOR }
    private val boundaryStrength = DoubleArray(count)
    private val vertical = DoubleArray(count)
    private val uplift = DoubleArray(count)
    private lateinit var mechanics: List<PlateMechanics>
    var oceanWaterCubicMetres: Double
        private set
    private var seaLevelMetres = 0.0

    init {
        project()
        contacts()
        // Old saves start at their recorded shoreline, which used the zero datum.
        oceanWaterCubicMetres = state?.oceanWaterCubicMetres ?: solidHeights().let { heights ->
            heights.indices.sumOf { max(0.0, -heights[it]) * area[it] } * meanCellArea
        }
    }

    fun checkpoint() = TectonicState(tick, nextPlateId, plates.map(::copyPlate), oceanWaterCubicMetres)

    private fun copyPlate(plate: CrustPlate) =
        plate.copy(columns = Array(count) { plate.columns[it]?.copy() })

    private fun initialize(continental: DoubleArray, initialHeight: (Int) -> Double): MutableList<CrustPlate> {
        val random = Random(seed xor 0x6619fe)
        val nuclei = ArrayList<Int>()
        val biases = ArrayList<Double>()
        repeat(min(11, count / 3)) {
            val tile = (0 until count).maxBy { tile ->
                if (tile in nuclei) -10.0 else {
                    val spacing = nuclei.minOfOrNull { 1 - position[tile].dot(position[it]) } ?: 0.0
                    spacing + 0.19 * random.nextDouble()
                }
            }
            nuclei += tile
            biases += random.nextDouble(-0.13, 0.13)
        }
        val result = nuclei.mapIndexed { index, _ ->
            CrustPlate(index, PlateRotation.IDENTITY, mantle(index, 0.0), -80 * random.nextDouble(), arrayOfNulls(count))
        }.toMutableList()
        for (tile in 0 until count) {
            val index = nuclei.indices.maxBy { centers -> position[tile].dot(position[nuclei[centers]]) + biases[centers] }
            val fraction = continental[tile]
            val height = initialHeight(tile)
            val thickness = fraction * (33_000 + max(0.0, height - 280) * 2.7)
            val oceanAge = 17 + (105 - 86 * (1 - position[tile].dot(position[nuclei[index]])).coerceAtMost(1.0)) *
                (0.82 + 0.18 * sin(8 * position[tile].z + 5 * position[tile].x))
            val crust = CrustColumn(thickness, 0.0, -oceanAge, 0.0, -700 - 9 * oceanAge)
            val equilibrium = crust.elevation(0.0)
            // Keep the generated shallow shelf. The offshore slope joins it to cooled seafloor.
            val offshore = ((-height - 120) / 390).coerceIn(0.0, 1.0)
            val margin = ((1 - fraction) / 0.3).coerceIn(0.0, 1.0)
            val basin = offshore * offshore * (3 - 2 * offshore) * margin * margin * (3 - 2 * margin)
            crust.relief = height - equilibrium + basin * min(0.0, crust.oceanFloorElevation(0.0) - height)
            result[index].columns[tile] = crust
        }
        result.removeAll { plate -> plate.columns.all { it == null } }
        return result
    }

    fun step(): Long {
        tick++
        move()
        project()
        consumeOverlaps()
        fillGaps()
        plates.removeAll { plate -> plate.columns.all { it == null } }
        project()
        contacts()
        deform()
        if (tick % (8.0 / dt).roundToLong() == 0L) accreteFragments()
        if (tick % (4.0 / dt).roundToLong() == 0L) tryRift()
        plates.removeAll { plate -> plate.columns.all { it == null } }
        refreshView()
        return if (tick % erosionSteps == 0L) stepYears * erosionSteps else 0L
    }

    fun refreshView() {
        project()
        contacts()
    }

    private data class PlateMechanics(
        val size: Double, val age: Double, val center: Vector3, val minimumDot: Double
    ) {
        var torque = Vector3(0.0, 0.0, 0.0)
    }

    private fun summarize(plate: CrustPlate): PlateMechanics {
        var size = 0.0
        var oceanAge = 0.0
        var oceanArea = 0.0
        var center = Vector3(0.0, 0.0, 0.0)
        for (i in 0 until count) {
            val column = plate.columns[i] ?: continue
            size += area[i]
            center += position[i] * area[i]
            if (!column.isContinental) {
                oceanArea += area[i]
                oceanAge += min(180.0, myr - column.oceanFormed) * area[i]
            }
        }
        val direction = if (center.length() > 1e-8) center.normalized() else Vector3(0.0, 0.0, 1.0)
        var minimumDot = -1.0
        if (size > 0.0) {
            minimumDot = 1.0
            for (i in 0 until count) if (plate.columns[i] != null)
                minimumDot = min(minimumDot, position[i].dot(direction))
            // Expand by the chord radius so a cell crossing the cap cannot disappear.
            minimumDot -= surface.maxCellChord + 1e-10
        }
        return PlateMechanics(size, oceanAge / max(1e-8, oceanArea), plate.rotation.forward(direction), minimumDot)
    }

    private fun mantle(id: Int, time: Double): Vector3 {
        val random = Random(seed xor (id * 0x199e37))
        fun component(): Double {
            val phase = random.nextDouble(2 * PI)
            val period = random.nextDouble(230.0, 630.0)
            return 0.0055 * sin(phase + time * 2 * PI / period) +
                0.004 * sin(2 * phase - time * 2 * PI / (period * 1.7))
        }
        return Vector3(component(), component(), component())
    }

    private fun move() {
        val targets = plates.mapIndexed { index, plate ->
            val stats = mechanics[index]
            val forcing = mantle(plate.id, myr)
            // Keep recently rifted margins moving apart while the young basin develops.
            val inherited = exp(-max(0.0, myr - plate.born) / 34.0) * 0.86
            val drive = forcing * (1 - inherited) + plate.omega * inherited
            drive + stats.torque * (0.32 / sqrt(max(12.0, stats.size)))
        }
        val worldArea = mechanics.sumOf { it.size }
        var frame = Vector3(0.0, 0.0, 0.0)
        for (index in plates.indices) frame += targets[index] * (mechanics[index].size / worldArea)
        val response = -expm1(-dt / 14.0)
        for (index in plates.indices) {
            val plate = plates[index]
            val target = targets[index] - frame
            val updated = plate.omega + (target - plate.omega) * response
            val speed = updated.length()
            plate.omega = updated * min(1.0, 0.014 / max(1e-12, speed))
            plate.rotation = plate.rotation.advance(plate.omega, dt)
        }
    }

    private fun tileAt(p: Vector3) = surface.tileAtVector(p.x, p.y, p.z)

    private fun strength(index: Int, column: CrustColumn): Double {
        val stats = mechanics[index]
        // Broadly uniform polarity across an ocean-ocean contact, with buoyant basement overriding.
        return 2 * column.fraction + (if (column.isContinental) 2.0 else 0.0) +
            0.85 * (1 - stats.age / 180) + 0.07 * ln(1 + stats.size) + plates[index].id * 1e-7
    }

    private fun project() {
        mechanics = plates.map(::summarize)
        covered.fill(false)
        priority.fill(Double.NEGATIVE_INFINITY)
        for ((index, plate) in plates.withIndex()) {
            val shape = mechanics[index]
            for (tile in 0 until count) {
                val point = position[tile]
                if (shape.minimumDot > -1 && point.dot(shape.center) < shape.minimumDot) continue
                val source = tileAt(plate.rotation.inverse(point))
                val crust = plate.columns[source] ?: continue
                val score = strength(index, crust)
                if (score <= priority[tile]) continue
                priority[tile] = score
                owner[tile] = index
                local[tile] = source
                covered[tile] = true
            }
        }
        // The nearest margin supplies a display sample for sub-cell slivers. This adds no material.
        var tail = 0
        for (tile in 0 until count) if (covered[tile]) queue[tail++] = tile else owner[tile] = -1
        check(tail > 0) { "The planet has lost its crust." }
        var head = 0
        while (head < tail) {
            val tile = queue[head++]
            for (edge in tile * stride until (tile + 1) * stride) {
                val next = neighbors[edge]
                if (owner[next] >= 0) continue
                owner[next] = owner[tile]
                local[next] = local[tile]
                queue[tail++] = next
            }
        }
    }

    private fun support(plate: CrustPlate, worldPosition: Vector3): Double {
        val p = plate.rotation.inverse(worldPosition)
        val used = surface.sample(p, sampleTiles, sampleWeights)
        var covered = 0.0
        for (i in 0 until used) if (plate.columns[sampleTiles[i]] != null) covered += sampleWeights[i]
        return covered
    }

    private data class Accretion(val from: Int, val source: Int, val to: Int, val target: Int)

    private fun consumeOverlaps() {
        val displaced = ArrayList<Accretion>()
        for ((index, plate) in plates.withIndex()) for (source in 0 until count) {
            val column = plate.columns[source] ?: continue
            val p = plate.rotation.forward(position[source])
            val tile = tileAt(p)
            val otherIndex = owner[tile]
            val other = plates[otherIndex]
            if (!covered[tile] || other === plate) {
                column.overlapMyr = 0.0
                continue
            }
            val contact = tileAt(other.rotation.inverse(p))
            val over = other.columns[contact]
            if (over == null || strength(otherIndex, over) <= strength(index, column) || support(other, p) < 0.79) {
                column.overlapMyr = 0.0
                continue
            }
            column.overlapMyr += dt
            if (column.overlapMyr >= if (column.isContinental && over.isContinental) 3.5 else 1.5)
                displaced += Accretion(index, source, otherIndex, contact)
        }
        // Defer edits until the entire overlap is measured. Stronger columns are processed last
        // so a three-way contact can pass its accreted material onward in the same step.
        displaced.sortBy { strength(it.from, plates[it.from].columns[it.source]!!) }
        for ((from, source, to, target) in displaced) {
            val donor = plates[from].columns[source] ?: continue
            val plate = plates[to]
            val receiver = plate.columns[target] ?: continue
            if (donor.buoyantThickness > 0.0) {
                val accreted = if (receiver.isContinental || donor.isContinental) 0.50 else 0.85
                transfer(donor, area[source], receiver, area[target], accreted)
                for (edge in target * stride until (target + 1) * stride) {
                    val i = neighbors[edge]
                    val margin = plate.columns[i] ?: continue
                    transfer(donor, area[source], margin, area[i], 0.20)
                }
                transfer(donor, area[source], receiver, area[target], 1.0)
            }
            plates[from].columns[source] = null
        }
    }

    /** Move a fixed fraction of a donor's remaining solid volume. */
    private fun transfer(donor: CrustColumn, sourceArea: Double, receiver: CrustColumn,
                         receivingArea: Double, fraction: Double) {
        val ratio = fraction * sourceArea / receivingArea
        val old = receiver.continental
        receiver.continental += donor.continental * ratio
        receiver.sediment += donor.sediment * ratio
        if (donor.continental > 0) {
            receiver.continentFormed = (receiver.continentFormed * old +
                donor.continentFormed * (receiver.continental - old)) / receiver.continental
        }
        donor.continental *= 1 - fraction
        donor.sediment *= 1 - fraction
    }

    private fun fillGaps() {
        // Evaluate all candidate slots against the same pre-spreading geometry.
        val additions = ArrayList<Pair<Int, Int>>()
        for (tile in 0 until count) {
            if (covered[tile]) continue
            val index = owner[tile]
            val plate = plates[index]
            val source = tileAt(plate.rotation.inverse(position[tile]))
            if (plate.columns[source] != null) continue
            val p = plate.rotation.forward(position[source])
            if (plates.sumOf { support(it, p) } > 0.35) continue
            // Extend a connected front by at most one material cell per step.
            if ((source * stride until (source + 1) * stride).none { plate.columns[neighbors[it]] != null }) continue
            additions += index to source
        }
        for ((index, source) in additions) {
            val plate = plates[index]
            if (plate.columns[source] != null) continue
            val crust = CrustColumn(0.0, 0.0, myr, 85 * sin(147 * position[source].y + 95 * position[source].z))
            plate.columns[source] = crust
            // Stretch adjacent passive margins into the newly opened basin.
            for (edge in source * stride until (source + 1) * stride) {
                val neighbor = neighbors[edge]
                val shelf = plate.columns[neighbor] ?: continue
                val stretching = when {
                    shelf.fraction < 0.10 -> 0.0
                    plate.born >= 0 && myr - plate.born < 30 -> 0.10
                    shelf.fraction <= 0.95 -> 0.04
                    else -> 0.0
                }
                if (stretching > 0) transfer(shelf, area[neighbor], crust, area[source], stretching)
            }
        }
    }

    private fun contacts() {
        boundary.fill(PlateBoundary.INTERIOR)
        boundaryStrength.fill(0.0)
        vertical.fill(0.0)
        uplift.fill(0.0)
        for (a in 0 until count) for (edge in a * stride until (a + 1) * stride) {
            val b = neighbors[edge]
            val ia = owner[a]
            val ib = owner[b]
            if (b <= a || ia == ib) continue
            val plateA = plates[ia]
            val plateB = plates[ib]
            val colA = plateA.columns[local[a]]!!
            val colB = plateB.columns[local[b]]!!
            val across = position[b] - position[a]
            val width = across.length()
            val side = edge % stride
            val first = surface.edgeVertex(a, side)
            val second = surface.edgeVertex(a, (side + 1) % stride)
            val outward = first.cross(second)
            val r = (first + second).normalized()
            val normal = outward.normalized() * if (outward.dot(across) > 0) 1.0 else -1.0
            val edgeLength = atan2(outward.length(), first.dot(second))
            val axis = r.cross(normal)
            val closure = (plateA.omega - plateB.omega).dot(axis)
            val load = edgeLength / meanSpacing
            if (closure < -0.0015) {
                mark(a, PlateBoundary.SPREADING, -closure)
                mark(b, PlateBoundary.SPREADING, -closure)
                val push = axis * (-0.10 * closure * load)
                mechanics[ia].torque -= push
                mechanics[ib].torque += push
            } else if (closure > 0.0015) {
                if (colA.isContinental && colB.isContinental) {
                    mark(a, PlateBoundary.COLLISION, closure)
                    mark(b, PlateBoundary.COLLISION, closure)
                    val resistance = axis * (3.2 * closure * load)
                    mechanics[ia].torque -= resistance
                    mechanics[ib].torque += resistance
                } else {
                    val aSinks = strength(ia, colA) < strength(ib, colB)
                    val overriding = if (aSinks) b else a
                    val sinking = if (aSinks) a else b
                    val sinkPlate = owner[sinking]
                    val cold = (myr - plates[sinkPlate].columns[local[sinking]]!!.oceanFormed).coerceIn(0.0, 140.0)
                    val pull = axis * ((if (aSinks) 1 else -1) * (0.0008 + 0.24 * closure) * cold / 140 * load)
                    mechanics[sinkPlate].torque += pull
                    mechanics[owner[overriding]].torque += pull * 0.22
                    mark(a, PlateBoundary.SUBDUCTION, closure)
                    mark(b, PlateBoundary.SUBDUCTION, closure)
                    val intensity = (closure / 0.012).coerceAtMost(1.0)
                    vertical[sinking] = min(vertical[sinking], -1150 * intensity)
                    for (i in overriding * stride until (overriding + 1) * stride) {
                        val inland = neighbors[i]
                        if (owner[inland] != owner[overriding]) continue
                        val intoPlate = (position[inland] - position[overriding]).dot(normal) * if (aSinks) 1 else -1
                        if (intoPlate > width * 0.30) uplift[inland] = max(uplift[inland], 165 * intensity)
                    }
                }
            } else {
                mark(a, PlateBoundary.TRANSFORM, 0.0015)
                mark(b, PlateBoundary.TRANSFORM, 0.0015)
            }
        }
    }

    private fun mark(tile: Int, kind: PlateBoundary, strength: Double) {
        if (strength <= boundaryStrength[tile]) return
        boundary[tile] = kind
        boundaryStrength[tile] = strength
    }

    private fun deform() {
        val floorRelaxation = exp(-dt / 155)
        val reliefRecovery = -expm1(-dt / 220)
        val rootSubsidence = -expm1(-dt / 24)
        val arcRelaxation = exp(-dt / 34)
        val sedimentSpreading = -expm1(-dt / sedimentSpreadMyr) / stride
        for (plate in plates) for (i in 0 until count) {
            val column = plate.columns[i] ?: continue
            if (!column.isContinental) column.relief *= floorRelaxation
            else {
                val target = column.relaxedRootOffset()
                // New shortening can lift the surface before the buried root adjusts.
                val adjustment = if (target < 0.0 && column.relief > target) rootSubsidence else reliefRecovery
                column.relief += (target - column.relief) * adjustment
            }
            column.arc *= arcRelaxation
            if (column.buoyantThickness > 65_000) spreadThickCrust(plate, i, column)
            if (column.sediment > 3500.0) for (edge in i * stride until (i + 1) * stride) {
                val j = neighbors[edge]
                val next = plate.columns[j] ?: continue
                val excess = column.sediment - max(3500.0, next.sediment)
                if (excess <= 0.0 || column.elevation(myr) <= next.elevation(myr)) continue
                // Shortening piles up sediment at contacts. Thick deposits spread downhill.
                val volume = excess * sedimentSpreading * min(area[i], area[j])
                column.sediment -= volume / area[i]
                next.sediment += volume / area[j]
            }
            // Thick crust spreads down its pressure gradient. Transfer solid volume by cell area.
            if (column.buoyantThickness < 39_000) continue
            for (edge in i * stride until (i + 1) * stride) {
                val j = neighbors[edge]
                val next = plate.columns[j] ?: continue
                val excess = (column.buoyantThickness - max(36_000.0, next.buoyantThickness + 2500)).coerceAtLeast(0.0)
                val fraction = 0.047 * dt * excess / column.buoyantThickness
                if (fraction > 0) transfer(column, area[i], next, area[j], fraction)
            }
        }
        for (tile in 0 until count) if (uplift[tile] > 0 && covered[tile]) {
            val plate = plates[owner[tile]]
            val column = plate.columns[local[tile]]!!
            if (tileAt(plate.rotation.forward(position[local[tile]])) == tile)
                column.arc += uplift[tile] * dt * (1 - column.arc / 4100).coerceAtLeast(0.0)
        }
    }

    /** Spread excessive shortening into nearby columns, including thin crust at the margin. */
    private fun spreadThickCrust(plate: CrustPlate, source: Int, column: CrustColumn) {
        val stamp = nextVisit()
        var head = 0
        var tail = 1
        transportQueue[0] = source
        visited[source] = stamp
        while (head < tail && column.buoyantThickness > 65_000.0001) {
            val tile = transportQueue[head++]
            if (tile != source) {
                val receiver = plate.columns[tile]!!
                val room = max(0.0, 52_000 - receiver.buoyantThickness) * area[tile]
                val excess = (column.buoyantThickness - 65_000) * area[source]
                val moved = min(room, excess)
                if (moved > 0.0) transfer(column, area[source], receiver, area[tile],
                    moved / (column.buoyantThickness * area[source]))
            }
            for (edge in tile * stride until (tile + 1) * stride) {
                val next = neighbors[edge]
                if (visited[next] == stamp || plate.columns[next] == null) continue
                visited[next] = stamp
                transportQueue[tail++] = next
            }
        }
        if (column.buoyantThickness <= 65_000.0001) return

        // An isolated terrane cannot accommodate further shortening. Its excess
        // accretes to material around the contact, in world-space distance order.
        val center = tileAt(plate.rotation.forward(position[source]))
        val worldStamp = nextVisit()
        head = 0
        tail = 1
        transportQueue[0] = center
        visited[center] = worldStamp
        while (head < tail && column.buoyantThickness > 65_000.0001) {
            val tile = transportQueue[head++]
            val index = local[tile]
            val target = plates[owner[tile]].columns[index]
            if (target != null && target !== column) {
                val room = max(0.0, 52_000 - target.buoyantThickness) * area[index]
                val amount = min(room, (column.buoyantThickness - 65_000) * area[source])
                if (amount > 0) transfer(column, area[source], target, area[index],
                    amount / (column.buoyantThickness * area[source]))
            }
            for (edge in tile * stride until (tile + 1) * stride) {
                val next = neighbors[edge]
                if (visited[next] == worldStamp) continue
                visited[next] = worldStamp
                transportQueue[tail++] = next
            }
        }
    }

    private fun nextVisit(): Int {
        if (visit == Int.MAX_VALUE) {
            visited.fill(0)
            visit = 0
        }
        return ++visit
    }

    private fun accreteFragments() {
        val smallest = max(2, (count * 0.0015).toInt())
        val overloaded = ArrayList<Triple<CrustPlate, Int, CrustColumn>>()
        for ((index, plate) in plates.withIndex()) {
            if (myr - plate.born < 24) continue
            val stamp = nextVisit()
            val destinationVotes = IntArray(plates.size)
            for (start in 0 until count) {
                if (plate.columns[start] == null || visited[start] == stamp) continue
                transportQueue[0] = start
                visited[start] = stamp
                var head = 0
                var tail = 1
                while (head < tail) {
                    val tile = transportQueue[head++]
                    for (edge in tile * stride until (tile + 1) * stride) {
                        val next = neighbors[edge]
                        if (visited[next] == stamp || plate.columns[next] == null) continue
                        visited[next] = stamp
                        transportQueue[tail++] = next
                    }
                }
                if (tail > smallest) continue
                destinationVotes.fill(0)
                for (j in 0 until tail) {
                    val tile = tileAt(plate.rotation.forward(position[transportQueue[j]]))
                    destinationVotes[owner[tile]]++
                    for (edge in tile * stride until (tile + 1) * stride) destinationVotes[owner[neighbors[edge]]]++
                }
                destinationVotes[index] = 0
                val recipient = destinationVotes.indices.maxBy { destinationVotes[it] }
                if (destinationVotes[recipient] == 0) continue
                val other = plates[recipient]
                for (j in 0 until tail) {
                    val source = transportQueue[j]
                    val column = plate.columns[source]!!
                    val target = tileAt(other.rotation.inverse(plate.rotation.forward(position[source])))
                    val existing = other.columns[target]
                    if (existing == null) {
                        val ratio = area[source] / area[target]
                        val adopted = column.copy(continental = column.continental * ratio,
                            sediment = column.sediment * ratio, overlapMyr = 0.0)
                        adopted.relief += column.elevation(myr) - adopted.elevation(myr)
                        other.columns[target] = adopted
                        if (adopted.buoyantThickness > 65_000) overloaded += Triple(other, target, adopted)
                    } else {
                        transfer(column, area[source], existing, area[target], 1.0)
                        if (existing.buoyantThickness > 65_000) {
                            // Finish once this component's traversal is no longer in use.
                            overloaded += Triple(other, target, existing)
                        }
                    }
                    plate.columns[source] = null
                }
            }
        }
        for ((plate, tile, column) in overloaded) if (plate.columns[tile] === column && column.buoyantThickness > 65_000)
            spreadThickCrust(plate, tile, column)
    }

    private fun tryRift(): Boolean {
        val random = Random(seed xor tick.hashCode() * 0x5aa7)
        for ((index, plate) in plates.withIndex()) {
            val stats = mechanics[index]
            if (myr - plate.born < 70 || stats.size < count * 0.055) continue
            val mass = plate.columns.indices.sumOf { i ->
                val crust = plate.columns[i]
                if (crust?.isContinental == true) area[i] else 0.0
            }
            if (mass < count * 0.025) continue
            val susceptibility = (mass / (count * 0.060)).coerceAtMost(4.0) *
                ((myr - plate.born - 55) / 135).coerceIn(0.0, 2.6)
            if (random.nextDouble() >= -expm1(-4 * susceptibility / 360)) continue
            val anchor = plate.rotation.inverse(stats.center)
            val continental = plate.columns.indices.filter { plate.columns[it]?.isContinental == true }
            val first = continental.minBy { position[it].dot(anchor) }
            val opposite = continental.minBy { position[it].dot(position[first]) }
            val axis = (position[first] - position[opposite]).normalized()
            val offset = continental.map { position[it].dot(axis) }.sorted()[continental.size / 2]
            val detached = connectedSide(plate, first, axis, offset)
            if (detached.size < count * 0.013 || (plate.columns.count { it != null } - detached.size) < count * 0.013)
                continue
            val pole = plate.rotation.forward(anchor.cross(axis))
            if (pole.length() < 0.1) continue
            val separation = pole.normalized() * 0.0074
            val fragment = CrustPlate(nextPlateId++, plate.rotation, plate.omega + separation, myr, arrayOfNulls(count))
            for (i in detached) {
                fragment.columns[i] = plate.columns[i]
                plate.columns[i] = null
            }
            plates[index] = plate.copy(omega = plate.omega - separation, born = myr)
            plates += fragment
            return true
        }
        return false
    }

    private fun connectedSide(plate: CrustPlate, start: Int, axis: Vector3, offset: Double): List<Int> {
        val seen = BooleanArray(count)
        val selected = ArrayList<Int>()
        seen[start] = true
        selected += start
        var head = 0
        while (head < selected.size) {
            val tile = selected[head++]
            for (edge in tile * stride until (tile + 1) * stride) {
                val next = neighbors[edge]
                if (seen[next] || plate.columns[next] == null) continue
                val p = position[next]
                val fracture = p.dot(axis) + 0.055 * sin(13 * p.x + 9 * p.y) +
                    0.025 * sin(21 * p.y - 17 * p.z)
                if (fracture <= offset) continue
                selected += next
                seen[next] = true
            }
        }
        return selected
    }

    private fun solidHeights(): DoubleArray = DoubleArray(count) { tile ->
        val plate = plates[owner[tile]]
        val column = plate.columns[local[tile]]!!
        val height = if (tick == 0L || !covered[tile]) column.elevation(myr)
        else projectedHeight(plate, plate.rotation.inverse(position[tile]), column.elevation(myr))
        if (tick == 0L) height else height + vertical[tile]
    }

    /** Publish elevations relative to a single ocean surface across all low basins. */
    fun heights(oceanVolume: Double = oceanWaterCubicMetres): DoubleArray {
        oceanWaterCubicMetres = oceanVolume.coerceAtLeast(0.0)
        val heights = solidHeights()
        seaLevelMetres = waterSurface(heights)
        for (tile in heights.indices) heights[tile] -= seaLevelMetres
        return heights
    }

    private fun waterSurface(heights: DoubleArray): Double {
        if (oceanWaterCubicMetres == 0.0) return min(0.0, heights.min())
        val target = oceanWaterCubicMetres / meanCellArea
        var level = 0.0
        while (true) {
            var capacity = 0.0
            var wetArea = 0.0
            for (tile in heights.indices) {
                val depth = level - heights[tile]
                if (depth <= 0.0) continue
                capacity += depth * area[tile]
                wetArea += area[tile]
            }
            // The slope of the piecewise-linear capacity is the current submerged area.
            // After the first correction the estimate is at or above the root.
            val next = if (wetArea > 0.0) level + (target - capacity) / wetArea
                else heights.max() + target / count
            if (abs(next - level) < max(1e-7, abs(level) * 1e-12)) return level
            level = next
        }
    }

    private fun projectedHeight(plate: CrustPlate, p: Vector3, fallback: Double): Double {
        val used = surface.sample(p, sampleTiles, sampleWeights)
        var total = 0.0
        for (i in 0 until used) {
            val height = plate.columns[sampleTiles[i]]?.elevation(myr) ?: fallback
            total += height * sampleWeights[i]
        }
        return total
    }

    /** Route continental-derived rock to the first coastal cell or closed sediment trap. */
    fun erode(runoffMmPerYear: DoubleArray, years: Long, oceanVolume: Double) {
        val heights = heights(oceanVolume)
        val topology = HydrologyTopology(heights, BooleanArray(count) { heights[it] < 0.0 }, surface)
        val discharge = DoubleArray(count) { runoffMmPerYear[it] * area[it] }
        val sediment = DoubleArray(count)
        val heightLimit = -expm1(-years / 35e6)
        val thicknessLimit = -expm1(-years / 330e6)
        for (tile in topology.processingOrder) {
            val next = topology.downstreamIndex[tile]
            if (next >= 0 && heights[tile] > 0) {
                discharge[next] += discharge[tile]
                val slope = ((heights[tile] - max(0.0, heights[next])) /
                    (surface.distanceRadians(tile, next) * PlanetScale.RADIUS_METRES)).coerceAtLeast(0.0)
                // Rerouted annual flow gives a coarse stream-power incision rate.
                val climate = sqrt(discharge[tile] / max(1e-8, area[tile] * 350)).coerceAtMost(5.0)
                val plate = plates[owner[tile]]
                val source = local[tile]
                if (covered[tile] && tileAt(plate.rotation.forward(position[source])) == tile) {
                    val column = plate.columns[source]!!
                    val removed = min(heights[tile] * heightLimit, slope * climate * years * 0.021)
                        .coerceAtMost(column.buoyantThickness * thicknessLimit)
                    val soil = min(column.sediment, removed)
                    column.sediment -= soil
                    column.continental -= removed - soil
                    sediment[tile] += removed * area[source]
                }
                val capacity = slope * climate * years * 0.18 * area[tile]
                val routed = min(capacity, sediment[tile])
                sediment[next] += routed
                sediment[tile] -= routed
            }
        }
        val deposited = DoubleArray(count)
        for (tile in 0 until count) if (sediment[tile] > 0)
            depositFan(tile, sediment[tile], heights, deposited, 75.0 * years / 2e6)
    }

    /** Deposition fans share sediment among nearby lowlands and shelves. */
    private fun depositFan(source: Int, volume: Double, heights: DoubleArray, deposited: DoubleArray, eventLimit: Double) {
        var remaining = volume
        val stamp = nextVisit()
        var head = 0
        var tail = 1
        transportQueue[0] = source
        visited[source] = stamp
        val grade = max(220.0, heights[source] + 150)
        while (head < tail && remaining > 1e-9) {
            val tile = transportQueue[head++]
            val plate = plates[owner[tile]]
            val index = local[tile]
            val column = plate.columns[index]!!
            if (covered[tile] && heights[tile] <= grade) {
                val limit = if (heights[tile] < 0) 3500.0 else 2000.0
                val room = min(eventLimit - deposited[tile], limit - column.sediment).coerceAtLeast(0.0)
                val amount = min(remaining, room * area[index])
                val depth = amount / area[index]
                deposited[tile] += depth
                column.sediment += depth
                remaining -= amount
            }
            for (edge in tile * stride until (tile + 1) * stride) {
                val next = neighbors[edge]
                if (visited[next] == stamp) continue
                visited[next] = stamp
                transportQueue[tail++] = next
            }
        }
        if (remaining > 0.0) {
            val plate = plates[owner[source]]
            val index = local[source]
            val column = plate.columns[index]!!
            column.sediment += remaining / area[index]
            if (column.buoyantThickness > 65_000) spreadThickCrust(plate, index, column)
        }
    }

    fun snapshot(): TectonicSnapshot {
        val ids = IntArray(count)
        val continental = DoubleArray(count)
        val thickness = DoubleArray(count)
        val age = DoubleArray(count)
        val speed = DoubleArray(count)
        val heading = DoubleArray(count)
        var coverage = 0.0
        for (tile in 0 until count) {
            val plate = plates[owner[tile]]
            val column = plate.columns[local[tile]]!!
            if (covered[tile]) coverage += area[tile]
            ids[tile] = plate.id
            continental[tile] = column.fraction
            thickness[tile] = column.thickness / 1000
            age[tile] = myr - if (column.isContinental) column.continentFormed else column.oceanFormed
            val p = position[tile]
            val velocity = plate.omega.cross(p)
            speed[tile] = velocity.length() * PlanetScale.RADIUS_METRES / 10_000
            val horizontal = hypot(p.x, p.y)
            val east = if (horizontal > 1e-9) Vector3(-p.y / horizontal, p.x / horizontal, 0.0)
                else Vector3(0.0, 1.0, 0.0)
            heading[tile] = (atan2(velocity.dot(east), velocity.dot(p.cross(east))) * 180 / PI + 360) % 360
        }
        return TectonicSnapshot(ids, boundary.copyOf(), continental, thickness, age, speed, heading, coverage / count,
            seaLevelMetres, plates.associate { it.id to it.rotation })
    }
}
