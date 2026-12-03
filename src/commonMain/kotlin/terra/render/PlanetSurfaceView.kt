package terra.render

import korlibs.graphics.AG
import korlibs.graphics.AGTexture
import korlibs.graphics.AGTextureTargetKind
import korlibs.graphics.AGTextureUnitInfo
import korlibs.graphics.AGTextureUnits
import korlibs.graphics.DefaultShaders.v_Tex
import korlibs.graphics.annotation.KoragExperimental
import korlibs.graphics.gl.AGOpengl
import korlibs.graphics.shader.*
import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import korlibs.kgl.KmlGl
import korlibs.kgl.getIntegerv
import korlibs.korge.render.RenderContext
import korlibs.korge.view.ShadedView
import korlibs.math.geom.Matrix
import korlibs.math.geom.Size
import korlibs.math.geom.Vector4F
import korlibs.memory.Buffer
import korlibs.memory.arraycopy
import korlibs.memory.asInt32
import terra.world.IcosphereSurface
import terra.world.Vector3
import kotlin.math.sqrt

internal class PlanetSurfaceView(private val surface: IcosphereSurface) : ShadedView(PLANET_PROGRAM) {
    private lateinit var fields: PhysicalGlobeFields
    private lateinit var camera: PlanetCamera
    private lateinit var terrainTexture: Bitmap32
    private val atlas = RegionalTerrainAtlas()
    private var clouds = false
    private var sun = Vector3(1.0, 0.0, 0.0)
    private var edges = emptyList<Vector3>()
    private var selection: Int? = null
    private var pixelScale = 1.0
    private var magnification = 1.0
    private val savedTextures = AGTextureUnits()

    fun present(
        fields: PhysicalGlobeFields, camera: PlanetCamera, selectedTile: Int?, clouds: Boolean, sun: Vector3?,
        pixelsPerUnit: Double = 1.0
    ) {
        val regional = camera.regions.pages.any { it.opacity > 0.0 }
        terrainTexture = atlas.update(fields.terrain, camera.regions.pages)
        program = if (regional) REGIONAL_PLANET_PROGRAM else PLANET_PROGRAM
        this.fields = fields
        this.camera = camera
        this.clouds = clouds
        pixelScale = pixelsPerUnit
        magnification = camera.focal / PlanetCamera.focalLength(camera.width, camera.height)
        this.sun = sun ?: (camera.zenith * 0.55 + camera.projection.up * 0.43 -
            camera.projection.right * 0.67).normalized()
        if (selectedTile != selection) {
            selection = selectedTile
            edges = selectedTile?.let(surface::selectionEdges).orEmpty()
        }
        unscaledSize = Size(camera.width, camera.height)
        invalidateRender()
    }

    override fun renderInternal(ctx: RenderContext) {
        if (!visible || !::camera.isInitialized) return
        val near = 1 - smoothRange(60.0, 210.0, camera.altitude)
        val zoomedOrbit = smoothRange(1.12, 2.30, magnification)
        val budget = 1_250_000.0 - 585_000.0 * near - 340_000.0 * zoomedOrbit
        val resolution = sqrt(budget / (camera.width * camera.height))
        if (resolution >= pixelScale * 0.98) {
            drawPlanet(ctx, pixelScale)
            return
        }
        val w = (camera.width * resolution).toInt().coerceAtLeast(1)
        val h = (camera.height * resolution).toInt().coerceAtLeast(1)
        ctx.renderToTexture(w, h, render = {
            // Convert global coordinates to the view's local origin before scaling to texture pixels.
            val toTexture = globalMatrixInv * Matrix.IDENTITY.scaled(w / camera.width, h / camera.height)
            ctx.useBatcher { batch -> batch.setViewMatrixTemp(toTexture) { drawPlanet(ctx, resolution) } }
        }, hasStencil = false) { texture ->
            ctx.useBatcher { batch ->
                batch.drawQuad(texture, width = camera.width.toFloat(), height = camera.height.toFloat(), m = globalMatrix)
            }
        }
    }

