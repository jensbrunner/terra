package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import terra.simulation.WorldPresentationSnapshot
import terra.world.IcosphereSurface
import terra.world.Vector3
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sqrt

private const val PARENT_INTERVALS = 128
private const val PARENT_HALO = 20
// The 15 regional and 30 aerial intervals both cover four parent intervals.
private const val REGIONAL_HALO = 15
private const val PARENT_CHILD_HALO = 4
private const val PARENT_SIZE = PARENT_INTERVALS + 1 + 2 * PARENT_HALO

/** One worker owns the parent cache. All output fields describe fixed cube cells. */
internal class CanonicalLandscapeBuilder {
    private data class ParentAddress(val face: LandscapeFace, val x: Int, val y: Int) {
        val minU get() = -1.0 + 2 * x * LANDSCAPE_TILE_SPAN
        val minV get() = -1.0 + 2 * y * LANDSCAPE_TILE_SPAN
        fun point(u: Double, v: Double) =
            face.point(minU + u * 2 * LANDSCAPE_TILE_SPAN, minV + v * 2 * LANDSCAPE_TILE_SPAN)
    }

    private data class Parent(
        val residual: DoubleArray, val cover: DoubleArray,
        val drainage: LandscapeDrainage, val localFlow: DoubleArray, val exteriorFlow: DoubleArray,
        val lakeOwner: IntArray, val lakeGate: DoubleArray?
    )
    private val parents = LinkedHashMap<ParentAddress, Parent>()
    private var revision: LandscapeRevision? = null

