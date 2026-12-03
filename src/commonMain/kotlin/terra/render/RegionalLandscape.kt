package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import terra.IntHeap
import terra.world.Vector3
import kotlin.math.*

internal const val REGIONAL_SIZE = 241
internal const val AERIAL_SIZE = 481
internal const val REGION_ATLAS_COLUMNS = 3
internal const val REGION_ATLAS_CAPACITY = 9

/** Signed bed residual, alluvial cover, and water data on an owned cube cell. */
internal class RegionalLandscape(
    val address: LandscapeAddress, val texture: Bitmap32, val lakeIds: IntArray = IntArray(0),
    val maxPositiveResidual: Double = 16.3835
) {
    fun heightAt(u: Double, v: Double): Double {
        val size = texture.width
        val x = u.coerceIn(0.0, 1.0) * (size - 1)
        val y = v.coerceIn(0.0, 1.0) * (size - 1)
        val left = x.toInt().coerceAtMost(size - 2)
        val top = y.toInt().coerceAtMost(size - 2)
        val fx = x - left
        val fy = y - top
        val index = top * size + left
        val a = regionalHeight(RGBA(texture.ints[index])) * (1 - fx) + regionalHeight(RGBA(texture.ints[index + 1])) * fx
        val b = regionalHeight(RGBA(texture.ints[index + size])) * (1 - fx) + regionalHeight(RGBA(texture.ints[index + size + 1])) * fx
        return a * (1 - fy) + b * fy
    }

    data class Sample(
        val height: Double, val weight: Double, val alluvium: Double, val wet: Double, val channelDepth: Double,
        val lake: LakeSample, val lakeWeight: Double
    ) {
        val visibleChannelDepth get() = channelDepth * weight * smoothRange(0.48, 0.82, wet)
    }

    data class LakeSample(val id: Int, val gate: Double, val coverage: Double) {
        fun blend(other: LakeSample, amount: Double): LakeSample {
            val previous = 1.0 - amount
            if (id == other.id) return LakeSample(id, gate * previous + other.gate * amount,
                coverage * previous + other.coverage * amount)
            return if (coverage * previous >= other.coverage * amount) {
                copy(gate = gate * previous, coverage = coverage * previous)
            } else other.copy(gate = other.gate * amount, coverage = other.coverage * amount)
        }

        companion object {
            val Dry = LakeSample(-1, 0.0, 0.0)
        }
    }

    fun sample(point: Vector3, opacity: Double): Sample? {
        if (opacity <= 0.0 || LandscapeAddress.at(point) != address) return null
        return sampleInChart(point, opacity)
    }

    fun sampleInChart(point: Vector3, opacity: Double): Sample {
        val face = address.face
        val invFacing = 1.0 / point.dot(face.normal)
        val size = texture.width
        val segments = size - 1.0
        val u = ((point.dot(face.uAxis) * invFacing - address.minU) / LANDSCAPE_TILE_SPAN).coerceIn(0.0, 1.0)
        val v = ((point.dot(face.vAxis) * invFacing - address.minV) / LANDSCAPE_TILE_SPAN).coerceIn(0.0, 1.0)
        val x = u * segments
        val y = v * segments
        val left = x.toInt().coerceAtMost(size - 2)
        val top = y.toInt().coerceAtMost(size - 2)
        val fx = x - left
        val fy = y - top
        var height = 0.0
        var alluvium = 0.0
        var wet = 0.0
        var channelDepth = 0.0
        var lakeCode = 0
        var lakeVote = 0.0
        for (dy in 0..1) for (dx in 0..1) {
            val weight = (if (dx == 0) 1 - fx else fx) * (if (dy == 0) 1 - fy else fy)
            val texel = RGBA(texture.ints[(top + dy) * size + left + dx])
            height += regionalHeight(texel) * weight
            val water = 255 - texel.a
            if (water >= FIRST_LAKE_CODE) {
                if (weight > lakeVote) {
                    lakeCode = water
                    lakeVote = weight
                }
                continue
            }
            val river = (texel.b and 15) / 15.0
            alluvium += ((texel.b ushr 4) / 15.0) * weight
            wet += river * river * weight
            channelDepth += water * CHANNEL_DEPTH_STEP_KM * weight
        }
        var lake = LakeSample.Dry
        if (lakeCode >= FIRST_LAKE_CODE) {
            var gate = 0.0
            var coverage = 0.0
            for (dy in 0..1) for (dx in 0..1) {
                val texel = RGBA(texture.ints[(top + dy) * size + left + dx])
                if (255 - texel.a != lakeCode) continue
                val weight = (if (dx == 0) 1 - fx else fx) * (if (dy == 0) 1 - fy else fy)
                gate += weight * decodeLakeGate(texel.b)
                coverage += weight
            }
            lake = LakeSample(lakeIds[lakeCode - FIRST_LAKE_CODE], gate, coverage)
        }
        val lakeWeight = if (lakeIds.isEmpty()) 0.0 else opacity *
            smoothRange(0.0, LOCAL_WATER_FEATHER, minOf(u, v, 1 - u, 1 - v))
        return Sample(height, opacity, alluvium, wet, channelDepth, lake, lakeWeight)
    }
}

