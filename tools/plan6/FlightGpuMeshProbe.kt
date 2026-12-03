package terra

import com.sun.jna.Memory
import com.sun.jna.NativeLibrary
import korlibs.graphics.gl.AGOpengl
import korlibs.image.bitmap.Bitmap32
import korlibs.image.format.PNG
import korlibs.image.format.writeBitmap
import korlibs.io.file.std.localVfs
import korlibs.kgl.*
import korlibs.korge.render.RenderContext
import korlibs.korge.view.Stage
import korlibs.korge.view.View
import korlibs.korge.view.renderToBitmap
import korlibs.math.geom.Rectangle
import korlibs.memory.Buffer
import korlibs.memory.arraycopy
import korlibs.memory.asFloat32
import korlibs.memory.asInt32
import terra.render.*
import terra.world.Vector3
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.sqrt
import kotlin.time.TimeSource
import kotlin.time.measureTime

private const val GL_DEPTH_COMPONENT24 = 0x81A6
private const val GL_MAX_VERTEX_TEXTURE_IMAGE_UNITS = 0x8B4C
private const val GL_TIME_ELAPSED = 0x88BF
private const val GL_QUERY_RESULT = 0x8866
private const val GL_QUERY_COUNTER_BITS = 0x8864
private val standardGridSteps = intArrayOf(120, 240, 480)

internal suspend fun Stage.auditGpuTerrain(
    fields: PhysicalGlobeFields, preset: ScenicView, regions: RegionalCoverage, sun: Vector3
) {
    val width = 1080
    val height = 760
    val camera = PlanetCamera(preset.projection, width.toDouble(), height.toDouble(), preset.range, preset.tilt,
        fields, preset.heading, regions = regions)
    val supersample = System.getenv("FLIGHT_GPU_SUPERSAMPLE") == "1"
    val probe = GpuTerrainView(fields, camera, sun, width, height, supersample)
    addChild(probe)
    probe.renderToBitmap(region = Rectangle(0, 0, 1, 1))
    probe.failure?.let {
        it.printStackTrace()
        kotlin.system.exitProcess(1)
    }
    val captures = checkNotNull(probe.captures)
    val dir = localVfs(checkNotNull(System.getenv("FLIGHT_OUT")))
    val site = System.getenv("FLIGHT_SITE") ?: "mountain"
    val seed = System.getenv("FLIGHT_SEED") ?: "31742"
    val suffix = System.getenv("FLIGHT_GPU_LABEL")?.let { "-$it" }.orEmpty()
    for ((label, bitmap) in captures) dir["gpu-mesh-$seed-$site$suffix-$label.png"].writeBitmap(bitmap, PNG)
    val methods = if (supersample) listOf("mesh480", "mesh960") else listOf("mesh480")
    for (method in methods) compareMeshToDense(camera, fields, captures.getValue("ray-depth"), captures.getValue("$method-depth"), method)
}

private class GpuTerrainView(
    private val fields: PhysicalGlobeFields, private val camera: PlanetCamera, private val sun: Vector3,
    private val targetWidth: Int, private val targetHeight: Int, private val supersample: Boolean
) : View() {
    var captures: Map<String, Bitmap32>? = null
        private set
    var failure: Throwable? = null
        private set

    override fun renderInternal(ctx: RenderContext) {
        if (captures != null || failure != null) return
        ctx.flush()
        val gl = (ctx.ag as? AGOpengl)?.gl ?: error("GPU mesh probe requires desktop OpenGL")
        val old = gl.getIntegerv(KmlGl.FRAMEBUFFER_BINDING)
        val viewport = Buffer(16, direct = true).asInt32()
        gl.getIntegerv(KmlGl.VIEWPORT, viewport.buffer)
        try {
            captures = GpuTerrainBench(gl, fields, camera, sun, targetWidth, targetHeight, supersample).run()
        } catch (error: Exception) {
            failure = error
        } finally {
            gl.bindFramebuffer(KmlGl.FRAMEBUFFER, old)
            gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3])
        }
    }
}

