package terra.world

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.sqrt
import kotlin.math.roundToInt

/** The cells are spherical triangles, with matching vertex identities at all twenty face seams. */
class IcosphereSurface(val frequency: Int) {
    init { require(frequency in 1..MAX_FREQUENCY) }

    private val cellsPerFace = frequency * frequency
    val tileCount = tileCount(frequency)
    val edgeNeighborCount get() = 3
    private val corners = IntArray(tileCount * 3)
    private val centers = Array(tileCount) { Vector3(0.0, 0.0, 0.0) }
    private val areas = DoubleArray(tileCount)
    private val vertices: List<Vector3>
    private val incident: Array<IntArray>
    private val neighbors: Array<IntArray>
    internal var maxCellChord = 0.0
        private set

    init {
        val vertices = ArrayList<Vector3>()
        val sharedVertices = HashMap<Int, Int>()
        for ((index, face) in FACES.withIndex()) {
            val a = VERTICES[face.a]
            val b = VERTICES[face.b]
            val c = VERTICES[face.c]
            val stride = frequency + 1
            val lattice = IntArray(stride * stride)
            for (row in 0..frequency) for (column in 0..frequency - row) {
                val first = frequency - row - column
                val point = a * first.toDouble() + b * column.toDouble() + c * row.toDouble()
                val key = when {
                    first == frequency -> face.a
                    column == frequency -> face.b
                    row == frequency -> face.c
                    first == 0 -> edgeVertexKey(face.b, face.c, row)
                    column == 0 -> edgeVertexKey(face.a, face.c, row)
                    row == 0 -> edgeVertexKey(face.a, face.b, column)
                    else -> -1
                }
                val vertex = if (key < 0) addVertex(vertices, point)
                    else sharedVertices.getOrPut(key) { addVertex(vertices, point) }
                lattice[row * stride + column] = vertex
            }
            for (row in 0 until frequency) for (column in 0 until frequency - row) {
                val tile = index * cellsPerFace + row * (2 * frequency - row) + 2 * column
                val node = row * stride + column
                setTriangle(tile, lattice[node], lattice[node + 1], lattice[node + stride],
                    a, b, c, column + 1.0 / 3, row + 1.0 / 3, vertices)
                if (column + row < frequency - 1) {
                    setTriangle(tile + 1, lattice[node + stride + 1], lattice[node + stride], lattice[node + 1],
                        a, b, c, column + 2.0 / 3, row + 2.0 / 3, vertices)
                }
            }
        }

        val vertexTiles = Array(vertices.size) { ArrayList<Int>(6) }
        val edgeTiles = HashMap<Long, Int>()
        val edgeNeighbors = IntArray(tileCount * 3) { -1 }
        for (tile in 0 until tileCount) for (side in 0..2) {
            val slot = tile * 3 + side
            val first = corners[slot]
            val second = corners[tile * 3 + (side + 1) % 3]
            vertexTiles[first].add(tile)
            val key = (minOf(first, second).toLong() shl 32) or maxOf(first, second).toLong()
            val other = edgeTiles.remove(key)
            if (other == null) edgeTiles[key] = slot
            else {
                edgeNeighbors[slot] = other / 3
                edgeNeighbors[other] = tile
            }
        }
        check(edgeTiles.isEmpty() && edgeNeighbors.none { it < 0 }) { "The icosphere has an open edge." }
        this.vertices = vertices
        incident = Array(vertexTiles.size) { vertexTiles[it].toIntArray() }
        neighbors = Array(tileCount) { tile ->
            val adjacent = ArrayList<Int>(12)
            for (side in 0..2) adjacent += edgeNeighbors[tile * 3 + side]
            for (side in 0..2) for (other in incident[corners[tile * 3 + side]]) {
                if (other != tile && other !in adjacent) adjacent += other
            }
            adjacent.toIntArray()
        }
    }

    private fun edgeVertexKey(first: Int, second: Int, weightOfSecond: Int): Int {
        val weightOfHigher = if (second > first) weightOfSecond else frequency - weightOfSecond
        return VERTICES.size + (minOf(first, second) * VERTICES.size + maxOf(first, second)) * (frequency + 1) +
            weightOfHigher
    }

    private fun addVertex(vertices: MutableList<Vector3>, point: Vector3): Int {
        vertices += point.normalized()
        return vertices.lastIndex
    }