    private fun drawPlanet(ctx: RenderContext, scale: Double) {
        ctx.flush()
        fun bind(sampler: Sampler, texture: Bitmap32) {
            savedTextures.copyFrom(ctx.textureUnits, sampler)
            var base = ctx.getTex(texture).base
            if (sampler == TerrainSampler && atlas.upload(ctx.ag, texture, base)) base = ctx.getTex(texture).base
            ctx.textureUnits.set(sampler, base, AGTextureUnitInfo(linear = true))
        }
        bind(TerrainSampler, terrainTexture)
        bind(AppearanceSampler, fields.appearance)
        val channels = fields.channels
        bind(DetailSampler, channels.bitmap)
        ctx[PlanetUniforms].push {
            fun vector(uniform: TypedUniform<Vector4F>, p: Vector3, w: Double = 0.0) =
                it.set(uniform, p.x.toFloat(), p.y.toFloat(), p.z.toFloat(), w.toFloat())
            vector(PlanetUniforms.right, camera.right, camera.width / camera.focal)
            vector(PlanetUniforms.up, camera.up, camera.height / camera.focal)
            vector(PlanetUniforms.look, camera.look, if (clouds) 1.0 else 0.0)
            vector(PlanetUniforms.zenith, camera.zenith, camera.altitude)
            vector(PlanetUniforms.sun, this@PlanetSurfaceView.sun)
            val zero = Vector3(0.0, 0.0, 0.0)
            for ((slot, uniform) in PlanetUniforms.regionPages.withIndex()) {
                val page = atlas.page(slot)
                it.set(uniform, page?.landscape?.address?.index?.toFloat() ?: -1f,
                    page?.opacity?.toFloat() ?: 0f, page?.aerialWeight?.toFloat() ?: 0f,
                    if (page?.landscape?.lakeIds?.isNotEmpty() == true) 1f else 0f)
            }
            it.set(PlanetUniforms.terrainSize, terrainTexture.width.toFloat(), terrainTexture.height.toFloat(),
                fields.appearance.height.toFloat(), camera.regions.maxPositiveResidual.toFloat())
            vector(PlanetUniforms.edgeA, edges.getOrElse(0) { zero }, if (edges.isEmpty()) 0.0 else 1.0)
            vector(PlanetUniforms.edgeB, edges.getOrElse(1) { zero })
            vector(PlanetUniforms.edgeC, edges.getOrElse(2) { zero })
            it.set(PlanetUniforms.detailInfo, channels.bitmap.width.toFloat(), channels.bitmap.height.toFloat(),
                channels.noiseTop.toFloat(), if (camera.aerialDetail) 1f else 0f)
            it.set(PlanetUniforms.textureInfo, fields.terrain.width.toFloat(), fields.terrain.height.toFloat(),
                fields.phase.toFloat(), (1.0 / (camera.focal * scale)).toFloat())
        }
        super.renderInternal(ctx)
        ctx.flush()
        for (sampler in listOf(TerrainSampler, AppearanceSampler, DetailSampler)) {
            ctx.textureUnits.copyFrom(savedTextures, sampler)
            savedTextures.set(sampler, null)
        }
    }
}

/** Keeps a live page in the same texture location across neighboring publications. */
private class RegionalTerrainAtlas {
    private data class PageUpload(val bitmap: Bitmap32, val x: Int, val y: Int, val table: Int, val tableWidth: Int)
    private var global: Bitmap32? = null
    private var texture: Bitmap32? = null
    private val slots = arrayOfNulls<RegionalPage>(REGION_ATLAS_CAPACITY)
    private val pending = arrayOfNulls<PageUpload>(REGION_ATLAS_CAPACITY * 2)
    private val uploadBuffer by lazy { Buffer(AERIAL_SIZE * AERIAL_SIZE * 4) }

    fun page(slot: Int) = slots[slot]

    fun update(base: Bitmap32, pages: List<RegionalPage>): Bitmap32 {
        if (pages.none { it.opacity > 0.0 }) {
            if (pages.isEmpty()) {
                global = null
                texture = null
                slots.fill(null)
                pending.fill(null)
            }
            return base
        }
        if (global !== base) {
            global = base
            slots.fill(null)
            pending.fill(null)
            val rows = REGION_ATLAS_CAPACITY / REGION_ATLAS_COLUMNS
            texture = Bitmap32(maxOf(base.width, AERIAL_SIZE * REGION_ATLAS_COLUMNS),
                base.height + (REGIONAL_SIZE + AERIAL_SIZE) * rows + 2, premultiplied = true)
            copyTerrain(base, checkNotNull(texture), 0, 0)
        }
        val packed = checkNotNull(texture)
        fun write(page: RegionalLandscape, slot: Int, aerial: Boolean = false) {
            val size = if (aerial) AERIAL_SIZE else REGIONAL_SIZE
            val plane = if (aerial) REGION_ATLAS_CAPACITY / REGION_ATLAS_COLUMNS * REGIONAL_SIZE else 0
            val x = slot % REGION_ATLAS_COLUMNS * size
            val y = base.height + plane + slot / REGION_ATLAS_COLUMNS * size
            copyTerrain(page.texture, packed, x, y)
            val table = (packed.height - if (aerial) 1 else 2) * packed.width + slot * LAKES_PER_PAGE
            for ((i, id) in page.lakeIds.withIndex()) {
                packed.ints[table + i] = RGBA(id ushr 16, (id ushr 8) and 255, id and 255, 255).value
            }
            val index = slot + if (aerial) REGION_ATLAS_CAPACITY else 0
            pending[index] = PageUpload(page.texture, x, y, table, page.lakeIds.size)
        }
        for (slot in slots.indices) {
            val old = slots[slot] ?: continue
            val current = pages.firstOrNull { it.landscape === old.landscape }
            slots[slot] = current
            val aerial = current?.aerial
            if (aerial != null && aerial !== old.aerial) write(aerial, slot, aerial = true)
        }
        for (page in pages) {
            if (slots.any { it?.landscape === page.landscape }) continue
            val slot = slots.indexOfFirst { it == null }
            check(slot >= 0)
            slots[slot] = page
            write(page.landscape, slot)
            page.aerial?.let { write(it, slot, aerial = true) }
        }
        return packed
    }