private class TerrainProgram(
    private val gl: KmlGl, vertex: String, fragment: String
) : AutoCloseable {
    val id = gl.createProgram()
    private val uniforms = HashMap<String, Int>()

    init {
        fun compile(type: Int, code: String): Int = gl.createShader(type).also {
            gl.shaderSource(it, "#version 120\n" + code)
            gl.compileShaderAndCheck(it)
            gl.attachShader(id, it)
        }
        val vs = compile(KmlGl.VERTEX_SHADER, vertex)
        val fs = compile(KmlGl.FRAGMENT_SHADER, fragment)
        gl.bindAttribLocation(id, 0, "a_Grid")
        gl.linkProgramAndCheck(id)
        gl.deleteShader(vs)
        gl.deleteShader(fs)
    }

    private fun location(name: String) = uniforms.getOrPut(name) { gl.getUniformLocation(id, name) }
    fun set(name: String, value: Int) = gl.uniform1i(location(name), value)
    fun set(name: String, value: Double) = gl.uniform1f(location(name), value.toFloat())
    fun set(name: String, x: Double, y: Double, z: Double, w: Double) =
        gl.uniform4f(location(name), x.toFloat(), y.toFloat(), z.toFloat(), w.toFloat())
    fun set(name: String, value: Vector3, w: Double = 0.0) = set(name, value.x, value.y, value.z, w)
    fun bind() = gl.useProgram(id)
    override fun close() = gl.deleteProgram(id)
}

/** OpenGL exposes elapsed GPU queries on macOS, outside KorGE's ES-style interface. */
private class GpuTimer(private val count: Int) : AutoCloseable {
    private val library = NativeLibrary.getInstance("/System/Library/Frameworks/OpenGL.framework/OpenGL")
    private val getQuery = library.getFunction("glGetQueryiv")
    private val generate = library.getFunction("glGenQueries")
    private val start = library.getFunction("glBeginQuery")
    private val end = library.getFunction("glEndQuery")
    private val read = runCatching { library.getFunction("glGetQueryObjectui64v") }
        .getOrElse { library.getFunction("glGetQueryObjectui64vEXT") }
    private val delete = library.getFunction("glDeleteQueries")
    private val ids = Memory(count * 4L)
    private val result = Memory(8)

    init {
        result.clear()
        getQuery.invokeVoid(arrayOf(GL_TIME_ELAPSED, GL_QUERY_COUNTER_BITS, result))
        check(result.getInt(0) > 0) { "The current OpenGL context has no elapsed GPU query" }
        generate.invokeVoid(arrayOf(count, ids))
    }

    fun begin(i: Int) = start.invokeVoid(arrayOf(GL_TIME_ELAPSED, ids.getInt(i * 4L)))
    fun end() = end.invokeVoid(arrayOf(GL_TIME_ELAPSED))
    fun milliseconds(i: Int): Double {
        read.invokeVoid(arrayOf(ids.getInt(i * 4L), GL_QUERY_RESULT, result))
        return result.getLong(0) / 1_000_000.0
    }
    override fun close() {
        delete.invokeVoid(arrayOf(count, ids))
        ids.close()
        result.close()
    }
}

