package terra

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import terra.render.*
import terra.world.Vector3
import kotlin.math.abs
import kotlin.math.acos
import kotlin.math.asin
import kotlin.math.atan2
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.sin
import kotlin.math.sqrt
import kotlin.math.PI
import kotlin.time.TimeSource
import kotlin.time.measureTimedValue

private const val flightLimitKm = 1800.0
private const val rootToleranceKm = 0.00025
private const val boundMarginKm = 1e-8
private const val chartMargin = 1e-10

/** A fixed radial surface whose heights are bilinear in the canonical cube chart. */
private class HeightPage(val address: LandscapeAddress, val cells: Int, private val heights: DoubleArray) {
    private class Level(val side: Int) {
        val low = FloatArray(side * side)
        val high = FloatArray(side * side)
    }

    private val levels = ArrayList<Level>()
    val storedBytes: Long get() = heights.size * 8L + levels.sumOf { it.low.size * 8L }

    init {
        require(cells > 0 && heights.size == (cells + 1) * (cells + 1))
        val leaves = Level(cells)
        for (y in 0 until cells) for (x in 0 until cells) {
            val a = node(x, y)
            val b = node(x + 1, y)
            val c = node(x, y + 1)
            val d = node(x + 1, y + 1)
            val low = minOf(a, b, c, d)
            val high = maxOf(a, b, c, d)
            val lowFloat = low.toFloat()
            val highFloat = high.toFloat()
            leaves.low[y * cells + x] = if (lowFloat.toDouble() > low) Math.nextDown(lowFloat) else lowFloat
            leaves.high[y * cells + x] = if (highFloat.toDouble() < high) Math.nextUp(highFloat) else highFloat
        }
        levels += leaves
        while (levels.last().side > 1) {
            val children = levels.last()
            val parent = Level((children.side + 1) / 2)
            for (y in 0 until parent.side) for (x in 0 until parent.side) {
                val index = y * parent.side + x
                var low = Float.POSITIVE_INFINITY
                var high = Float.NEGATIVE_INFINITY
                for (row in 2 * y until minOf(2 * y + 2, children.side)) {
                    for (column in 2 * x until minOf(2 * x + 2, children.side)) {
                        val child = row * children.side + column
                        low = minOf(low, children.low[child])
                        high = maxOf(high, children.high[child])
                    }
                }
                parent.low[index] = low
                parent.high[index] = high
            }
            levels += parent
        }
    }

    private fun node(x: Int, y: Int) = heights[y * (cells + 1) + x]

    fun heightAt(p: Vector3): Double {
        val n = p.dot(address.face.normal)
        val x = ((p.dot(address.face.uAxis) / n - address.minU) * cells / LANDSCAPE_TILE_SPAN).coerceIn(0.0, cells.toDouble())
        val y = ((p.dot(address.face.vAxis) / n - address.minV) * cells / LANDSCAPE_TILE_SPAN).coerceIn(0.0, cells.toDouble())
        val ix = x.toInt().coerceAtMost(cells - 1)
        val iy = y.toInt().coerceAtMost(cells - 1)
        return cell(ix, iy).height(x - ix, y - iy)
    }

    private fun cell(x: Int, y: Int): HeightCell {
        val a = node(x, y)
        val b = node(x + 1, y)
        val c = node(x, y + 1)
        val d = node(x + 1, y + 1)
        return HeightCell(x, y, a, b - a, c - a, (d - c) - (b - a))
    }

    fun span(ray: SphericalRay, end: Double): Segment? = ChartRay(ray, address, cells).clip(
        Segment(0.0, end), 0, 0, cells, cells
    )