    fun build(
        address: LandscapeAddress, fields: PhysicalGlobeFields,
        snapshot: WorldPresentationSnapshot, aerial: Boolean = false, regional: RegionalLandscape? = null,
        checkCancelled: () -> Unit
    ): RegionalLandscape {
        val basePage = if (aerial) regional ?: build(address, fields, snapshot, checkCancelled = checkCancelled) else null
        check(basePage == null || basePage.address == address && basePage.texture.width == REGIONAL_SIZE)
        val inputRevision = LandscapeRevision(snapshot)
        if (revision != inputRevision) {
            parents.clear()
            revision = inputRevision
        }
        val parentAddress = ParentAddress(address.face, address.x / 2, address.y / 2)
        val parent = parents.remove(parentAddress) ?: buildParent(parentAddress, fields, snapshot, checkCancelled)
        parents[parentAddress] = parent
        if (parents.size > 4) parents.remove(parents.keys.first())

        val pageSize = if (aerial) AERIAL_SIZE else REGIONAL_SIZE
        val intervals = pageSize - 1
        val halo = if (aerial) 2 * REGIONAL_HALO else REGIONAL_HALO
        val size = pageSize + 2 * halo
        val grid = LandscapeInput(size, fields, snapshot, aerial)
        val parentElevation = DoubleArray(size * size)
        val startX = (address.x % 2) * 0.5
        val startY = (address.y % 2) * 0.5
        for (y in 0 until size) {
            checkCancelled()
            val v = (y - halo).toDouble() / intervals
            for (x in 0 until size) {
                val u = (x - halo).toDouble() / intervals
                val index = y * size + x
                grid.initialize(index, address.point(u, v), bands = terrainBands.size)
                val parentU = startX + u * 0.5
                val parentV = startY + v * 0.5
                parentElevation[index] = sampleParent(parent.residual, parentU, parentV)
                if (grid.coast[index] > 0.0) {
                    grid.height[index] = maxOf(grid.coast[index] * 0.08, grid.height[index] + parentElevation[index])
                }
            }
        }
        val spacing = address.spacing(pageSize)
        val incoming = exteriorInflow(parent, address.x % 2, address.y % 2, size, checkCancelled)
        val solved = if (basePage == null) {
            erodeLandscape(size, spacing, grid.height, grid.coast, grid.runoff, grid.rock, incoming, checkCancelled)
        } else null
        var fluvialDetail: DoubleArray? = null
        var glacialContrast: DoubleArray? = null
        if (basePage != null) {
            val ice = grid.glacier
            val proposedChange = if (grid.coast.indices.any { grid.coast[it] > 0.08 && (ice?.get(it) ?: 0f) < 1f })
                amplify(grid, size, spacing, address, checkCancelled) else null
            val inherited = if (ice != null && ice.any { it > 0f }) DoubleArray(size * size) else null
            for (y in 0 until size) {
                checkCancelled()
                val v = (y - halo).toDouble() / intervals
                for (x in 0 until size) {
                    val u = (x - halo).toDouble() / intervals
                    val i = y * size + x
                    if (u in 0.0..1.0 && v in 0.0..1.0) parentElevation[i] = basePage.heightAt(u, v)
                    if (proposedChange != null || inherited != null) {
                        val bed = resolvedLandscapeBed(grid.coast[i], grid.reference[i], parentElevation[i])
                        if (proposedChange != null) proposedChange[i] -= bed
                        if (inherited != null) inherited[i] = bed
                    }
                }
            }
            fluvialDetail = proposedChange?.let { aerialHighPass(size, spacing, it, checkCancelled) }
            glacialContrast = inherited?.let { aerialHighPass(size, spacing, it, checkCancelled) }
        }
        // Resolve the signed residual, edge contract, sea level and quantization before runoff.
        val finalBed = grid.reference.copyOf()
        for (y in 0 until size) {
            checkCancelled()
            val v = (y - halo).toDouble() / intervals
            for (x in 0 until size) {
                val u = (x - halo).toDouble() / intervals
                val i = y * size + x
                val edge = min(min(u, 1 - u), min(v, 1 - v))
                val detail = smoothRange(0.0, LOCAL_WATER_FEATHER, edge)
                val residualHeight = if (edge == 0.0) sharedBorder(y - halo, x - halo, intervals) { column, row ->
                    val sample = sampleParent(parent.residual, startX + column * 0.5 / intervals, startY + row * 0.5 / intervals)
                    (sample * 1000.0).roundToInt().coerceIn(-16384, 16383) * 0.001
                } else if (solved != null) parentElevation[i] + (solved.height[i] - grid.height[i]) * detail
                else if (edge > 0.0 && (fluvialDetail != null || glacialContrast != null)) {
                    val aerialWeight = smoothRange(0.0, 0.15, edge) * smoothRange(0.08, 0.55, grid.coast[i])
                    val ice = grid.glacier?.get(i)?.toDouble() ?: 0.0
                    val fluvial = fluvialDetail?.get(i)?.coerceIn(-0.24, 0.24) ?: 0.0
                    // Round short-wavelength relief beneath thick ice while retaining the inherited basin and ridges.
                    val glacial = -(glacialContrast?.get(i) ?: 0.0).coerceIn(-0.16, 0.16) * 0.75
                    parentElevation[i] + (fluvial * (1 - ice) + glacial * ice) * aerialWeight
                } else parentElevation[i]
                val encodedResidual = (residualHeight * 2000).roundToInt()
                    .coerceIn(-32768, 32767)
                val residual = encodedResidual * 0.0005
                parentElevation[i] = residual
                finalBed[i] = resolvedLandscapeBed(grid.coast[i], grid.reference[i], residual)
            }
        }
        val water = landscapeWaterSurface(size, spacing, finalBed, grid.runoff, incoming, checkCancelled)
        val crossings = inlandRiverCrossings(address, intervals, halo, fields.channels)
        val riverDepth = water.channelDepth ?: if (crossings.isNotEmpty()) FloatArray(finalBed.size) else null
        for (crossing in crossings) {
            val (path, level) = traceInlandRiver(size, spacing, finalBed, crossing, checkCancelled) ?: continue
            paintInlandRiver(size, spacing, finalBed, path, level, crossing.width,
                water.wet, checkNotNull(riverDepth), water.sediment)
        }
        val lakeIds = grid.lakeIds()
        val lakeSlots = IntArray(snapshot.drainage.lakeCount) { -1 }
        for ((slot, id) in lakeIds.withIndex()) lakeSlots[id] = slot
        val lakeGate = grid.resolveLakes(finalBed, lakeIds,
            lakeChart(address.face, address.minU, address.minV, LANDSCAPE_TILE_SPAN, halo, intervals),
            inherit = { x, y, id ->
                val px = PARENT_HALO + (startX + (x - halo) * 0.5 / intervals) * PARENT_INTERVALS
                val py = PARENT_HALO + (startY + (y - halo) * 0.5 / intervals) * PARENT_INTERVALS
                val index = py.roundToInt() * PARENT_SIZE + px.roundToInt()
                if (parent.lakeOwner[index] == id) parent.lakeGate?.get(index) ?: Double.POSITIVE_INFINITY
                else Double.POSITIVE_INFINITY
            }, checkCancelled)
        val bitmap = Bitmap32(pageSize, pageSize, premultiplied = true)
        var maxPositiveResidual = 0.0
        for (y in 0..intervals) {
            checkCancelled()
            val v = y.toDouble() / intervals
            for (x in 0..intervals) {
                val u = x.toDouble() / intervals
                val index = (y + halo) * size + x + halo
                val edge = min(min(u, 1 - u), min(v, 1 - v))
                val detail = smoothRange(0.0, LOCAL_WATER_FEATHER, edge)
                val parentU = startX + u * 0.5
                val parentV = startY + v * 0.5
                val cover = sampleParent(parent.cover, parentU, parentV)
                val sedimentPrior = solved?.alluvium?.get(index)?.times(0.75) ?: cover
                val bedMaterial = maxOf(sedimentPrior, water.sediment[index].toDouble())
                val alluvium = if (edge == 0.0) sharedBorder(y, x, intervals) { column, row ->
                    val sample = sampleParent(parent.cover, startX + column * 0.5 / intervals, startY + row * 0.5 / intervals)
                    (sample * 7.5).roundToInt().coerceIn(0, 7) / 7.5
                } else cover + (bedMaterial - cover) * detail
                val encoded = (parentElevation[index] * 2000).roundToInt() + 32768
                maxPositiveResidual = maxOf(maxPositiveResidual, parentElevation[index])
                val stream = sqrt(water.wet[index].toDouble() * detail)
                var material = ((15 * alluvium).roundToInt().coerceIn(0, 15) shl 4) or
                    (15 * stream).roundToInt().coerceIn(0, 15)
                val channelDepth = (riverDepth?.get(index) ?: 0f) * detail
                var waterCode = (channelDepth / CHANNEL_DEPTH_STEP_KM).roundToInt().coerceIn(0, CHANNEL_DEPTH_CODES)
                val gate = lakeGate?.get(index)
                if (gate != null && gate - finalBed[index] <= LAKE_GATE_RANGE_KM && detail > 0.0) {
                    val slot = lakeSlots[grid.lakeOwner[index]]
                    if (slot >= 0) {
                        material = encodeLakeGate(gate - finalBed[index])
                        waterCode = FIRST_LAKE_CODE + slot
                    }
                }
                // The atlas uploads raw RGBA data, with the last byte storing depth below 255.
                bitmap.ints[y * pageSize + x] = RGBA(encoded ushr 8, encoded and 255, material, 255 - waterCode).value
            }
        }
        return RegionalLandscape(address, bitmap, lakeIds, maxPositiveResidual)
    }

