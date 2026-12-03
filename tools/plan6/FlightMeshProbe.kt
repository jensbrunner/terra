package terra

import terra.render.*
import terra.world.Vector3
import java.awt.image.BufferedImage
import java.io.File
import javax.imageio.ImageIO
import korlibs.image.bitmap.Bitmap32
import kotlin.math.*
import kotlin.time.measureTimedValue

/** Offline oracle and CPU raster prototype over the same sampled spherical patches. */
internal class FlightMeshProbe(camera: PlanetCamera, fields: PhysicalGlobeFields) {
    private val camera = camera
    private val width = camera.width.toInt()
    private val height = camera.height.toInt()
    private val pageAddresses = camera.regions.pages.map { it.landscape.address }.toSet()
    private val patches: List<TerrainMesh>
    private val raster: DoubleArray

    init {
        verifyThinRidge()
        val (sampled, buildTime) = measureTimedValue {
            camera.regions.pages.map { page ->
                val address = page.landscape.address
                val side = (page.aerial ?: page.landscape).texture.width
                TerrainMesh(side) { x, y ->
                    val point = address.point(x.toDouble() / (side - 1), y.toDouble() / (side - 1))
                    var position = point * PLANET_RADIUS_KM - camera.eye
                    // At each angular node, solve the radial height with that point's viewing distance.
                    repeat(2) {
                        val height = fields.height(point, position.length(), camera.regions)
                        position = point * (PLANET_RADIUS_KM + height) - camera.eye
                    }
                    cameraSpace(position)
                }
            }
        }
        patches = sampled
        val (pixels, rasterTime) = measureTimedValue { rasterize() }
        raster = pixels
        val vertices = patches.sumOf { it.vertexCount }
        val triangles = patches.sumOf { it.triangleCount }
        val covered = raster.count { it.isFinite() }
        println("MESH patches=${patches.size} vertices=$vertices triangles=$triangles build=$buildTime cpuRaster=$rasterTime viewport=${width}x$height covered=$covered")
    }

    private fun cameraSpace(v: Vector3) = Vector3(v.dot(camera.right), v.dot(camera.up), v.dot(camera.look))

    fun intersection(ray: Vector3): Double? {
        val direction = cameraSpace(ray)
        var nearest = Double.POSITIVE_INFINITY
        for (patch in patches) nearest = patch.intersection(direction, nearest)
        return nearest.takeIf(Double::isFinite)
    }

    fun rasterDepth(x: Int, y: Int, ray: Vector3): Double? =
        raster[y * width + x].takeIf(Double::isFinite)?.div(ray.dot(camera.look))

    data class Outlier(val x: Int, val y: Int, val gpu: Double, val mesh: Double)

    fun saveComparison(path: String, marched: Bitmap32): List<Outlier> {
        val labels = 24
        val image = BufferedImage(width * 3, height + labels, BufferedImage.TYPE_INT_RGB)
        fun shade(depth: Double): Int {
            val light = if (depth.isFinite()) (255 / (1 + depth / 52.0)).roundToInt() else 0
            return (light shl 16) or (light shl 8) or light
        }
        val worst = ArrayList<Outlier>()
        var compared = 0
        var over100m = 0
        for (y in 0 until height) for (x in 0 until width) {
            val texel = marched.getRgba(x, y)
            val raw = (texel.r shl 8) or texel.g
            val gpuDepth = if (raw == 65535) Double.POSITIVE_INFINITY else raw * 0.01
            val ray = camera.ray(x + 0.5, y + 0.5)
            val meshDepth = rasterDepth(x, y, ray) ?: Double.POSITIVE_INFINITY
            val error = when {
                !meshDepth.isFinite() -> 0x303030
                !gpuDepth.isFinite() -> 0xe7a516
                LandscapeAddress.at((camera.eye + ray * gpuDepth).normalized()) !in pageAddresses -> 0x303030
                else -> {
                    compared++
                    val difference = abs(gpuDepth - meshDepth)
                    if (difference > 0.1) {
                        over100m++
                        val lowest = worst.minByOrNull { abs(it.gpu - it.mesh) }
                        if (worst.size < 3 || lowest != null && difference > abs(lowest.gpu - lowest.mesh)) {
                            if (worst.size == 3 && lowest != null) worst.remove(lowest)
                            worst += Outlier(x, y, gpuDepth, meshDepth)
                        }
                    }
                    val level = (255 * difference / 0.100).roundToInt().coerceIn(0, 255)
                    level shl 16 or (level / 2 shl 8)
                }
            }
            image.setRGB(x, y + labels, shade(gpuDepth))
            image.setRGB(x + width, y + labels, shade(meshDepth))
            image.setRGB(x + 2 * width, y + labels, error)
        }
        val graphics = image.createGraphics()
        graphics.color = java.awt.Color.WHITE
        graphics.drawString("GPU marcher", 8, 17)
        graphics.drawString("CPU mesh in resident pages", width + 8, 17)
        graphics.drawString("Depth difference · red reaches 100 m, gray outside resident pages", 2 * width + 8, 17)
        graphics.dispose()
        ImageIO.write(image, "png", File(path))
        println("MESH whole-frame common resident depths compared=$compared over100m=$over100m")
        return worst.sortedByDescending { abs(it.gpu - it.mesh) }
    }