    fun trace(ray: SphericalRay, end: Double, hierarchical: Boolean, work: TraceWork): Contact? {
        val chart = ChartRay(ray, address, cells)

        fun visible(level: Int, x: Int, y: Int, segment: Segment): Segment? {
            work.nodes++
            val stride = 1 shl level
            val left = x * stride
            val top = y * stride
            val clipped = chart.clip(segment, left, top, minOf(cells, left + stride), minOf(cells, top + stride)) ?: return null
            if (!hierarchical) return clipped
            val layer = levels[level]
            val index = y * layer.side + x
            if (ray.excludes(clipped, layer.low[index].toDouble(), layer.high[index].toDouble())) {
                work.rejected++
                return null
            }
            return clipped
        }

        fun visit(level: Int, x: Int, y: Int, interval: Segment): Contact? {
            if (level == 0) {
                work.cells++
                return cell(x, y).firstContact(chart, interval, work)
            }
            val children = ArrayList<ChildVisit>(4)
            val side = levels[level - 1].side
            for (row in 2 * y until minOf(2 * y + 2, side)) for (column in 2 * x until minOf(2 * x + 2, side)) {
                visible(level - 1, column, row, interval)?.let { children += ChildVisit(column, row, it) }
            }
            children.sortBy { it.interval.start }
            var best: Contact? = null
            for ((column, row, child) in children) {
                val near = best?.interval?.start
                if (near != null && child.start > near) break
                val candidate = visit(level - 1, column, row, child)
                if (candidate != null && (near == null || candidate.interval.start < near)) best = candidate
            }
            return best
        }

        val root = visible(levels.lastIndex, 0, 0, Segment(0.0, end)) ?: return null
        return visit(levels.lastIndex, 0, 0, root)
    }

    companion object {
        fun takeSnapshot(address: LandscapeAddress, cells: Int, fields: PhysicalGlobeFields, coverage: RegionalCoverage): HeightPage {
            val size = cells + 1
            val heights = DoubleArray(size * size)
            for (y in 0..cells) for (x in 0..cells) {
                heights[y * size + x] = fields.height(address.point(x.toDouble() / cells, y.toDouble() / cells), 30.0, coverage)
            }
            return HeightPage(address, cells, heights)
        }
    }
}

private data class ChildVisit(val x: Int, val y: Int, val interval: Segment)
private data class Segment(val start: Double, val end: Double)
private data class Contact(val interval: Segment, val confirmed: Boolean) {
    val distance: Double get() = (interval.start + interval.end) * 0.5
}

private class TraceWork {
    var nodes = 0
    var rejected = 0
    var cells = 0
    var intervals = 0
    var gaps = 0
}

private class SphericalRay(val origin: Vector3, val direction: Vector3) {
    private val closest = -origin.dot(direction)

    fun altitude(t: Double) = (origin + direction * t).length() - PLANET_RADIUS_KM

    // Each interval includes the closest approach when it lies between the endpoints.
    fun excludes(segment: Segment, lowHeight: Double, highHeight: Double): Boolean {
        val lowest = altitude(closest.coerceIn(segment.start, segment.end))
        if (lowest > highHeight + boundMarginKm) return true
        val highest = maxOf(altitude(segment.start), altitude(segment.end))
        return highest < lowHeight - boundMarginKm
    }

    fun slope(t: Double) = (t - closest) / (PLANET_RADIUS_KM + altitude(t))

    fun belowCeiling(segment: Segment, height: Double): Segment? {
        val radius = PLANET_RADIUS_KM + height + boundMarginKm
        val closestRadius = (origin + direction * closest).length()
        if (closestRadius > radius) return null
        val chord = sqrt((radius - closestRadius) * (radius + closestRadius))
        val a = maxOf(segment.start, closest - chord)
        val b = minOf(segment.end, closest + chord)
        return if (a <= b) Segment(a, b) else null
    }

    fun seaIntersections(): Segment? {
        val closestRadius = (origin + direction * closest).length()
        if (closestRadius > PLANET_RADIUS_KM) return null
        val chord = sqrt((PLANET_RADIUS_KM - closestRadius) * (PLANET_RADIUS_KM + closestRadius))
        return Segment(closest - chord, closest + chord)
    }
}

