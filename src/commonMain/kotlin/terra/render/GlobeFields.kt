package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import terra.climate.snowCoverFraction
import terra.hydrology.SurfaceWaterSnapshot
import terra.simulation.WorldPresentationSnapshot
import terra.world.IcosphereSurface
import terra.world.PhysicalGeography
import terra.world.PlanetScale
import terra.world.PlateBoundary
import terra.world.TectonicSnapshot
import terra.world.Vector3
import terra.world.coordinate
import terra.world.valueNoise3
import kotlin.math.*

/** Fixed globe-space sampling. The camera never participates in field preparation. */
internal class GlobeFields(private val surface: IcosphereSurface) {
    val columns = (surface.frequency * 28).coerceIn(512, 1536)
    val rows = columns / 2 + 1
    private val stride = columns + 2
    private val tiles = IntArray(columns * rows)
    private val weights = IntArray(tiles.size)
    private val longitudeCosine = DoubleArray(columns) { cos(2 * PI * it / columns - PI) }
    private val longitudeSine = DoubleArray(columns) { sin(2 * PI * it / columns - PI) }
    private val latitudeSine = DoubleArray(rows) { sin(PI * (0.5 - it.toDouble() / (rows - 1))) }
    private val latitudeCosine = DoubleArray(rows) {
        if (it == 0 || it == rows - 1) 0.0 else sqrt(1 - latitudeSine[it] * latitudeSine[it])
    }
    private val corners = IntArray(surface.tileCount * 3) { surface.vertexIndex(it / 3, it % 3) }
    private val counts = IntArray(surface.vertexCount)
    private var geography: PhysicalGeography? = null
    private val heights = Field()
    private val slope = Field()
    private val relief = Field()
    private val trees = Field()
    private val grasses = Field()
    private val moisture = Field()
    private val warmth = Field()
    private val snow = Field()
    private val ice = Field()
    private val lakes = Field()
    private val clouds = Field()
    private val seaIce = Field()
    private val diagnostic = Field()
    private val auxiliary = Field()
    private val rivers = ByteArray(tiles.size)
    private val majorRivers = ByteArray(tiles.size)
    private val grain = ByteArray(tiles.size) { 128.toByte() }
    private var grainFor: TectonicSnapshot? = null
    private var riverWater: SurfaceWaterSnapshot? = null

    init {
        corners.forEach { counts[it]++ }
        val patch = DoubleArray(3)
        for (row in 0 until rows) {
            val horizontal = latitudeCosine[row]
            val z = latitudeSine[row]
            for (column in 0 until columns) {
                val index = row * columns + column
                tiles[index] = surface.landscapePatch(horizontal * longitudeCosine[column],
                    horizontal * longitudeSine[column], z, patch)
                weights[index] = (patch[0] * 1023).toInt() or
                    ((patch[1] * 1023).toInt() shl 10) or ((patch[2] * 1023).toInt() shl 20)
            }
        }
    }

    private inner class Field {
        val centres = FloatArray(surface.tileCount)
        private val vertices = FloatArray(surface.vertexCount)

        fun update(value: (Int) -> Double) {
            for (tile in centres.indices) centres[tile] = value(tile).toFloat()
            averageCorners()
        }

        fun averageCorners() {
            vertices.fill(0f)
            for (i in corners.indices) vertices[corners[i]] += centres[i / 3]
            for (i in vertices.indices) vertices[i] /= counts[i]
        }

        fun sample(tile: Int, packed: Int): Float {
            val a = packed and 1023
            val b = (packed ushr 10) and 1023
            val c = packed ushr 20
            val offset = tile * 3
            return (centres[tile] * (1023 - a - b - c) + vertices[corners[offset]] * a +
                vertices[corners[offset + 1]] * b + vertices[corners[offset + 2]] * c) / 1023f
        }
    }