    // Intermediate aerial nodes are exact midpoints of the encoded regional edge.
    private inline fun sharedBorder(y: Int, x: Int, intervals: Int, sample: (Int, Int) -> Double): Double {
        if (intervals == REGIONAL_SIZE - 1) return sample(x, y)
        if (x % 2 != 0) return (sample(x - 1, y) + sample(x + 1, y)) * 0.5
        if (y % 2 != 0) return (sample(x, y - 1) + sample(x, y + 1)) * 0.5
        return sample(x, y)
    }

    private fun amplify(
        grid: LandscapeInput, size: Int, spacing: Double, address: LandscapeAddress, checkCancelled: () -> Unit
    ): DoubleArray {
        val coarseSize = 17
        val coarse = DoubleArray(coarseSize * coarseSize) {
            val x = ((it % coarseSize) * (size - 1.0) / (coarseSize - 1)).roundToInt()
            val y = ((it / coarseSize) * (size - 1.0) / (coarseSize - 1)).roundToInt()
            grid.height[y * size + x]
        }
        val humidity = (grid.runoff.sum() / grid.runoff.count { it > 0.0 }.coerceAtLeast(1)).coerceIn(0.05, 1.6)
        return multiscaleTerrain(coarse, coarseSize, spacing * (size - 1), size, humidity,
            seed = address.index * 0.37, checkCancelled = checkCancelled)
    }