/** Chart extents are four planes through the globe center. Ray-plane clipping
 * uses linear inequalities before any division by the face projection. */
private class ChartRay(val ray: SphericalRay, address: LandscapeAddress, cells: Int) {
    private val n0 = ray.origin.dot(address.face.normal)
    private val nd = ray.direction.dot(address.face.normal)
    private val scale = cells / LANDSCAPE_TILE_SPAN
    private val u0 = (ray.origin.dot(address.face.uAxis) - address.minU * n0) * scale
    private val ud = (ray.direction.dot(address.face.uAxis) - address.minU * nd) * scale
    private val v0 = (ray.origin.dot(address.face.vAxis) - address.minV * n0) * scale
    private val vd = (ray.direction.dot(address.face.vAxis) - address.minV * nd) * scale
    private val du = ud * n0 - u0 * nd
    private val dv = vd * n0 - v0 * nd

    private fun facing(t: Double) = n0 + nd * t

    fun u(t: Double) = (u0 + ud * t) / facing(t)
    fun v(t: Double) = (v0 + vd * t) / facing(t)
    fun uSlope(t: Double): Double { val n = facing(t); return du / (n * n) }
    fun vSlope(t: Double): Double { val n = facing(t); return dv / (n * n) }

    fun clip(segment: Segment, x0: Int, y0: Int, x1: Int, y1: Int): Segment? {
        var a = segment.start
        var b = segment.end
        fun plane(offset: Double, rate: Double): Boolean {
            if (rate > 0.0) a = maxOf(a, (-offset - chartMargin) / rate)
            else if (rate < 0.0) b = minOf(b, (-offset - chartMargin) / rate)
            else if (offset < -chartMargin) return false
            return a <= b
        }
        if (!plane(n0 - 1e-8, nd) ||
            !plane(u0 - x0 * n0, ud - x0 * nd) ||
            !plane(x1 * n0 - u0, x1 * nd - ud) ||
            !plane(v0 - y0 * n0, vd - y0 * nd) ||
            !plane(y1 * n0 - v0, y1 * nd - vd)) return null
        return Segment(a, b)
    }
}

private data class DerivativeRange(val low: Double, val high: Double) {
    operator fun plus(other: DerivativeRange) = DerivativeRange(low + other.low, high + other.high)
    operator fun times(other: DerivativeRange): DerivativeRange {
        val a = low * other.low
        val b = low * other.high
        val c = high * other.low
        val d = high * other.high
        return DerivativeRange(minOf(a, b, c, d), maxOf(a, b, c, d))
    }
}

private fun rangeOf(a: Double, b: Double) = DerivativeRange(minOf(a, b), maxOf(a, b))

/** Upper envelope for the existing CPU surface, including both lake paths.
 * It uses invariant source bounds and does not need terrain height samples. */
private class LiveCeiling(private val fields: PhysicalGlobeFields, private val regions: RegionalCoverage) {
    private val terrain = fields.terrain
    private val appearance = fields.appearance
    private val longitudeCells = terrain.width - 2
    private val latitudeCells = terrain.height - 1
    private val residual = maxOf(0.0, regions.maxPositiveResidual)
    private val localLake = regions.pages.asSequence().flatMap { page ->
        (page.landscape.lakeIds.asSequence() + (page.aerial?.lakeIds?.asSequence() ?: emptySequence()))
    }.distinct().maxOfOrNull { id ->
        height(RGBA(appearance.ints[terrain.height * APPEARANCE_BANDS * appearance.width + id]))
    } ?: 0.0

    private fun height(pixel: RGBA) = ((pixel.r shl 8 or pixel.g) - 32768) * 0.0005