    /**
     * Three texture bands: land material, signed height and lake coverage, then cloud, river, sea ice and grain.
     * Guard columns repeat the opposite longitude so hardware filtering crosses the antimeridian.
     */
    fun physical(snapshot: WorldPresentationSnapshot): Bitmap32 {
        updateGeography(snapshot)
        prepareGrain(snapshot)
        val world = snapshot.world
        val weather = snapshot.weather
        val water = snapshot.drainage
        trees.update(world::treeCoverAtSurfaceTile)
        grasses.update(world::grassCoverAtSurfaceTile)
        moisture.update { weather.soilMoistureAtSurfaceTile(it).coerceIn(0.0, 1.0) }
        warmth.update(weather.normals::warmestSeasonC)
        snow.update { snowCoverFraction(weather.snowWaterAtSurfaceTile(it)) }
        ice.update(weather::landIceFractionAtSurfaceTile)
        lakes.update { if (water.isLakeSurfaceTileWet(it)) 1.0 else 0.0 }
        clouds.update(weather::cloudCoverAtSurfaceTile)
        seaIce.update(weather::seaIceFractionAtSurfaceTile)
        prepareRivers(snapshot)
        val band = stride * rows
        // This texture carries raw channels, including a fourth data channel. No alpha conversion is needed.
        return Bitmap32(stride, rows * 3, premultiplied = true).apply {
            for (index in tiles.indices) {
                val tile = tiles[index]
                val patch = weights[index]
                val pixel = index + (index / columns) * 2 + 1
                ints[pixel] = landMaterial(trees.sample(tile, patch), grasses.sample(tile, patch), moisture.sample(tile, patch),
                    warmth.sample(tile, patch), snow.sample(tile, patch), ice.sample(tile, patch),
                    slope.sample(tile, patch), relief.sample(tile, patch))
                    .withA(majorRivers[index].toInt() and 255).value
                val height = (heights.sample(tile, patch) * 2).roundToInt().coerceIn(-32768, 32767) + 32768
                ints[band + pixel] = RGBA(height ushr 8, height and 255, channel(lakes.sample(tile, patch)), 255).value
                ints[2 * band + pixel] = RGBA(channel(clouds.sample(tile, patch)), rivers[index].toInt() and 255,
                    channel(seaIce.sample(tile, patch)), grain[index].toInt() and 255).value
            }
            wrapLongitude(this)
        }
    }

    fun analytical(snapshot: WorldPresentationSnapshot, layer: GlobeLayer): Bitmap32 {
        if (layer == GlobeLayer.Elevation || (layer is GlobeLayer.Climate && layer.field.landOnly))
            updateGeography(snapshot)
        if (layer is GlobeLayer.Climate) {
            diagnostic.update {
                if (layer.field.landOnly && snapshot.world.isOcean(it)) 0.0
                else weatherValue(layer.field, snapshot.weather, it)
            }
            if (layer.field == ClimateLayer.PRECIPITATION) auxiliary.update(snapshot.weather::snowFractionAtSurfaceTile)
        }
        return Bitmap32(stride, rows, premultiplied = true).apply {
            for (index in tiles.indices) {
                val tile = tiles[index]
                val patch = weights[index]
                val pixel = index + (index / columns) * 2 + 1
                ints[pixel] = when (layer) {
                    GlobeLayer.Elevation -> ElevationPalette.color(heights.sample(tile, patch)).value
                    is GlobeLayer.Climate -> {
                        val field = layer.field
                        if (field.landOnly && heights.sample(tile, patch) < 0f) unavailableFieldColor.value
                        else weatherColor(field, diagnostic.sample(tile, patch).toDouble(),
                            if (field == ClimateLayer.PRECIPITATION) auxiliary.sample(tile, patch).toDouble() else 0.0).value
                    }
                    else -> error("Layer requires exact cells")
                }
            }
            wrapLongitude(this)
        }
    }

    private fun updateGeography(snapshot: WorldPresentationSnapshot) {
        if (geography === snapshot.world.geography) return
        geography = snapshot.world.geography
        grainFor = null
        heights.update(snapshot.world::heightMetres)
        val pole = Vector3(0.0, 0.0, 1.0)
        for (tile in heights.centres.indices) {
            val point = surface.unitPosition(tile)
            val east = pole.cross(point)
            val north = point.cross(east)
            val horizontal = east.length().coerceAtLeast(1e-8)
            var xx = 0.0
            var xy = 0.0
            var yy = 0.0
            var xh = 0.0
            var yh = 0.0
            for (edge in 0..2) {
                val neighbour = surface.neighbor(tile, edge)
                val delta = surface.unitPosition(neighbour) - point
                val x = delta.dot(east) / horizontal
                val y = delta.dot(north) / horizontal
                // Use above-water relief for the land hillshade. Shelves have a separate optical depth ramp.
                val h = (heights.centres[neighbour].coerceAtLeast(0f) -
                    heights.centres[tile].coerceAtLeast(0f)) / PlanetScale.RADIUS_METRES
                xx += x * x
                xy += x * y
                yy += y * y
                xh += x * h
                yh += y * h
            }
            val determinant = xx * yy - xy * xy
            val eastSlope = (yy * xh - xy * yh) / determinant.coerceAtLeast(1e-16)
            val northSlope = (xx * yh - xy * xh) / determinant.coerceAtLeast(1e-16)
            slope.centres[tile] = ((northSlope * 0.76 - eastSlope * 0.65) * smoothPolarLight(horizontal)).toFloat()
            relief.centres[tile] = hypot(eastSlope, northSlope).toFloat()
        }
        slope.averageCorners()
        relief.averageCorners()
    }

