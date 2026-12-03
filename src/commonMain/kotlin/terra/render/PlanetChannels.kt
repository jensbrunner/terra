package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import terra.climate.YEAR_SECONDS
import terra.simulation.WorldPresentationSnapshot
import terra.world.PlanetScale
import terra.world.Vector3
import terra.world.coordinate
import kotlin.math.*

internal const val CHANNEL_LOOKUPS = 3
internal const val CHANNEL_RECORD_SIZE = 6
internal const val CHANNEL_RANGE_KM = 340.0
internal const val CHANNEL_VALLEY_KM = 10.0
internal const val CHANNEL_WIDTH_KM = 0.64
internal const val CHANNEL_BED_DEPTH_KM = 0.004

/** A coarse spatial index of inferred reaches. Segment endpoints are shared by
 * the receiver graph. The texture also stores their monotone water levels.
 */
internal class PlanetChannels(
    val bitmap: Bitmap32, private val columns: Int, private val rows: Int,
    val noiseTop: Int, val reaches: List<Reach>
) {
    internal class Reach(
        val start: Vector3, val end: Vector3, val sourceLevel: Double, val outletLevel: Double,
        val width: Double, val discharge: Double, val sourceContribution: Double
    ) {
        val tangent = end - start
        val transverse = start.cross(end).normalized()
        private val lengthSquared = tangent.dot(tangent)
        private val lengthKm = sqrt(lengthSquared) * PLANET_RADIUS_KM
        private val bend = (0.25 + 0.75 * (1 - smoothRange(0.07, 1.4, sourceLevel - outletLevel))) *
            cos(start.x * 19 + start.y * 23 + start.z * 31) * 3.1
        private val meander = width * 0.85 * smoothRange(0.12, 0.32, width) *
            (1 - smoothRange(0.0008, 0.003, (sourceLevel - outletLevel) / lengthKm))
        private val wavelength = maxOf(5.0, 25.0 * width)
        private val phase = start.dot(Vector3(51.0, -17.0, 36.0))

        fun position(p: Vector3): Double = ((p - start).dot(tangent) / lengthSquared).coerceIn(0.0, 1.0)
        fun pointAt(t: Double): Vector3 {
            val envelope = sin(PI * t)
            val broad = bend * envelope * sin(7.5 * t)
            val bends = meander * envelope * envelope * sin(2 * PI * lengthKm * t / wavelength + phase)
            return (start + tangent * t + transverse * ((broad + bends) / PLANET_RADIUS_KM)).normalized()
        }

        fun distance(p: Vector3, t: Double): Double = (p - pointAt(t)).length() * PLANET_RADIUS_KM
    }

    fun bed(p: Vector3, bed: Double, distance: Double): Double {
        if (distance >= CHANNEL_RANGE_KM) return bed
        val x = (1 + (0.5 + atan2(p.y, p.x) / (2 * PI)) * columns).roundToInt()
        val y = ((0.5 - asin(p.z.coerceIn(-1.0, 1.0)) / PI) * (rows - 1)).roundToInt()
        var result = bed
        var strongest = 0.0
        for (candidate in 0 until CHANNEL_LOOKUPS) {
            val texel = RGBA(bitmap.ints[(y + rows * candidate) * bitmap.width + x])
            val reach = reaches.getOrNull(((texel.r shl 8) or texel.g) - 1) ?: break
            val t = reach.position(p)
            val lateral = reach.distance(p, t)
            val weight = (1 - smoothRange(reach.width * 0.58, CHANNEL_VALLEY_KM, lateral)) *
                (1 - smoothRange(175.0, CHANNEL_RANGE_KM, distance))
            val level = reach.sourceLevel + (reach.outletLevel - reach.sourceLevel) * t
            if (weight <= strongest) continue
            strongest = weight
            val depth = CHANNEL_BED_DEPTH_KM * (1 - smoothRange(reach.width * 0.36, reach.width * 0.84, lateral))
            val bank = maxOf(level - depth, 0.0)
            result = bed + (minOf(bank, bed) - bed) * weight
        }
        return result
    }

    companion object {
        fun build(snapshot: WorldPresentationSnapshot, columns: Int, rows: Int): PlanetChannels {
            val world = snapshot.world
            val surface = world.surface
            val water = snapshot.drainage
            val normals = snapshot.weather.normals
            val levels = DoubleArray(surface.tileCount) { tile -> maxOf(0.0, (world.heightMetres(tile) - 95) / 1000) }
            // Representative runoff in cubic metres per second conditions the stable render network.
            val flow = DoubleArray(surface.tileCount) { tile ->
                if (!water.isLandSurfaceTile(tile)) 0.0 else {
                    val rainfall = normals.annualPrecipitationMm(tile)
                    val runoffFraction = 0.16 + 0.36 * smoothRange(260.0, 1700.0, rainfall)
                    val runoffMetres = (rainfall - 140.0).coerceAtLeast(0.0) * runoffFraction * 0.001
                    runoffMetres * surface.areaFraction(tile) * PlanetScale.SURFACE_SQUARE_METRES / YEAR_SECONDS
                }
            }
            // A receiver has more upstream land than its inputs. Keep the same reaches between weather ticks.
            val tiles = levels.indices.sortedBy(water::upstreamLandSurfaceTileCount)
            val widthByTile = DoubleArray(surface.tileCount)
            for (tile in tiles) {
                val next = water.downstreamSurfaceTile(tile)
                if (next < 0 || !water.isLandSurfaceTile(tile)) continue
                if (water.isVirtualSpillSurfaceTile(tile) && water.isLakeSurfaceTileCandidate(tile)) continue
                val discharge = flow[tile]
                flow[next] += discharge
                if (discharge < 100 || water.contributingAreaSquareKilometres(tile) < 72_000) continue
                levels[next] = minOf(levels[next], maxOf(0.0, levels[tile] - 0.0005))
                widthByTile[tile] = (0.0038 * sqrt(discharge)).coerceIn(0.032, CHANNEL_WIDTH_KM)
            }
            val drainageReaches = ArrayList<Reach>()
            val represented = DoubleArray(surface.tileCount)
            for (tile in tiles) if (widthByTile[tile] > 0.0) {
                represented[water.downstreamSurfaceTile(tile)] += flow[tile]
            }
            for (tile in tiles) {
                val width = widthByTile[tile]
                if (width == 0.0) continue
                val next = water.downstreamSurfaceTile(tile)
                val packedWidth = (width * 255 / CHANNEL_WIDTH_KM).roundToInt() * CHANNEL_WIDTH_KM / 255
                drainageReaches += Reach(surface.unitPosition(tile), surface.unitPosition(next),
                    levels[tile], levels[next], packedWidth, flow[tile], (flow[tile] - represented[tile]).coerceAtLeast(0.0))
            }
            val reaches = if (drainageReaches.size <= 65535) drainageReaches
                else drainageReaches.sortedByDescending(Reach::width).take(65535)
            // Custom views have three slots in KorGE's batcher. Keep the channel
            // records and the guarded noise lattice in one texture with separate regions.
            val noise = PlanetNoise.texture
            val width = maxOf(columns + 2, noise.width)
            val lookupRows = rows * CHANNEL_LOOKUPS
            val extraRows = (reaches.size * CHANNEL_RECORD_SIZE + width - 1) / width
            val noiseTop = lookupRows + maxOf(1, extraRows)
            val bitmap = Bitmap32(width, noiseTop + noise.height, premultiplied = true)
            bitmap.ints.fill(RGBA(0, 0, 0, 255).value, toIndex = noiseTop * width)
            for (row in 0 until noise.height)
                noise.ints.copyInto(bitmap.ints, (noiseTop + row) * width, row * noise.width, (row + 1) * noise.width)
            val distances = FloatArray(width * lookupRows) { Float.POSITIVE_INFINITY }
            val step = 2 * PI / columns
            val dy = PI / (rows - 1)
            val cosLon = DoubleArray(columns) { cos(it * step - PI) }
            val sinLon = DoubleArray(columns) { sin(it * step - PI) }
            val cosLat = DoubleArray(rows) { cos(PI / 2 - it * dy) }
            val sinLat = DoubleArray(rows) { sin(PI / 2 - it * dy) }

            fun packed24(fraction: Double): Int {
                val encoded = (fraction.coerceIn(0.0, 1.0) * 16777215).roundToInt()
                return RGBA(encoded ushr 16, (encoded ushr 8) and 255, encoded and 255, 255).value
            }
            for ((index, reach) in reaches.withIndex()) {
                val a = reach.start.coordinate()
                val b = reach.end.coordinate()
                val record = lookupRows * width + index * CHANNEL_RECORD_SIZE
                bitmap.ints[record] = packed24(0.5 + a.longitudeRadians / (2 * PI))
                bitmap.ints[record + 1] = packed24(0.5 + a.latitudeRadians / PI)
                bitmap.ints[record + 2] = packed24(0.5 + b.longitudeRadians / (2 * PI))
                bitmap.ints[record + 3] = packed24(0.5 + b.latitudeRadians / PI)
                val halfWidth = (reach.width / CHANNEL_WIDTH_KM * 255).roundToInt()
                for ((i, level) in listOf(reach.sourceLevel, reach.outletLevel).withIndex()) {
                    val code = (level * 2000).roundToInt().coerceIn(0, 32767) + 32768
                    bitmap.ints[record + 4 + i] = RGBA(code ushr 8, code and 255, halfWidth, 255).value
                }
                val code = RGBA((index + 1) ushr 8, (index + 1) and 255, 0, 255).value
                // Cover the whole spherical arc, even for links wrapping at a pole.
                val middle = (reach.start + reach.end).normalized().coordinate()
                val reachAngle = acos(reach.start.dot(reach.end).coerceIn(-1.0, 1.0)) * 0.5 +
                    (CHANNEL_VALLEY_KM + 4.0) / PLANET_RADIUS_KM + maxOf(step, dy) * 0.72
                val centreColumn = (0.5 + middle.longitudeRadians / (2 * PI)) * columns
                val minRow = floor((PI / 2 - middle.latitudeRadians - reachAngle) / dy).toInt().coerceAtLeast(0)
                val maxRow = ceil((PI / 2 - middle.latitudeRadians + reachAngle) / dy).toInt().coerceAtMost(rows - 1)
                val span = (reachAngle / (cos(abs(middle.latitudeRadians) + reachAngle).coerceAtLeast(1e-8) * step))
                    .coerceAtMost(columns * 0.5)
                val first = floor(centreColumn - span).toInt()
                val last = minOf(ceil(centreColumn + span).toInt(), first + columns - 1)
                for (row in minRow..maxRow) for (unwrapped in first..last) {
                    val column = (unwrapped % columns + columns) % columns
                    val p = Vector3(cosLat[row] * cosLon[column], cosLat[row] * sinLon[column], sinLat[row])
                    val delta = reach.distance(p, reach.position(p)).toFloat()
                    if (delta > (CHANNEL_VALLEY_KM + 4.0) + maxOf(step * cosLat[row], dy) * PLANET_RADIUS_KM * 0.76)
                        continue
                    val address = row * width + column + 1
                    var near = delta
                    var value = code
                    for (candidate in 0 until CHANNEL_LOOKUPS) {
                        val slot = address + candidate * rows * width
                        if (near >= distances[slot]) continue
                        val oldDistance = distances[slot]
                        val oldValue = bitmap.ints[slot]
                        distances[slot] = near
                        bitmap.ints[slot] = value
                        near = oldDistance
                        value = oldValue
                    }
                }
            }
            for (row in 0 until lookupRows) {
                val offset = row * width
                bitmap.ints[offset] = bitmap.ints[offset + columns]
                bitmap.ints[offset + columns + 1] = bitmap.ints[offset + 1]
            }
            return PlanetChannels(bitmap, columns, rows, noiseTop, reaches)
        }
    }
}
