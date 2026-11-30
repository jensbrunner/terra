package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import terra.climate.EnvironmentSnapshot
import terra.hydrology.SurfaceWaterSnapshot
import terra.simulation.WorldPresentationSnapshot
import terra.world.CubedSphereSurface
import terra.world.SphericalSurface
import terra.world.TerrainGenerationSettings
import terra.world.TerrainNoise
import terra.world.Vector3
import kotlin.math.PI
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.ln1p
import kotlin.math.sin
import kotlin.math.sqrt

/** CPU globe raster. Camera projection and tile stencils are shared across map layers. */
internal class GlobeRaster(private val surface: SphericalSurface) {
    private val landscape = LandscapePalette(surface)
    private val colors = IntArray(surface.tileCount)
    private val air = Colors["#76b3d3"]
    private val rivers = LandscapeColors.river.value
    private val terrainGrain = TerrainNoise(TerrainGenerationSettings())
    private val grid = Colors["#d3e5ed"].value
    private val reticle = Colors["#ffe5a3"].value
    private val reticleShadow = Colors["#192a39"].value
    private var size = 0
    private var primary = IntArray(0)
    private var stencil = IntArray(0)
    private var fraction = ByteArray(0)
    private var shade = ByteArray(0)
    private var grain = ByteArray(0)
    private var haze = ByteArray(0)
    private var outside = IntArray(0)
    private var projectedFor: GlobeProjection? = null
    lateinit var bitmap: Bitmap32
        private set
    val radiusPixels get() = size / 2.0 / 1.055
    private val center get() = size / 2.0 - 0.5

    fun resize(resolution: Int) {
        if (size == resolution) return
        size = resolution
        bitmap = Bitmap32(size, size, premultiplied = true)
        primary = IntArray(size * size)
        stencil = IntArray(size * size * 4)
        fraction = ByteArray(size * size * 2)
        shade = ByteArray(size * size)
        grain = ByteArray(size * size)
        haze = ByteArray(size * size)
        outside = IntArray(size * size)
        projectedFor = null
    }

    fun draw(
        camera: GlobeProjection, presentation: WorldPresentationSnapshot, showElevation: Boolean,
        overlays: Set<ClimateLayer>, selectedTile: Int?, graticule: Boolean, zoom: Double
    ) {
        if (projectedFor !== camera) prepareProjection(camera)
        val weather = presentation.weather
        val water = presentation.drainage
        val world = presentation.world
        landscape.update(world, weather, water)
        landscape.shade(camera.light, colors, world, showElevation)
        val tints = if (!showElevation) ClimateLayer.entries
            .filter { it != ClimateLayer.WIND && it in overlays }
            .map { OverlayTint(it, weather, surface.tileCount) } else emptyList()
        bitmap.lock {
            for (pixel in primary.indices) {
                val tile = primary[pixel]
                if (tile < 0) {
                    bitmap.ints[pixel] = outside[pixel]
                    continue
                }
                val corner = pixel * 4
                val a = stencil[corner]
                val b = stencil[corner + 1]
                val c = stencil[corner + 2]
                val d = stencil[corner + 3]
                val u = fraction[pixel * 2].toInt() and 255
                val v = fraction[pixel * 2 + 1].toInt() and 255
                val base = if (showElevation) sampleColor(colors, a, b, c, d, u, v)
                    else landscapeColor(a, b, c, d, u, v)
                val detail = if (!showElevation && !landscape.isWater(tile)) grain[pixel].toInt() else 0
                var color = scaleColor(base, ((shade[pixel].toInt() and 255) + detail).coerceIn(0, 255))
                for (i in tints.indices) {
                    val tint = tints[i]
                    val strength = tint.opacity(a, b, c, d, u, v)
                    if (strength > 0) color = blend(color, sampleColor(tint.colors, a, b, c, d, u, v), strength)
                }
                color = blend(color, air.value, haze[pixel].toInt() and 255)
                bitmap.ints[pixel] = color
            }
            if (!showElevation) drawRivers(camera, water, weather, overlays, zoom)
            if (graticule) drawGraticule(camera)
            if (!showElevation && ClimateLayer.WIND in overlays) drawWind(camera, weather)
            selectedTile?.let { drawSelection(camera, it) }
        }
    }