    fun bounds(address: LandscapeAddress, side: Int, x: Int, y: Int, span: Int): Double {
        fun point(column: Int, row: Int) = address.point(column.toDouble() / side, row.toDouble() / side)
        val centre = address.point((x + span * 0.5) / side, (y + span * 0.5) / side)
        // A normalized positive combination of chart corners stays inside their enclosing spherical cap.
        val angle = acos(minOf(centre.dot(point(x, y)), centre.dot(point(x + span, y)), centre.dot(point(x, y + span)),
            centre.dot(point(x + span, y + span))).coerceIn(-1.0, 1.0)) + 1e-8
        val latitude = asin(centre.z.coerceIn(-1.0, 1.0))
        val longitude = atan2(centre.y, centre.x)
        val south = maxOf(-PI * 0.5, latitude - angle)
        val north = minOf(PI * 0.5, latitude + angle)
        val lonRadius = if (south <= -PI * 0.5 || north >= PI * 0.5) PI
            else asin((sin(angle) / cos(latitude)).coerceIn(0.0, 1.0))
        fun lonNode(lon: Double) = 1.0 + (0.5 + lon / (2.0 * PI)) * longitudeCells
        fun latNode(lat: Double) = (0.5 - lat / PI) * latitudeCells
        val x0 = floor(lonNode(longitude - lonRadius)).toInt()
        val x1 = ceil(lonNode(longitude + lonRadius)).toInt()
        val y0 = floor(latNode(north)).toInt().coerceIn(0, latitudeCells)
        val y1 = ceil(latNode(south)).toInt().coerceIn(0, latitudeCells)
        var highest = Double.NEGATIVE_INFINITY
        var ruggedness = 0.0
        var lakeRatio = 0.0
        var zeroCoverageHeight = 0.0
        for (row in y0..y1) for (column in x0..x1) {
            val wrapped = (column - 1).mod(longitudeCells) + 1
            val index = row * terrain.width + wrapped
            val bed = RGBA(terrain.ints[index])
            highest = maxOf(highest, height(bed))
            ruggedness = maxOf(ruggedness, bed.b / 255.0)
            val lake = RGBA(appearance.ints[(terrain.height + row) * appearance.width + wrapped])
            if (lake.b > 0) lakeRatio = maxOf(lakeRatio, height(lake) * 255.0 / lake.b)
            else zeroCoverageHeight = maxOf(zeroCoverageHeight, height(lake))
        }
        // The two shoreline octaves contribute at most 68 + 23 m. The positive procedural
        // compression asymptote is its limit; channels can only lower the reference bed.
        val coast = highest + 0.091
        if (coast <= 0.0) return maxOf(0.0, coast + residual)
        val relief = 0.54 + 1.85 * smoothRange(0.37, 2.25, coast) + 0.32 * ruggedness
        val bed = maxOf(coast * 0.04, coast + relief + residual)
        val fallbackLake = lakeRatio + zeroCoverageHeight / 0.23
        return maxOf(bed + CHANNEL_DEPTH_CODES * CHANNEL_DEPTH_STEP_KM, fallbackLake, localLake)
    }
}

private class LiveCandidates(val sea: Segment?) {
    val intervals = ArrayList<Segment>()
    var oceanContact = Double.POSITIVE_INFINITY
    var firstUnknown = Double.POSITIVE_INFINITY
}

private class LiveBoundPage(val address: LandscapeAddress, private val envelope: LiveCeiling, private val side: Int) {
    private class Node(val x: Int, val y: Int, val size: Int, val ceiling: Double, val children: List<Node>)

    private fun build(x: Int, y: Int, size: Int): Node {
        val half = size / 2
        val children = if (half == 0) emptyList() else listOf(build(x, y, half), build(x + half, y, half),
            build(x, y + half, half), build(x + half, y + half, half))
        val ceiling = if (children.isEmpty()) envelope.bounds(address, side, x, y, size) else children.maxOf { it.ceiling }
        val distinct = if (children.all { it.ceiling == ceiling }) emptyList() else children
        return Node(x, y, size, ceiling, distinct)
    }

    private val root = build(0, 0, side)
    val nodeCount: Int get() {
        fun count(node: Node): Int = 1 + node.children.sumOf(::count)
        return count(root)
    }