    private fun buildParent(
        address: ParentAddress, fields: PhysicalGlobeFields, snapshot: WorldPresentationSnapshot, checkCancelled: () -> Unit
    ): Parent {
        val grid = LandscapeInput(PARENT_SIZE, fields, snapshot)
        for (y in 0 until PARENT_SIZE) {
            checkCancelled()
            val v = (y - PARENT_HALO).toDouble() / PARENT_INTERVALS
            for (x in 0 until PARENT_SIZE) {
                val u = (x - PARENT_HALO).toDouble() / PARENT_INTERVALS
                grid.initialize(y * PARENT_SIZE + x, address.point(u, v), bands = 3)
            }
        }
        val spacing = 2 * LandscapeAddress(address.face, address.x * 2, address.y * 2).spacing(PARENT_INTERVALS + 1)
        val solved = erodeLandscape(PARENT_SIZE, spacing, grid.height, grid.coast, grid.runoff, grid.rock, checkCancelled = checkCancelled)
        val residual = DoubleArray(grid.height.size)
        for (y in 0 until PARENT_SIZE) {
            checkCancelled()
            val v = (y - PARENT_HALO).toDouble() / PARENT_INTERVALS
            for (x in 0 until PARENT_SIZE) {
                val i = y * PARENT_SIZE + x
                val u = (x - PARENT_HALO).toDouble() / PARENT_INTERVALS
                val edge = min(min(u, 1 - u), min(v, 1 - v))
                val contract = smoothRange(0.0, 0.10, edge)
                residual[i] = (solved.height[i] - grid.height[i]) * contract
                solved.alluvium[i] *= contract
                grid.height[i] += residual[i]
            }
        }
        val localFlow = DoubleArray(grid.runoff.size) { grid.runoff[it] * spacing * spacing }
        val exterior = macroInflow(address, fields.channels, grid.height, localFlow.sum(), spacing, checkCancelled)
        val flow = routeLandscape(PARENT_SIZE, spacing, grid.height, grid.coast, grid.runoff, exterior, checkCancelled)
        val lakeGate = grid.resolveLakes(grid.height, grid.lakeIds(),
            lakeChart(address.face, address.minU, address.minV, 2 * LANDSCAPE_TILE_SPAN, PARENT_HALO, PARENT_INTERVALS),
            inherit = null, checkCancelled)
        return Parent(residual, solved.alluvium, flow, localFlow, exterior, grid.lakeOwner, lakeGate)
    }

    private fun macroInflow(
        address: ParentAddress, channels: PlanetChannels, bed: DoubleArray, localFlow: Double,
        spacing: Double, checkCancelled: () -> Unit
    ): DoubleArray {
        val centre = address.point(0.5, 0.5)
        val haloRadius = 2.0 * PLANET_RADIUS_KM * LANDSCAPE_TILE_SPAN
        val result = DoubleArray(bed.size)
        val span = 2 * LANDSCAPE_TILE_SPAN
        fun gridIndex(point: Vector3): Int {
            val facing = point.dot(address.face.normal)
            if (facing <= 0.0) return -1
            val x = (PARENT_HALO + (point.dot(address.face.uAxis) / facing - address.minU) * PARENT_INTERVALS / span)
            val y = (PARENT_HALO + (point.dot(address.face.vAxis) / facing - address.minV) * PARENT_INTERVALS / span)
            if (x < 1 || x >= PARENT_SIZE - 1 || y < 1 || y >= PARENT_SIZE - 1) return -1
            return floor(y).toInt() * PARENT_SIZE + floor(x).toInt()
        }

        for (reach in channels.reaches) {
            val reachKm = reach.tangent.length() * PLANET_RADIUS_KM
            if ((centre - reach.start).length() * PLANET_RADIUS_KM > haloRadius + reachKm) continue
            // Count boundary entries in full. At junctions already inside the halo,
            // use only flow that is absent from the represented incoming reaches.
            val source = gridIndex(reach.start)
            val upstream = if (source >= 0) reach.sourceContribution else reach.discharge
            val flow = (upstream / CUBIC_METRES_PER_SECOND_PER_FLOW - localFlow).coerceAtLeast(0.0)
            if (flow == 0.0) continue
            if (source >= 0) {
                if (bed[source] > 0.0) result[source] += flow
                continue
            }
            checkCancelled()
            val samples = ceil(reachKm / spacing).toInt().coerceAtLeast(2)
            for (sample in 1..samples) {
                val point = reach.pointAt(sample.toDouble() / samples)
                val inlet = gridIndex(point)
                if (inlet < 0) continue
                if (bed[inlet] > 0.0) result[inlet] += flow
                break
            }
        }
        return result
    }