    private data class Vertex(val x: Double, val y: Double, val inverseDepth: Double)

    private fun rasterize(): DoubleArray {
        val depths = DoubleArray(width * height) { Double.POSITIVE_INFINITY }
        val near = 0.1
        fun project(v: Vector3) = Vertex(width * 0.5 + v.x * camera.focal / v.z,
            height * 0.5 - v.y * camera.focal / v.z, 1.0 / v.z)
        fun draw(a: Vertex, b: Vertex, c: Vertex) {
            val firstX = maxOf(0, ceil(minOf(a.x, b.x, c.x) - 0.5).toInt())
            val lastX = minOf(width - 1, floor(maxOf(a.x, b.x, c.x) - 0.5).toInt())
            val firstY = maxOf(0, ceil(minOf(a.y, b.y, c.y) - 0.5).toInt())
            val lastY = minOf(height - 1, floor(maxOf(a.y, b.y, c.y) - 0.5).toInt())
            if (firstX > lastX || firstY > lastY) return
            val area = (b.y - c.y) * (a.x - c.x) + (c.x - b.x) * (a.y - c.y)
            if (abs(area) < 1e-12) return
            for (y in firstY..lastY) for (x in firstX..lastX) {
                val px = x + 0.5 - c.x
                val py = y + 0.5 - c.y
                val w0 = ((b.y - c.y) * px + (c.x - b.x) * py) / area
                val w1 = ((c.y - a.y) * px + (a.x - c.x) * py) / area
                val w2 = 1 - w0 - w1
                if (minOf(w0, w1, w2) < -1e-10) continue
                val depth = 1.0 / (a.inverseDepth * w0 + b.inverseDepth * w1 + c.inverseDepth * w2)
                val sample = y * width + x
                if (depth < depths[sample]) depths[sample] = depth
            }
        }
        for (patch in patches) {
            val projected = Array(patch.vertexCount) { i -> patch.vertex(i).takeIf { it.z >= near }?.let(::project) }
            patch.forEachTriangle { a, b, c ->
                val pa = projected[a]
                val pb = projected[b]
                val pc = projected[c]
                if (pa != null && pb != null && pc != null) draw(pa, pb, pc)
                else if (pa != null || pb != null || pc != null) {
                    val triangle = listOf(patch.vertex(a), patch.vertex(b), patch.vertex(c))
                    val clipped = buildList {
                        var previous = triangle.last()
                        for (point in triangle) {
                            if ((previous.z >= near) != (point.z >= near)) {
                                val t = (near - previous.z) / (point.z - previous.z)
                                add(project(previous + (point - previous) * t))
                            }
                            if (point.z >= near) add(project(point))
                            previous = point
                        }
                    }
                    for (i in 1 until clipped.lastIndex) draw(clipped[0], clipped[i], clipped[i + 1])
                }
            }
        }
        return depths
    }
}

/** Cartesian bounds enclose every triangle of the sampled spherical surface. */
private class TerrainMesh(private val size: Int, position: (Int, Int) -> Vector3) {
    private val vertices = Array(size * size) { position(it % size, it / size) }
    val vertexCount get() = vertices.size
    val triangleCount get() = 2 * (size - 1) * (size - 1)
    private val root = build(0, 0, size - 1, size - 1)

    fun vertex(index: Int) = vertices[index]