    private fun prepareProjection(camera: GlobeProjection) {
        val cube = surface as? CubedSphereSurface
        val radius = radiusPixels
        val cx = camera.right.x; val cy = camera.right.y
        val ux = camera.up.x; val uy = camera.up.y; val uz = camera.up.z
        val fx = camera.forward.x; val fy = camera.forward.y; val fz = camera.forward.z
        for (row in 0 until size) for (column in 0 until size) {
            val pixel = row * size + column
            val x = (column - center) / radius
            val y = (center - row) / radius
            val radial = x * x + y * y
            if (radial > 1) {
                primary[pixel] = -1
                val halo = (1 - (sqrt(radial) - 1) / 0.052).coerceIn(0.0, 1.0)
                val opacity = (59 * halo * halo).toInt()
                outside[pixel] = (scaleColor(air.value, opacity) and 0x00ffffff) or (opacity shl 24)
                continue
            }
            val depth = sqrt(1 - radial)
            val wx = x * cx + y * ux + depth * fx
            val wy = x * cy + y * uy + depth * fy
            val wz = y * uz + depth * fz
            primary[pixel] = if (cube != null) cube.rasterSample(wx, wy, wz, stencil, fraction, pixel) else {
                val tile = surface.tileAtVector(wx, wy, wz)
                stencil.fill(tile, pixel * 4, pixel * 4 + 4)
                tile
            }
            shade[pixel] = ((0.68 + 0.32 * camera.diffuse(x, y, depth)) * 255).toInt().toByte()
            grain[pixel] = (terrainGrain.valueNoise3(wx * 178, wy * 178, wz * 178, 731) * 16).toInt().toByte()
            val limb = 1 - depth
            haze[pixel] = (79 * limb * limb * limb * limb).toInt().toByte()
        }
        projectedFor = camera
    }

    private fun landscapeColor(a: Int, b: Int, c: Int, d: Int, u: Int, v: Int): Int {
        val wa = landscape.isWater(a)
        val wb = landscape.isWater(b)
        val wc = landscape.isWater(c)
        val wd = landscape.isWater(d)
        if (wa == wb && wa == wc && wa == wd) return sampleColor(colors, a, b, c, d, u, v)

        // Interpolate each side independently so a narrow shoreline separates land from the shelf.
        val top = 255 - v
        val left = 255 - u
        val topLeft = left * top
        val topRight = u * top
        val bottomLeft = left * v
        val bottomRight = u * v
        val waterWeight = (if (wa) topLeft else 0) + (if (wb) topRight else 0) +
            (if (wc) bottomLeft else 0) + (if (wd) bottomRight else 0)
        val waterMix = ((waterWeight - 28_000) * 255 / 9_000).coerceIn(0, 255)
        val ground = if (waterMix == 255) 0 else weightedColor(a, b, c, d,
            if (wa) 0 else topLeft, if (wb) 0 else topRight, if (wc) 0 else bottomLeft, if (wd) 0 else bottomRight)
        val water = if (waterMix == 0) 0 else weightedColor(a, b, c, d,
            if (wa) topLeft else 0, if (wb) topRight else 0, if (wc) bottomLeft else 0, if (wd) bottomRight else 0)
        return blend(ground, water, waterMix)
    }

    private fun weightedColor(a: Int, b: Int, c: Int, d: Int, wa: Int, wb: Int, wc: Int, wd: Int): Int {
        val first = RGBA(colors[a]); val second = RGBA(colors[b]); val third = RGBA(colors[c]); val last = RGBA(colors[d])
        val total = wa + wb + wc + wd
        return RGBA(
            (first.r * wa + second.r * wb + third.r * wc + last.r * wd) / total,
            (first.g * wa + second.g * wb + third.g * wc + last.g * wd) / total,
            (first.b * wa + second.b * wb + third.b * wc + last.b * wd) / total
        ).value
    }

