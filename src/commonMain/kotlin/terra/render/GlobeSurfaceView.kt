package terra.render

import korlibs.graphics.AGTextureUnits
import korlibs.graphics.AGTextureUnitInfo
import korlibs.graphics.DefaultShaders.v_Tex
import korlibs.graphics.shader.*
import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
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
    private var physical = true
    private var cloudOpacity = 0.0
    private var sunlight: Vector3? = null
    private val savedTextures = AGTextureUnits()
    private var edges = emptyList<Vector3>()

    fun present(bitmap: Bitmap32, physical: Boolean) {
        atlas = bitmap
        this.physical = physical
        invalidateRender()
    }

    fun point(camera: GlobeProjection, viewport: GlobeViewport, selection: Int?, clouds: Boolean, sun: Vector3?) {
        this.camera = camera
        this.viewport = viewport
        cloudOpacity = if (clouds) 1.0 else 0.0
        sunlight = sun
        edges = selection?.let { tile ->
            val centre = surface.unitPosition(tile)
            List(3) { edge ->
                val normal = surface.edgeVertex(tile, edge)
                    .cross(surface.edgeVertex(tile, (edge + 1) % 3)).normalized()
                if (normal.dot(centre) >= 0.0) normal else normal * -1.0
            }
        }.orEmpty()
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
            vector(GlobeUniforms.forward, camera.forward, cloudOpacity)
            val zero = Vector3(0.0, 0.0, 0.0)
            vector(GlobeUniforms.sun, sunlight ?: zero, if (sunlight == null) 0.0 else 1.0)
            vector(GlobeUniforms.edgeA, edges.getOrElse(0) { zero }, if (edges.isEmpty()) 0.0 else 1.0)
            vector(GlobeUniforms.edgeB, edges.getOrElse(1) { zero })
            vector(GlobeUniforms.edgeC, edges.getOrElse(2) { zero })
            it.set(GlobeUniforms.atlasSize, bitmap.width.toFloat(), bitmap.height.toFloat(),
                if (physical) 1f else 0f, (0.85 / view.radius).toFloat())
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
    val sun by vec4()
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
    val material = createTemp(VarType.Float4)
    val color = createTemp(VarType.Float3)
    val alpha = createTemp(VarType.Float1)
    val limbWidth = createTemp(VarType.Float1)
    val physical = uniforms.atlasSize.z
    fun pigment(color: RGBA) = vec3(color.rf.lit, color.gf.lit, color.bf.lit)
    val air = vec3(0.32f.lit, 0.56f.lit, 0.75f.lit)
    SET(disk, (v_Tex - vec2(0.5f.lit)) * vec2(uniforms.right.w, uniforms.up.w))
    SET(radial, length(disk))
    SET(limbWidth, max(fwidth(radial) * 0.70f.lit, 0.0001f.lit))
    IF(radial gt (1.044f.lit + limbWidth)) { DISCARD() }
    SET(depth, sqrt(max(1f.lit - dot(disk, disk), 0f.lit)))
    SET(point, normalize(uniforms.right["xyz"] * disk.x - uniforms.up["xyz"] * disk.y + uniforms.forward["xyz"] * depth))
    // The guard columns give the same bilinear footprint on both sides of the longitude seam.
    SET(map, vec2(
        (1.5f.lit + (atan(point.y, point.x) * (0.5 / PI).toFloat().lit + 0.5f.lit) *
            (uniforms.atlasSize.x - 2f.lit)) / uniforms.atlasSize.x,
        0.5f.lit - asin(clamp(point.z, (-1f).lit, 1f.lit)) * (1 / PI).toFloat().lit
    ))
    SET(alpha, 1f.lit - smoothstep(1f.lit - limbWidth, 1f.lit + limbWidth, radial))
    fun band(index: Float): Operand {
        val rows = uniforms.atlasSize.y / (1f.lit + 2f.lit * physical)
        return texture2D(AtlasSampler, vec2(map.x,
            (index.lit * rows + 0.5f.lit + map.y * (rows - 1f.lit)) / uniforms.atlasSize.y))
    }
    SET(material, band(0f))
    SET(color, material["rgb"])
    IF(physical gt 0.5f.lit) {
        val terrain = createTemp(VarType.Float3)
        val weather = createTemp(VarType.Float4)
        val elevation = createTemp(VarType.Float1)
        val coast = createTemp(VarType.Float1)
        val lake = createTemp(VarType.Float1)
        val ocean = createTemp(VarType.Float3)
        val skyOpacity = createTemp(VarType.Float1)
        val daylight = createTemp(VarType.Float1)
        SET(terrain, band(1f)["rgb"])
        SET(weather, band(2f))
        // Both bytes are filtered as ordinary channels. Their weighted sum remains linear in height.
        SET(elevation, (dot(terrain["rg"], vec2(65280f.lit, 255f.lit)) - 32768f.lit) * 0.5f.lit)
        val coastWidth = clamp(fwidth(elevation) * 0.60f.lit, 1.0f.lit, 220f.lit)
        SET(coast, smoothstep(0f.lit - coastWidth, coastWidth, elevation))
        SET(lake, smoothstep(0.37f.lit, 0.46f.lit, terrain.b))
        SET(ocean, mix(pigment(LandscapeColors.deep),
            pigment(LandscapeColors.shelf), exp(min(elevation, 0f.lit) / 425f.lit)))
        SET(ocean, mix(ocean, vec3(0.72f.lit, 0.83f.lit, 0.89f.lit), weather.b * 0.92f.lit))
        val regional = 1f.lit - smoothstep(0.0009f.lit, 0.0022f.lit, uniforms.atlasSize.w)
        val river = smoothstep(0.44f.lit, 0.84f.lit, max(material.a, weather.g * regional))
        val detail = (weather.a - (128f / 255f).lit) *
            (1f.lit - smoothstep(0.00042f.lit, 0.0013f.lit, uniforms.atlasSize.w))
        SET(color, color * (1f.lit + 0.26f.lit * detail))
        SET(color, mix(color, pigment(LandscapeColors.river), river * 0.57f.lit))
        SET(color, mix(ocean, mix(color, pigment(LandscapeColors.lake), lake), coast))
        // A view-relative atlas light keeps the globe readable during accelerated geological evolution.
        val atlasLight = 0.88f.lit + 0.12f.lit * depth + 0.075f.lit * (disk.y * (-1f).lit - disk.x)
        val sunDot = dot(uniforms.sun["xyz"], point)
        SET(daylight, mix(atlasLight, 0.18f.lit + 0.82f.lit * smoothstep((-0.13f).lit, 0.55f.lit, sunDot), uniforms.sun.w))
        SET(color, color * daylight)
        val haze = pow(1f.lit - depth, 3f.lit) * (0.19f.lit + 0.15f.lit * (1f.lit - coast))
        SET(color, mix(color, air * min(daylight + 0.23f.lit, 1f.lit), haze))
        val cloud = smoothstep(0.37f.lit, 0.93f.lit, weather.r) * uniforms.forward.w
        SET(color, mix(color, vec3(0.84f.lit, 0.90f.lit, 0.93f.lit) * daylight, cloud * 0.57f.lit))
        SET(skyOpacity, exp(max(radial - 1f.lit, 0f.lit) * (-110f).lit) *
            (1f.lit - smoothstep(1.012f.lit, 1.044f.lit, radial)) * 0.35f.lit * max(daylight, 0.32f.lit))
        SET(out, vec4(air * skyOpacity * (1f.lit - alpha), skyOpacity * (1f.lit - alpha)))
    } ELSE {
        SET(out, vec4(0f.lit))
    }
    IF(uniforms.edgeA.w gt 0.5f.lit) {
        val edge = min(dot(uniforms.edgeA["xyz"], point),
            min(dot(uniforms.edgeB["xyz"], point), dot(uniforms.edgeC["xyz"], point)))
        val stroke = clamp(fwidth(edge) * 0.9f.lit, uniforms.atlasSize.w, 0.018f.lit)
        SET(color, mix(color, vec3(1f.lit, 0.88f.lit, 0.60f.lit),
            1f.lit - smoothstep(stroke * 0.3f.lit, stroke * 1.4f.lit, abs(edge))))
    }
    SET(out, out + vec4(color * alpha, alpha))
}