    private data class Box(val lower: Vector3, val upper: Vector3) {
        fun merge(other: Box) = Box(minimum(lower, other.lower), maximum(upper, other.upper))

        fun intersects(direction: Vector3, distance: Double): Boolean {
            var near = 0.0
            var far = distance
            fun slab(minimum: Double, maximum: Double, velocity: Double): Boolean {
                if (abs(velocity) < 1e-14) return minimum <= 0 && maximum >= 0
                val a = minimum / velocity
                val b = maximum / velocity
                near = maxOf(near, minOf(a, b))
                far = minOf(far, maxOf(a, b))
                return near <= far + 1e-9
            }
            return slab(lower.x, upper.x, direction.x) && slab(lower.y, upper.y, direction.y) &&
                slab(lower.z, upper.z, direction.z)
        }
    }

    private data class Node(val x: Int, val y: Int, val endX: Int, val endY: Int, val bounds: Box, val children: List<Node>)

    private fun build(x: Int, y: Int, endX: Int, endY: Int): Node {
        if (endX - x <= 12 && endY - y <= 12) {
            var low = vertices[y * size + x]
            var high = low
            for (row in y..endY) for (column in x..endX) {
                val vertex = vertices[row * size + column]
                low = minimum(low, vertex)
                high = maximum(high, vertex)
            }
            return Node(x, y, endX, endY, Box(low, high), emptyList())
        }
        val mx = (x + endX) / 2
        val my = (y + endY) / 2
        val children = listOf(build(x, y, mx, my), build(mx, y, endX, my),
            build(x, my, mx, endY), build(mx, my, endX, endY))
        return Node(x, y, endX, endY, children.map(Node::bounds).reduce(Box::merge), children)
    }

    fun forEachTriangle(draw: (Int, Int, Int) -> Unit) = triangles(root, draw)

    private inline fun triangles(node: Node, draw: (Int, Int, Int) -> Unit) {
        for (row in node.y until node.endY) for (column in node.x until node.endX) {
            val a = row * size + column
            val d = a + size + 1
            draw(a, a + 1, d)
            draw(a, d, a + size)
        }
    }

    fun intersection(ray: Vector3, limit: Double): Double {
        var nearest = limit
        fun visit(node: Node) {
            if (!node.bounds.intersects(ray, nearest)) return
            if (node.children.isEmpty()) triangles(node) { a, b, c ->
                val distance = triangleHit(ray, vertices[a], vertices[b], vertices[c])
                if (distance < nearest) nearest = distance
            } else for (child in node.children) visit(child)
        }
        visit(root)
        return nearest
    }
}

private fun triangleHit(ray: Vector3, a: Vector3, b: Vector3, c: Vector3): Double {
    val edge = b - a
    val other = c - a
    val cross = ray.cross(other)
    val det = edge.dot(cross)
    if (abs(det) < 1e-12) return Double.POSITIVE_INFINITY
    val offset = a * -1.0
    val u = offset.dot(cross) / det
    if (u < -1e-9 || u > 1.0 + 1e-9) return Double.POSITIVE_INFINITY
    val q = offset.cross(edge)
    val v = ray.dot(q) / det
    if (v < -1e-9 || u + v > 1.0 + 1e-9) return Double.POSITIVE_INFINITY
    val depth = other.dot(q) / det
    return if (depth > 0.0) depth else Double.POSITIVE_INFINITY
}

private fun minimum(a: Vector3, b: Vector3) = Vector3(minOf(a.x, b.x), minOf(a.y, b.y), minOf(a.z, b.z))
private fun maximum(a: Vector3, b: Vector3) = Vector3(maxOf(a.x, b.x), maxOf(a.y, b.y), maxOf(a.z, b.z))

private fun verifyThinRidge() {
    val ray = Vector3(1.0, 0.0, -0.01).normalized()
    val mesh = TerrainMesh(7) { x, y -> Vector3(10.0 + 0.05 * x, (y - 3) * 0.05,
        if (x == 2) 0.015 else -0.6) }
    val expected = (0.6 + 12.3 * 10.05) / 12.31 / ray.x
    val bounded = mesh.intersection(ray, Double.POSITIVE_INFINITY)
    check(abs(bounded - expected) < 1e-9) { "Thin ridge expected $expected km, bounded result $bounded" }
    println("MESH synthetic thin ridge hit=${bounded} km, 250 m samples pass above the ridge on either side")
}