    private fun drawRivers(camera: GlobeProjection, water: SurfaceWaterSnapshot, weather: EnvironmentSnapshot,
                           overlays: Set<ClimateLayer>, zoom: Double) {
        val areaScale = surface.tileCount.toDouble()
        val maxLinkDistanceSquared = 40 * PI / areaScale
        val dark = ClimateLayer.DAY_NIGHT in overlays
        val opacity = if (overlays.any { weatherLegend(it) != null }) 93 else 173
        for (tile in 0 until water.tileCount) {
            if (!water.isStreamSurfaceTile(tile) || water.isVirtualSpillSurfaceTile(tile)) continue
            val next = water.downstreamSurfaceTile(tile)
            if (next < 0) continue
            val start = landscape.positions[tile]
            val end = landscape.positions[next]
            val link = start - end
            if (link.dot(link) > maxLinkDistanceSquared) continue
            val flow = water.dischargeCubicMetresPerSecond(tile) / 400
            val width = (0.65 + 0.36 * ln1p(flow)).coerceAtMost(2.45) * (size / 900.0).coerceIn(0.75, 1.35)
            val alpha = if (dark) (opacity * (1 - weather.nightOpacityAtSurfaceTile(tile))).toInt() else opacity
            arc(camera.project(start), camera.project(end), rivers, alpha, maxOf(0.42, width / sqrt(zoom)))
        }
    }

    private fun drawGraticule(camera: GlobeProjection) {
        fun trace(from: Int, to: Int, longitude: Int? = null, latitude: Int? = null) {
            var previous: Vector3? = null
            for (degrees in from..to step 3) {
                val lon = (longitude ?: degrees) * PI / 180
                val lat = (latitude ?: degrees) * PI / 180
                val current = camera.project(Vector3(cos(lat) * cos(lon), cos(lat) * sin(lon), sin(lat)))
                previous?.let { arc(it, current, grid, if (latitude == 0 || longitude == 0) 98 else 58, 1.0) }
                previous = current
            }
        }
        for (longitude in -180 until 180 step 30) trace(-90, 90, longitude = longitude)
        for (latitude in -60..60 step 30) trace(-180, 180, latitude = latitude)
    }

    private fun drawWind(camera: GlobeProjection, weather: EnvironmentSnapshot) {
        for (row in 16 until size step 29) for (column in 16 until size step 29) {
            val point = camera.pointAt((column - center) / radiusPixels, (row - center) / radiusPixels) ?: continue
            val tile = surface.tileAtVector(point.x, point.y, point.z)
            val horizontal = hypot(point.x, point.y)
            if (horizontal < 0.00001) continue
            val east = Vector3(-point.y / horizontal, point.x / horizontal, 0.0)
            val south = east.cross(point)
            val eastSpeed = weather.windEastAtSurfaceTile(tile)
            val southSpeed = weather.windSouthAtSurfaceTile(tile)
            val speed = hypot(eastSpeed, southSpeed)
            val ink = WindGlyph.color(speed).value
            val velocity = camera.project(east * eastSpeed + south * southSpeed)
            val projectedSpeed = hypot(velocity.x, velocity.y)
            if (speed < 0.2 || projectedSpeed < 0.1) {
                segment(column.toDouble(), row.toDouble(), column.toDouble(), row.toDouble(), ink, 185, 1.4)
                continue
            }
            val dx = velocity.x / projectedSpeed
            val dy = velocity.y / projectedSpeed
            val halfLength = 0.75 * WindGlyph.length(speed)
            val head = 0.55 * halfLength
            val tipX = column + dx * halfLength
            val tipY = row + dy * halfLength
            segment(column - dx * halfLength, row - dy * halfLength, tipX, tipY, ink, 220, 1.05)
            segment(tipX, tipY, tipX - (dx + dy * 0.65) * head, tipY - (dy - dx * 0.65) * head, ink, 220, 1.05)
            segment(tipX, tipY, tipX - (dx - dy * 0.65) * head, tipY - (dy + dx * 0.65) * head, ink, 220, 1.05)
        }
    }

    private fun drawSelection(camera: GlobeProjection, tile: Int) {
        val point = camera.project(landscape.positions[tile])
        if (point.z <= 0) return
        val x = center + point.x * radiusPixels
        val y = center + point.y * radiusPixels
        for (step in 0..23) {
            val start = step * PI / 12
            val end = (step + 1) * PI / 12
            val x0 = x + 8 * cos(start); val y0 = y + 8 * sin(start)
            val x1 = x + 8 * cos(end); val y1 = y + 8 * sin(end)
            segment(x0, y0, x1, y1, reticleShadow, 244, 3.2)
            segment(x0, y0, x1, y1, reticle, 255, 1.4)
        }
        segment(x, y, x, y, reticle, 255, 2.6)
    }

