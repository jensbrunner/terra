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

private const val GL_DEPTH24_STENCIL8 = 0x88F0
private const val GL_RGBA16 = 0x805B
private const val GL_RGBA32F = 0x8814
private const val GL_MAX_VERTEX_TEXTURE_IMAGE_UNITS = 0x8B4C
private const val GL_TIME_ELAPSED = 0x88BF
private const val GL_QUERY_RESULT = 0x8866
private const val GL_QUERY_COUNTER_BITS = 0x8864
private const val cachedFadeFrames = 8
private val standardGridSteps = intArrayOf(120, 240, 480)

internal suspend fun Stage.auditGpuTerrain(
    fields: PhysicalGlobeFields, preset: ScenicView, regions: RegionalCoverage, sun: Vector3,
    route: List<GpuRouteFrame> = emptyList()
) {
    val width = 1080
    val height = 760
    val camera = PlanetCamera(preset.projection, width.toDouble(), height.toDouble(), preset.range, preset.tilt,
        fields, preset.heading, regions = regions)
    val supersample = System.getenv("FLIGHT_GPU_SUPERSAMPLE") == "1"
    val probe = GpuTerrainView(fields, route.firstOrNull()?.camera ?: camera, sun, width, height, supersample, route)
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
    val suffix = System.getenv("FLIGHT_GPU_LABEL")?.let { "-$it" } ?: if (route.isEmpty()) "" else "-route"
    for ((label, bitmap) in captures) dir["gpu-mesh-$seed-$site$suffix-$label.png"].writeBitmap(bitmap, PNG)
    if (route.isNotEmpty()) return
    val methods = if (supersample) listOf("mesh480", "mesh960") else listOf("mesh480")
    for (method in methods) compareMeshToDense(camera, fields, captures.getValue("ray-depth"), captures.getValue("$method-depth"), method)
    compareMeshToDense(camera, fields, captures.getValue("ray-depth"), captures.getValue("horizon-depth"), "horizon", outside = true)
}