    fun interval(ray: SphericalRay) = ChartRay(ray, address, side).clip(Segment(0.0, flightLimitKm), 0, 0, side, side)

    fun candidates(ray: SphericalRay, output: LiveCandidates) {
        val chart = ChartRay(ray, address, side)
        fun visit(node: Node, range: Segment) {
            val inside = chart.clip(range, node.x, node.y, node.x + node.size, node.y + node.size) ?: return
            val possible = ray.belowCeiling(inside, node.ceiling) ?: return
            if (node.children.isEmpty()) {
                output.intervals += possible
                if (node.ceiling == 0.0) {
                    // The evaluated surface is nonnegative. A zero upper bound fixes it to the sea sphere.
                    val sea = output.sea ?: return
                    if (sea.start in inside.start..inside.end) output.oceanContact = minOf(output.oceanContact, sea.start)
                    if (sea.end in inside.start..inside.end) output.oceanContact = minOf(output.oceanContact, sea.end)
                } else {
                    output.firstUnknown = minOf(output.firstUnknown, possible.start)
                }
            } else node.children.forEach { visit(it, possible) }
        }
        visit(root, Segment(0.0, flightLimitKm))
    }
}

private fun validateLiveEnvelope(camera: PlanetCamera, fields: PhysicalGlobeFields, addresses: List<LandscapeAddress>) {
    val envelope = LiveCeiling(fields, camera.regions)
    val (pages, build) = measureTimedValue { addresses.map { LiveBoundPage(it, envelope, 16) } }
    var rays = 0
    var before = 0
    var after = 0
    var hits = 0
    var exactOceanHits = 0
    var segmentsCount = 0
    val step = 0.04
    var baselineNanos = 0L
    var boundedNanos = 0L
    var traversalNanos = 0L
    var liveMarchNanos = 0L
    var liveMarchSamples = 0

    fun firstSample(ray: SphericalRay, spans: List<Segment>, count: () -> Unit): Int? {
        var previous = -1
        for (span in spans) {
            val start = maxOf(previous + 1, ceil(span.start / step).toInt())
            val end = floor(span.end / step).toInt()
            for (i in start..end) {
                count()
                val t = i * step
                val p = ray.origin + ray.direction * t
                val r = p.length()
                if (r - PLANET_RADIUS_KM - fields.height(p * (1.0 / r), t, camera.regions) <= 0.0) return i
            }
            previous = maxOf(previous, end)
        }
        return null
    }

    for (y in 10 until camera.height.toInt() step 19) for (x in 8 until camera.width.toInt() step 23) {
        val ray = SphericalRay(camera.eye, camera.ray(x + 0.5, y + 0.5))
        val domains = pages.mapNotNull { it.interval(ray) }.sortedBy { it.start }
        if (domains.isEmpty()) continue
        val candidates = LiveCandidates(ray.seaIntersections())
        val startTraversal = TimeSource.Monotonic.markNow()
        for (page in pages) page.candidates(ray, candidates)
        candidates.intervals.sortBy { it.start }
        traversalNanos += startTraversal.elapsedNow().inWholeNanoseconds
        segmentsCount += candidates.intervals.size
        rays++
        val startBaseline = TimeSource.Monotonic.markNow()
        val plain = firstSample(ray, domains) { before++ }
        baselineNanos += startBaseline.elapsedNow().inWholeNanoseconds
        val startBounded = TimeSource.Monotonic.markNow()
        val bounded = firstSample(ray, candidates.intervals) { after++ }
        boundedNanos += startBounded.elapsedNow().inWholeNanoseconds
        check(plain == bounded) { "Ceiling changed the first sampled live hit at $x,$y, expected=$plain got=$bounded" }
        if (plain != null) hits++
        if (candidates.oceanContact < candidates.firstUnknown) {
            // Earlier selected-page intervals are either excluded or known to contain no other surface.
            if (plain != null) check(plain * step + boundMarginKm >= candidates.oceanContact)
            exactOceanHits++
        }

        val startLive = TimeSource.Monotonic.markNow()
        liveMarchSamples += camera.trace(ray.direction).samples
        liveMarchNanos += startLive.elapsedNow().inWholeNanoseconds
    }
    println("FIELD liveEnvelope rays=$rays nodes=${pages.sumOf { it.nodeCount }} build=$build retainedSegments=$segmentsCount " +
        "firstSampledHits=$hits exactOceanHits=$exactOceanHits " +
        "denseStepMetres=40 candidateSamplesBefore=$before after=$after certifiedRejected=${before - after}")
    println("FIELD liveEnvelope cpuMs dense=${baselineNanos / 1e6} boundedScan=${boundedNanos / 1e6} " +
        "traversal=${traversalNanos / 1e6} originalMarch=${liveMarchNanos / 1e6} originalMarchSamples=$liveMarchSamples")
}

