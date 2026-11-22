package terra.world

import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.floor
import kotlin.math.hypot

/** A single oriented segment separates its two faces, including across either periodic seam. */
internal class PlatePartition(
    val width: Int, val height: Int, val points: List<Point>, val edges: List<Edge>, private val background: Int = 0
) {
    data class Point(val x: Double, val y: Double) {
        operator fun plus(other: Point) = Point(x + other.x, y + other.y)
        operator fun minus(other: Point) = Point(x - other.x, y - other.y)
        operator fun times(scale: Double) = Point(x * scale, y * scale)
        fun length() = hypot(x, y)
        fun cross(other: Point) = x * other.y - y * other.x
        fun dot(other: Point) = x * other.x + y * other.y
    }

    data class ContactPosition(val from: Int, val to: Int, val fraction: Double)

    data class Edge(val a: Int, val b: Int, val left: Int, val right: Int) {
        fun reversed() = Edge(b, a, right, left)
        fun other(plate: Int) = if (left == plate) right else left
    }

    private val vectors = edges.map { delta(points[it.a], points[it.b]) }
    private val incidence = Array(points.size) { ArrayList<Int>(2) }
    private val rows = Array(height) { ArrayList<Int>() }
    private val columns = Array(width) { ArrayList<Int>() }
    private val referenceY = edges.indices.firstOrNull { abs(vectors[it].y) > EPS }?.let {
        points[edges[it].a].y + vectors[it].y * 0.5
    }
    var conflict = IntArray(0)
        private set
    var validationFailure: String? = null
        private set

    init {
        for (i in edges.indices) {
            incidence[edges[i].a].add(i)
            incidence[edges[i].b].add(i)
            val a = points[edges[i].a]
            val b = a + vectors[i]
            for (row in floor(minOf(a.y, b.y) - EPS).toInt()..floor(maxOf(a.y, b.y) + EPS).toInt())
                rows[wrapIndex(row, height)].add(i)
            for (col in floor(minOf(a.x, b.x) - EPS).toInt()..floor(maxOf(a.x, b.x) + EPS).toInt())
                columns[wrapIndex(col, width)].add(i)
        }
    }

    fun delta(a: Point, b: Point) = Point(periodicDelta(b.x - a.x, width.toDouble()),
        periodicDelta(b.y - a.y, height.toDouble()))

    fun wrap(p: Point) = Point(wrapPosition(p.x, width.toDouble()), wrapPosition(p.y, height.toDouble()))
    fun vector(edge: Int) = vectors[edge]
    fun middle(edge: Int) = points[edges[edge].a] + vectors[edge] * 0.5

    /** Anchor each contact to its junctions, or to one point on a closed loop. */
    fun contactPositions(): Array<ContactPosition?> {
        val result = arrayOfNulls<ContactPosition>(points.size)
        val visited = BooleanArray(edges.size)
        fun follow(start: Int, first: Int) {
            val vertices = ArrayList<Int>()
            val lengths = ArrayList<Double>()
            var vertex = start
            var id = first
            var length = 0.0
            while (!visited[id]) {
                visited[id] = true
                val edge = edges[id]
                vertex = if (edge.a == vertex) edge.b else edge.a
                length += vectors[id].length()
                if (vertex == start || incidence[vertex].size != 2) break
                vertices += vertex
                lengths += length
                val links = incidence[vertex]
                id = if (links[0] == id) links[1] else links[0]
            }
            for (i in vertices.indices) result[vertices[i]] = ContactPosition(start, vertex, lengths[i] / length)
        }
        for (vertex in points.indices) if (incidence[vertex].size != 2) {
            for (id in incidence[vertex]) if (!visited[id]) follow(vertex, id)
        }
        for (id in edges.indices) if (!visited[id]) follow(edges[id].a, id)
        return result
    }

    fun rounding(vertex: Int, motion: List<Point>): Point {
        val links = incidence[vertex]
        if (links.size != 2) return Point(0.0, 0.0)
        val a = edges[links[0]]
        val b = edges[links[1]]
        val relative = (motion[a.left] - motion[a.right]).length()
        if (relative < EPS) return Point(0.0, 0.0)
        val first = if (a.a == vertex) vectors[links[0]] else vectors[links[0]] * -1.0
        val second = if (b.a == vertex) vectors[links[1]] else vectors[links[1]] * -1.0
        val midpoint = (first + second) * 0.5
        val length = midpoint.length()
        val strength = minOf(0.35, relative * 0.9, if (length > EPS) 0.14 / length else 1.0)
        return midpoint * strength
    }

    fun normal(id: Int): Point {
        val edge = edges[id]
        val direction = vectors[id]
        var along = direction * (2 / direction.length())
        for (point in intArrayOf(edge.a, edge.b)) if (incidence[point].size == 2) {
            val other = incidence[point].first { it != id }
            val adjacent = edges[other]
            if (adjacent.left == edge.left && adjacent.right == edge.right ||
                adjacent.left == edge.right && adjacent.right == edge.left) {
                val sign = if (adjacent.left == edge.left) 1.0 else -1.0
                along += vectors[other] * (sign / vectors[other].length())
            }
        }
        if (along.length() < EPS) along = direction
        return Point(along.y, -along.x) * (1 / along.length())
    }

    fun nearestEdge(p: Int, q: Int, point: Point): Int {
        var result = -1
        var distance = Double.POSITIVE_INFINITY
        val row = floor(point.y).toInt()
        for (r in row - 1..row + 1) for (id in rows[wrapIndex(r, height)]) {
            val edge = edges[id]
            if (!(edge.left == p && edge.right == q || edge.left == q && edge.right == p)) continue
            val offset = delta(points[edge.a], point)
            val v = vectors[id]
            val rest = offset - v * (offset.dot(v) / v.dot(v)).coerceIn(0.0, 1.0)
            val d = rest.dot(rest)
            if (d < distance) { distance = d; result = id }
        }
        return result
    }

    /** The only topology change is a two-neighbor lens or periodic band collapsing to one seam. */
    fun closeStrip(ocean: Int, first: List<Int>, second: List<Int>): PlatePartition? {
        val a = chain(first) ?: return null
        var b = chain(second) ?: return null
        val closed = a.first() == a.last()
        if (closed != (b.first() == b.last())) return null
        if (closed) {
            val loop = b.dropLast(1)
            val start = loop.indices.minBy { delta(points[a.first()], points[loop[it]]).length() }
            b = List(loop.size + 1) { loop[(start + it) % loop.size] }
            if (delta(points[a[0]], points[a[1]]).dot(delta(points[b[0]], points[b[1]])) < 0) b = b.reversed()
        } else {
            if (a.first() == b.last()) b = b.reversed()
            if (a.first() != b.first() || a.last() != b.last()) return null
        }
        val lengthsA = distanceAlong(a)
        val lengthsB = distanceAlong(b)
        val stations = (lengthsA.asList() + lengthsB.asList()).sorted()
        val merged = ArrayList<Point>()
        var previous = -1.0
        for (t in stations) if (t - previous > EPS) {
            val pa = pointAlong(a, lengthsA, t)
            val pb = pointAlong(b, lengthsB, t)
            val width = delta(pa, pb)
            if (width.length() >= 0.5) return null
            merged += wrap(pa + width * 0.5)
            previous = t
        }
        if (merged.size < 2) return null
        val firstEdge = first.map { edges[it] }.firstOrNull {
            it.a == a[0] && it.b == a[1] || it.a == a[1] && it.b == a[0]
        } ?: return null
        val forward = if (firstEdge.a == a[0]) firstEdge else firstEdge.reversed()
        val other = edges[second.first()].other(ocean)
        val left = if (forward.left == ocean) other else forward.left
        val right = if (forward.right == ocean) other else forward.right
        val vertices = points.toMutableList()
        val seam = IntArray(merged.size) {
            when {
                !closed && it == 0 -> a.first()
                !closed && it == merged.lastIndex -> a.last()
                closed && it == merged.lastIndex -> -1
                else -> vertices.size.also { _ -> vertices += merged[it] }
            }
        }
        if (closed) seam[seam.lastIndex] = seam.first()
        val removed = (first + second).toSet()
        val newEdges = edges.filterIndexed { index, _ -> index !in removed }.toMutableList()
        for (i in 1 until seam.size) newEdges += Edge(seam[i - 1], seam[i], left, right)
        val kept = newEdges.flatMap { listOf(it.a, it.b) }.distinct()
        val ids = IntArray(vertices.size) { -1 }
        kept.forEachIndexed { index, old -> ids[old] = index }
        val result = PlatePartition(width, height, kept.map { vertices[it] },
            newEdges.map { it.copy(a = ids[it.a], b = ids[it.b]) }, left)
        return result.takeIf { it.valid() }
    }

    private fun chain(segments: List<Int>): List<Int>? {
        val links = HashMap<Int, MutableList<Int>>()
        for (id in segments) {
            val edge = edges[id]
            links.getOrPut(edge.a) { ArrayList() }.add(id)
            links.getOrPut(edge.b) { ArrayList() }.add(id)
        }
        if (links.values.any { it.size > 2 }) return null
        val start = links.keys.filter { links.getValue(it).size == 1 }.minOrNull() ?: links.keys.minOrNull() ?: return null
        val ordered = ArrayList<Int>(segments.size + 1)
        ordered += start
        var previous = -1
        var vertex = start
        repeat(segments.size) {
            val id = links.getValue(vertex).firstOrNull { it != previous } ?: return null
            vertex = if (edges[id].a == vertex) edges[id].b else edges[id].a
            ordered += vertex
            if (vertex == start && it != segments.lastIndex) return null
            previous = id
        }
        return ordered
    }

    private fun distanceAlong(chain: List<Int>): DoubleArray {
        val distances = DoubleArray(chain.size)
        for (i in 1 until chain.size)
            distances[i] = distances[i - 1] + delta(points[chain[i - 1]], points[chain[i]]).length()
        val total = distances.last()
        for (i in distances.indices) distances[i] /= total
        return distances
    }

    private fun pointAlong(chain: List<Int>, stations: DoubleArray, t: Double): Point {
        val at = stations.binarySearch(t)
        if (at >= 0) return points[chain[at]]
        val i = -at - 2
        val a = points[chain[i]]
        return a + delta(a, points[chain[i + 1]]) * ((t - stations[i]) / (stations[i + 1] - stations[i]))
    }

    /** The next oriented crossing on a periodic ray identifies the face containing the starting point. */
    fun owner(x: Double, y: Double): Int {
        val p = Point(x, y)
        val across = ray(p, horizontal = true)
        if (across >= 0) return across
        val down = ray(p, horizontal = false)
        if (down >= 0) return down
        return if (referenceY != null) ray(Point(x, referenceY), horizontal = true).takeIf { it >= 0 } ?: background
            else background
    }

    private fun ray(p: Point, horizontal: Boolean): Int {
        val across = if (horizontal) p.y else p.x
        val along = if (horizontal) p.x else p.y
        val crossPeriod = if (horizontal) height else width
        val alongPeriod = if (horizontal) width else height
        val candidates = (if (horizontal) rows else columns)[wrapIndex(floor(across).toInt(), crossPeriod)]
        var answer = -1
        var onEdge = Int.MAX_VALUE
        var distance = Double.POSITIVE_INFINITY
        for (id in candidates) {
            val edge = edges[id]
            val a = points[edge.a]
            val d = vectors[id]
            val from = if (horizontal) a.y else a.x
            val span = if (horizontal) d.y else d.x
            val origin = if (horizontal) a.x else a.y
            val advance = if (horizontal) d.x else d.y
            val offset = periodicDelta(across - from, crossPeriod.toDouble())
            if (abs(span) < EPS) {
                if (abs(offset) < EPS) {
                    val t = periodicDelta(along - origin, alongPeriod.toDouble()) / advance
                    if (t >= -EPS && t <= 1 + EPS) onEdge = minOf(onEdge, edge.left, edge.right)
                }
                continue
            }
            val t = offset / span
            if (t < -EPS || t > 1 + EPS) continue
            val crossing = origin + advance * t
            val gap = wrapPosition(crossing - along, alongPeriod.toDouble())
            if (minOf(gap, alongPeriod - gap) < EPS) {
                onEdge = minOf(onEdge, edge.left, edge.right)
                continue
            }
            // Include the smaller transverse endpoint and exclude the larger one.
            if (offset >= maxOf(0.0, span) - EPS) continue
            val before = if ((span > 0) == horizontal) edge.left else edge.right
            if (gap < distance - EPS || abs(gap - distance) < EPS && before < answer) {
                distance = gap
                answer = before
            }
        }
        return if (onEdge != Int.MAX_VALUE) onEdge else answer
    }

    /** Rasterize each row via its sorted crossings. Point queries are only needed on a border. */
    fun rasterize(result: IntArray) {
        val crossings = ArrayList<Pair<Double, Int>>()
        for (y in 0 until height) {
            val row = y + 0.5
            crossings.clear()
            for (id in rows[y]) {
                val edge = edges[id]
                val a = points[edge.a]
                val d = vectors[id]
                val offset = periodicDelta(row - a.y, height.toDouble())
                if (abs(d.y) < EPS || offset < minOf(0.0, d.y) || offset >= maxOf(0.0, d.y)) continue
                val x = wrapPosition(a.x + d.x * offset / d.y, width.toDouble())
                crossings += x to if (d.y > 0) edge.left else edge.right
            }
            if (crossings.isEmpty() || rows[y].any {
                    abs(vectors[it].y) < EPS &&
                        abs(periodicDelta(row - points[edges[it].a].y, height.toDouble())) < EPS
                }) {
                for (x in 0 until width) result[y * width + x] = owner(x + 0.5, row)
            } else {
                crossings.sortBy { it.first }
                var next = 0
                for (x in 0 until width) {
                    val center = x + 0.5
                    while (next < crossings.size && crossings[next].first < center - EPS) next++
                    val crossing = crossings[if (next == crossings.size) 0 else next]
                    result[y * width + x] = if (abs(crossing.first - center) < EPS) owner(center, row) else crossing.second
                }
            }
        }
    }

    /** An embedding with unchanged junction order and no crossings preserves the existing faces. */
    fun valid(previous: PlatePartition? = null): Boolean {
        conflict = IntArray(0)
        validationFailure = null
        val binWidth = (width + BIN - 1) / BIN
        val binHeight = (height + BIN - 1) / BIN
        val bins = arrayOfNulls<MutableList<Int>>(binWidth * binHeight)
        val seen = IntArray(edges.size) { -1 }
        val intersections = BooleanArray(points.size)
        var crossing = false
        val margin = if (previous == null) EPS else CLEARANCE
        for (i in edges.indices) {
            val a = points[edges[i].a]
            val d = vectors[i]
            if (d.dot(d) < EPS * EPS || abs(d.x) >= width * 0.5 - EPS || abs(d.y) >= height * 0.5 - EPS)
                return invalid("collapsed or ambiguous segment", edges[i].a, edges[i].b)
            val b = a + d
            // Scale the bin grid evenly so the shortened last bin wraps identically.
            val x0 = floor((minOf(a.x, b.x) - margin) * binWidth / width).toInt()
            val x1 = floor((maxOf(a.x, b.x) + margin) * binWidth / width).toInt()
            val y0 = floor((minOf(a.y, b.y) - margin) * binHeight / height).toInt()
            val y1 = floor((maxOf(a.y, b.y) + margin) * binHeight / height).toInt()
            for (y in y0..y1) for (x in x0..x1) {
                val key = worldIndex(x, y, binWidth, binHeight)
                val near = bins[key] ?: ArrayList<Int>().also { bins[key] = it }
                if (near.lastOrNull() == i) continue
                for (j in near) {
                    if (seen[j] == i) continue
                    seen[j] = i
                    if (conflicts(i, j, previous)) {
                        intersections[edges[i].a] = true
                        intersections[edges[i].b] = true
                        intersections[edges[j].a] = true
                        intersections[edges[j].b] = true
                        crossing = true
                    }
                }
                near += i
            }
        }
        if (crossing) return invalid("crossing or pinching segments", *intersections.indices.filter { intersections[it] }.toIntArray())
        val next = IntArray(2 * edges.size) { -1 }
        for (vertex in incidence.indices) if (incidence[vertex].isNotEmpty()) {
            if (incidence[vertex].size < 2) return invalid("open junction", vertex)
            val ordered = if (incidence[vertex].size == 2) incidence[vertex]
                else incidence[vertex].sortedBy { angle(vertex, it) }
            for (i in ordered.indices) {
                val a = edges[ordered[i]]
                val b = edges[ordered[(i + 1) % ordered.size]]
                val afterA = if (a.a == vertex) a.left else a.right
                val beforeB = if (b.a == vertex) b.right else b.left
                if (afterA != beforeB) return invalid("inverted junction", vertex, a.a, a.b, b.a, b.b)
                val outgoing = 2 * ordered[i] + if (a.a == vertex) 0 else 1
                val incoming = 2 * ordered[(i + 1) % ordered.size] + if (b.a == vertex) 1 else 0
                next[incoming] = outgoing
            }
            if (previous != null && ordered.size > 2) {
                val old = incidence[vertex].sortedBy { previous.angle(vertex, it) }
                val start = old.indexOf(ordered.first())
                if (ordered.indices.any { ordered[it] != old[(start + it) % old.size] })
                    return invalid("reordered junction", vertex)
            }
        }
        return previous == null || preservesFaces(previous, next) || invalid("inverted face")
    }

    private fun invalid(reason: String, vararg vertices: Int): Boolean {
        validationFailure = reason
        conflict = vertices
        return false
    }

    private fun preservesFaces(previous: PlatePartition, next: IntArray): Boolean {
        val seen = BooleanArray(next.size)
        for (start in next.indices) if (!seen[start]) {
            var current = start
            var x = 0.0
            var y = 0.0
            var a = 0.0
            var oldX = 0.0
            var oldY = 0.0
            var oldArea = 0.0
            do {
                seen[current] = true
                val d = vectors[current / 2]
                val old = previous.vectors[current / 2]
                val direction = if (current % 2 == 0) 1 else -1
                a += direction * (x * d.y - y * d.x)
                oldArea += direction * (oldX * old.y - oldY * old.x)
                x += direction * d.x
                y += direction * d.y
                oldX += direction * old.x
                oldY += direction * old.y
                current = next[current]
            } while (!seen[current])
            if (current != start || abs(x - oldX) > EPS || abs(y - oldY) > EPS) return false
            if (abs(x) < EPS && abs(y) < EPS && a * oldArea <= EPS) return false
        }
        return true
    }

    private fun angle(vertex: Int, edge: Int): Double {
        val d = if (edges[edge].a == vertex) vectors[edge] else vectors[edge] * -1.0
        return atan2(d.y, d.x)
    }

    private fun conflicts(i: Int, j: Int, previous: PlatePartition?): Boolean {
        val a = edges[i]
        val b = edges[j]
        val vertex = when {
            a.a == b.a || a.a == b.b -> a.a
            a.b == b.a || a.b == b.b -> a.b
            else -> -1
        }
        if (vertex >= 0) {
            val u = vectors[i] * if (a.a == vertex) 1.0 else -1.0
            val v = vectors[j] * if (b.a == vertex) 1.0 else -1.0
            val alignment = u.dot(v)
            if (alignment <= 0) return false
            if (abs(u.cross(v)) < EPS) return true
            if (previous == null || incidence[vertex].size != 2) return false
            val cosine = alignment / (u.length() * v.length())
            if (cosine < 0.94) return false
            val oldU = previous.vectors[i]
            val oldV = previous.vectors[j]
            val oldCosine = oldU.dot(oldV) / (oldU.length() * oldV.length()) *
                if ((a.a == vertex) == (b.a == vertex)) 1 else -1
            // An ordinary bend must not sharpen into a hairpin. Triple junctions
            // can still narrow into the supported ocean closure.
            return cosine > oldCosine + EPS
        }
        val u = vectors[i]
        val v = vectors[j]
        val d = delta(middle(i), middle(j)) - (v - u) * 0.5
        val det = u.cross(v)
        if (abs(det) < EPS) {
            if (abs(u.cross(d)) <= EPS) {
                val a0 = d.dot(u) / u.dot(u)
                val a1 = (d + v).dot(u) / u.dot(u)
                if (maxOf(a0, a1) >= -EPS && minOf(a0, a1) <= 1 + EPS) return true
            }
        } else {
            val t = d.cross(v) / det
            val s = d.cross(u) / det
            if (t in -EPS..(1 + EPS) && s in -EPS..(1 + EPS)) return true
        }
        if (previous == null) return false
        if (maxOf(0.0, u.x) + CLEARANCE < minOf(d.x, d.x + v.x) ||
            maxOf(d.x, d.x + v.x) + CLEARANCE < minOf(0.0, u.x) ||
            maxOf(0.0, u.y) + CLEARANCE < minOf(d.y, d.y + v.y) ||
            maxOf(d.y, d.y + v.y) + CLEARANCE < minOf(0.0, u.y)) return false
        val gap = separation(u, v, d)
        if (gap >= CLEARANCE * CLEARANCE) return false
        val oldU = previous.vectors[i]
        val oldV = previous.vectors[j]
        val oldD = previous.delta(previous.middle(i), previous.middle(j)) - (oldV - oldU) * 0.5
        // Already narrow contacts may slide or open. Further pinching belongs to a closure event.
        return gap + EPS < separation(oldU, oldV, oldD)
    }

    private fun separation(u: Point, v: Point, d: Point): Double {
        fun distance(point: Point, segment: Point): Double {
            val rest = point - segment * (point.dot(segment) / segment.dot(segment)).coerceIn(0.0, 1.0)
            return rest.dot(rest)
        }
        return minOf(distance(d, u), distance(d + v, u), distance(d * -1.0, v), distance(u - d, v))
    }

    companion object {
        const val EPS = 1e-7
        private const val BIN = 4
        private const val CLEARANCE = 0.32

        fun trace(width: Int, height: Int, owners: IntArray, smooth: Boolean = false): PlatePartition {
            val points = ArrayList<Point>()
            val edges = ArrayList<Edge>()
            val vertices = IntArray(owners.size) { -1 }
            fun vertex(x: Int, y: Int): Int {
                val tile = worldIndex(x, y, width, height)
                if (vertices[tile] < 0) {
                    vertices[tile] = points.size
                    points += Point((tile % width).toDouble(), (tile / width).toDouble())
                }
                return vertices[tile]
            }
            for (i in owners.indices) {
                val x = i % width
                val y = i / width
                val own = owners[i]
                val east = owners[worldIndex(x + 1, y, width, height)]
                val south = owners[worldIndex(x, y + 1, width, height)]
                if (own != east) {
                    var from = vertex(x + 1, y)
                    // Keep segments shorter than half the period, even on one- or two-row maps.
                    val pieces = if (height <= 2) 4 - height else 1
                    for (part in 1 until pieces) {
                        val to = points.size
                        points += Point(wrapIndex(x + 1, width).toDouble(), y + part.toDouble() / pieces)
                        edges += Edge(from, to, own, east)
                        from = to
                    }
                    edges += Edge(from, vertex(x + 1, y + 1), own, east)
                }
                if (own != south) edges += Edge(vertex(x + 1, y + 1), vertex(x, y + 1), own, south)
            }
            val shape = PlatePartition(width, height, points, edges, owners.first())
            if (!smooth) return shape
            val links = Array(points.size) { ArrayList<Int>(2) }
            for (edge in edges) {
                links[edge.a].add(edge.b)
                links[edge.b].add(edge.a)
            }
            val rounded = points.mapIndexed { i, p ->
                if (links[i].size != 2) p else shape.wrap(p +
                    (shape.delta(p, points[links[i][0]]) + shape.delta(p, points[links[i][1]])) * 0.28)
            }
            val candidate = PlatePartition(width, height, rounded, edges, owners.first())
            val check = IntArray(owners.size)
            candidate.rasterize(check)
            return if (check.contentEquals(owners) && candidate.valid(shape)) candidate else shape
        }
    }
}