    private fun exteriorInflow(
        parent: Parent, childX: Int, childY: Int, size: Int, checkCancelled: () -> Unit
    ): DoubleArray = transferExteriorRunoff(
        PARENT_SIZE, parent.drainage, parent.localFlow, size,
        PARENT_HALO + childX * PARENT_INTERVALS / 2 - PARENT_CHILD_HALO,
        PARENT_HALO + childY * PARENT_INTERVALS / 2 - PARENT_CHILD_HALO,
        PARENT_INTERVALS / 2 + 2 * PARENT_CHILD_HALO, parent.exteriorFlow, checkCancelled
    )

    private fun sampleParent(field: DoubleArray, u: Double, v: Double): Double {
        val x = PARENT_HALO + u * PARENT_INTERVALS
        val y = PARENT_HALO + v * PARENT_INTERVALS
        val left = x.toInt()
        val top = y.toInt()
        val a = top * PARENT_SIZE + left
        val s = x - left
        val t = y - top
        val first = field[a] + (field[a + 1] - field[a]) * s
        val second = field[a + PARENT_SIZE] + (field[a + PARENT_SIZE + 1] - field[a + PARENT_SIZE]) * s
        return first + (second - first) * t
    }
}

private fun lakeChart(face: LandscapeFace, minU: Double, minV: Double, span: Double, halo: Int, intervals: Int):
    (Vector3) -> Pair<Int, Int> = { point ->
    val facing = point.dot(face.normal)
    if (facing <= 0.0) -100000 to -100000 else {
        val x = halo + (point.dot(face.uAxis) / facing - minU) * intervals / span
        val y = halo + (point.dot(face.vAxis) / facing - minV) * intervals / span
        x.coerceIn(-100000.0, 100000.0).roundToInt() to y.coerceIn(-100000.0, 100000.0).roundToInt()
    }
}

/**
 * Trace only rain that originates outside the fine solve, stopping each contribution at its first
 * entry. Seed the aligned inlet just inside the fine rim, which is still a fixed elevation boundary.
 */
internal fun transferExteriorRunoff(
    parentSize: Int, flow: LandscapeDrainage, localFlow: DoubleArray, fineSize: Int,
    left: Int, top: Int, intervals: Int, parentExteriorFlow: DoubleArray? = null, checkCancelled: () -> Unit
): DoubleArray {
    fun inside(i: Int): Boolean =
        i % parentSize in left..left + intervals && i / parentSize in top..top + intervals

    val outside = DoubleArray(localFlow.size) {
        if (inside(it)) 0.0 else localFlow[it] + (parentExteriorFlow?.get(it) ?: 0.0)
    }
    val incoming = DoubleArray(fineSize * fineSize)
    val scale = (fineSize - 1.0) / intervals
    fun seed(node: Int, amount: Double) {
        val x = ((node % parentSize - left) * scale).roundToInt().coerceIn(1, fineSize - 2)
        val y = ((node / parentSize - top) * scale).roundToInt().coerceIn(1, fineSize - 2)
        incoming[y * fineSize + x] += amount
    }
    if (parentExteriorFlow != null) for (i in parentExteriorFlow.indices) {
        if (parentExteriorFlow[i] > 0.0 && inside(i)) seed(i, parentExteriorFlow[i])
    }
    for (position in flow.order.indices.reversed()) {
        if (position % parentSize == 0) checkCancelled()
        val i = flow.order[position]
        val next = flow.receiver[i]
        if (next < 0 || outside[i] == 0.0) continue
        if (!inside(next)) {
            outside[next] += outside[i]
            continue
        }
        seed(next, outside[i])
    }
    return incoming
}