private class GpuTerrainBench(
    private val gl: KmlGl, private val fields: PhysicalGlobeFields, private val camera: PlanetCamera,
    private val sun: Vector3, private val width: Int, private val height: Int, private val supersample: Boolean
) {
    private data class Patch(val address: LandscapeAddress, val origin: Vector3, val size: Double, val visible: Boolean)
    private data class IndexBuffer(val name: Int, val count: Int)
    private data class Timings(val gpu: List<Double>, val cpu: List<Double>)
    private val atlas = RegionalTerrainAtlas()
    private val buffers = ArrayList<Int>()
    private val textures = ArrayList<Int>()
    private val target = gl.genFramebuffer()
    private val depth = gl.genRenderbuffer()
    private val near = 0.075
    private val far = 1800.0
    private val gridSteps = if (supersample) standardGridSteps + 960 else standardGridSteps
    private val gridSize = gridSteps.last() + 1
    private val pixelsPerQuad = (System.getenv("FLIGHT_GPU_PIXELS_PER_QUAD")?.toDouble() ?: 2.5).also {
        require(it.isFinite() && it > 0)
    }
    private lateinit var patches: List<Patch>

    fun run(): Map<String, Bitmap32> {
        val result = linkedMapOf<String, Bitmap32>()
        val original = planetFragment(regionalDetail = true)
        val colorProgram: TerrainProgram
        val meshProgram: TerrainProgram
        val skyProgram: TerrainProgram
        val shaderMs = measureTime {
            colorProgram = TerrainProgram(gl, quadVertex, rasterFragment(original, null))
            meshProgram = TerrainProgram(gl, meshVertex(original), rasterFragment(original, "length(probeRelative)"))
            skyProgram = TerrainProgram(gl, quadVertex, rasterFragment(original, "-1.0"))
        }.inWholeNanoseconds / 1e6
        colorProgram.use {
            meshProgram.use {
                skyProgram.use {
                    try {
                        val packed: Bitmap32
                        val atlasMs = measureTime {
                            packed = atlas.update(fields.terrain, camera.regions.pages)
                            patches = camera.regions.pages.map { patch(it.landscape.address) }
                        }.inWholeNanoseconds / 1e6
                        val maps = listOf(packed, fields.appearance, fields.channels.bitmap)
                        val vertices: Int
                        val quad: Int
                        val indices: Map<Int, IndexBuffer>
                        val setupMs = measureTime {
                            vertices = uploadVertices(gridSize)
                            quad = uploadVertices(2)
                            indices = gridSteps.associateWith(::uploadIndices)
                            setupTarget()
                        }.inWholeNanoseconds / 1e6
                        gl.finish()
                        val terrainTextures: List<Int>
                        val uploadMs = measureTime {
                            terrainTextures = maps.map(::uploadTexture)
                            gl.finish()
                        }.inWholeNanoseconds / 1e6
                        val mapBytes = maps.sumOf { it.area.toLong() * 4 }
                        val vertexBytes = gridSize * gridSize * 8L + 32
                        val indexBytes = indices.values.sumOf { it.count * 4L }
                        val targetBytes = width * height * 8L
                        println("GPU-MESH renderer=${gl.getString(KmlGl.RENDERER)} driver=${gl.getString(KmlGl.VERSION)} " +
                            "viewport=${width}x$height altitudeKm=${camera.altitude} " +
                            "vertexTextures=${gl.getIntegerv(GL_MAX_VERTEX_TEXTURE_IMAGE_UNITS)}")
                        println("GPU-MESH prepare shaderMs=$shaderMs atlasAndFrustumCpuMs=$atlasMs buffersAndTargetMs=$setupMs synchronizedTextureUploadMs=$uploadMs " +
                            "terrainTexturesBytes=$mapBytes vertexBytes=$vertexBytes indexBytes=$indexBytes colorAndDepthBytes~$targetBytes")
                        terrainTextures.forEachIndexed { index, id ->
                            gl.activeTexture(KmlGl.TEXTURE0 + index)
                            gl.bindTexture(KmlGl.TEXTURE_2D, id)
                        }
                        for (program in listOf(colorProgram, meshProgram, skyProgram)) setScene(program, packed)
                        val visible = patches.filter { it.visible }
                        val antipodeCulled = !patch(LandscapeAddress.at(camera.zenith * -1.0)).visible
                        check(antipodeCulled)
                        println("GPU-MESH frustum input=${patches.size} drawn=${visible.size} antipodeCulled=$antipodeCulled " +
                            "pages=${visible.joinToString { it.address.index.toString() }}")
                        fun forMesh(lod: Int, diagnostic: Boolean) {
                            gl.enable(KmlGl.DEPTH_TEST)
                            gl.depthFunc(KmlGl.LESS)
                            meshProgram.bind()
                            meshProgram.set("probeDepth", if (diagnostic) 1 else 0)
                            bindVertices(vertices)
                            for (p in visible) {
                                val address = p.address
                                meshProgram.set("probeU", address.face.uAxis, address.minU)
                                meshProgram.set("probeV", address.face.vAxis, address.minV)
                                meshProgram.set("probeFace", address.face.normal, LANDSCAPE_TILE_SPAN)
                                meshProgram.set("probeCentre", address.centre)
                                meshProgram.set("probeOrigin", p.origin)
                                val index = indices.getValue(if (lod == 0) lod(p) else lod)
                                gl.bindBuffer(KmlGl.ELEMENT_ARRAY_BUFFER, index.name)
                                gl.drawElements(KmlGl.TRIANGLES, index.count, KmlGl.UNSIGNED_INT, 0)
                            }
                        }
                        fun meshWithSky(lod: Int, diagnostic: Boolean) {
                            drawQuad(skyProgram, quad, diagnostic)
                            forMesh(lod, diagnostic)
                        }
                        val renderers = linkedMapOf<String, (Boolean) -> Unit>(
                            "ray" to { drawQuad(colorProgram, quad, it) },
                            "mesh480" to { meshWithSky(480, it) },
                            "mesh240" to { meshWithSky(240, it) },
                            "dynamic" to { meshWithSky(0, it) },
                            "hybrid" to {
                                forMesh(0, it)
                                gl.depthFunc(KmlGl.LEQUAL)
                                gl.depthMask(false)
                                drawQuad(colorProgram, quad, it, useDepth = true)
                                gl.depthMask(true)
                            },
                        )
                        if (supersample) renderers["mesh960"] = { meshWithSky(960, it) }
                        val activeTriangles = visible.sumOf { 2 * lod(it) * lod(it) }
                        println("GPU-MESH dynamic pixelsPerQuad=$pixelsPerQuad " +
                            "patchLod=${visible.joinToString { "${it.address.index}:${lod(it)}" }} " +
                            "triangles=$activeTriangles")
                        val captures = linkedMapOf<String, Bitmap32>()
                        for ((name, draw) in renderers) {
                            repeat(5) { frame { draw(false) } }
                            gl.finish()
                            val timing = timings { frame { draw(false) } }
                            val gpu = timing.gpu.sorted()
                            val cpu = timing.cpu.sorted()
                            println("GPU-MESH $name gpuMs p50=${percentile(gpu, 0.50)} p95=${percentile(gpu, 0.95)} " +
                                "max=${gpu.last()} cpuSubmitMs p50=${percentile(cpu, 0.50)} p95=${percentile(cpu, 0.95)}")
                            drawAndRead(name, draw, captures)
                        }
                        val reference = captures.getValue("ray-depth")
                        for ((name, bitmap) in captures.filterKeys { it.endsWith("-depth") && it != "ray-depth" }) {
                            compareDepth(name, reference, bitmap)
                        }
                        result.putAll(captures)
                    } finally {
                        gl.disableVertexAttribArray(0)
                        gl.useProgram(0)
                        gl.disable(KmlGl.DEPTH_TEST)
                        gl.bindBuffer(KmlGl.ARRAY_BUFFER, 0)
                        gl.bindBuffer(KmlGl.ELEMENT_ARRAY_BUFFER, 0)
                        gl.activeTexture(KmlGl.TEXTURE0)
                        textures.forEach(gl::deleteTexture)
                        buffers.forEach(gl::deleteBuffer)
                        gl.deleteRenderbuffer(depth)
                        gl.deleteFramebuffer(target)
                    }
                }
            }
        }
        return result
    }

    private fun patch(address: LandscapeAddress): Patch {
        val centre = address.centre
        val radius = listOf(address.point(0.0, 0.0), address.point(0.0, 1.0),
            address.point(1.0, 0.0), address.point(1.0, 1.0)).maxOf { (it - centre).length() } * PLANET_RADIUS_KM
        val origin = centre * PLANET_RADIUS_KM - camera.eye
        val axis = origin.dot(camera.look)
        val halfWidth = width * 0.5 / camera.focal
        val halfHeight = height * 0.5 / camera.focal
        val sphere = radius + TERRAIN_CEILING_KM
        val visible = axis + sphere >= near && axis - sphere <= far &&
            axis * halfWidth - abs(origin.dot(camera.right)) >= -sphere * sqrt(1 + halfWidth * halfWidth) &&
            axis * halfHeight - abs(origin.dot(camera.up)) >= -sphere * sqrt(1 + halfHeight * halfHeight)
        return Patch(address, origin, radius, visible)
    }

    private fun lod(patch: Patch): Int {
        val ahead = patch.origin.dot(camera.look)
        val closest = max(camera.altitude * 0.45, ahead - patch.size * 0.6)
        val pixels = 2.0 * patch.size * camera.focal / closest
        return standardGridSteps.firstOrNull { pixels / it < pixelsPerQuad } ?: standardGridSteps.last()
    }

    private fun setupTarget() {
        gl.bindFramebuffer(KmlGl.FRAMEBUFFER, target)
        val color = texture()
        gl.texImage2D(KmlGl.TEXTURE_2D, 0, KmlGl.RGBA, width, height, 0, KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, null)
        gl.framebufferTexture2D(KmlGl.FRAMEBUFFER, KmlGl.COLOR_ATTACHMENT0, KmlGl.TEXTURE_2D, color, 0)
        gl.bindRenderbuffer(KmlGl.RENDERBUFFER, depth)
        gl.renderbufferStorage(KmlGl.RENDERBUFFER, GL_DEPTH_COMPONENT24, width, height)
        gl.framebufferRenderbuffer(KmlGl.FRAMEBUFFER, KmlGl.DEPTH_ATTACHMENT, KmlGl.RENDERBUFFER, depth)
        check(gl.checkFramebufferStatus(KmlGl.FRAMEBUFFER) == KmlGl.FRAMEBUFFER_COMPLETE)
    }

    private fun texture(): Int = gl.genTexture().also {
        textures += it
        gl.bindTexture(KmlGl.TEXTURE_2D, it)
        for (axis in listOf(KmlGl.TEXTURE_WRAP_S, KmlGl.TEXTURE_WRAP_T))
            gl.texParameteri(KmlGl.TEXTURE_2D, axis, KmlGl.CLAMP_TO_EDGE)
        gl.texParameteri(KmlGl.TEXTURE_2D, KmlGl.TEXTURE_MIN_FILTER, KmlGl.LINEAR)
        gl.texParameteri(KmlGl.TEXTURE_2D, KmlGl.TEXTURE_MAG_FILTER, KmlGl.LINEAR)
    }

    private fun uploadTexture(bitmap: Bitmap32): Int {
        val id = texture()
        val buffer = Buffer(bitmap.area * 4, direct = true)
        arraycopy(bitmap.ints, 0, buffer.asInt32(), 0, bitmap.area)
        gl.texImage2D(KmlGl.TEXTURE_2D, 0, KmlGl.RGBA, bitmap.width, bitmap.height, 0,
            KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, buffer)
        return id
    }

    private fun uploadVertices(size: Int): Int {
        val buffer = Buffer(size * size * 8, direct = true).asFloat32()
        for (y in 0 until size) for (x in 0 until size) {
            val offset = (y * size + x) * 2
            buffer[offset] = x.toFloat() / (size - 1)
            buffer[offset + 1] = y.toFloat() / (size - 1)
        }
        return uploadBuffer(KmlGl.ARRAY_BUFFER, buffer.buffer, size * size * 8)
    }

    private fun uploadIndices(steps: Int): IndexBuffer {
        val count = steps * steps * 6
        val buffer = Buffer(count * 4, direct = true).asInt32()
        val stride = (gridSize - 1) / steps
        var offset = 0
        for (y in 0 until steps) for (x in 0 until steps) {
            val first = y * stride * gridSize + x * stride
            val second = first + stride
            val third = first + stride * gridSize
            val fourth = third + stride
            buffer[offset++] = first
            buffer[offset++] = second
            buffer[offset++] = third
            buffer[offset++] = third
            buffer[offset++] = second
            buffer[offset++] = fourth
        }
        return IndexBuffer(uploadBuffer(KmlGl.ELEMENT_ARRAY_BUFFER, buffer.buffer, count * 4), count)
    }

    private fun uploadBuffer(target: Int, bytes: Buffer, count: Int): Int = gl.genBuffer().also {
        buffers += it
        gl.bindBuffer(target, it)
        gl.bufferData(target, count, bytes, KmlGl.STATIC_DRAW)
    }

    private fun bindVertices(buffer: Int) {
        gl.bindBuffer(KmlGl.ARRAY_BUFFER, buffer)
        gl.enableVertexAttribArray(0)
        gl.vertexAttribPointer(0, 2, KmlGl.FLOAT, false, 8, 0L)
    }

    private fun setScene(program: TerrainProgram, packed: Bitmap32) = with(program) {
        bind()
        set("u_PlanetTerrain", 0)
        set("u_PlanetAppearance", 1)
        set("u_PlanetDetail", 2)
        set("right", camera.right, width / camera.focal)
        set("up", camera.up, height / camera.focal)
        set("look", camera.look)
        set("zenith", camera.zenith, camera.altitude)
        set("sun", sun)
        set("textureInfo", fields.terrain.width.toDouble(), fields.terrain.height.toDouble(), fields.phase, 1.0 / camera.focal)
        set("terrainSize", packed.width.toDouble(), packed.height.toDouble(), fields.appearance.height.toDouble(),
            camera.regions.maxPositiveResidual)
        val channels = fields.channels
        set("detailInfo", channels.bitmap.width.toDouble(), channels.bitmap.height.toDouble(), channels.noiseTop.toDouble(),
            if (camera.aerialDetail) 1.0 else 0.0)
        set("probeClip", 2 * camera.focal / width, 2 * camera.focal / height, (far + near) / (far - near),
            -2 * far * near / (far - near))
        for (i in 0 until REGION_ATLAS_CAPACITY) {
            val page = atlas.page(i)
            set("regionPage$i", page?.landscape?.address?.index?.toDouble() ?: -1.0, page?.opacity ?: 0.0,
                page?.aerialWeight ?: 0.0, if (page?.landscape?.lakeIds?.isNotEmpty() == true) 1.0 else 0.0)
        }
    }

    private fun frame(render: () -> Unit) {
        gl.bindFramebuffer(KmlGl.FRAMEBUFFER, target)
        gl.viewport(0, 0, width, height)
        gl.disable(KmlGl.BLEND)
        gl.disable(KmlGl.SCISSOR_TEST)
        gl.disable(KmlGl.CULL_FACE)
        gl.disable(KmlGl.DITHER)
        gl.depthMask(true)
        gl.clearColor(0f, 0f, 0f, 0f)
        gl.clear(KmlGl.COLOR_BUFFER_BIT or KmlGl.DEPTH_BUFFER_BIT)
        render()
    }

    private fun drawQuad(program: TerrainProgram, quad: Int, diagnostic: Boolean, useDepth: Boolean = false) {
        if (!useDepth) gl.disable(KmlGl.DEPTH_TEST)
        program.bind()
        program.set("probeDepth", if (diagnostic) 1 else 0)
        bindVertices(quad)
        gl.drawArrays(KmlGl.TRIANGLE_STRIP, 0, 4)
    }

    private fun timings(draw: () -> Unit): Timings {
        val frames = 36
        val submit = ArrayList<Double>()
        GpuTimer(frames).use { timer ->
            for (i in 0 until frames) {
                timer.begin(i)
                submit += measureTime { draw() }.inWholeNanoseconds / 1e6
                timer.end()
            }
            gl.flush()
            return Timings(List(frames, timer::milliseconds), submit)
        }
    }

    private fun drawAndRead(name: String, draw: (Boolean) -> Unit, captures: MutableMap<String, Bitmap32>) {
        fun read(diagnostic: Boolean): Bitmap32 {
            frame { draw(diagnostic) }
            gl.finish()
            val pixels = Buffer(width * height * 4, direct = true)
            val elapsed = measureTime { gl.readPixels(0, 0, width, height, KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, pixels) }
            if (!diagnostic) println("GPU-MESH $name separateReadbackMs=${elapsed.inWholeNanoseconds / 1e6}")
            val bits = pixels.asInt32()
            return Bitmap32(width, height, premultiplied = false).apply {
                for (y in 0 until height) arraycopy(bits, (height - 1 - y) * width, ints, y * width, width)
            }
        }
        captures[name] = read(false)
        captures["$name-depth"] = read(true)
    }

    private fun compareDepth(label: String, ray: Bitmap32, mesh: Bitmap32) {
        val common = ArrayList<Double>()
        val grazing = ArrayList<Double>()
        var rayOnly = 0
        var meshOnly = 0
        var outsidePages = 0
        var outsideMissing = 0
        val eligible = patches.map { it.address }.toSet()
        for (y in 2 until height step 4) for (x in 2 until width step 4) {
            val a = depthKm(ray.ints[y * width + x])
            val b = depthKm(mesh.ints[y * width + x])
            if (a == null) {
                if (b != null) meshOnly++
                continue
            }
            val direction = camera.ray(x + 0.5, y + 0.5)
            val point = (camera.eye + direction * a).normalized()
            if (LandscapeAddress.at(point) !in eligible) {
                outsidePages++
                if (b == null) outsideMissing++
                continue
            }
            if (b == null) rayOnly++ else {
                common += abs(a - b)
                if (abs(direction.dot(point)) < 0.12) grazing += abs(a - b)
            }
        }
        val error = common.sorted()
        println("GPU-MESH $label sampledCommon=${error.size} missedInside=$rayOnly meshWhereRaySky=$meshOnly " +
            "rayHitsOutsidePages=$outsidePages missedOutside=$outsideMissing grazingCommon=${grazing.size} " +
            "grazingP95Km=${percentile(grazing.sorted(), 0.95)} errorKm p50=${percentile(error, 0.50)} " +
            "p95=${percentile(error, 0.95)} max=${error.lastOrNull()}")
    }
}