    private fun setTriangle(tile: Int, first: Int, second: Int, third: Int, a: Vector3, b: Vector3, c: Vector3,
                            u: Double, v: Double, vertices: List<Vector3>) {
        corners[tile * 3] = first
        corners[tile * 3 + 1] = second
        corners[tile * 3 + 2] = third
        val center = (a * (frequency - u - v) + b * u + c * v).normalized()
        centers[tile] = center
        val p = vertices[first]
        val q = vertices[second]
        val r = vertices[third]
        val area = 2 * atan2(abs(p.dot(q.cross(r))), 1 + p.dot(q) + q.dot(r) + r.dot(p))
        areas[tile] = area / (4 * PI)
        // A cell is a normalized convex combination of its corners, all within this radius.
        val farthest = minOf(center.dot(p), center.dot(q), center.dot(r))
        maxCellChord = maxOf(maxCellChord, sqrt(2 * (1 - farthest)))
    }

    internal fun unitPosition(tile: Int) = centers[tile]
    internal val vertexCount get() = vertices.size
    internal fun vertexIndex(tile: Int, corner: Int) = corners[tile * 3 + corner]
    internal fun edgeVertex(tile: Int, corner: Int) = vertices[vertexIndex(tile, corner)]
    fun coordinate(tile: Int) = centers[tile].coordinate()
    fun areaFraction(tile: Int) = areas[tile]
    fun neighborCount(tile: Int) = neighbors[tile].size
    fun neighbor(tile: Int, index: Int) = neighbors[tile][index]

    fun distanceRadians(first: Int, second: Int): Double {
        val a = centers[first]
        val b = centers[second]
        return atan2(a.cross(b).length(), a.dot(b))
    }

    fun tileAt(longitudeRadians: Double, latitudeRadians: Double): Int {
        val p = SphericalCoordinate(longitudeRadians, latitudeRadians).unitVector()
        return tileAtVector(p.x, p.y, p.z)
    }

    fun tileAtVector(x: Double, y: Double, z: Double): Int = locate(x, y, z, null, null)

    /**
     * Piecewise-linear sampling through each triangle's center and vertices.
     * A vertex uses the mean of its incident cells, giving both sides of a seam the same edge values.
     */
    internal fun sample(p: Vector3, tiles: IntArray, weights: DoubleArray): Int =
        locate(p.x, p.y, p.z, tiles, weights)

    internal fun landscapePatch(x: Double, y: Double, z: Double, corners: DoubleArray): Int =
        locate(x, y, z, null, null, corners)

    private fun locate(x: Double, y: Double, z: Double, tiles: IntArray?, weights: DoubleArray?,
                       patch: DoubleArray? = null): Int {
        var index = FACE_SEEDS[seedSlot(x, y, z)]
        var face = FACES[index]
        var wa = face.weightA.dot(x, y, z)
        var wb = face.weightB.dot(x, y, z)
        var wc = face.weightC.dot(x, y, z)
        if (minOf(wa, wb, wc) < -1e-12) {
            index = nearestFace(x, y, z)
            face = FACES[index]
            wa = face.weightA.dot(x, y, z)
            wb = face.weightB.dot(x, y, z)
            wc = face.weightC.dot(x, y, z)
        }
        val scale = frequency / (wa + wb + wc)
        val u = (wb * scale).coerceIn(0.0, frequency.toDouble())
        val v = (wc * scale).coerceIn(0.0, frequency.toDouble() - u)
        val row = v.toInt().coerceAtMost(frequency - 1)
        val column = u.toInt().coerceAtMost(frequency - 1 - row)
        val du = u - column
        val dv = v - row
        val down = column + row < frequency - 1 && du + dv > 1.0
        val tile = index * cellsPerFace + row * (2 * frequency - row) + 2 * column + if (down) 1 else 0
        if (tiles == null && patch == null) return tile
        val first = if (down) du + dv - 1 else 1 - du - dv
        val second = if (down) 1 - du else du
        val third = if (down) 1 - dv else dv
        val center = minOf(first, second, third).coerceAtLeast(0.0)
        if (patch != null) {
            patch[0] = (first - center).coerceAtLeast(0.0)
            patch[1] = (second - center).coerceAtLeast(0.0)
            patch[2] = (third - center).coerceAtLeast(0.0)
        }
        if (tiles == null || weights == null) return tile
        tiles[0] = tile
        weights[0] = 3 * center
        var used = 1
        used = addSamples(tile * 3, (first - center).coerceAtLeast(0.0), tiles, weights, used)
        used = addSamples(tile * 3 + 1, (second - center).coerceAtLeast(0.0), tiles, weights, used)
        return addSamples(tile * 3 + 2, (third - center).coerceAtLeast(0.0), tiles, weights, used)
    }

