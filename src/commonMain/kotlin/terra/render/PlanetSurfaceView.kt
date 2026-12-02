package terra.render

import korlibs.graphics.AGTextureUnitInfo
import korlibs.graphics.AGTextureUnits
import korlibs.graphics.DefaultShaders.v_Tex
import korlibs.graphics.annotation.KoragExperimental
import korlibs.graphics.shader.*
import korlibs.image.bitmap.Bitmap32
import korlibs.korge.render.RenderContext
import korlibs.korge.view.ShadedView
import korlibs.math.geom.Matrix
import korlibs.math.geom.Size
import korlibs.math.geom.Vector4F
import terra.world.IcosphereSurface
import terra.world.Vector3
import kotlin.math.sqrt

internal class PlanetSurfaceView(private val surface: IcosphereSurface) : ShadedView(PLANET_PROGRAM) {
    private lateinit var fields: PhysicalGlobeFields
    private lateinit var camera: PlanetCamera
    private var region: RegionalLandscape? = null
    private var refinement = 0.0
    private var clouds = false
    private var sun = Vector3(1.0, 0.0, 0.0)
    private var edges = emptyList<Vector3>()
    private var selection: Int? = null
    private var pixelScale = 1.0
    private var preview = false
    private var magnification = 1.0
    private val savedTextures = AGTextureUnits()

    fun present(
        fields: PhysicalGlobeFields, camera: PlanetCamera, selectedTile: Int?, clouds: Boolean, sun: Vector3?,
        pixelsPerUnit: Double = 1.0, interacting: Boolean = false,
        region: RegionalLandscape? = null, refinement: Double = 0.0
    ) {
        this.fields = fields
        this.camera = camera
        this.region = region
        this.refinement = refinement
        this.clouds = clouds
        pixelScale = pixelsPerUnit
        preview = interacting
        magnification = camera.focal / PlanetCamera.focalLength(camera.width, camera.height)
        val landformLight = maxOf(smoothRange(0.30, 0.86, camera.tilt), smoothRange(1.12, 2.30, magnification))
        val ahead = camera.zenith.cross(camera.right)
        this.sun = sun ?: (camera.zenith * (0.71 - 0.36 * landformLight) +
            ahead * 0.43 - camera.right * (0.54 + 0.23 * landformLight)).normalized()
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
        val budget = if (preview) 560_000.0 - 215_000.0 * near
            else 1_250_000.0 - 585_000.0 * near - 340_000.0 * zoomedOrbit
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
            ctx.textureUnits.set(sampler, ctx.getTex(texture).base, AGTextureUnitInfo(linear = true))
        }
        val region = region
        val terrain = region?.texture ?: fields.terrain
        bind(TerrainSampler, terrain)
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
            val projection = region?.projection
            vector(PlanetUniforms.regionCentre, projection?.forward ?: camera.zenith, if (region == null) 0.0 else refinement)
            vector(PlanetUniforms.regionEast, projection?.right ?: camera.right, terrain.height.toDouble())
            vector(PlanetUniforms.regionNorth, projection?.up ?: camera.up)
            val zero = Vector3(0.0, 0.0, 0.0)
            vector(PlanetUniforms.edgeA, edges.getOrElse(0) { zero }, if (edges.isEmpty()) 0.0 else 1.0)
            vector(PlanetUniforms.edgeB, edges.getOrElse(1) { zero })
            vector(PlanetUniforms.edgeC, edges.getOrElse(2) { zero })
            it.set(PlanetUniforms.detailInfo, channels.bitmap.width.toFloat(), channels.bitmap.height.toFloat(),
                channels.noiseTop.toFloat(), 0f)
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
    val regionCentre by vec4()
    val regionEast by vec4()
    val regionNorth by vec4()
}

// The pinned KorGE generator does not resolve nested GLSL function dependencies.
@OptIn(KoragExperimental::class)
private val PLANET_PROGRAM = ShadedView.buildShader("Terra perspective planet") {
    // KorGE uses the shader metadata to bind these textures and uniforms.
    SET(out, texture2D(TerrainSampler, v_Tex) + texture2D(AppearanceSampler, v_Tex) + texture2D(DetailSampler, v_Tex) +
        PlanetUniforms.right + PlanetUniforms.up + PlanetUniforms.look + PlanetUniforms.zenith +
        PlanetUniforms.sun + PlanetUniforms.edgeA + PlanetUniforms.edgeB + PlanetUniforms.edgeC + PlanetUniforms.textureInfo + PlanetUniforms.detailInfo +
        PlanetUniforms.regionCentre + PlanetUniforms.regionEast + PlanetUniforms.regionNorth)
}.let { it.copy(fragment = FragmentShader(mapOf("GLSL" to planetFragment()), it.fragment.stm)) }