private fun depthKm(pixel: Int): Double? {
    val code = ((pixel and 255) shl 8) or (pixel ushr 8 and 255)
    return if (code == 65535) null else code * 0.01
}

private fun compareMeshToDense(camera: PlanetCamera, fields: PhysicalGlobeFields, ray: Bitmap32, mesh: Bitmap32, method: String) {
    data class Candidate(val x: Int, val y: Int, val ray: Double?, val mesh: Double?, val discrepancy: Double)
    val worst = ArrayList<Candidate>()
    val eligible = camera.regions.pages.map { it.landscape.address }.toSet()
    for (y in 2 until ray.height step 4) for (x in 2 until ray.width step 4) {
        val address = y * ray.width + x
        val a = depthKm(ray.ints[address])
        val b = depthKm(mesh.ints[address])
        val reference = a ?: b ?: continue
        val direction = camera.ray(x + 0.5, y + 0.5)
        if (LandscapeAddress.at((camera.eye + direction * reference).normalized()) !in eligible) continue
        val mismatch = if (a == null || b == null) Double.POSITIVE_INFINITY else abs(a - b)
        if (mismatch >= 0.25) worst += Candidate(x, y, a, b, mismatch)
    }
    val start = TimeSource.Monotonic.markNow()
    for (sample in worst.sortedByDescending { it.discrepancy }.take(6)) {
        val direction = camera.ray(sample.x + 0.5, sample.y + 0.5)
        val reference = denseHit(camera, fields, direction, 0.005)
        println("GPU-MESH $method dense5m x=${sample.x} y=${sample.y} ray=${sample.ray} mesh=${sample.mesh} reference=$reference")
    }
    println("GPU-MESH $method dense leadingDisagreements=${minOf(6, worst.size)} sampledDisagreements=${worst.size} elapsed=${start.elapsedNow()}")
}