private class LandscapeInput(
    private val size: Int, private val fields: PhysicalGlobeFields, private val snapshot: WorldPresentationSnapshot,
    aerial: Boolean = false
) {
    val height = DoubleArray(size * size)
    val coast = DoubleArray(height.size)
    val reference = DoubleArray(height.size)
    val runoff = DoubleArray(height.size)
    val rock = DoubleArray(height.size)
    val glacier = if (aerial && snapshot.weather.normals.hasGroundedIce) FloatArray(height.size) else null
    val lakeOwner = IntArray(height.size) { -1 }
    private val tiles = IntArray(IcosphereSurface.MAX_SAMPLES)
    private val weights = DoubleArray(tiles.size)

    fun initialize(i: Int, point: Vector3, bands: Int) {
        val (base, rug) = fields.coarse(point)
        val shore = fields.coast(point, base, rug)
        coast[i] = shore
        height[i] = shore
        reference[i] = shore
        if (shore <= 0.0) return
        val normals = snapshot.weather.normals
        var precipitation = 0.0
        var summer = 0.0
        var iceMetres = 0.0
        var nearest = 0
        val count = snapshot.world.surface.sample(point, tiles, weights)
        for (j in 0 until count) {
            precipitation += normals.annualPrecipitationMm(tiles[j]) * weights[j]
            summer += normals.warmestSeasonC(tiles[j]) * weights[j]
            if (glacier != null) iceMetres += normals.referenceGroundedIceMetres(tiles[j]) * weights[j]
            if (weights[j] > weights[nearest]) nearest = j
        }
        if (glacier != null) glacier[i] = smoothRange(20.0, 200.0, iceMetres).toFloat()
        if (count > 0) lakeOwner[i] = snapshot.drainage.lakeIdAtSurfaceTile(tiles[nearest])
        val wetness = smoothRange(140.0, 1600.0, precipitation)
        val ice = 1 - smoothRange(-8.0, 3.0, summer)
        runoff[i] = (0.04 + 1.8 * wetness * wetness) * (1 - 0.76 * ice)
        rock[i] = smoothRange(0.015, 0.65, shore) *
            (0.40 + 0.60 * smoothRange(0.015, 0.32, rug)) * (1 - 0.65 * ice)
        height[i] = fields.channels.bed(point, fields.proceduralBed(point, shore, rug, 0.0, bands), 0.0)
        height[i] = resolvedLandscapeBed(shore, height[i], 0.0)
        reference[i] = height[i]
    }

    fun lakeIds(): IntArray {
        val seen = BooleanArray(snapshot.drainage.lakeCount)
        for (owner in lakeOwner) if (owner >= 0) seen[owner] = true
        return seen.indices.filter { seen[it] }.take(LAKES_PER_PAGE).toIntArray()
    }

    fun resolveLakes(
        bed: DoubleArray, lakeIds: IntArray, chart: (Vector3) -> Pair<Int, Int>,
        inherit: ((Int, Int, Int) -> Double)?, checkCancelled: () -> Unit
    ): DoubleArray? {
        if (lakeIds.isEmpty()) return null
        val water = snapshot.drainage
        val spill = DoubleArray(water.lakeCount) { water.lakeSpillMetres(it) * 0.001 }
        val seed = DoubleArray(bed.size) { Double.POSITIVE_INFINITY }
        for (id in lakeIds) {
            val (ax, ay) = chart(snapshot.world.surface.unitPosition(water.lakeBottomTile(id)))
            if (ax in 0 until size && ay in 0 until size && lakeOwner[ay * size + ax] == id) {
                seed[ay * size + ax] = bed[ay * size + ax]
                continue
            }
            var best = -1
            var bestDistance = Double.POSITIVE_INFINITY
            var bestGate = Double.POSITIVE_INFINITY
            fun consider(x: Int, y: Int) {
                val i = y * size + x
                if (lakeOwner[i] != id || bed[i] <= 0.0) return
                val gate = maxOf(bed[i], inherit?.invoke(x, y, id) ?: bed[i])
                if (!gate.isFinite() || gate > spill[id]) return
                val distance = (x - ax).toDouble() * (x - ax) + (y - ay).toDouble() * (y - ay)
                if (distance >= bestDistance) return
                best = i
                bestDistance = distance
                bestGate = gate
            }
            for (i in 0 until size) {
                consider(i, 0)
                consider(i, size - 1)
                consider(0, i)
                consider(size - 1, i)
            }
            if (best >= 0) seed[best] = bestGate
        }
        return lakeGates(size, bed, lakeOwner, spill, seed, checkCancelled)
    }
}
