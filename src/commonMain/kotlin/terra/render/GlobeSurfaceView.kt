package terra.render

import korlibs.graphics.AGTextureUnits
import korlibs.graphics.AGTextureUnitInfo
import korlibs.graphics.DefaultShaders.v_Tex
import korlibs.graphics.shader.*
import korlibs.image.bitmap.Bitmap32
import korlibs.korge.render.RenderContext
import korlibs.korge.view.ShadedView
import korlibs.korge.view.xy
import korlibs.math.geom.Size
import korlibs.math.geom.Vector4F
import terra.world.IcosphereSurface
import terra.world.Vector3
import kotlin.math.PI

/** Draws the sphere directly at framebuffer resolution. The texture contains no camera-dependent pixels. */
internal class GlobeSurfaceView(private val surface: IcosphereSurface) : ShadedView(GLOBE_PROGRAM) {
    private var atlas: Bitmap32? = null
    private var camera = GlobeProjection(0.0, 0.0)
    private var viewport: GlobeViewport? = null
    private val savedTextures = AGTextureUnits()
    private var edges = emptyList<Vector3>()

    fun present(bitmap: Bitmap32) {
        atlas = bitmap
        invalidateRender()
    }

    fun point(camera: GlobeProjection, viewport: GlobeViewport, selection: Int?) {
        this.camera = camera
        this.viewport = viewport
        edges = selection?.let(surface::selectionEdges).orEmpty()
        val width = minOf(viewport.viewWidth, 2.11 * viewport.radius)
        val height = minOf(viewport.viewHeight, 2.11 * viewport.radius)
        unscaledSize = Size(width, height)
        xy((viewport.viewWidth - width) / 2, (viewport.viewHeight - height) / 2)
        invalidateRender()
    }

    override fun renderInternal(ctx: RenderContext) {
        val bitmap = atlas ?: return
        val view = viewport ?: return
        if (!visible) return
        ctx.flush()
        savedTextures.copyFrom(ctx.textureUnits, AtlasSampler)
        ctx.textureUnits.set(AtlasSampler, ctx.getTex(bitmap).base, AGTextureUnitInfo(linear = true))
        ctx[GlobeUniforms].push {
            fun vector(uniform: TypedUniform<Vector4F>, p: Vector3, w: Double = 0.0) {
                it.set(uniform, p.x.toFloat(), p.y.toFloat(), p.z.toFloat(), w.toFloat())
            }
            vector(GlobeUniforms.right, camera.right, unscaledSize.width / view.radius)
            vector(GlobeUniforms.up, camera.up, unscaledSize.height / view.radius)
            vector(GlobeUniforms.forward, camera.forward)
            val zero = Vector3(0.0, 0.0, 0.0)
            vector(GlobeUniforms.edgeA, edges.getOrElse(0) { zero }, if (edges.isEmpty()) 0.0 else 1.0)
            vector(GlobeUniforms.edgeB, edges.getOrElse(1) { zero })
            vector(GlobeUniforms.edgeC, edges.getOrElse(2) { zero })
            it.set(GlobeUniforms.atlasSize, bitmap.width.toFloat(), bitmap.height.toFloat(),
                0f, (0.85 / view.radius).toFloat())
        }
        super.renderInternal(ctx)
        ctx.flush()
        ctx.textureUnits.copyFrom(savedTextures, AtlasSampler)
        savedTextures.set(AtlasSampler, null)
    }
}

private val AtlasSampler = Sampler("u_PlanetAtlas", 0, SamplerVarType.Sampler2D)

private object GlobeUniforms : UniformBlock(fixedLocation = 5) {
    val right by vec4()
    val up by vec4()
    val forward by vec4()
    val edgeA by vec4()
    val edgeB by vec4()
    val edgeC by vec4()
    val atlasSize by vec4()
}

private val GLOBE_PROGRAM = ShadedView.buildShader("Terra globe") {
    val uniforms = GlobeUniforms
    val disk = createTemp(VarType.Float2)
    val radial = createTemp(VarType.Float1)
    val depth = createTemp(VarType.Float1)
    val point = createTemp(VarType.Float3)
    val map = createTemp(VarType.Float2)
    val color = createTemp(VarType.Float3)
    val alpha = createTemp(VarType.Float1)
    val limbWidth = createTemp(VarType.Float1)
    SET(disk, (v_Tex - vec2(0.5f.lit)) * vec2(uniforms.right.w, uniforms.up.w))
    SET(radial, length(disk))
    SET(limbWidth, max(fwidth(radial) * 0.70f.lit, 0.0001f.lit))
    IF(radial gt (1f.lit + limbWidth)) { DISCARD() }
    SET(depth, sqrt(max(1f.lit - dot(disk, disk), 0f.lit)))
    SET(point, normalize(uniforms.right["xyz"] * disk.x - uniforms.up["xyz"] * disk.y + uniforms.forward["xyz"] * depth))
    // The guard columns give the same bilinear footprint on both sides of the longitude seam.
    SET(map, vec2(
        (1.5f.lit + (atan(point.y, point.x) * (0.5 / PI).toFloat().lit + 0.5f.lit) *
            (uniforms.atlasSize.x - 2f.lit)) / uniforms.atlasSize.x,
        0.5f.lit - asin(clamp(point.z, (-1f).lit, 1f.lit)) * (1 / PI).toFloat().lit
    ))
    SET(alpha, 1f.lit - smoothstep(1f.lit - limbWidth, 1f.lit + limbWidth, radial))
    SET(color, texture2D(AtlasSampler, vec2(map.x,
        (0.5f.lit + map.y * (uniforms.atlasSize.y - 1f.lit)) / uniforms.atlasSize.y))["rgb"])
    IF(uniforms.edgeA.w gt 0.5f.lit) {
        val edge = min(dot(uniforms.edgeA["xyz"], point),
            min(dot(uniforms.edgeB["xyz"], point), dot(uniforms.edgeC["xyz"], point)))
        val stroke = clamp(fwidth(edge) * 0.9f.lit, uniforms.atlasSize.w, 0.018f.lit)
        SET(color, mix(color, vec3(1f.lit, 0.88f.lit, 0.60f.lit),
            1f.lit - smoothstep(stroke * 0.3f.lit, stroke * 1.4f.lit, abs(edge))))
    }
    SET(out, vec4(color * alpha, alpha))
}
