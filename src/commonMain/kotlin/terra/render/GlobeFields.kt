package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import terra.climate.snowCoverFraction
import terra.climate.ClimateNormals
import terra.simulation.WorldPresentationSnapshot
import terra.world.IcosphereSurface
import terra.world.PhysicalGeography
import terra.world.Vector3
import terra.world.coordinate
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
    private val relief = Field()
    private val trees = Field()
    private val grasses = Field()
    private val moisture = Field()
    private val warmth = Field()
    private val snow = Field()
    private val ice = Field()
    private val temperature = Field()
    private val snowfallSupply = Field()
    private val lakes = Field()
    private val lakeLevels = Field()
    private val clouds = Field()
    private val seaIce = Field()
    private val diagnostic = Field()
    private val auxiliary = Field()
    private val rivers = ByteArray(tiles.size)
    private var terrain: Bitmap32? = null
    private var channels: PlanetChannels? = null
    private var riverClimate: ClimateNormals? = null
    private val slopeStencil by lazy { SlopeStencil(surface) }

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

    fun physical(snapshot: WorldPresentationSnapshot): PhysicalGlobeFields {
        updateGeography(snapshot)
        val geometry = terrain ?: terrainTexture().also { terrain = it }
        val world = snapshot.world
        val weather = snapshot.weather
        val water = snapshot.drainage
        trees.update(world::treeCoverAtSurfaceTile)
        grasses.update(world::grassCoverAtSurfaceTile)
        moisture.update { weather.soilMoistureAtSurfaceTile(it).coerceIn(0.0, 1.0) }
        warmth.update(weather.normals::warmestSeasonC)
        snow.update { snowCoverFraction(weather.snowWaterAtSurfaceTile(it)) }
        ice.update(weather::landIceFractionAtSurfaceTile)
        temperature.update { tile ->
            val current = weather.temperatureAtSurfaceTile(tile)
            val coldest = weather.normals.coldestSeasonC(tile)
            // An instantaneous warm afternoon should not erase the seasonal snowline.
            ((current * 0.66 + coldest * 0.34 + 65) / 110).coerceIn(0.0, 1.0)
        }
        snowfallSupply.update { smoothRange(25.0, 900.0, weather.normals.annualPrecipitationMm(it)) }
        lakes.update { if (water.isLakeSurfaceTileWet(it)) 1.0 else 0.0 }
        lakeLevels.update { if (water.isLakeSurfaceTileWet(it)) water.lakeLevelMetresAtSurfaceTile(it) ?: 0.0 else 0.0 }
        clouds.update(weather::cloudCoverAtSurfaceTile)
        seaIce.update(weather::seaIceFractionAtSurfaceTile)
        val channels = updateChannels(snapshot)
        val band = stride * rows
        val lakeRows = (water.lakeCount + stride - 1) / stride
        val appearance = Bitmap32(stride, rows * APPEARANCE_BANDS + lakeRows, premultiplied = true).apply {
            for (index in tiles.indices) {
                val tile = tiles[index]
                val patch = weights[index]
                val pixel = index + (index / columns) * 2 + 1
                ints[pixel] = landMaterial(trees.sample(tile, patch), grasses.sample(tile, patch), moisture.sample(tile, patch),
                    warmth.sample(tile, patch), 0f, ice.sample(tile, patch),
                    relief.sample(tile, patch)).value
                // Store a coverage-weighted water level. Dividing by coverage after interpolation
                // retains the common basin level as the samples approach its dry perimeter.
                val level = encodeHeight(lakeLevels.sample(tile, patch))
                ints[band + pixel] = RGBA(level ushr 8, level and 255, channel(lakes.sample(tile, patch)), 255).value
                ints[2 * band + pixel] = RGBA(channel(clouds.sample(tile, patch)), rivers[index].toInt() and 255,
                    channel(seaIce.sample(tile, patch)), 255).value
                ints[3 * band + pixel] = RGBA(channel(trees.sample(tile, patch)), channel(moisture.sample(tile, patch)),
                    channel(snow.sample(tile, patch)), 255).value
                ints[4 * band + pixel] = RGBA(channel(temperature.sample(tile, patch)),
                    channel(snowfallSupply.sample(tile, patch)), channel(ice.sample(tile, patch)), 255).value
            }
            wrapLongitude(this)
            for (id in 0 until water.lakeCount) {
                val level = encodeHeight(water.lakeLevelMetres(id).toFloat())
                ints[APPEARANCE_BANDS * band + id] = RGBA(level ushr 8, level and 255, 0, 255).value
            }
        }
        return PhysicalGlobeFields(geometry, appearance, phaseForSeed(world.seed.toLong()), channels)
    }

    private fun terrainTexture() = Bitmap32(stride, rows, premultiplied = true).apply {
        for (index in tiles.indices) {
            val tile = tiles[index]
            val patch = weights[index]
            val pixel = index + (index / columns) * 2 + 1
            val height = encodeHeight(heights.sample(tile, patch))
            ints[pixel] = RGBA(height ushr 8, height and 255, channel(relief.sample(tile, patch) * 49), 255).value
        }
        wrapLongitude(this)
    }

    private fun encodeHeight(metres: Float) = (metres * 2).roundToInt().coerceIn(-32768, 32767) + 32768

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
        terrain = null
        channels = null
        heights.update(snapshot.world::heightMetres)
        slopeStencil.update(heights.centres, relief.centres)
        // A mountain belt should taper into connected foothills. Spread the
        // measured roughness through its land neighbours before interpolation.
        repeat(2) {
            val current = relief.centres.copyOf()
            for (tile in current.indices) {
                if (heights.centres[tile] <= 0f) continue
                for (edge in 0 until surface.neighborCount(tile)) {
                    val neighbor = surface.neighbor(tile, edge)
                    relief.centres[tile] = maxOf(relief.centres[tile], current[neighbor] * 0.58f)
                }
            }
        }
        relief.averageCorners()
    }

    private fun updateChannels(snapshot: WorldPresentationSnapshot): PlanetChannels {
        val climate = snapshot.weather.normals
        channels?.let { if (riverClimate === climate) return it }
        val network = PlanetChannels.build(snapshot, columns, rows)
        channels = network
        riverClimate = climate
        rivers.fill(0)
        for (reach in network.reaches) {
            val radius = 0.27 + 0.69 * reach.width
            var start = reach.start
            for (step in 1..4) {
                val end = reach.pointAt(step / 4.0)
                riverSegment(start, end, radius)
                start = end
            }
        }
        return network
    }

    private fun riverSegment(first: Vector3, last: Vector3, radius: Double) {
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
}