private class HeightCell(private val x: Int, private val y: Int, private val a: Double, private val b: Double,
    private val c: Double, private val d: Double
) {
    fun height(u: Double, v: Double) = a + b * u + c * v + d * u * v

    fun firstContact(chart: ChartRay, interval: Segment, work: TraceWork): Contact? {
        fun gap(t: Double): Double {
            work.gaps++
            return chart.ray.altitude(t) - height(chart.u(t) - x, chart.v(t) - y)
        }
        fun search(cellSpan: Segment): Contact? {
            work.intervals++
            val lo = cellSpan.start
            val hi = cellSpan.end
            val u = rangeOf(chart.u(lo) - x, chart.u(hi) - x)
            val v = rangeOf(chart.v(lo) - y, chart.v(hi) - y)
            // Linear-fractional chart coordinates are monotone on the positive face halfspace.
            val h0 = height(u.low, v.low)
            val h1 = height(u.low, v.high)
            val h2 = height(u.high, v.low)
            val h3 = height(u.high, v.high)
            if (chart.ray.excludes(cellSpan, minOf(h0, h1, h2, h3), maxOf(h0, h1, h2, h3))) return null
            val alongU = rangeOf(b + d * v.low, b + d * v.high) * rangeOf(chart.uSlope(lo), chart.uSlope(hi))
            val alongV = rangeOf(c + d * u.low, c + d * u.high) * rangeOf(chart.vSlope(lo), chart.vSlope(hi))
            val terrainSlope = alongU + alongV
            val slopeLow = chart.ray.slope(lo) - terrainSlope.high
            val slopeHigh = chart.ray.slope(hi) - terrainSlope.low
            if (slopeLow > 1e-10 || slopeHigh < -1e-10) {
                val leftGap = gap(lo)
                val rightGap = gap(hi)
                if (leftGap > boundMarginKm && rightGap > boundMarginKm ||
                    leftGap < -boundMarginKm && rightGap < -boundMarginKm) return null
                if (leftGap * rightGap <= 0.0) {
                    var a = lo
                    var b = hi
                    while (b - a > rootToleranceKm) {
                        val mid = (a + b) * 0.5
                        if ((gap(mid) > 0.0) == (leftGap > 0.0)) a = mid else b = mid
                    }
                    return Contact(Segment(a, b), true)
                }
            }
            if (hi - lo <= rootToleranceKm) return Contact(cellSpan, gap(lo) * gap(hi) <= 0.0)
            val mid = (lo + hi) * 0.5
            return search(Segment(lo, mid)) ?: search(Segment(mid, hi))
        }
        return search(interval)
    }
}

private fun firstContact(pages: List<HeightPage>, ray: SphericalRay, bounds: Boolean, work: TraceWork): Contact? {
    var first: Contact? = null
    for (page in pages) {
        val candidate = page.trace(ray, first?.interval?.end ?: flightLimitKm, bounds, work)
        if (candidate != null && candidate.interval.start < (first?.interval?.start ?: Double.POSITIVE_INFINITY)) first = candidate
    }
    return first
}