    private fun prepareGrain(snapshot: WorldPresentationSnapshot) {
        val tectonics = snapshot.tectonics ?: return
        if (grainFor === tectonics) return
        grainFor = tectonics
        val rotations = Array(surface.tileCount, tectonics::materialRotation)
        auxiliary.update { if (tectonics.boundary(it) == PlateBoundary.INTERIOR) 1.0 else 0.0 }
        val frequency = min(columns / 9.0, surface.frequency * 2.3)
        for (row in 0 until rows) for (column in 0 until columns) {
            val index = row * columns + column
            val tile = tiles[index]
            val patch = weights[index]
            val dryLand = ((heights.sample(tile, patch) - 150f) / 620f).coerceIn(0f, 1f)
            val stability = (auxiliary.sample(tile, patch) * 1.8f - 0.8f).coerceIn(0f, 1f)
            if (dryLand == 0f || stability == 0f) {
                grain[index] = 128.toByte()
                continue
            }
            val p = rotations[tile].inverse(Vector3(latitudeCosine[row] * longitudeCosine[column],
                latitudeCosine[row] * longitudeSine[column], latitudeSine[row])) * frequency
            val coarse = valueNoise3(p.x, p.y, p.z, snapshot.world.seed)
            val fine = valueNoise3(p.x * 1.53, p.y * 1.53, p.z * 1.53, snapshot.world.seed + 997)
            val roughness = (0.28f + relief.sample(tile, patch) * 44f).coerceAtMost(1f)
            val detail = (0.73 * coarse + 0.27 * fine) * dryLand * stability * roughness
            grain[index] = (128 + 127 * detail).roundToInt().coerceIn(0, 255).toByte()
        }
    }

    private fun prepareRivers(snapshot: WorldPresentationSnapshot) {
        val water = snapshot.drainage
        if (riverWater === water) return
        riverWater = water
        rivers.fill(0)
        majorRivers.fill(0)
        for (tile in 0 until surface.tileCount) {
            if (!water.isLandSurfaceTile(tile)) continue
            val next = water.downstreamSurfaceTile(tile)
            val flow = water.dischargeCubicMetresPerSecond(tile)
            val area = water.contributingAreaSquareKilometres(tile)
            if (next < 0 || flow < 130 || area < 90_000) continue
            if (water.isVirtualSpillSurfaceTile(tile) && water.isLakeSurfaceTileCandidate(tile) &&
                !water.isLakeSurfaceTileWet(tile)) continue
            val first = surface.unitPosition(tile)
            val last = surface.unitPosition(next)
            val mid = (first + last).normalized()
            val radius = (0.29 + 0.080 * ln(flow / 130)).coerceAtMost(0.82)
            val major = area >= 350_000 && flow >= 450
            riverSegment(first, mid, radius, major)
            riverSegment(mid, last, radius, major)
        }
    }

    private fun riverSegment(first: Vector3, last: Vector3, radius: Double, major: Boolean) {
        val a = first.coordinate()
        val b = last.coordinate()
        val x = (a.longitudeRadians / (2 * PI) + 0.5) * columns
        val deltaLongitude = (b.longitudeRadians - a.longitudeRadians + 3 * PI) % (2 * PI) - PI
        val y = (0.5 - a.latitudeRadians / PI) * (rows - 1)
        val dy = (a.latitudeRadians - b.latitudeRadians) / PI * (rows - 1)
        val dx = deltaLongitude * columns / (2 * PI)
        val longitudeScale = cos((a.latitudeRadians + b.latitudeRadians) * 0.5).coerceAtLeast(0.08)
        val tangentX = dx * longitudeScale
        val lengthSquared = tangentX * tangentX + dy * dy
        val reach = radius + 1.1
        val horizontalReach = reach / longitudeScale
        for (row in floor(min(y, y + dy) - reach).toInt().coerceAtLeast(0)..
            ceil(max(y, y + dy) + reach).toInt().coerceAtMost(rows - 1)) {
            for (column in floor(min(x, x + dx) - horizontalReach).toInt()..
                ceil(max(x, x + dx) + horizontalReach).toInt()) {
                val px = (column - x) * longitudeScale
                val py = row - y
                val t = if (lengthSquared == 0.0) 0.0 else ((px * tangentX + py * dy) / lengthSquared).coerceIn(0.0, 1.0)
                val coverage = (0.78 + (radius - hypot(px - t * tangentX, py - t * dy)) * 0.72).coerceIn(0.0, 1.0)
                val ink = (255 * coverage).roundToInt()
                val index = row * columns + (column % columns + columns) % columns
                if (ink > (rivers[index].toInt() and 255)) rivers[index] = ink.toByte()
                if (major && ink > (majorRivers[index].toInt() and 255)) majorRivers[index] = ink.toByte()
            }
        }
    }

    private fun wrapLongitude(bitmap: Bitmap32) {
        for (row in 0 until bitmap.height) {
            val offset = row * stride
            bitmap.ints[offset] = bitmap.ints[offset + columns]
            bitmap.ints[offset + columns + 1] = bitmap.ints[offset + 1]
        }
    }

    private fun channel(value: Float) = (value.coerceIn(0f, 1f) * 255).roundToInt()
    private fun smoothPolarLight(horizontal: Double) = (horizontal * 6).coerceAtMost(1.0)
}