    /** Returns whether the texture manager needs to observe a new bitmap version. */
    fun upload(ag: AG, bitmap: Bitmap32, target: AGTexture?): Boolean {
        if (bitmap !== texture || pending.all { it == null }) return false
        var versionChanged = true
        if (ag is AGOpengl && target != null) {
            val gl = ag.gl
            val previous = gl.getIntegerv(KmlGl.TEXTURE_BINDING_2D)
            try {
                // KorGE uploads the coherent CPU copy on first use or when recreating the context.
                // Subsequent page publications update only their rectangles.
                ag.textureBind(target, AGTextureTargetKind.TEXTURE_2D)
                for (page in pending) {
                    if (page == null) continue
                    val source = page.bitmap
                    arraycopy(source.ints, 0, uploadBuffer.asInt32(), 0, source.area)
                    gl.texSubImage2D(KmlGl.TEXTURE_2D, 0, page.x, page.y, source.width, source.height,
                        KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, uploadBuffer)
                    if (page.tableWidth > 0) {
                        arraycopy(bitmap.ints, page.table, uploadBuffer.asInt32(), 0, page.tableWidth)
                        gl.texSubImage2D(KmlGl.TEXTURE_2D, 0, page.table % bitmap.width, page.table / bitmap.width,
                            page.tableWidth, 1, KmlGl.RGBA, KmlGl.UNSIGNED_BYTE, uploadBuffer)
                    }
                }
                versionChanged = false
            } catch (_: NotImplementedError) {
                // Backends without subregion uploads use the regular bitmap update path.
            } finally {
                gl.bindTexture(KmlGl.TEXTURE_2D, previous)
            }
        }
        if (versionChanged) bitmap.unlock()
        pending.fill(null)
        return versionChanged
    }

    private fun copyTerrain(source: Bitmap32, destination: Bitmap32, x: Int, y: Int) {
        for (row in 0 until source.height) {
            val start = row * source.width
            source.ints.copyInto(destination.ints, (y + row) * destination.width + x, start, start + source.width)
        }
    }
}

internal fun IcosphereSurface.selectionEdges(tile: Int): List<Vector3> {
    val centre = unitPosition(tile)
    return List(3) { edge ->
        val normal = edgeVertex(tile, edge).cross(edgeVertex(tile, (edge + 1) % 3)).normalized()
        if (normal.dot(centre) >= 0.0) normal else normal * -1.0
    }
}

private val TerrainSampler = Sampler("u_PlanetTerrain", 0, SamplerVarType.Sampler2D)
private val AppearanceSampler = Sampler("u_PlanetAppearance", 1, SamplerVarType.Sampler2D)
private val DetailSampler = Sampler("u_PlanetDetail", 2, SamplerVarType.Sampler2D)
private object PlanetUniforms : UniformBlock(fixedLocation = 5) {
    val right by vec4()
    val up by vec4()
    val look by vec4()
    val zenith by vec4()
    val sun by vec4()
    val edgeA by vec4()
    val edgeB by vec4()
    val edgeC by vec4()
    val textureInfo by vec4()
    val detailInfo by vec4()
    val regionPage0 by vec4()
    val regionPage1 by vec4()
    val regionPage2 by vec4()
    val regionPage3 by vec4()
    val regionPage4 by vec4()
    val regionPage5 by vec4()
    val regionPage6 by vec4()
    val regionPage7 by vec4()
    val regionPage8 by vec4()
    val regionPages = listOf(regionPage0, regionPage1, regionPage2, regionPage3, regionPage4, regionPage5,
        regionPage6, regionPage7, regionPage8)
    val terrainSize by vec4()
}

private val PLANET_PROGRAM = buildPlanetProgram(regionalDetail = false)
private val REGIONAL_PLANET_PROGRAM = buildPlanetProgram(regionalDetail = true)

// The pinned KorGE generator does not resolve nested GLSL function dependencies.
@OptIn(KoragExperimental::class)
private fun buildPlanetProgram(regionalDetail: Boolean) = ShadedView.buildShader(
    if (regionalDetail) "Terra regional planet" else "Terra perspective planet"
) {
    // KorGE uses the shader metadata to bind these textures and uniforms.
    var inputs = texture2D(TerrainSampler, v_Tex) + texture2D(AppearanceSampler, v_Tex) + texture2D(DetailSampler, v_Tex) +
        PlanetUniforms.right + PlanetUniforms.up + PlanetUniforms.look + PlanetUniforms.zenith +
        PlanetUniforms.sun + PlanetUniforms.edgeA + PlanetUniforms.edgeB + PlanetUniforms.edgeC + PlanetUniforms.textureInfo +
        PlanetUniforms.detailInfo + PlanetUniforms.terrainSize
    if (regionalDetail) for (uniform in PlanetUniforms.regionPages) inputs += uniform
    SET(out, inputs)
}.let { it.copy(fragment = FragmentShader(mapOf("GLSL" to planetFragment(regionalDetail)), it.fragment.stm)) }