    private fun addSamples(corner: Int, weight: Double, tiles: IntArray, weights: DoubleArray, first: Int): Int {
        if (weight == 0.0) return first
        val adjacent = incident[corners[corner]]
        val share = weight / adjacent.size
        for (i in adjacent.indices) {
            tiles[first + i] = adjacent[i]
            weights[first + i] = share
        }
        return first + adjacent.size
    }

    private class Face(val a: Int, val b: Int, val c: Int) {
        private val p = VERTICES[a]
        private val q = VERTICES[b]
        private val r = VERTICES[c]
        val weightA = q.cross(r)
        val weightB = r.cross(p)
        val weightC = p.cross(q)
        val normal = (p + q + r).normalized()
    }

    companion object {
        const val DEFAULT_FREQUENCY = 35
        internal const val MAX_FREQUENCY = 128

        internal fun tileCount(frequency: Int) = 20 * frequency * frequency

        internal fun stepYears(frequency: Int): Long {
            val linearResolution = sqrt(tileCount(frequency) / 6.0).roundToInt()
            return minOf(500_000L, 25_000_000L / linearResolution)
        }

        internal fun forMapDimensions(width: Int, height: Int): IcosphereSurface {
            require(width > 0 && height > 0)
            val frequency = sqrt(width.toDouble() * height / 80).roundToInt().coerceIn(1, MAX_FREQUENCY)
            return IcosphereSurface(frequency)
        }

        internal const val MAX_SAMPLES = 19
        private const val SEED_SIZE = 20
        private val VERTICES = buildList {
            val phi = (1 + sqrt(5.0)) / 2
            for (small in listOf(-1.0, 1.0)) for (large in listOf(-phi, phi)) {
                add(Vector3(0.0, small, large).normalized())
                add(Vector3(small, large, 0.0).normalized())
                add(Vector3(large, 0.0, small).normalized())
            }
        }
        private val FACES = buildList {
            val adjacent = 1 / sqrt(5.0) - 1e-9
            for (a in VERTICES.indices) for (b in a + 1 until VERTICES.size) for (c in b + 1 until VERTICES.size) {
                val p = VERTICES[a]
                val q = VERTICES[b]
                val r = VERTICES[c]
                if (minOf(p.dot(q), q.dot(r), p.dot(r)) < adjacent) continue
                add(if (p.dot(q.cross(r)) > 0) Face(a, b, c) else Face(a, c, b))
            }
            check(size == 20)
        }
        // A small direction table supplies a candidate face. Exact half-space checks handle seams.
        private val FACE_SEEDS = IntArray(6 * SEED_SIZE * SEED_SIZE) { slot ->
            val axis = slot / (SEED_SIZE * SEED_SIZE)
            val u = 2 * ((slot % SEED_SIZE + 0.5) / SEED_SIZE) - 1
            val v = 2 * ((slot / SEED_SIZE % SEED_SIZE + 0.5) / SEED_SIZE) - 1
            val sign = if (axis % 2 == 0) 1.0 else -1.0
            when (axis / 2) {
                0 -> nearestFace(sign, u, v)
                1 -> nearestFace(u, sign, v)
                else -> nearestFace(u, v, sign)
            }
        }

        private fun seedSlot(x: Double, y: Double, z: Double): Int {
            val ax = abs(x)
            val ay = abs(y)
            val az = abs(z)
            return when {
                ax >= ay && ax >= az -> seedSlot(if (x >= 0) 0 else 1, y, z, ax)
                ay >= az -> seedSlot(if (y >= 0) 2 else 3, x, z, ay)
                else -> seedSlot(if (z >= 0) 4 else 5, x, y, az)
            }
        }

        private fun seedSlot(face: Int, u: Double, v: Double, depth: Double): Int {
            val factor = 0.5 * SEED_SIZE / depth
            val col = ((u + depth) * factor).toInt().coerceIn(0, SEED_SIZE - 1)
            val row = ((v + depth) * factor).toInt().coerceIn(0, SEED_SIZE - 1)
            return (face * SEED_SIZE + row) * SEED_SIZE + col
        }

        private fun nearestFace(x: Double, y: Double, z: Double): Int {
            var result = 0
            var best = Double.NEGATIVE_INFINITY
            for (i in FACES.indices) {
                val score = FACES[i].normal.dot(x, y, z)
                if (score > best) {
                    result = i
                    best = score
                }
            }
            return result
        }

        private fun Vector3.dot(x: Double, y: Double, z: Double) = this.x * x + this.y * y + this.z * z
    }
}
