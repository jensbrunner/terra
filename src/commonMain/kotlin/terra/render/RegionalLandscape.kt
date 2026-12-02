package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import terra.IntHeap
import terra.simulation.WorldPresentationSnapshot
import terra.world.IcosphereSurface
import terra.world.Vector3
import kotlin.math.*

internal const val REGIONAL_SIZE = 481
internal const val REGIONAL_HALF_WIDTH_KM = 180.0
internal const val REGIONAL_CORE = 0.72
internal const val REGIONAL_RIDGE_FREQUENCY = 0.82
internal const val REGIONAL_RIDGE_AMPLITUDE_KM = 0.22
internal const val REGIONAL_NORMAL_STRIDE_KM = 0.45
internal const val REGIONAL_GRAIN_FREQUENCY = 2.8
internal const val REGIONAL_GRAIN_AMPLITUDE_KM = 0.036

/** One gnomonic patch with a guard area. Rows sit after the global terrain in the
 * same texture, so rendering still fits the existing three texture slots. */
internal class RegionalLandscape(
    val projection: GlobeProjection, val texture: Bitmap32, private val globalRows: Int
) {
    data class Sample(val height: Double, val weight: Double, val alluvium: Double)

    fun sample(p: Vector3, opacity: Double): Sample? {
        if (opacity <= 0.0) return null
        val facing = p.dot(projection.forward)
        if (facing <= 0.0) return null
        val scale = PLANET_RADIUS_KM / (facing * REGIONAL_HALF_WIDTH_KM)
        val east = p.dot(projection.right) * scale
        val north = p.dot(projection.up) * scale
        val edge = max(abs(east), abs(north))
        if (edge >= 1.0) return null
        val half = (REGIONAL_SIZE - 1) * 0.5
        val (height, alluvium) = sampleTerrainTexels(texture, (1 + east) * half, globalRows + (1 - north) * half,
            globalRows + REGIONAL_SIZE - 2)
        return Sample(height, opacity * (1 - smoothRange(REGIONAL_CORE, 1.0, edge)), alluvium)
    }
}

internal fun buildRegionalLandscape(
    projection: GlobeProjection, fields: PhysicalGlobeFields, snapshot: WorldPresentationSnapshot,
    anchor: Int, checkCancelled: () -> Unit
): RegionalLandscape {
    val surface = snapshot.world.surface
    val rotation = snapshot.tectonics?.materialRotation(anchor)
    val size = REGIONAL_SIZE
    val half = (size - 1) * 0.5
    val spacing = REGIONAL_HALF_WIDTH_KM / half
    val heights = DoubleArray(size * size)
    val coast = DoubleArray(heights.size)
    val runoff = DoubleArray(heights.size)
    val erodibility = DoubleArray(heights.size)
    val sampleTiles = IntArray(IcosphereSurface.MAX_SAMPLES)
    val sampleWeights = DoubleArray(IcosphereSurface.MAX_SAMPLES)
    for (y in 0 until size) {
        checkCancelled()
        for (x in 0 until size) {
            val index = y * size + x
            val p = (projection.forward + projection.right * ((x - half) * spacing / PLANET_RADIUS_KM) +
                projection.up * ((half - y) * spacing / PLANET_RADIUS_KM)).normalized()
            val (base, ruggedness) = fields.coarse(p)
            val shore = fields.coast(p, base, ruggedness)
            coast[index] = shore
            heights[index] = shore
            if (shore <= 0.0) continue
            val samples = surface.sample(p, sampleTiles, sampleWeights)
            var annualRunoff = 0.0
            var ice = 0.0
            for (i in 0 until samples) {
                val tile = sampleTiles[i]
                annualRunoff += snapshot.weather.annualRunoffAtSurfaceTile(tile) * sampleWeights[i]
                ice += snapshot.weather.landIceFractionAtSurfaceTile(tile) * sampleWeights[i]
            }
            val wetness = smoothRange(30.0, 650.0, annualRunoff)
            runoff[index] = (0.04 + 1.8 * wetness * wetness) * (1 - 0.76 * ice)
            erodibility[index] = smoothRange(0.015, 0.65, shore) *
                (0.40 + 0.60 * smoothRange(0.015, 0.32, ruggedness)) * (1 - 0.65 * ice)
            val material = (rotation?.inverse(p) ?: p) * PLANET_RADIUS_KM
            val roughness = PlanetNoise.sample(material * 0.235 + Vector3(fields.phase, 0.0, 0.0))
            val texture = (roughness.x + 0.3 * roughness.y) * 0.22 * erodibility[index]
            heights[index] = max(shore * 0.16, fields.proceduralBed(p, shore, ruggedness, 0.0, bandCount = 3) + texture)
        }
    }

    // Solve a wider drainage pattern first. Prolongate only its elevation change
    // so the finer pass can start new tributaries in the seeded relief.
    val parentSize = (size + 1) / 2
    fun restrict(field: DoubleArray) = DoubleArray(parentSize * parentSize) { i ->
        field[2 * (i / parentSize * size + i % parentSize)]
    }
    val parent = restrict(heights)
    val parentResult = erodeLandscape(parentSize, 2 * spacing, parent, restrict(coast), restrict(runoff),
        restrict(erodibility), checkCancelled)
    for (y in 1 until size - 1) {
        checkCancelled()
        for (x in 1 until size - 1) {
            val i = y * size + x
            if (coast[i] <= 0) continue
            val a = y / 2 * parentSize + x / 2
            val b = a + x % 2
            val c = a + y % 2 * parentSize
            val d = c + x % 2
            val residual = (parentResult.height[a] - parent[a] + parentResult.height[b] - parent[b] +
                parentResult.height[c] - parent[c] + parentResult.height[d] - parent[d]) * 0.25
            heights[i] = max(coast[i] * 0.08, heights[i] + residual)
        }
    }
    val solved = erodeLandscape(size, spacing, heights, coast, runoff, erodibility, checkCancelled)
    val global = fields.terrain
    val bitmap = Bitmap32(global.width, global.height + size, premultiplied = true)
    global.ints.copyInto(bitmap.ints)
    for (y in 0 until size) {
        checkCancelled()
        for (x in 0 until size) {
            val i = y * size + x
            val h = (solved.height[i] * 2000).roundToInt().coerceIn(-32768, 32767) + 32768
            val sediment = (255 * solved.alluvium[i]).roundToInt()
            bitmap.ints[(y + global.height) * bitmap.width + x] = RGBA(h ushr 8, h and 255, sediment, 255).value
        }
    }
    return RegionalLandscape(projection, bitmap, global.height)
}

internal class LandscapePass(val height: DoubleArray, val alluvium: DoubleArray)

/** Depression-aware D8 routing followed by a downstream-first incision pass.
 * Closed depressions can collect sediment. Virtual uphill links carry no incision. */
internal fun erodeLandscape(
    size: Int, spacing: Double, height: DoubleArray, coast: DoubleArray,
    runoff: DoubleArray, erodibility: DoubleArray, checkCancelled: () -> Unit
): LandscapePass {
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
    val flow = DoubleArray(height.size) { runoff[it] * spacing * spacing }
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