/** Fixed least-squares weights for terrain slope on each simulation triangle. */
private class SlopeStencil(private val surface: IcosphereSurface) {
    private val eastWeight = DoubleArray(3 * surface.tileCount)
    private val northWeight = DoubleArray(eastWeight.size)

    init {
        val pole = Vector3(0.0, 0.0, 1.0)
        val eastOffset = DoubleArray(3)
        val northOffset = DoubleArray(3)
        for (tile in 0 until surface.tileCount) {
            val point = surface.unitPosition(tile)
            val east = pole.cross(point)
            val north = point.cross(east)
            val horizontal = east.length().coerceAtLeast(1e-8)
            var xx = 0.0
            var xy = 0.0
            var yy = 0.0
            for (edge in 0..2) {
                val delta = surface.unitPosition(surface.neighbor(tile, edge)) - point
                val x = delta.dot(east) / horizontal
                val y = delta.dot(north) / horizontal
                eastOffset[edge] = x
                northOffset[edge] = y
                xx += x * x
                xy += x * y
                yy += y * y
            }
            val determinant = (xx * yy - xy * xy).coerceAtLeast(1e-16)
            for (edge in 0..2) {
                val x = eastOffset[edge]
                val y = northOffset[edge]
                eastWeight[tile * 3 + edge] = (yy * x - xy * y) / determinant
                northWeight[tile * 3 + edge] = (xx * y - xy * x) / determinant
            }
        }
    }

    fun update(elevation: FloatArray, slope: FloatArray) {
        for (tile in slope.indices) {
            val height = elevation[tile].coerceAtLeast(0f)
            var east = 0.0
            var north = 0.0
            for (edge in 0..2) {
                val neighbour = surface.neighbor(tile, edge)
                // Shelves have a separate optical depth ramp.
                val h = (elevation[neighbour].coerceAtLeast(0f) - height) / (PLANET_RADIUS_KM * 1000)
                east += h * eastWeight[tile * 3 + edge]
                north += h * northWeight[tile * 3 + edge]
            }
            slope[tile] = hypot(east, north).toFloat()
        }
    }
}