    /** Short spherical arcs are projected as chords and clipped at the visible limb. */
    private fun arc(a: Vector3, b: Vector3, color: Int, opacity: Int, width: Double) {
        if (a.z <= 0 && b.z <= 0) return
        val start = if (a.z < 0) (a + (b - a) * (-a.z / (b.z - a.z))).normalized() else a
        val end = if (b.z < 0) (b + (a - b) * (-b.z / (a.z - b.z))).normalized() else b
        segment(center + start.x * radiusPixels, center + start.y * radiusPixels,
            center + end.x * radiusPixels, center + end.y * radiusPixels, color, opacity, width)
    }

    private fun segment(x0: Double, y0: Double, x1: Double, y1: Double, color: Int, opacity: Int, width: Double) {
        val dx = x1 - x0
        val dy = y1 - y0
        val lengthSquared = dx * dx + dy * dy
        val reach = width / 2 + 0.5
        val left = floor(minOf(x0, x1) - reach).toInt().coerceAtLeast(0)
        val right = ceil(maxOf(x0, x1) + reach).toInt().coerceAtMost(size - 1)
        val top = floor(minOf(y0, y1) - reach).toInt().coerceAtLeast(0)
        val bottom = ceil(maxOf(y0, y1) + reach).toInt().coerceAtMost(size - 1)
        for (y in top..bottom) for (x in left..right) {
            val pixel = y * size + x
            if (primary[pixel] < 0) continue
            val t = if (lengthSquared == 0.0) 0.0 else
                (((x - x0) * dx + (y - y0) * dy) / lengthSquared).coerceIn(0.0, 1.0)
            val distance = hypot(x - x0 - dx * t, y - y0 - dy * t)
            val alpha = ((reach - distance).coerceIn(0.0, 1.0) * opacity).toInt()
            if (alpha > 0) bitmap.ints[pixel] = blend(bitmap.ints[pixel], color, alpha)
        }
    }
}

private class OverlayTint(layer: ClimateLayer, weather: EnvironmentSnapshot, count: Int) {
    val colors = IntArray(count) { tile -> tileColorAtSurfaceTile(layer, weather, tile).value }
    private val alpha = IntArray(count) { tile ->
        val strength = when (layer) {
            ClimateLayer.DAY_NIGHT -> weather.nightOpacityAtSurfaceTile(tile)
            ClimateLayer.CLOUDS -> weather.cloudCoverAtSurfaceTile(tile) * 0.87
            ClimateLayer.PRECIPITATION -> precipitationOpacity(weather.precipitationAtSurfaceTile(tile))
            else -> 0.78
        }
        (strength * 255).toInt()
    }

    fun opacity(a: Int, b: Int, c: Int, d: Int, u: Int, v: Int): Int =
        lerp(lerp(alpha[a], alpha[b], u), lerp(alpha[c], alpha[d], u), v)
}

private fun lerp(a: Int, b: Int, weight: Int) = (a * (255 - weight) + b * weight + 127) / 255

private fun sampleColor(colors: IntArray, a: Int, b: Int, c: Int, d: Int, u: Int, v: Int): Int =
    blend(blend(colors[a], colors[b], u), blend(colors[c], colors[d], u), v)

// Interpolate paired channels in separate integer lanes. Alpha is opaque inside the globe.
private fun blend(a: Int, b: Int, weight: Int): Int {
    val w = weight + (weight ushr 7)
    val inverse = 256 - w
    val rb = ((((a and 0x00ff00ff) * inverse + (b and 0x00ff00ff) * w) ushr 8) and 0x00ff00ff)
    val green = ((((a and 0x0000ff00) * inverse + (b and 0x0000ff00) * w) ushr 8) and 0x0000ff00)
    return (0xff shl 24) or rb or green
}

private fun scaleColor(color: Int, shade: Int): Int = blend(0, color, shade)