/** Independent fixed-step sampling of the same frozen bilinear representation. */
private fun denseFieldHit(pages: List<HeightPage>, indexed: Map<LandscapeAddress, HeightPage>, ray: SphericalRay,
    step: Double
): Double? {
    val spans = pages.mapNotNull { it.span(ray, flightLimitKm) }
    if (spans.isEmpty()) return null
    val start = spans.minOf { it.start }
    val end = spans.maxOf { it.end }
    var previous = start
    var previousGap: Double? = null
    var t = start
    while (t <= end) {
        val point = ray.origin + ray.direction * t
        val page = indexed[LandscapeAddress.at(point)]
        val gap = page?.let { ray.altitude(t) - it.heightAt(point) }
        val oldGap = previousGap
        if (gap != null && oldGap != null && gap * oldGap <= 0.0) {
            var lo = previous
            var hi = t
            repeat(12) {
                val mid = (lo + hi) * 0.5
                val v = ray.origin + ray.direction * mid
                val midGap = ray.altitude(mid) - page.heightAt(v)
                if ((midGap > 0.0) == (oldGap > 0.0)) lo = mid else hi = mid
            }
            return (lo + hi) * 0.5
        }
        previous = t
        previousGap = gap
        t += step
    }
    return null
}

private fun checkSyntheticFields() {
    val address = LandscapeAddress(LandscapeFace.POSITIVE_X, 64, 64)
    val cells = 480
    val ridge = HeightPage(address, cells, DoubleArray((cells + 1) * (cells + 1)) { if (it % (cells + 1) == 254) 1.5 else 0.0 })
    val start = address.point(0.16, 0.5)
    val ahead = address.point(0.53, 0.5)
    val ray = SphericalRay(start * (PLANET_RADIUS_KM + 0.75), (ahead - start * start.dot(ahead)).normalized())
    val work = TraceWork()
    val hit = checkNotNull(firstContact(listOf(ridge), ray, true, work))
    val dense = checkNotNull(denseFieldHit(listOf(ridge), mapOf(address to ridge), ray, 0.001))
    check(hit.confirmed && abs(hit.distance - dense) <= rootToleranceKm)
    check(denseFieldHit(listOf(ridge), mapOf(address to ridge), ray, 1.0) == null) { "Synthetic ridge is visible to the coarse reference" }
    val centre = address.centre
    val tangent = (ahead - centre * centre.dot(ahead)).normalized()
    val flat = HeightPage(address, 16, DoubleArray(17 * 17) { 0.4 })
    val tangentRay = SphericalRay(centre * (PLANET_RADIUS_KM + 0.4) - tangent * 5.0, tangent)
    val tangentHit = checkNotNull(firstContact(listOf(flat), tangentRay, true, TraceWork()))
    check(abs(tangentHit.distance - 5.0) < 0.02)
    val straight = SphericalRay(centre * (PLANET_RADIUS_KM + 2.4), centre * -1.0)
    val radial = checkNotNull(firstContact(listOf(flat), straight, true, TraceWork()))
    check(radial.confirmed && abs(radial.distance - 2.0) < rootToleranceKm)
    val clear = SphericalRay(tangentRay.origin + centre * 0.001, tangent)
    check(firstContact(listOf(flat), clear, true, TraceWork()) == null)
    println("FIELD synthetic narrowKm=${hit.distance} dense1mKm=$dense coarse1km=miss tangentKm=${tangentHit.distance} " +
        "tangentConfirmed=${tangentHit.confirmed} radialKm=${radial.distance} clearTangent=miss")
}