private fun regionalHeight(texel: RGBA) = (((texel.r shl 8) or texel.g) - 32768) * 0.0005

internal data class RegionalPage(
    val landscape: RegionalLandscape, val opacity: Double,
    val aerial: RegionalLandscape? = null, val aerialWeight: Double = 0.0
)

internal data class RegionalCoverage(val pages: List<RegionalPage> = emptyList()) {
    val maxPositiveResidual = pages.maxOfOrNull { maxOf(it.landscape.maxPositiveResidual, it.aerial?.maxPositiveResidual ?: 0.0) } ?: 0.0
    companion object {
        val Empty = RegionalCoverage()
    }

    fun sample(point: Vector3): RegionalLandscape.Sample? {
        if (pages.isEmpty()) return null
        val address = LandscapeAddress.at(point)
        val page = pages.firstOrNull { it.landscape.address == address && it.opacity > 0.0 } ?: return null
        val finer = page.aerial?.takeIf { page.aerialWeight > 0.0 }
        if (finer != null && page.aerialWeight >= 1.0) return finer.sampleInChart(point, page.opacity)
        val coarse = page.landscape.sampleInChart(point, page.opacity)
        if (finer == null) return coarse
        val fine = finer.sampleInChart(point, page.opacity)
        return coarse.copy(height = coarse.height + (fine.height - coarse.height) * page.aerialWeight,
            alluvium = coarse.alluvium + (fine.alluvium - coarse.alluvium) * page.aerialWeight,
            wet = coarse.wet + (fine.wet - coarse.wet) * page.aerialWeight,
            channelDepth = coarse.channelDepth + (fine.channelDepth - coarse.channelDepth) * page.aerialWeight,
            lake = coarse.lake.blend(fine.lake, page.aerialWeight))
    }
}

internal class LandscapePass(val height: DoubleArray, val alluvium: DoubleArray)

internal data class LandscapeDrainage(
    val order: IntArray, val receiver: IntArray, val flow: DoubleArray, val length: DoubleArray
)

internal fun routeLandscape(
    size: Int, spacing: Double, height: DoubleArray, coast: DoubleArray,
    runoff: DoubleArray, exteriorFlow: DoubleArray? = null, checkCancelled: () -> Unit
): LandscapeDrainage {
    val filled = height.copyOf()
    val order = IntArray(height.size)
    val receiver = IntArray(height.size) { -2 }
    val rank = IntArray(height.size)
    val queue = IntHeap(height.size) { a, b ->
        filled[a] < filled[b] || (filled[a] == filled[b] && a < b)
    }
    for (i in height.indices) {
        val x = i % size
        val y = i / size
        if (x == 0 || y == 0 || x == size - 1 || y == size - 1 || coast[i] <= 0.0) {
            receiver[i] = -1
            queue.add(i)
        }
    }
    var count = 0
    while (queue.isNotEmpty()) {
        if (count % size == 0) checkCancelled()
        val i = queue.removeMin()
        rank[i] = count
        order[count++] = i
        val x = i % size
        val y = i / size
        for (dy in maxOf(-1, -y)..minOf(1, size - 1 - y)) {
            for (dx in maxOf(-1, -x)..minOf(1, size - 1 - x)) {
                val next = i + dy * size + dx
                if (receiver[next] != -2) continue
                filled[next] = max(filled[i], height[next])
                receiver[next] = i
                queue.add(next)
            }
        }
    }
    val length = DoubleArray(height.size)
    val flow = DoubleArray(height.size) { runoff[it] * spacing * spacing + (exteriorFlow?.get(it) ?: 0.0) }
    for (position in order.indices.reversed()) {
        if (position % size == 0) checkCancelled()
        val i = order[position]
        var next = receiver[i]
        if (next < 0) continue
        // Prefer actual downhill directions across unfilled slopes. On flats
        // retain the priority-flood link so the graph always reaches an outlet.
        var best = 0.0
        for (dy in -1..1) for (dx in -1..1) {
            val other = i + dy * size + dx
            if (rank[other] >= position || filled[other] > filled[i]) continue
            val distance = if (dx == 0 || dy == 0) spacing else spacing * SQRT_TWO
            val slope = (height[i] - max(0.0, height[other])) / distance
            if (slope > best) {
                best = slope
                next = other
            }
        }
        receiver[i] = next
        length[i] = if (abs(i / size - next / size) + abs(i % size - next % size) == 1) spacing else spacing * SQRT_TWO
        flow[next] += flow[i]
    }

    return LandscapeDrainage(order, receiver, flow, length)
}