private fun percentile(sorted: List<Double>, ratio: Double) =
    if (sorted.isEmpty()) Double.NaN else sorted[(ratio * (sorted.size - 1)).toInt()]

private val quadVertex = """
    attribute vec2 a_Grid;
    varying vec2 v_Tex;
    void main() {
        v_Tex = vec2(a_Grid.x, 1.0 - a_Grid.y);
        gl_Position = vec4(2.0 * a_Grid - 1.0, 1.0, 1.0);
    }
""".trimIndent()

private fun meshVertex(source: String) = source.substringBefore("float heightAlong") + """
    attribute vec2 a_Grid;
    uniform vec4 probeU, probeV, probeFace, probeCentre, probeOrigin, probeClip;
    varying vec3 probeRelative;
    void main() {
        v_Tex = a_Grid;
        vec3 anchor = probeFace.xyz + probeU.xyz * (probeU.w + 0.5 * probeFace.w)
            + probeV.xyz * (probeV.w + 0.5 * probeFace.w);
        vec2 uv = (a_Grid - 0.5) * probeFace.w;
        vec3 offset = probeU.xyz * uv.x + probeV.xyz * uv.y;
        vec3 q = anchor + offset;
        float magnitude = length(q);
        vec3 direction = q / magnitude;
        float normDelta = dot(offset, 2.0 * anchor + offset) / (magnitude + length(anchor));
        vec3 relative = probeOrigin.xyz + (offset - probeCentre.xyz * normDelta) * (R / magnitude);
        float h = terrainAt(direction, length(relative)).x;
        h = terrainAt(direction, length(relative + direction * h)).x;
        probeRelative = relative + direction * h;
        float z = dot(probeRelative, look.xyz);
        gl_Position = vec4(dot(probeRelative, right.xyz) * probeClip.x,
            dot(probeRelative, up.xyz) * probeClip.y, z * probeClip.z + probeClip.w, z);
    }
""".trimIndent()

private fun rasterFragment(source: String, meshDistance: String?): String {
    val mesh = meshDistance != null && meshDistance != "-1.0"
    var shader = source.replace("varying vec2 v_Tex;", """
        varying vec2 v_Tex;
        uniform int probeDepth;
        ${if (mesh) "varying vec3 probeRelative;" else ""}
    """.trimIndent())
    if (mesh) shader = shader.replace(
        "vec3 ray = normalize(look.xyz + xy.x * right.xyz - xy.y * up.xyz);",
        "vec3 ray = normalize(probeRelative);")
    if (meshDistance != null) shader = shader.replace("vec2 trace = surfaceHit(ray, b);", "")
        .replace("float distance = trace.x;", "float distance = $meshDistance;")
    return shader.replace("float stop = atmosphere.y;", """
        if (probeDepth != 0) {
            float code = distance < 0.0 ? 65535.0 : clamp(floor(distance * 100.0 + 0.5), 0.0, 65534.0);
            gl_FragColor = vec4(floor(code / 256.0) / 255.0, mod(code, 256.0) / 255.0, 0.0, 1.0);
            return;
        }
        float stop = atmosphere.y;
    """.trimIndent())
}