internal fun auditHeightHierarchy(camera: PlanetCamera, fields: PhysicalGlobeFields, depth: Bitmap32) {
    checkSyntheticFields()
    val pageLimit = (System.getenv("FLIGHT_FIELD_PAGES")?.toInt() ?: 5).coerceIn(1, REGION_ATLAS_CAPACITY)
    val cells = (System.getenv("FLIGHT_FIELD_CELLS")?.toInt() ?: AERIAL_SIZE - 1).coerceIn(16, AERIAL_SIZE - 1)
    val (pages, build) = measureTimedValue {
        camera.regions.pages.take(pageLimit).map { HeightPage.takeSnapshot(it.landscape.address, cells, fields, camera.regions) }
    }
    check(pages.isNotEmpty())
    val indexed = pages.associateBy { it.address }
    val tested = TraceWork()
    val exhaustive = TraceWork()
    var checked = 0
    var hits = 0
    var ambiguous = 0
    var denseMisses = 0
    var denseOnly = 0
    var comparable = 0
    var gpuMissing = 0
    val exactErrors = ArrayList<Double>()
    val gpuErrors = ArrayList<Double>()
    var hierarchicalNanos = 0L
    var exhaustiveNanos = 0L
    var denseNanos = 0L
    for (y in 10 until depth.height step 19) for (x in 8 until depth.width step 23) {
        val ray = SphericalRay(camera.eye, camera.ray(x + 0.5, y + 0.5))
        val before = TimeSource.Monotonic.markNow()
        val found = firstContact(pages, ray, true, tested)
        hierarchicalNanos += before.elapsedNow().inWholeNanoseconds
        val baselineStart = TimeSource.Monotonic.markNow()
        val baseline = firstContact(pages, ray, false, exhaustive)
        exhaustiveNanos += baselineStart.elapsedNow().inWholeNanoseconds
        check((found == null) == (baseline == null))
        if (found != null && baseline != null) {
            check(abs(found.distance - baseline.distance) <= rootToleranceKm)
            check(found.confirmed == baseline.confirmed)
            hits++
            if (!found.confirmed) ambiguous++
        }
        val denseStart = TimeSource.Monotonic.markNow()
        val dense = denseFieldHit(pages, indexed, ray, 0.025)
        denseNanos += denseStart.elapsedNow().inWholeNanoseconds
        checked++
        if (found == null && dense != null) denseOnly++
        if (found != null && dense == null) denseMisses++
        if (found != null && dense != null) exactErrors += abs(found.distance - dense)
        val rgba = depth.getRgba(x, y)
        val code = (rgba.r shl 8) or rgba.g
        if (found != null && code == 65535) gpuMissing++
        if (found != null && code != 65535) {
            val live = code * 0.01
            val owner = LandscapeAddress.at(camera.eye + ray.direction * live)
            if (owner in indexed) {
                comparable++
                gpuErrors += abs(found.distance - live)
            }
        }
    }
    fun summary(errors: List<Double>): String {
        val sorted = errors.sorted()
        return "shared=${errors.size} p95Km=${sorted.getOrNull((0.95 * (sorted.size - 1)).toInt())} maxKm=${sorted.lastOrNull()}"
    }
    println("FIELD pages=${pages.size} cellsPerSide=$cells build=$build storedBytes=${pages.sumOf { it.storedBytes }}")
    println("FIELD rays=$checked boundedHits=$hits unresolved=$ambiguous exhaustiveDisagreements=0 denseStepMetres=25 " +
        "denseMisses=$denseMisses denseOnly=$denseOnly ${summary(exactErrors)}")
    println("FIELD bounded nodes=${tested.nodes} pruned=${tested.rejected} leafCells=${tested.cells} " +
        "intervals=${tested.intervals} gaps=${tested.gaps} cpuMs=${hierarchicalNanos / 1e6}")
    println("FIELD exhaustive nodes=${exhaustive.nodes} leafCells=${exhaustive.cells} " +
        "intervals=${exhaustive.intervals} gaps=${exhaustive.gaps} cpuMs=${exhaustiveNanos / 1e6} denseCpuMs=${denseNanos / 1e6}")
    println("FIELD originalGpu fixedFieldComparison=$comparable gpuMissingWhereFieldHit=$gpuMissing ${summary(gpuErrors)}")
    validateLiveEnvelope(camera, fields, pages.map { it.address })
}