/** Depression-aware D8 routing followed by a downstream-first incision pass.
 * Closed depressions can collect sediment. Virtual uphill links carry no incision. */
internal fun erodeLandscape(
    size: Int, spacing: Double, height: DoubleArray, coast: DoubleArray,
    runoff: DoubleArray, erodibility: DoubleArray, exteriorFlow: DoubleArray? = null, checkCancelled: () -> Unit
): LandscapePass {
    val (order, receiver, flow, length) = routeLandscape(size, spacing, height, coast, runoff, exteriorFlow, checkCancelled)
    val bed = height.copyOf()
    val alluvium = DoubleArray(height.size)
    val looseMaterial = DoubleArray(height.size)
    for ((position, i) in order.withIndex()) {
        if (position % size == 0) checkCancelled()
        val next = receiver[i]
        if (next < 0) continue
        val drop = height[i] - max(0.0, height[next])
        val flux = sqrt(flow[i])
        if (drop > 0.0) {
            val alpha = (0.14 + 0.075 * flux).coerceAtMost(2.1) * erodibility[i] * spacing / length[i]
            val cut = (height[i] - max(0.0, bed[next])) * alpha / (1 + alpha)
            // Coarse samples smear valley bottoms across the hillslopes. Greater
            // discharge concentrates the cut into a connected, narrower valley.
            val valley = 0.29 * smoothRange(3.0, 19.0, flux) * smoothRange(0.002, 0.075, drop / length[i])
            val incision = min(cut * 0.7 + valley * erodibility[i], 0.45 * erodibility[i])
            val bank = (height[i - 1] + height[i + 1] + height[i - size] + height[i + size]) * 0.25
            // Mild hillslope relaxation widens incised valleys and rounds crests.
            val hillslope = (bank - height[i]).coerceIn(-0.12, 0.12) * 0.23
            val channelFloor = max(0.0, bed[next]) + drop * 0.025
            bed[i] = max(max(coast[i] * 0.06, channelFloor), min(height[i], height[i] - incision + hillslope))
            looseMaterial[i] = height[i] - bed[i]
        }
        val gradient = max(0.0, (bed[i] - max(0.0, bed[next])) / length[i])
        alluvium[i] = smoothRange(3.0, 16.0, flux) * (1 - smoothRange(0.006, 0.085, gradient))
    }
    val shelf = DoubleArray(height.size)
    val upstreamFloor = DoubleArray(height.size) { Double.POSITIVE_INFINITY }
    for (i in height.indices) {
        val next = receiver[i]
        if (next >= 0 && bed[i] > bed[next]) upstreamFloor[next] = min(upstreamFloor[next], bed[i])
    }
    // Lower gradients retain some incision products. A bounded drape widens
    // depositional valley floors without creating misplaced dams at pixel scale.
    for (position in order.indices.reversed()) {
        if (position % size == 0) checkCancelled()
        val i = order[position]
        val next = receiver[i]
        if (next < 0) continue
        val gradient = (bed[i] - max(0.0, bed[next])) / length[i]
        val storage = minOf(looseMaterial[i], min(0.016, looseMaterial[i] * 0.16) * alluvium[i],
            (upstreamFloor[i] - bed[i]) * 0.35)
        bed[i] += storage
        val export = looseMaterial[i] - storage
        if (coast[next] > 0.0) {
            if (gradient > 0.0) looseMaterial[next] += export
            continue
        }
        // A sediment-rich outlet can advance across shallow water. Spread into a
        // small seaward fan and leave the rest outside the represented shelf.
        if (flow[i] < 90.0 || export <= 0.0 || coast[next] < -0.075) continue
        val outletX = next % size
        val outletY = next / size
        val directionX = outletX - i % size
        val directionY = outletY - i / size
        val available = min(export, 0.32 * smoothRange(90.0, 600.0, flow[i]))
        for (dy in -2..2) for (dx in -2..2) {
            val x = outletX + dx
            val y = outletY + dy
            if (x !in 1 until size - 1 || y !in 1 until size - 1 || dx * directionX + dy * directionY < 0) continue
            val target = y * size + x
            if (coast[target] !in -0.075..0.0) continue
            val distance = hypot(dx.toDouble(), dy.toDouble())
            val toe = 1 - smoothRange(0.0, 2.8, distance)
            val deposit = available * 0.10 * toe * smoothRange(-0.075, -0.015, coast[target])
            shelf[target] = min(shelf[target] + deposit, 0.010 + abs(coast[target]))
        }
    }
    for (i in shelf.indices) {
        if (i % size == 0) checkCancelled()
        if (shelf[i] <= 0.0) continue
        bed[i] += shelf[i]
        alluvium[i] = smoothRange(0.001, 0.020, shelf[i])
    }
    return LandscapePass(bed, alluvium)
}

private const val SQRT_TWO = 1.4142135623730951