private class GpuTerrainView(
    private val fields: PhysicalGlobeFields, private val camera: PlanetCamera, private val sun: Vector3,
    private val targetWidth: Int, private val targetHeight: Int, private val supersample: Boolean,
    private val route: List<GpuRouteFrame>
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
            captures = GpuTerrainBench(gl, fields, camera, sun, targetWidth, targetHeight, supersample).run(route)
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
    private val gl: KmlGl, private val fields: PhysicalGlobeFields, private var camera: PlanetCamera,
    private val sun: Vector3, private val width: Int, private val height: Int, private val supersample: Boolean
) {
    private data class Patch(
        val address: LandscapeAddress, val origin: Vector3, val size: Double, val visible: Boolean, val opacity: Double
    )
    private data class IndexBuffer(val name: Int, val count: Int)
    private data class Timings(val gpu: List<Double>, val cpu: List<Double>)
    private val extraLimit = (System.getenv("FLIGHT_GPU_EXTRA_PAGES")?.toInt() ?: 0).also {
        require(it in 0..9 && it % REGION_ATLAS_COLUMNS == 0)
    }
    private val extraBounds = System.getenv("FLIGHT_GPU_EXTRA_BOUNDS") == "1"
    private val bakeSize = (System.getenv("FLIGHT_GPU_BAKE_SIZE")?.toInt() ?: 0).also { require(it in listOf(0, 241, 481)) }
    private val bakeTerms = (System.getenv("FLIGHT_GPU_BAKE_TERMS") == "1").also {
        require(!it || bakeSize == AERIAL_SIZE && !supersample) { "Terms require the native 481-sample grid" }
    }
    private val compactTerms = bakeTerms && System.getenv("FLIGHT_GPU_BAKE_COMPACT") == "1"
    private val bakeGrazingGuard = System.getenv("FLIGHT_GPU_BAKE_GRAZING") == "1"
    private val bakeSlopeGuard = System.getenv("FLIGHT_GPU_BAKE_SLOPE") == "1"
    private data class BakedPage(
        val address: LandscapeAddress, val terrain: RegionalLandscape? = null, val aerial: RegionalLandscape? = null
    )
    private val bakedPages = HashMap<Int, BakedPage>()
    private var bakeActive = false
    private val capacity = REGION_ATLAS_CAPACITY + extraLimit
    private val atlas = RegionalTerrainAtlas(capacity)
    private val buffers = ArrayList<Int>()
    private val textures = ArrayList<Int>()
    private val target = gl.genFramebuffer()
    private val depth = gl.genRenderbuffer()
    private val near = 0.075
    private val far = 1800.0
    private val gridSteps = if (supersample) standardGridSteps + 960 else standardGridSteps
    private val gridSize = gridSteps.last() + 1
    private val fadeCached = System.getenv("FLIGHT_GPU_CACHE_FADE") == "1"
    private val depthJoin = System.getenv("FLIGHT_GPU_DEPTH_JOIN") == "1"
    private var depthJoinActive = depthJoin
    private val morph = fadeCached || System.getenv("FLIGHT_GPU_MORPH") == "1"
    private var morphActive = morph
    private var rasterWeights = emptyMap<LandscapeAddress, Double>()
    private val horizonSectors = horizonResolution("FLIGHT_GPU_HORIZON_SECTORS", 512)
    private val horizonRings = horizonResolution("FLIGHT_GPU_HORIZON_RINGS", 224)
    private val pixelsPerQuad = (System.getenv("FLIGHT_GPU_PIXELS_PER_QUAD")?.toDouble() ?: 2.5).also {
        require(it.isFinite() && it > 0)
    }
    private lateinit var patches: List<Patch>
    private var regions = camera.regions
    private var rasterRegions = regions

    private fun refreshPatches() {
        patches = rasterRegions.pages.mapNotNull { page ->
            val opacity = rasterOpacity(page)
            if (opacity > 0.0) patch(page.landscape.address, opacity) else null
        }
    }

    private fun rasterOpacity(page: RegionalPage) = minOf(page.opacity, rasterWeights[page.landscape.address] ?: 1.0)

    private fun bakedKey(page: RegionalPage): BakedPage? {
        val address = page.landscape.address
        // The noise terms depend on the chart and the seed, while the vertex shader reads the live page and water state.
        if (bakeTerms) return BakedPage(address)
        if (rasterOpacity(page) != 1.0 || (page.aerialWeight != 0.0 && page.aerialWeight != 1.0)) return null
        return BakedPage(address, page.landscape, page.aerial.takeIf { page.aerialWeight == 1.0 })
    }

    fun run(route: List<GpuRouteFrame>): Map<String, Bitmap32> {
        val result = linkedMapOf<String, Bitmap32>()
        val original = planetFragment(regionalDetail = true, capacity = capacity)
        val colorProgram: TerrainProgram
        val meshProgram: TerrainProgram
        val skyProgram: TerrainProgram
        val horizonProgram: TerrainProgram
        val shaderMs = measureTime {
            colorProgram = TerrainProgram(gl, quadVertex, rasterFragment(original, null))
            meshProgram = TerrainProgram(gl, meshVertex(original, morph, bakeSize > 0, bakeGrazingGuard, bakeSlopeGuard, bakeTerms, compactTerms),
                rasterFragment(original, "length(probeRelative)"))
            skyProgram = TerrainProgram(gl, quadVertex, rasterFragment(original, "-1.0"))
            horizonProgram = TerrainProgram(gl, horizonVertex(original), rasterFragment(original, "length(probeRelative)"))
        }.inWholeNanoseconds / 1e6
        colorProgram.use {
            meshProgram.use {
                skyProgram.use {
                    val bakeProgram = when {
                        bakeTerms -> TerrainProgram(gl, termsVertex(original, compactTerms), termsFragment)
                        bakeSize > 0 -> TerrainProgram(gl, bakeVertex, bakeFragment(original))
                        else -> null
                    }
                    val bakeTarget = if (bakeProgram != null) gl.genFramebuffer() else 0
                    try {
                        val packed: Bitmap32
                        val atlasMs = measureTime {
                            packed = atlas.update(fields.terrain, camera.regions.pages)
                            refreshPatches()
                        }.inWholeNanoseconds / 1e6
                        val maps = listOf(packed, fields.appearance, fields.channels.bitmap)
                        val vertices: Int
                        val quad: Int
                        val indices: Map<Int, IndexBuffer>
                        val horizonVertices: Int
                        val horizonIndices: IndexBuffer
                        val setupMs = measureTime {
                            vertices = uploadVertices(gridSize)
                            quad = uploadVertices(2)
                            indices = gridSteps.associateWith(::uploadIndices)
                            horizonVertices = uploadVertices(horizonSectors + 1, horizonRings + 1)
                            horizonIndices = uploadIndices(horizonSectors, horizonRings, horizonSectors + 1, stride = 1)
                            setupTarget()
                        }.inWholeNanoseconds / 1e6
                        gl.finish()
                        val terrainTextures: List<Int>
                        val uploadMs = measureTime {
                            terrainTextures = maps.map(::uploadTexture)
                            atlas.probeTakeUploads { _, _, _, _, _ -> } // The packed bitmap was just sent in full.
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
                        val bakeTexture = if (bakeTarget != 0) createBakeTarget(bakeTarget) else 0
                        println("GPU-MESH horizon radiusKm=${horizonRadius()} triangles=${horizonIndices.count / 3} " +
                            "buffersBytes=${(horizonSectors + 1L) * (horizonRings + 1) * 8 + horizonIndices.count * 4L}")
                        val programs = listOf(colorProgram, meshProgram, skyProgram, horizonProgram)
                        fun uniforms(currentPacked: Bitmap32) {
                            for (program in programs) setScene(program, currentPacked, program !== colorProgram)
                            for (program in listOf(meshProgram, horizonProgram)) {
                                program.bind()
                                program.set("probeHorizonRight", camera.right, horizonRadius() / PLANET_RADIUS_KM)
                                program.set("probeHorizonUp", camera.zenith.cross(camera.right))
                                program.set("probeHorizonGrid", horizonSectors.toDouble(), horizonRings.toDouble(), 0.0, 0.0)
                            }
                        }
                        fun prepareHeights(currentPacked: Bitmap32): Int {
                            if (!bakeActive || bakeProgram == null) return 0
                            val changed = ArrayList<Pair<Int, RegionalPage>>()
                            for (slot in 0 until capacity) {
                                val page = atlas.page(slot) ?: continue
                                val key = bakedKey(page) ?: continue
                                if (bakedPages[slot] != key) changed += slot to page
                            }
                            if (changed.isEmpty()) return 0
                            gl.bindFramebuffer(KmlGl.FRAMEBUFFER, bakeTarget)
                            gl.disable(KmlGl.STENCIL_TEST)
                            gl.disable(KmlGl.DEPTH_TEST)
                            gl.disable(KmlGl.BLEND)
                            gl.disable(KmlGl.SCISSOR_TEST)
                            gl.disable(KmlGl.DITHER)
                            setScene(bakeProgram, currentPacked, raster = true)
                            bakeProgram.set("probeBakeSize", bakeSize.toDouble())
                            bindVertices(if (bakeTerms) vertices else quad)
                            for ((slot, page) in changed) {
                                val address = page.landscape.address
                                gl.viewport(slot % REGION_ATLAS_COLUMNS * bakeSize, slot / REGION_ATLAS_COLUMNS * bakeSize,
                                    bakeSize, bakeSize)
                                bakeProgram.set("probeU", address.face.uAxis, address.minU)
                                bakeProgram.set("probeV", address.face.vAxis, address.minV)
                                bakeProgram.set("probeFace", address.face.normal, LANDSCAPE_TILE_SPAN)
                                if (bakeTerms) gl.drawArrays(KmlGl.POINTS, 0, bakeSize * bakeSize)
                                else gl.drawArrays(KmlGl.TRIANGLE_STRIP, 0, 4)
                                bakedPages[slot] = checkNotNull(bakedKey(page))
                            }
                            return changed.size
                        }
                        uniforms(packed)
                        var visible = patches.filter { it.visible }
                        val antipodeCulled = !patch(LandscapeAddress.at(camera.zenith * -1.0)).visible
                        check(antipodeCulled)
                        println("GPU-MESH frustum input=${patches.size} drawn=${visible.size} antipodeCulled=$antipodeCulled " +
                            "pages=${visible.joinToString { it.address.index.toString() }}")
                        fun forMesh(lod: Int, diagnostic: Boolean, joining: Boolean = false) {
                            gl.enable(KmlGl.DEPTH_TEST)
                            gl.depthFunc(KmlGl.LESS)
                            meshProgram.bind()
                            meshProgram.set("probeDepth", if (diagnostic) 1 else 0)
                            if (morph) meshProgram.set("probeMorph", if (morphActive) 1 else 0)
                            bindVertices(vertices)
                            for (p in visible) {
                                if (joining) {
                                    // Only settled mesh pixels mask the horizon. During the morph, both surfaces can occlude.
                                    gl.stencilFunc(KmlGl.ALWAYS, if (p.opacity < 1.0) 0 else 1, 255)
                                }
                                val address = p.address
                                meshProgram.set("probeU", address.face.uAxis, address.minU)
                                meshProgram.set("probeV", address.face.vAxis, address.minV)
                                meshProgram.set("probeFace", address.face.normal, LANDSCAPE_TILE_SPAN)
                                meshProgram.set("probeCentre", address.centre)
                                meshProgram.set("probeOrigin", p.origin, p.opacity)
                                if (bakeSize > 0) {
                                    val slot = if (bakeActive) (0 until capacity).firstOrNull {
                                        val page = atlas.page(it)
                                        page?.landscape?.address == address && bakedKey(page) == bakedPages[it] && bakedPages[it] != null
                                    } else null
                                    meshProgram.set("probeBakedSlot", slot?.toDouble() ?: -1.0)
                                    meshProgram.set("probeBaked", 3)
                                    meshProgram.set("probeBakeLayout", bakeSize.toDouble(), REGION_ATLAS_COLUMNS.toDouble(),
                                        (capacity / REGION_ATLAS_COLUMNS).toDouble(), 0.0)
                                    gl.activeTexture(KmlGl.TEXTURE0 + 3)
                                    gl.bindTexture(KmlGl.TEXTURE_2D, bakeTexture)
                                }
                                val index = indices.getValue(if (lod == 0) lod(p) else lod)
                                gl.bindBuffer(KmlGl.ELEMENT_ARRAY_BUFFER, index.name)
                                gl.drawElements(KmlGl.TRIANGLES, index.count, KmlGl.UNSIGNED_INT, 0)
                            }
                        }
                        fun meshWithSky(lod: Int, diagnostic: Boolean) {
                            drawQuad(skyProgram, quad, diagnostic)
                            forMesh(lod, diagnostic)
                        }
                        fun drawHorizon(diagnostic: Boolean, phase: Double = 0.0) {
                            drawQuad(skyProgram, quad, diagnostic)
                            gl.enable(KmlGl.STENCIL_TEST)
                            gl.stencilFunc(KmlGl.ALWAYS, 1, 255)
                            gl.stencilOp(KmlGl.KEEP, KmlGl.KEEP, KmlGl.REPLACE)
                            forMesh(0, diagnostic, joining = depthJoinActive)
                            gl.stencilFunc(KmlGl.EQUAL, 0, 255)
                            gl.stencilOp(KmlGl.KEEP, KmlGl.KEEP, KmlGl.KEEP)
                            horizonProgram.bind()
                            horizonProgram.set("probeDepth", if (diagnostic) 1 else 0)
                            horizonProgram.set("probeHorizonPhase", phase)
                            bindVertices(horizonVertices)
                            gl.bindBuffer(KmlGl.ELEMENT_ARRAY_BUFFER, horizonIndices.name)
                            gl.drawElements(KmlGl.TRIANGLES, horizonIndices.count, KmlGl.UNSIGNED_INT, 0)
                            gl.disable(KmlGl.STENCIL_TEST)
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
                            "horizon" to { drawHorizon(it) },
                        )
                        if (supersample) renderers["mesh960"] = { meshWithSky(960, it) }
                        if (route.isNotEmpty()) {
                            val scratch = Buffer(AERIAL_SIZE * AERIAL_SIZE * 4, direct = true)
                            var currentPacked = packed
                            println("GPU-ROUTE morph=$morph cachedFade=$fadeCached depthJoin=$depthJoin")
                            var extras = emptyList<RegionalPage>()
                            fun update(next: PlanetCamera, coverage: RegionalCoverage, weights: Map<LandscapeAddress, Double>): Long {
                                camera = next
                                regions = coverage
                                val resident = regions.pages.map { it.landscape.address }.toSet()
                                rasterRegions = RegionalCoverage(regions.pages + extras.filter { it.landscape.address !in resident })
                                rasterWeights = weights
                                refreshPatches()
                                visible = patches.filter { it.visible }
                                val updated = atlas.update(fields.terrain, rasterRegions.pages)
                                val transfer = transferAtlas(currentPacked, updated, terrainTextures.first(), scratch)
                                currentPacked = updated
                                uniforms(currentPacked)
                                return transfer
                            }
                            val cameras = route.map { it.camera }
                            val ray = renderers.getValue("ray")
                            val mesh = renderers.getValue("horizon")
                            if (extraLimit > 0) {
                                val cached = planCachedCoverage(route)
                                fun cachedUpdate(next: PlanetCamera, active: RegionalCoverage, cachedPages: List<RegionalPage>): Long {
                                    extras = cachedPages
                                    return update(next, active, emptyMap())
                                }
                                if (bakeSize > 0) {
                                    println("GPU-BAKE configuration size=$bakeSize terms=$bakeTerms compact=$compactTerms " +
                                        "grazingGuard=$bakeGrazingGuard slopeGuard=$bakeSlopeGuard")
                                    return replayBakedCoverage(cameras, cached, ray, mesh, ::cachedUpdate) { prepareHeights(currentPacked) }
                                }
                                return replayCachedCoverage(cameras, cached, ray, mesh, ::cachedUpdate)
                            }
                            return replayRoute(cameras, ray, mesh, ::update)
                        }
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
                        drawAndRead("horizon-shifted", { drawHorizon(it, 0.5 / horizonSectors) }, captures)
                        compareSilhouette("horizon-vs-ray", reference, captures.getValue("horizon-depth"))
                        compareSilhouette("horizon-grid-shift", captures.getValue("horizon-depth"), captures.getValue("horizon-shifted-depth"))
                        compareDepth("horizon-grid-shift", captures.getValue("horizon-depth"), captures.getValue("horizon-shifted-depth"))
                        result.putAll(captures)
                    } finally {
                        gl.disableVertexAttribArray(0)
                        gl.useProgram(0)
                        gl.disable(KmlGl.DEPTH_TEST)
                        gl.disable(KmlGl.STENCIL_TEST)
                        gl.bindBuffer(KmlGl.ARRAY_BUFFER, 0)
                        gl.bindBuffer(KmlGl.ELEMENT_ARRAY_BUFFER, 0)
                        gl.activeTexture(KmlGl.TEXTURE0)
                        textures.forEach(gl::deleteTexture)
                        buffers.forEach(gl::deleteBuffer)
                        gl.deleteRenderbuffer(depth)
                        gl.deleteFramebuffer(target)
                        if (bakeTarget != 0) gl.deleteFramebuffer(bakeTarget)
                        bakeProgram?.close()
                        horizonProgram.close()
                    }
                }
            }
        }
        return result
    }

    private fun patch(address: LandscapeAddress, opacity: Double = 1.0): Patch {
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
        return Patch(address, origin, radius, visible, opacity)
    }

    private fun horizonRadius() = (sqrt(2 * PLANET_RADIUS_KM * camera.altitude) +
        sqrt(2 * PLANET_RADIUS_KM * TERRAIN_CEILING_KM)) * 1.08

    private fun transferAtlas(previous: Bitmap32, updated: Bitmap32, texture: Int, scratch: Buffer): Long {
        gl.activeTexture(KmlGl.TEXTURE0)
        gl.bindTexture(KmlGl.TEXTURE_2D, texture)
        var bytes = 0L
        val full = previous !== updated
        if (full) {
            val buffer = Buffer(updated.area * 4, direct = true)
            arraycopy(updated.ints, 0, buffer.asInt32(), 0, updated.area)
            gl.texImage2D(KmlGl.TEXTURE_2D, 0, KmlGl.RGBA, updated.width, updated.height, 0,
                KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, buffer)
            bytes = updated.area * 4L
        }
        atlas.probeTakeUploads { source, x, y, table, tableWidth ->
            if (!full) {
                val pixels = scratch.asInt32()
                arraycopy(source.ints, 0, pixels, 0, source.area)
                gl.texSubImage2D(KmlGl.TEXTURE_2D, 0, x, y, source.width, source.height, KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, scratch)
                if (tableWidth > 0) {
                    arraycopy(updated.ints, table, pixels, 0, tableWidth)
                    gl.texSubImage2D(KmlGl.TEXTURE_2D, 0, table % updated.width, table / updated.width,
                        tableWidth, 1, KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, scratch)
                }
                bytes += (source.area + tableWidth) * 4L
            }
        }
        return bytes
    }

    private fun replayRoute(
        route: List<PlanetCamera>, ray: (Boolean) -> Unit, mesh: (Boolean) -> Unit,
        update: (PlanetCamera, RegionalCoverage, Map<LandscapeAddress, Double>) -> Long
    ): Map<String, Bitmap32> {
        val weights = if (fadeCached) cachedPageWeights(route) else List(route.size) { emptyMap() }
        repeat(5) {
            frame { ray(false) }
            frame { mesh(false) }
        }
        gl.finish()
        val setup = ArrayList<Double>()
        val transferBytes = ArrayList<Long>()
        val rayTimes: List<Double>
        val meshTimes: List<Double>
        GpuTimer(route.size * 2).use { timer ->
            for ((index, pose) in route.withIndex()) {
                val time = measureTime { transferBytes += update(pose, pose.regions, weights[index]) }
                setup += time.inWholeNanoseconds / 1e6
                val order = if (index % 2 == 0) listOf(ray, mesh) else listOf(mesh, ray)
                for ((position, draw) in order.withIndex()) {
                    val query = index * 2 + ((position + index) % 2)
                    timer.begin(query)
                    frame { draw(false) }
                    timer.end()
                }
            }
            gl.flush()
            rayTimes = List(route.size) { timer.milliseconds(it * 2) }
            meshTimes = List(route.size) { timer.milliseconds(it * 2 + 1) }
        }
        fun summary(label: String, values: List<Double>) {
            val sorted = values.sorted()
            println("GPU-ROUTE $label ms p50=${percentile(sorted, 0.50)} p95=${percentile(sorted, 0.95)} max=${sorted.last()}")
        }
        summary("ray", rayTimes)
        summary("raster", meshTimes)
        summary("shared atlas and uniforms CPU submission with queued draws", setup)
        val changed = transferBytes.indices.filter { transferBytes[it] > 0 }
        if (changed.isNotEmpty()) {
            summary("publication shared CPU submission", changed.map(setup::get))
            summary("publication ray", changed.map(rayTimes::get))
            summary("publication raster", changed.map(meshTimes::get))
        }
        println("GPU-ROUTE upload frames=${changed.size} bytes=${transferBytes.sum()} maxFrameBytes=${transferBytes.max()}")
        val idleUploadSubmit = ArrayList<Double>()
        val idleUploadComplete = ArrayList<Double>()
        for (pose in route) {
            gl.finish()
            val start = TimeSource.Monotonic.markNow()
            val bytes = update(pose, pose.regions, emptyMap())
            val submitted = start.elapsedNow().inWholeNanoseconds / 1e6
            if (bytes > 0) {
                gl.finish()
                idleUploadSubmit += submitted
                idleUploadComplete += start.elapsedNow().inWholeNanoseconds / 1e6
            }
        }
        if (idleUploadSubmit.isNotEmpty()) {
            summary("idle publication CPU submission", idleUploadSubmit)
            summary("idle publication synchronized completion", idleUploadComplete)
        }

        val captures = linkedMapOf<String, Bitmap32>()
        val probes = (route.indices.filter { it % 10 == 0 } + route.lastIndex).distinct()
        val checkpointFrames = setOf(probes.first(), probes[probes.size / 2], probes.last())
        val depthErrors = ArrayList<Double>()
        val skylineErrors = ArrayList<Double>()
        var outsideMissing = 0
        var residentMissing = 0
        var extras = 0
        var worstFrame = -1
        var worstError = 0.0
        var worstSkyline = 0
        val referenceSamples = ArrayList<Triple<PlanetCamera, Int, Int>>()
        for (index in probes) {
            val pose = route[index]
            update(pose, pose.regions, weights[index])
            val baseline = readFrame(true, ray).first
            val raster = readFrame(true, mesh).first
            val skyline = silhouette(baseline, raster)
            skylineErrors += skyline.errors
            val discrepancy = skyline.largestDifference
            if (discrepancy != null && discrepancy.second > worstSkyline) {
                worstSkyline = discrepancy.second
                val reference = discrepancy.first
                val baselineTop = firstHit(baseline, reference)
                val rasterTop = firstHit(raster, reference)
                if (baselineTop != null && rasterTop != null) {
                    referenceSamples += Triple(pose, reference, (baselineTop + rasterTop) / 2)
                    println("GPU-ROUTE skyline outlier frame=$index x=$reference rayRow=$baselineTop rasterRow=$rasterTop")
                }
            }
            for (y in 4 until height step 8) for (x in 4 until width step 8) {
                val offset = y * width + x
                val a = depthKm(baseline.ints[offset])
                val b = depthKm(raster.ints[offset])
                if (a == null) {
                    if (b != null) extras++
                    continue
                }
                val point = (camera.eye + camera.ray(x + 0.5, y + 0.5) * a).normalized()
                val local = camera.regions.sample(point)?.weight?.let { it > 0.0 } ?: false
                if (b == null) {
                    if (local) residentMissing++ else outsideMissing++
                } else if (local) {
                    val error = abs(a - b)
                    depthErrors += error
                    if (error > worstError) {
                        worstError = error
                        worstFrame = index
                    }
                }
            }
            if (index in checkpointFrames) {
                captures["$index-ray"] = readFrame(false, ray).first
                captures["$index-raster"] = readFrame(false, mesh).first
            }
        }
        println("GPU-ROUTE depth frames=${probes.size} residentCommon=${depthErrors.size} residentMisses=$residentMissing " +
            "outsideMisses=$outsideMissing meshWhereRaySky=$extras residentErrorKmP95=${percentile(depthErrors.sorted(), 0.95)} " +
            "worstResidentErrorKm=$worstError worstFrame=$worstFrame")
        println("GPU-ROUTE skyline pairedColumns=${skylineErrors.size} rowErrorPixelsP95=${percentile(skylineErrors.sorted(), 0.95)} " +
            "max=${skylineErrors.maxOrNull()}")
        for ((pose, x, y) in referenceSamples.takeLast(3)) {
            val direction = pose.ray(x + 0.5, y + 0.5)
            println("GPU-ROUTE skyline dense5m x=$x y=$y referenceKm=${denseHit(pose, fields, direction, 0.005)}")
        }
        val updateWithoutFade: (PlanetCamera, RegionalCoverage) -> Long = { pose, coverage -> update(pose, coverage, emptyMap()) }
        auditHandoffs(route, ray, mesh, updateWithoutFade)
        if (morph) {
            morphActive = false
            auditHandoffs(route, ray, mesh, updateWithoutFade)
            morphActive = true
        }
        if (fadeCached) {
            auditCachedFade(route, mesh, update, captures)
            if (depthJoin) {
                depthJoinActive = false
                auditCachedFade(route, mesh, update, linkedMapOf())
                depthJoinActive = true
            }
        }
        return captures
    }

    private fun planCachedCoverage(route: List<GpuRouteFrame>): List<List<RegionalPage>> {
        var previous = emptySet<LandscapeAddress>()
        lateinit var plans: List<List<RegionalPage>>
        val elapsed = measureTime {
            plans = route.map { record ->
                camera = record.camera
                val resident = camera.regions.pages.map { it.landscape.address }.toSet()
                val candidates = record.cached.mapNotNull { page ->
                    if (page.landscape.address in resident) null else {
                        val bounds = patch(page.landscape.address)
                        if (bounds.visible) page to bounds else null
                    }
                }
                val scores = HashMap<LandscapeAddress, Int>()
                if (candidates.isNotEmpty()) {
                    for (y in 3..8) for (x in 0..14) {
                        val point = camera.pointAt((x + 0.5) * width / 15, (y + 0.5) * height / 10) ?: continue
                        val address = LandscapeAddress.at(point)
                        scores[address] = (scores[address] ?: 0) + 1
                    }
                }
                val selected = candidates.filter { (page, _) ->
                    extraBounds || page.landscape.address in scores || page.landscape.address in previous
                }.sortedWith(compareByDescending<Pair<RegionalPage, Patch>> { (page, bounds) ->
                    val address = page.landscape.address
                    val stable = if (address in previous) 1.0 else 0.0
                    val angularSize = bounds.size / max(bounds.size, bounds.origin.length())
                    2.0 * (scores[address] ?: 0) + stable + angularSize
                }.thenBy { it.first.landscape.address.index }).take(extraLimit).map { it.first }
                previous = selected.map { it.landscape.address }.toSet()
                selected
            }
        }
        val addresses = plans.map { pages -> pages.map { it.landscape.address }.toSet() }
        var arrivals = 0
        var covered = 0
        for (i in 1 until route.size) {
            val entering = cachedArrivals(route[i - 1].camera, route[i].camera)
            arrivals += entering.size
            covered += entering.count { it in addresses[i - 1] }
            if (entering.any { it.index == 88939 }) println("GPU-CACHE page88939 admission frame=$i early=${addresses[i - 1].any { it.index == 88939 }}")
        }
        println("GPU-CACHE limit=$extraLimit projectedBounds=$extraBounds activatedFrames=${plans.count { it.isNotEmpty() }} maxDrawn=${plans.maxOf { it.size }} " +
            "extraChanges=${addresses.zipWithNext().count { (a, b) -> a != b }} cachedArrivals=$arrivals drawnBeforeArrival=$covered " +
            "plannerMeanMs=${elapsed.inWholeNanoseconds / 1e6 / route.size}")
        return plans
    }

    private fun replayBakedCoverage(
        route: List<PlanetCamera>, cached: List<List<RegionalPage>>, ray: (Boolean) -> Unit, mesh: (Boolean) -> Unit,
        update: (PlanetCamera, RegionalCoverage, List<RegionalPage>) -> Long, prepare: () -> Int
    ): Map<String, Bitmap32> {
        fun statistics(values: List<Double>): String {
            val sorted = values.sorted()
            return "p50=${percentile(sorted, 0.50)} p95=${percentile(sorted, 0.95)} max=${sorted.lastOrNull()}"
        }
        update(route.first(), route.first().regions, emptyList())
        repeat(4) { frame { ray(false) } }
        gl.finish()
        val rayTimes = GpuTimer(route.size).use { timer ->
            for ((i, pose) in route.withIndex()) {
                update(pose, pose.regions, emptyList())
                timer.begin(i)
                frame { ray(false) }
                timer.end()
            }
            gl.flush()
            List(route.size, timer::milliseconds)
        }
        println("GPU-BAKE rayLiveMs ${statistics(rayTimes)}")
        for (enabled in listOf(false, true)) {
            bakeActive = enabled
            bakedPages.clear()
            update(route.first(), route.first().regions, cached.first())
            repeat(4) { frame { mesh(false) } }
            gl.finish()
            val batch = IntArray(route.size)
            val gpuTimes = GpuTimer(route.size * 2).use { timer ->
                for ((i, pose) in route.withIndex()) {
                    update(pose, pose.regions, cached[i])
                    timer.begin(i * 2)
                    batch[i] = prepare()
                    timer.end()
                    timer.begin(i * 2 + 1)
                    frame { mesh(false) }
                    timer.end()
                }
                gl.flush()
                List(route.size) { timer.milliseconds(2 * it) to timer.milliseconds(2 * it + 1) }
            }
            val draws = gpuTimes.map { it.second }
            val prepares = batch.indices.filter { batch[it] > 0 }.map { gpuTimes[it].first }
            val steady = batch.indices.filter { batch[it] == 0 }.map(draws::get)
            val totals = batch.indices.map { i -> draws[i] + if (batch[i] > 0) gpuTimes[i].first else 0.0 }
            println("GPU-BAKE enabled=$enabled drawMs ${statistics(draws)} steadyDrawMs ${statistics(steady)} totalMs ${statistics(totals)}")
            if (prepares.isNotEmpty()) println("GPU-BAKE updates=${prepares.size} pages=${batch.sum()} maxBatch=${batch.max()} " +
                "prepareMs ${statistics(prepares)}")
        }
        val differences = ArrayList<Double>()
        val residentDifferences = ArrayList<Double>()
        val grazingDifferences = ArrayList<Double>()
        data class ErrorSample(val index: Int, val x: Int, val y: Int, val live: Double, val baked: Double, val incidence: Double)
        val largest = ArrayList<ErrorSample>()
        val coverageChanges = IntArray(2)
        val captures = linkedMapOf<String, Bitmap32>()
        for (i in route.indices step 10) {
            val camera = route[i]
            update(camera, camera.regions, cached[i])
            bakeActive = false
            val reference = readFrame(true, mesh).first
            if (i == 130) captures["bake-live"] = readFrame(false, mesh).first
            bakeActive = true
            prepare()
            val baked = readFrame(true, mesh).first
            if (i == 130) captures["bake-prepared"] = readFrame(false, mesh).first
            for (y in 4 until height step 8) for (x in 4 until width step 8) {
                val pixel = y * width + x
                val a = depthKm(reference.ints[pixel])
                val b = depthKm(baked.ints[pixel])
                if (a != null && b != null) {
                    val error = abs(a - b)
                    differences += error
                    val ray = camera.ray(x + 0.5, y + 0.5)
                    val point = (camera.eye + ray * a).normalized()
                    val address = LandscapeAddress.at(point)
                    if (a <= 220.0 && rasterRegions.pages.any { it.landscape.address == address && bakedKey(it) != null }) {
                        val incidence = abs(ray.dot(point))
                        residentDifferences += error
                        if (incidence < 0.12) grazingDifferences += error
                        if (error > if (bakeTerms) 0.02 else 0.25) largest += ErrorSample(i, x, y, a, b, incidence)
                    }
                } else if (a != b) coverageChanges[if (a != null) 0 else 1]++
            }
        }
        println("GPU-BAKE accuracy shared=${differences.size} preparedMisses=${coverageChanges[0]} preparedOnly=${coverageChanges[1]} " +
            "depthKm ${statistics(differences)} over100m=${differences.count { it > 0.1 }}")
        println("GPU-BAKE eligible shared=${residentDifferences.size} depthKm ${statistics(residentDifferences)} " +
            "grazing=${grazingDifferences.size} grazingDepthKm ${statistics(grazingDifferences)}")
        for (sample in largest.sortedByDescending { abs(it.live - it.baked) }.take(3)) {
            val pose = route[sample.index]
            val pages = (pose.regions.pages + cached[sample.index]).distinctBy { it.landscape.address }
            val reference = denseHit(pose, fields, pose.ray(sample.x + 0.5, sample.y + 0.5), 0.005, RegionalCoverage(pages))
            println("GPU-BAKE outlier frame=${sample.index} x=${sample.x} y=${sample.y} incidence=${sample.incidence} " +
                "live=${sample.live} baked=${sample.baked} denseRasterCoverageKm=$reference")
        }
        return captures
    }

    private fun replayCachedCoverage(
        route: List<PlanetCamera>, cached: List<List<RegionalPage>>, ray: (Boolean) -> Unit, mesh: (Boolean) -> Unit,
        update: (PlanetCamera, RegionalCoverage, List<RegionalPage>) -> Long
    ): Map<String, Bitmap32> {
        val captures = linkedMapOf<String, Bitmap32>()
        for (enabled in listOf(false, true)) {
            val label = if (enabled) "extra" else "base"
            var uploaded = 0L
            update(route.first(), route.first().regions, if (enabled) cached.first() else emptyList())
            repeat(4) { frame { mesh(false) } }
            gl.finish()
            val gpuMs = GpuTimer(route.size).use { timer ->
                for ((index, pose) in route.withIndex()) {
                    uploaded += update(pose, pose.regions, if (enabled) cached[index] else emptyList())
                    timer.begin(index)
                    frame { mesh(false) }
                    timer.end()
                }
                gl.flush()
                List(route.size, timer::milliseconds).sorted()
            }
            println("GPU-CACHE $label raster ms p50=${percentile(gpuMs, 0.50)} p95=${percentile(gpuMs, 0.95)} max=${gpuMs.last()} uploadedBytes=$uploaded")
        }

        val baseChanges = ArrayList<Double>()
        val extraAtAdmission = ArrayList<Double>()
        val baseRosterChange = ArrayList<Double>()
        val extraRosterChange = ArrayList<Double>()
        var largestBase = 0.0
        var largestExtra = 0.0
        var baseSkyChanges = 0
        var extraSkyChanges = 0
        var baseRosterSkyChanges = 0
        var extraRosterSkyChanges = 0
        var rayChangedPixels = 0
        val residentIds = route.map { pose -> pose.regions.pages.filter { it.opacity > 0.0 }.map { it.landscape.address }.toSet() }
        val extraIds = cached.map { pages -> pages.map { it.landscape.address }.toSet() }
        val events = (1 until route.size).filter { i -> residentIds[i] != residentIds[i - 1] || extraIds[i] != extraIds[i - 1] }
        for (i in events) {
            val pose = route[i]
            val admitted = cachedArrivals(route[i - 1], pose)
            val fullBefore = residentIds[i - 1] + extraIds[i - 1]
            val fullAfter = residentIds[i] + extraIds[i]
            val roster = (fullBefore - fullAfter) + (fullAfter - fullBefore)
            val baseRoster = (residentIds[i - 1] - residentIds[i]) + (residentIds[i] - residentIds[i - 1])
            if (baseRoster.isEmpty() && roster.isEmpty()) continue
            val beforeCoverage = route[i - 1].regions
            val afterCoverage = pose.regions
            fun capture(coverage: RegionalCoverage, extras: List<RegionalPage>): Bitmap32 {
                update(pose, coverage, extras)
                return readFrame(true, mesh).first
            }
            val extraBefore = capture(beforeCoverage, cached[i - 1])
            val extraAfter = capture(afterCoverage, cached[i])
            val baseBefore = if (baseRoster.isNotEmpty()) capture(beforeCoverage, emptyList()) else null
            val baseAfter = if (baseRoster.isNotEmpty()) capture(afterCoverage, emptyList()) else null
            if (i == events[events.size / 2] || admitted.any { it.index == 88939 }) {
                update(pose, afterCoverage, emptyList())
                val rawRay = readFrame(true, ray).first
                update(pose, afterCoverage, cached[i])
                val cacheRay = readFrame(true, ray).first
                for (pixel in rawRay.ints.indices) if (rawRay.ints[pixel] != cacheRay.ints[pixel]) rayChangedPixels++
            }
            for (y in 2 until height step 4) for (x in 2 until width step 4) {
                val pixel = y * width + x
                val a = depthKm(extraBefore.ints[pixel])
                val b = depthKm(extraAfter.ints[pixel])
                val c = baseBefore?.let { depthKm(it.ints[pixel]) }
                val d = baseAfter?.let { depthKm(it.ints[pixel]) }
                val reference = d ?: b ?: a ?: c ?: continue
                val point = (pose.eye + pose.ray(x + 0.5, y + 0.5) * reference).normalized()
                val address = LandscapeAddress.at(point)
                if (address in admitted) {
                    if (c != null && d != null) {
                        val delta = abs(c - d)
                        baseChanges += delta
                        if (delta > largestBase) {
                            largestBase = delta
                            println("GPU-CACHE base outlier frame=$i x=$x y=$y page=${address.index} before=$c after=$d cachedBefore=$a cachedAfter=$b")
                        }
                    } else if ((c == null) != (d == null)) baseSkyChanges++
                    if (a != null && b != null) extraAtAdmission += abs(a - b)
                    else if ((a == null) != (b == null)) extraSkyChanges++
                }
                if (address in baseRoster) {
                    if (c != null && d != null) baseRosterChange += abs(c - d)
                    else if ((c == null) != (d == null)) baseRosterSkyChanges++
                }
                if (address in roster) {
                    if (a != null && b != null) {
                        val delta = abs(a - b)
                        extraRosterChange += delta
                        if (delta > largestExtra) {
                            largestExtra = delta
                            println("GPU-CACHE full roster outlier frame=$i x=$x y=$y page=${address.index} before=$a after=$b")
                        }
                    } else if ((a == null) != (b == null)) {
                        extraRosterSkyChanges++
                    }
                }
            }
            if (admitted.any { it.index == 88939 }) {
                update(pose, beforeCoverage, emptyList())
                captures["$i-base-before"] = readFrame(false, mesh).first
                update(pose, beforeCoverage, cached[i - 1])
                captures["$i-cache-before"] = readFrame(false, mesh).first
                update(pose, afterCoverage, cached[i])
                captures["$i-cache-after"] = readFrame(false, mesh).first
            }
        }
        println("GPU-CACHE audit events=${events.size} rayChangedPixels=$rayChangedPixels skyChangesAtAdmission=$baseSkyChanges/$extraSkyChanges " +
            "rosterSkyChanges=$baseRosterSkyChanges/$extraRosterSkyChanges")
        val summaries = listOf("baseAdmission" to baseChanges, "cacheAdmission" to extraAtAdmission,
            "baseRasterRoster" to baseRosterChange, "fullRasterRoster" to extraRosterChange)
        for ((name, values) in summaries) {
            val sorted = values.sorted()
            println("GPU-CACHE $name samples=${sorted.size} depthChangeKmP95=${percentile(sorted, 0.95)} max=${sorted.lastOrNull()}")
        }
        return captures
    }

    private fun auditHandoffs(
        route: List<PlanetCamera>, ray: (Boolean) -> Unit, mesh: (Boolean) -> Unit,
        update: (PlanetCamera, RegionalCoverage) -> Long
    ) {
        val arrivals = route.zipWithNext().mapNotNull { (previous, current) ->
            val old = previous.regions.pages.filter { it.opacity > 0.0 }.map { it.landscape.address }.toSet()
            val added = current.regions.pages.filter { it.opacity > 0.0 && it.landscape.address !in old }
            if (added.isEmpty()) null else current to added.map { it.landscape.address }.toSet()
        }
        if (arrivals.isEmpty()) return
        val selected = arrivals.filterIndexed { index, _ -> index % maxOf(1, arrivals.size / 12) == 0 }.take(16)
        var zeroWeightDifferences = 0
        var affected = 0
        var missingPairs = 0
        var largestDifference = 0.0
        var largestSample = ""
        val divergence = ArrayList<Double>()
        for ((pose, added) in selected) {
            val retained = pose.regions.pages.filter { it.landscape.address !in added }
            update(pose, RegionalCoverage(retained))
            val before = readFrame(true, mesh).first
            val rayBefore = readFrame(true, ray).first
            update(pose, RegionalCoverage(pose.regions.pages.map { if (it.landscape.address in added) it.copy(opacity = 0.0) else it }))
            val atZero = readFrame(true, mesh).first
            for (index in before.ints.indices) if (atZero.ints[index] != before.ints[index]) zeroWeightDifferences++
            update(pose, pose.regions)
            val after = readFrame(true, mesh).first
            val rayAfter = readFrame(true, ray).first
            for (y in 2 until height step 4) for (x in 2 until width step 4) {
                val index = y * width + x
                val reference = depthKm(rayAfter.ints[index]) ?: continue
                val point = (pose.eye + pose.ray(x + 0.5, y + 0.5) * reference).normalized()
                val address = LandscapeAddress.at(point)
                if (address !in added) continue
                affected++
                val a = depthKm(before.ints[index])
                val b = depthKm(after.ints[index])
                val c = depthKm(rayBefore.ints[index])
                if (a == null || b == null || c == null) missingPairs++
                else {
                    val delta = abs((b - a) - (reference - c))
                    divergence += delta
                    if (delta > largestDifference) {
                        largestDifference = delta
                        val page = pose.regions.pages.first { it.landscape.address == address }
                        largestSample = "pixel=$x,$y page=${address.index} opacity=${page.opacity} aerial=${page.aerialWeight} " +
                            "rasterBefore=$a rasterAfter=$b rayBefore=$c rayAfter=$reference"
                    }
                }
            }
        }
        println("GPU-ROUTE samePose morph=$morphActive arrivals=${selected.size}/${arrivals.size} zeroWeightDepthPixelDifferences=$zeroWeightDifferences " +
            "affectedSamples=$affected missingDepthPairs=$missingPairs " +
            "transitionDifferenceKmP95=${percentile(divergence.sorted(), 0.95)} max=${divergence.maxOrNull()}")
        if (largestSample.isNotEmpty()) println("GPU-ROUTE arrival outlier morph=$morphActive $largestSample")
    }

    private fun auditCachedFade(
        route: List<PlanetCamera>, mesh: (Boolean) -> Unit,
        update: (PlanetCamera, RegionalCoverage, Map<LandscapeAddress, Double>) -> Long,
        captures: MutableMap<String, Bitmap32>
    ) {
        data class Outlier(val pose: PlanetCamera, val pixel: Int, val added: Set<LandscapeAddress>)
        val arrivals = route.zipWithNext().mapNotNull { (previous, next) ->
            val added = cachedArrivals(previous, next)
            if (added.isEmpty()) null else next to added
        }
        if (arrivals.isEmpty()) return
        val selected = arrivals.filterIndexed { i, _ -> i % maxOf(1, arrivals.size / 8) == 0 }.take(12)
        var entryChanged = 0L
        var visibleSamples = 0
        var immediateMisses = 0
        var fadeMisses = 0
        var largestFade = 0.0
        var largestSample = ""
        var outlier: Outlier? = null
        val immediate = ArrayList<Double>()
        val fade = ArrayList<Double>()
        for ((pose, added) in selected) {
            val retained = RegionalCoverage(pose.regions.pages.filter { it.landscape.address !in added })
            update(pose, retained, emptyMap())
            val absent = readFrame(true, mesh).first
            update(pose, pose.regions, emptyMap())
            val present = readFrame(true, mesh).first
            val pixels = ArrayList<Int>()
            for (y in 2 until height step 4) for (x in 2 until width step 4) {
                val pixel = y * width + x
                val hit = depthKm(present.ints[pixel]) ?: continue
                val point = (pose.eye + pose.ray(x + 0.5, y + 0.5) * hit).normalized()
                if (LandscapeAddress.at(point) !in added) continue
                pixels += pixel
                val prior = depthKm(absent.ints[pixel])
                if (prior == null) immediateMisses++ else immediate += abs(prior - hit)
            }
            visibleSamples += pixels.size
            var previous = absent
            val largestPerPixel = DoubleArray(pixels.size)
            val changedVisibility = BooleanArray(pixels.size)
            for (frame in 0..cachedFadeFrames) {
                val opacity = fadeWeight(frame)
                update(pose, pose.regions, added.associateWith { opacity })
                val image = readFrame(true, mesh).first
                if (frame == 0) for (pixel in previous.ints.indices) {
                    if (image.ints[pixel] != previous.ints[pixel]) entryChanged++
                }
                for ((index, pixel) in pixels.withIndex()) {
                    val a = depthKm(previous.ints[pixel])
                    val b = depthKm(image.ints[pixel])
                    if ((a == null) != (b == null)) changedVisibility[index] = true
                    if (a != null && b != null) {
                        val change = abs(a - b)
                        largestPerPixel[index] = maxOf(largestPerPixel[index], change)
                        if (change > largestFade) {
                            largestFade = change
                            largestSample = "step=$frame opacity=$opacity x=${pixel % width} y=${pixel / width} before=$a after=$b pages=$added"
                            outlier = Outlier(pose, pixel, added)
                        }
                    }
                }
                if (frame == cachedFadeFrames) check(image.ints.contentEquals(present.ints))
                previous = image
            }
            for (index in pixels.indices) {
                if (changedVisibility[index]) fadeMisses++ else fade += largestPerPixel[index]
            }
        }
        println("GPU-ROUTE cached depthJoin=$depthJoinActive arrivals=${selected.size}/${arrivals.size} sampledPixels=$visibleSamples " +
            "rasterEntryChangedPixels=$entryChanged immediateVisibilityChanges=$immediateMisses fadeVisibilityChanges=$fadeMisses " +
            "immediateDepthChangeKmP95=${percentile(immediate.sorted(), 0.95)} max=${immediate.maxOrNull()} " +
            "fadeLargestStepKmP95=${percentile(fade.sorted(), 0.95)} max=$largestFade")
        if (largestSample.isNotEmpty()) println("GPU-ROUTE cached fade outlier depthJoin=$depthJoinActive $largestSample")
        outlier?.let { event ->
            val (pose, pixel, added) = event
            val depths = List(cachedFadeFrames + 1) { frame ->
                val alpha = fadeWeight(frame)
                update(pose, pose.regions, added.associateWith { alpha })
                if (frame == 0 || frame == cachedFadeFrames - 1 || frame == cachedFadeFrames) {
                    captures["cached-step-$frame"] = readFrame(false, mesh).first
                }
                depthKm(readFrame(true, mesh).first.ints[pixel])
            }
            val direction = pose.ray(pixel % width + 0.5, pixel / width + 0.5)
            val reference = denseHit(pose, fields, direction, 0.005)
            println("GPU-ROUTE cached fade outlier depthJoin=$depthJoinActive stepsKm=$depths dense5mKm=$reference")
        }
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
        gl.renderbufferStorage(KmlGl.RENDERBUFFER, GL_DEPTH24_STENCIL8, width, height)
        gl.framebufferRenderbuffer(KmlGl.FRAMEBUFFER, KmlGl.DEPTH_ATTACHMENT, KmlGl.RENDERBUFFER, depth)
        gl.framebufferRenderbuffer(KmlGl.FRAMEBUFFER, KmlGl.STENCIL_ATTACHMENT, KmlGl.RENDERBUFFER, depth)
        check(gl.checkFramebufferStatus(KmlGl.FRAMEBUFFER) == KmlGl.FRAMEBUFFER_COMPLETE)
    }

    private fun createBakeTarget(framebuffer: Int): Int {
        gl.activeTexture(KmlGl.TEXTURE0 + 3)
        val output = texture()
        val cols = bakeSize * REGION_ATLAS_COLUMNS
        val rows = bakeSize * (capacity / REGION_ATLAS_COLUMNS)
        val floatTerms = bakeTerms && !compactTerms
        val format = if (floatTerms) GL_RGBA32F else GL_RGBA16
        val dataType = if (floatTerms) KmlGl.FLOAT else KmlGl.UNSIGNED_SHORT
        gl.texImage2D(KmlGl.TEXTURE_2D, 0, format, cols, rows, 0, KmlGl.RGBA, dataType, null)
        if (bakeTerms) {
            gl.texParameteri(KmlGl.TEXTURE_2D, KmlGl.TEXTURE_MIN_FILTER, KmlGl.NEAREST)
            gl.texParameteri(KmlGl.TEXTURE_2D, KmlGl.TEXTURE_MAG_FILTER, KmlGl.NEAREST)
        }
        gl.bindFramebuffer(KmlGl.FRAMEBUFFER, framebuffer)
        gl.framebufferTexture2D(KmlGl.FRAMEBUFFER, KmlGl.COLOR_ATTACHMENT0, KmlGl.TEXTURE_2D, output, 0)
        check(gl.checkFramebufferStatus(KmlGl.FRAMEBUFFER) == KmlGl.FRAMEBUFFER_COMPLETE)
        gl.activeTexture(KmlGl.TEXTURE0)
        println("GPU-BAKE atlas=${cols}x$rows format=${if (floatTerms) "RGBA32F" else "RGBA16"} " +
            "bytes=${cols * rows * if (floatTerms) 16L else 8L}")
        return output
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

    private fun uploadVertices(columns: Int, rows: Int = columns): Int {
        val buffer = Buffer(columns * rows * 8, direct = true).asFloat32()
        for (y in 0 until rows) for (x in 0 until columns) {
            val offset = (y * columns + x) * 2
            buffer[offset] = x.toFloat() / (columns - 1)
            buffer[offset + 1] = y.toFloat() / (rows - 1)
        }
        return uploadBuffer(KmlGl.ARRAY_BUFFER, buffer.buffer, columns * rows * 8)
    }

    private fun uploadIndices(steps: Int) = uploadIndices(steps, steps, gridSize, (gridSize - 1) / steps)

    private fun uploadIndices(columns: Int, rows: Int, pitch: Int, stride: Int): IndexBuffer {
        val count = columns * rows * 6
        val buffer = Buffer(count * 4, direct = true).asInt32()
        var offset = 0
        for (y in 0 until rows) for (x in 0 until columns) {
            val first = y * stride * pitch + x * stride
            val second = first + stride
            val third = first + stride * pitch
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

    private fun setScene(program: TerrainProgram, packed: Bitmap32, raster: Boolean) = with(program) {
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
            regions.maxPositiveResidual)
        val channels = fields.channels
        set("detailInfo", channels.bitmap.width.toDouble(), channels.bitmap.height.toDouble(), channels.noiseTop.toDouble(),
            if ((if (raster) rasterRegions else regions).pages.any {
                    (if (raster) rasterOpacity(it) else it.opacity) > 0.0 && it.aerialWeight > 0.0
                }) 1.0 else 0.0)
        set("probeClip", 2 * camera.focal / width, 2 * camera.focal / height, (far + near) / (far - near),
            -2 * far * near / (far - near))
        for (i in 0 until capacity) {
            val page = atlas.page(i)
            val opacity = when {
                page == null -> 0.0
                raster -> rasterOpacity(page)
                extraLimit == 0 || regions.pages.any { it.landscape === page.landscape } -> page.opacity
                else -> 0.0
            }
            set("regionPage$i", page?.landscape?.address?.index?.toDouble() ?: -1.0, opacity,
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
        gl.disable(KmlGl.STENCIL_TEST)
        gl.stencilMask(255)
        gl.depthMask(true)
        gl.clearColor(0f, 0f, 0f, 0f)
        gl.clearStencil(0)
        gl.clear(KmlGl.COLOR_BUFFER_BIT or KmlGl.DEPTH_BUFFER_BIT or KmlGl.STENCIL_BUFFER_BIT)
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
        val (image, time) = readFrame(false, draw)
        println("GPU-MESH $name separateReadbackMs=$time")
        captures[name] = image
        captures["$name-depth"] = readFrame(true, draw).first
    }

    private fun readFrame(diagnostic: Boolean, draw: (Boolean) -> Unit): Pair<Bitmap32, Double> {
        frame { draw(diagnostic) }
        gl.finish()
        val pixels = Buffer(width * height * 4, direct = true)
        val elapsed = measureTime { gl.readPixels(0, 0, width, height, KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, pixels) }
        val bits = pixels.asInt32()
        val bitmap = Bitmap32(width, height, premultiplied = false).apply {
            for (y in 0 until height) arraycopy(bits, (height - 1 - y) * width, ints, y * width, width)
        }
        return bitmap to elapsed.inWholeNanoseconds / 1e6
    }

    private fun compareDepth(label: String, ray: Bitmap32, mesh: Bitmap32) {
        val common = ArrayList<Double>()
        val grazing = ArrayList<Double>()
        val outside = ArrayList<Double>()
        val outsideGrazing = ArrayList<Double>()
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
                if (b == null) outsideMissing++ else {
                    outside += abs(a - b)
                    if (abs(direction.dot(point)) < 0.12) outsideGrazing += abs(a - b)
                }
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
            "p95=${percentile(error, 0.95)} max=${error.lastOrNull()} outsideP95Km=${percentile(outside.sorted(), 0.95)} " +
            "outsideGrazingP95Km=${percentile(outsideGrazing.sorted(), 0.95)}")
    }
}

private fun cachedArrivals(previous: PlanetCamera, next: PlanetCamera): Set<LandscapeAddress> {
    val old = previous.regions.pages.filter { it.opacity > 0.0 }.map { it.landscape.address }.toSet()
    return next.regions.pages.filter { it.opacity == 1.0 && it.landscape.address !in old }
        .map { it.landscape.address }.toSet()
}

private fun cachedPageWeights(route: List<PlanetCamera>): List<Map<LandscapeAddress, Double>> {
    val started = HashMap<LandscapeAddress, Int>()
    return route.mapIndexed { frame, pose ->
        val active = pose.regions.pages.filter { it.opacity > 0.0 }.map { it.landscape.address }.toSet()
        started.entries.removeAll { (address, at) -> address !in active || frame - at >= cachedFadeFrames }
        if (frame > 0) for (address in cachedArrivals(route[frame - 1], pose)) started[address] = frame
        started.mapValues { (_, at) -> fadeWeight(frame - at) }
    }
}

private fun fadeWeight(frame: Int) = smoothRange(0.0, cachedFadeFrames.toDouble(), frame.toDouble())

private fun horizonResolution(name: String, default: Int): Int = (System.getenv(name)?.toInt() ?: default).also {
    require(it in 16..2048) { "$name must be between 16 and 2048" }
}

private fun firstHit(bitmap: Bitmap32, x: Int): Int? = (0 until bitmap.height).firstOrNull { y ->
    depthKm(bitmap.ints[y * bitmap.width + x]) != null
}

private data class Silhouette(val errors: List<Double>, val unmatched: Int, val largestDifference: Pair<Int, Int>?)

private fun silhouette(reference: Bitmap32, candidate: Bitmap32): Silhouette {
    var unmatched = 0
    var largestDifference: Pair<Int, Int>? = null
    val errors = ArrayList<Double>()
    for (x in 0 until reference.width) {
        val a = firstHit(reference, x)
        val b = firstHit(candidate, x)
        if (a != null && b != null) {
            val error = abs(a - b)
            errors += error.toDouble()
            if (error > (largestDifference?.second ?: 0)) largestDifference = x to error
        } else if (a != b) unmatched++
    }
    return Silhouette(errors, unmatched, largestDifference)
}

private fun compareSilhouette(label: String, reference: Bitmap32, candidate: Bitmap32) {
    val (errors, unmatched) = silhouette(reference, candidate)
    val sorted = errors.sorted()
    println("GPU-MESH $label skyline pairedColumns=${sorted.size} unmatchedColumns=$unmatched " +
        "rowErrorPixels p95=${percentile(sorted, 0.95)} max=${sorted.lastOrNull()}")
}

private fun depthKm(pixel: Int): Double? {
    val code = ((pixel and 255) shl 16) or ((pixel ushr 8 and 255) shl 8) or (pixel ushr 16 and 255)
    return if (code == 0xFFFFFF) null else code * 0.01
}

private fun compareMeshToDense(
    camera: PlanetCamera, fields: PhysicalGlobeFields, ray: Bitmap32, mesh: Bitmap32, method: String, outside: Boolean = false
) {
    data class Candidate(val x: Int, val y: Int, val ray: Double?, val mesh: Double?, val discrepancy: Double)
    val worst = ArrayList<Candidate>()
    val eligible = camera.regions.pages.map { it.landscape.address }.toSet()
    for (y in 2 until ray.height step 4) for (x in 2 until ray.width step 4) {
        val address = y * ray.width + x
        val a = depthKm(ray.ints[address])
        val b = depthKm(mesh.ints[address])
        val reference = a ?: b ?: continue
        val direction = camera.ray(x + 0.5, y + 0.5)
        val resident = LandscapeAddress.at((camera.eye + direction * reference).normalized()) in eligible
        if (resident == outside) continue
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

private fun meshVertex(source: String, morph: Boolean, baked: Boolean, guard: Boolean, slopeGuard: Boolean,
    terms: Boolean, compact: Boolean) =
    source.substringBefore("float heightAlong") + "\n" +
    (if (morph) "$horizonGeometry\n$horizonMorph\n" else "") +
    (if (terms) sampleBakedTerms(source, compact) else if (baked) "$sampleBakedHeight\n" else "") + """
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
        ${if (terms) termDisplacement else if (baked) bakeDisplacement(guard, slopeGuard) else ""}
        float h = 0.0;
        ${if (baked) "if (bakeWeight < 1.0)" else ""} {
            h = terrainAt(direction, length(relative)).x;
            h = terrainAt(direction, length(relative + direction * h)).x;
        }
        ${if (baked) "if (bakeWeight > 0.0) h = mix(h, preparedHeight, bakeWeight);" else ""}
        ${if (morph) "if (probeMorph != 0 && probeOrigin.w < 1.0) h = mix(horizonHeight(direction, relative, h), h, probeOrigin.w);" else ""}
        probeRelative = relative + direction * h;
        float z = dot(probeRelative, look.xyz);
        gl_Position = vec4(dot(probeRelative, right.xyz) * probeClip.x,
            dot(probeRelative, up.xyz) * probeClip.y, z * probeClip.z + probeClip.w, z);
    }
""".trimIndent()

private fun bakeDisplacement(guard: Boolean, slopeGuard: Boolean): String = """
    float range = length(relative);
    float bakeWeight = probeBakedSlot < 0.0 ? 0.0 : 1.0 - smoothstep(200.0, 220.0, range);
    float preparedHeight = 0.0;
    if (bakeWeight > 0.0) {
        preparedHeight = sampledHeight(a_Grid, relative, direction);
        ${if (guard) """
            vec3 surface = relative + direction * preparedHeight;
            float incidence = abs(dot(surface, direction)) / max(length(surface), 0.001);
            float guard = smoothstep(0.16, 0.22, incidence);
            ${if (slopeGuard) """
                if (guard < 1.0) {
                    vec3 along = surface - direction * dot(surface, direction);
                    vec2 step = vec2(dot(along, probeU.xyz), dot(along, probeV.xyz));
                    step *= 1.0 / (max(max(abs(step.x), abs(step.y)), 0.001) * (probeBakeLayout.x - 1.0));
                    float before = bakedAt(clamp(a_Grid - step, 0.0, 1.0), length(surface));
                    float after = bakedAt(clamp(a_Grid + step, 0.0, 1.0), length(surface));
                    vec3 move = probeU.xyz * step.x + probeV.xyz * step.y;
                    vec3 tangent = move - direction * dot(move, direction);
                    float stepKm = max(R * probeFace.w * length(tangent) / magnitude, 0.001);
                    float slope = max(abs(before - preparedHeight), abs(after - preparedHeight)) / stepKm;
                    guard = mix(1.0, guard, smoothstep(0.025, max(0.05, incidence * 0.45), slope));
                }
            """.trimIndent() else ""}
            bakeWeight *= guard;
        """.trimIndent() else ""}
    }
""".trimIndent()

private val bakeVertex = """
    attribute vec2 a_Grid;
    varying vec2 v_Tex;
    void main() {
        v_Tex = a_Grid;
        gl_Position = vec4(2.0 * a_Grid - 1.0, 0.0, 1.0);
    }
""".trimIndent()

private fun bakeFragment(source: String) = source.substringBefore("float heightAlong") + "\n" + """
    uniform vec4 probeU, probeV, probeFace;
    uniform float probeBakeSize;
    void main() {
        vec2 uv = floor(v_Tex * probeBakeSize) / (probeBakeSize - 1.0);
        vec3 anchor = probeFace.xyz + probeU.xyz * (probeU.w + 0.5 * probeFace.w)
            + probeV.xyz * (probeV.w + 0.5 * probeFace.w);
        vec2 delta = (uv - 0.5) * probeFace.w;
        vec3 q = anchor + (probeU.xyz * delta.x + probeV.xyz * delta.y);
        vec3 p = q / length(q);
        gl_FragColor = vec4(terrainAt(p, 10.0).x, terrainAt(p, 31.0).x,
            terrainAt(p, 76.0).x, terrainAt(p, 220.0).x) / 32.7675;
    }
""".trimIndent()

private fun noiseTermSpan(): String {
    // The relief profile lies in [-1.472, 1.808], so ±2 times amplitude covers each term.
    val span = listOf(terrainBands.take(3).sumOf { it.amplitude }) + terrainBands.drop(3).map { it.amplitude }
    return "vec4(${span.joinToString { (it * 4.0).toString() }})"
}

private val termsFragment = """
    varying vec4 v_Terms;
    void main() { gl_FragColor = v_Terms; }
""".trimIndent()

private fun termsVertex(source: String, compact: Boolean): String {
    check(terrainBands.size == 6)
    val terms = terrainBands.mapIndexed { index, band ->
        "float t$index = reliefProfile(terrainNoise((basis + warp * 24.0) * ${band.frequency} + offset)) * ${band.amplitude};"
    }.joinToString("\n")
    return source.substringBefore("float heightAlong") + "\n" + """
        attribute vec2 a_Grid;
        uniform vec4 probeU, probeV, probeFace;
        uniform float probeBakeSize;
        varying vec4 v_Terms;
        void main() {
            vec3 anchor = probeFace.xyz + probeU.xyz * (probeU.w + 0.5 * probeFace.w)
                + probeV.xyz * (probeV.w + 0.5 * probeFace.w);
            vec2 uv = (a_Grid - 0.5) * probeFace.w;
            vec3 delta = probeU.xyz * uv.x + probeV.xyz * uv.y;
            vec3 q = anchor + delta;
            vec3 p = q / length(q);
            vec3 metric = p * R;
            vec3 offset = phase * vec3(1.0, 0.63, -0.47);
            vec3 basis = vec3(metric.x + 0.41 * metric.y, metric.y * 0.81 - 0.27 * metric.z, metric.z * 1.22);
            vec3 warp = terrainNoise(metric * 0.014 + offset);
            $terms
            vec4 terms = vec4((t0 + t1) + t2, t3, t4, t5);
            v_Terms = ${if (compact) "terms / ${noiseTermSpan()} + 0.5" else "terms"};
            vec2 target = (a_Grid * (probeBakeSize - 1.0) + 0.5) / probeBakeSize;
            gl_Position = vec4(target * 2.0 - 1.0, 0.0, 1.0);
            gl_PointSize = 1.0;
        }
    """.trimIndent()
}

private fun sampleBakedTerms(source: String, compact: Boolean): String {
    val declaration = "vec4 terrainAt(vec3 p, float distance) {"
    val body = source.substringAfter(declaration).substringBefore("float heightAlong")
    val start = body.indexOf("    float detail = 0.0;")
    val end = body.indexOf("    detail *= amount;")
    check(start >= 0 && end > start)
    val strength = body.substring(body.indexOf("    float amount ="), body.indexOf("    if (distance <", start))
    check(terrainBands.take(3).all { it.fadesFrom >= 255.0 })
    val sum = terrainBands.drop(3).zip("yzw".toList()).joinToString("\n") { (band, channel) ->
        "detail += terms.$channel * (1.0 - smoothstep(${band.fadesFrom}, ${band.fadesBy}, distance));"
    }
    return """
        uniform sampler2D probeBaked;
        uniform vec4 probeBakeLayout;
        uniform float probeBakedSlot;
        vec4 sampledTerms(vec2 uv) {
            vec2 tile = vec2(mod(probeBakedSlot, probeBakeLayout.y), floor(probeBakedSlot / probeBakeLayout.y));
            vec2 pixel = tile * probeBakeLayout.x + 0.5 + uv * (probeBakeLayout.x - 1.0);
            vec4 terms = texture2D(probeBaked, pixel / (probeBakeLayout.x * probeBakeLayout.yz));
            return ${if (compact) "(terms - 0.5) * ${noiseTermSpan()}" else "terms"};
        }
        vec4 terrainWithTerms(vec3 p, float distance, vec4 terms) {
        ${body.substring(0, start)}
        $strength
        float detail = terms.x;
        $sum
        ${body.substring(end)}
    """.trimIndent() + "\n"
}

private val termDisplacement = """
    float range = length(relative);
    float bakeWeight = probeBakedSlot >= 0.0 && range < 220.0 ? 1.0 : 0.0;
    float preparedHeight = 0.0;
    if (bakeWeight > 0.0) {
        vec4 terms = sampledTerms(a_Grid);
        float h = terrainWithTerms(direction, range, terms).x;
        float refinedRange = length(relative + direction * h);
        if (refinedRange < 255.0) preparedHeight = terrainWithTerms(direction, refinedRange, terms).x;
        else bakeWeight = 0.0;
    }
""".trimIndent()

private val sampleBakedHeight = """
    uniform sampler2D probeBaked;
    uniform vec4 probeBakeLayout;
    uniform float probeBakedSlot;
    float interpolateHeight(vec4 h, float distance) {
        if (distance < 31.0) return mix(h.x, h.y, smoothstep(11.0, 31.0, distance));
        if (distance < 76.0) return mix(h.y, h.z, (smoothstep(14.0, 76.0, distance) - smoothstep(14.0, 76.0, 31.0))
            / (1.0 - smoothstep(14.0, 76.0, 31.0)));
        return mix(h.z, h.w, clamp((distance - 76.0) / 144.0, 0.0, 1.0));
    }
    vec4 bakedSamples(vec2 uv) {
        vec2 tile = vec2(mod(probeBakedSlot, probeBakeLayout.y), floor(probeBakedSlot / probeBakeLayout.y));
        vec2 pixel = tile * probeBakeLayout.x + 0.5 + uv * (probeBakeLayout.x - 1.0);
        return texture2D(probeBaked, pixel / (probeBakeLayout.x * probeBakeLayout.yz)) * 32.7675;
    }
    float bakedAt(vec2 uv, float distance) {
        return interpolateHeight(bakedSamples(uv), distance);
    }
    float sampledHeight(vec2 uv, vec3 relative, vec3 direction) {
        vec4 heights = bakedSamples(uv);
        float h = interpolateHeight(heights, length(relative));
        return interpolateHeight(heights, length(relative + direction * h));
    }
""".trimIndent()

private val horizonGeometry = """
    uniform vec4 probeHorizonRight, probeHorizonUp, probeHorizonGrid;
    uniform float probeHorizonPhase;
    vec3 capVertex(vec2 uv) {
        float azimuth = fract(uv.x + probeHorizonPhase) * 6.28318530718;
        float fraction = uv.y;
        float theta = probeHorizonRight.w * fraction * (0.16 + 0.84 * fraction);
        vec3 tangent = cos(azimuth) * probeHorizonRight.xyz + sin(azimuth) * probeHorizonUp.xyz;
        vec3 direction = zenith.xyz * cos(theta) + tangent * sin(theta);
        float halfSin = sin(0.5 * theta);
        vec3 relative = tangent * (R * sin(theta)) - zenith.xyz * (altitude + 2.0 * R * halfSin * halfSin);
        float h = terrainAt(direction, length(relative)).x;
        return relative + direction * h;
    }
""".trimIndent()

private val horizonMorph = """
    uniform int probeMorph;
    float horizonHeight(vec3 direction, vec3 relative, float fallback) {
        vec2 tangent = vec2(dot(direction, probeHorizonRight.xyz), dot(direction, probeHorizonUp.xyz));
        float arc = atan(length(tangent), dot(direction, zenith.xyz));
        float mapped = arc / probeHorizonRight.w;
        if (mapped <= 0.0 || mapped >= 1.0) return fallback;
        float radius = (sqrt(0.0256 + 3.36 * mapped) - 0.16) / 1.68;
        float azimuth = fract(atan(tangent.y, tangent.x) / 6.28318530718 - probeHorizonPhase);
        vec2 node = vec2(azimuth, radius) * probeHorizonGrid.xy;
        vec2 base = floor(node);
        vec2 fraction = fract(node);
        vec2 scale = 1.0 / probeHorizonGrid.xy;
        vec3 a = capVertex((base + vec2(1.0, 0.0)) * scale);
        vec3 b = capVertex((base + vec2(0.0, 1.0)) * scale);
        float corner = step(1.0, fraction.x + fraction.y);
        vec3 c = capVertex((base + vec2(corner)) * scale);
        vec3 plane = cross(b - a, c - a);
        float denominator = dot(plane, direction);
        if (abs(denominator) < 0.000001) return fallback;
        return dot(plane, a - relative) / denominator;
    }
""".trimIndent()

private fun horizonVertex(source: String) = source.substringBefore("float heightAlong") + "\n$horizonGeometry\n" + """
    attribute vec2 a_Grid;
    uniform vec4 probeClip;
    varying vec3 probeRelative;
    void main() {
        v_Tex = a_Grid;
        probeRelative = capVertex(a_Grid);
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
            float code = distance < 0.0 ? 16777215.0 : clamp(floor(distance * 100.0 + 0.5), 0.0, 16777214.0);
            vec3 bytes = vec3(floor(code / 65536.0), floor(mod(code, 65536.0) / 256.0), mod(code, 256.0));
            gl_FragColor = vec4(bytes / 255.0, 1.0);
            return;
        }
        float stop = atmosphere.y;
    """.trimIndent())
}
