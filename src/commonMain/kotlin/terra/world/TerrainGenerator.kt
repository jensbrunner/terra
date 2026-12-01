package terra.world

import kotlin.math.*
import kotlin.random.Random
import terra.hydrology.HydrologyTopology

/** Seeded continents, shelves and inherited mountain belts on the spherical tile surface. */
internal class TerrainGenerator(
    seed: Int, private val settings: TerrainGenerationSettings, private val surface: IcosphereSurface
) {
    private data class Footprint(
        val center: Vector3, val major: Vector3, val minor: Vector3,
        val length: Double, val breadth: Double
    )


    private val noiseSalt = Random(seed).nextInt()
    private val noise = TerrainNoise(settings)
    private val land = ArrayList<Footprint>()
    private val continentCenters = ArrayList<Vector3>()

    init {
        require(surface.tileCount > 0)
        require(settings.continentScale > 0 && settings.regionalScale > 0 && settings.detailScale > 0)
        require(settings.continentOctaves > 0 && settings.regionalOctaves > 0 && settings.detailOctaves > 0)
        require(settings.baseElevation in 0.0..1.0 && settings.seaLevel in 0.0..1.0 && settings.mountainThreshold in 0.0..1.0)
        require(listOf(settings.continentScale, settings.regionalScale, settings.detailScale,
            settings.continentStrength, settings.regionalStrength, settings.detailStrength).all { it.isFinite() && it >= 0 })
        require(settings.noisePersistence in 0.0..1.0 && settings.noiseLacunarity.isFinite() && settings.noiseLacunarity >= 1.0)
        require(settings.mountainRelief in 0.0..0.6 && settings.erosionStrength in 0.0..1.0)
        val random = Random(seed xor 0x36ac71)
        val scale = settings.continentScale
        val continentCount = random.nextInt(2, 5)
        val blockScale = scale * 0.76 * sqrt(3.0 / continentCount)
        repeat(continentCount) { continent ->
            val length = min(1.25 * PlanetScale.RADIUS, blockScale * random.nextDouble(0.50, 0.76))
            val breadth = blockScale * random.nextDouble(0.30, 0.46)
            val center = List(if (continent == 0) 1 else 24) {
                val longitude = random.nextDouble(-PI, PI)
                val latitude = asin(random.nextDouble(-1.0, 1.0))
                val latCos = cos(latitude)
                Vector3(latCos * cos(longitude), latCos * sin(longitude), sin(latitude))
            }.maxBy { candidate -> continentCenters.minOfOrNull { acos(candidate.dot(it).coerceIn(-1.0, 1.0)) } ?: 0.0 }
            continentCenters += center
            val longitude = kotlin.math.atan2(center.y, center.x)
            val latitude = asin(center.z.coerceIn(-1.0, 1.0))
            val east = Vector3(-sin(longitude), cos(longitude), 0.0)
            val north = Vector3(-sin(latitude) * cos(longitude), -sin(latitude) * sin(longitude), cos(latitude))
            val angle = random.nextDouble(2 * PI)
            val major = (east * cos(angle) + north * sin(angle)).normalized()
            val minor = center.cross(major).normalized()
            val core = Footprint(center, major, minor, length, breadth)
            land += core
            val side = if (random.nextBoolean()) 1 else -1
            val along = random.nextDouble(-0.55, 0.55) * core.length
            val across = side * core.breadth * random.nextDouble(0.70, 1.05)
            val lobeAngle = angle + random.nextDouble(-1.4, 1.4)
            val lobeCenter = offset(core.center, core.major, core.minor, along, across)
            val lobeMajor = (core.major * cos(lobeAngle - angle) + core.minor * sin(lobeAngle - angle)).normalized()
            land += Footprint(lobeCenter, lobeMajor, lobeCenter.cross(lobeMajor).normalized(),
                core.length * random.nextDouble(0.38, 0.61), core.breadth * random.nextDouble(0.45, 0.72))

            val margin = -side * core.breadth
            val chainStart = random.nextDouble(-0.85, 0.2)
            repeat(random.nextInt(2, 6)) { island ->
                val distanceAlong = core.length * (chainStart + island * 0.26)
                val offshore = margin * (1.42 + 0.32 * cos(island.toDouble()))
                val size = scale * 0.76 * random.nextDouble(0.035, 0.095)
                val islandCenter = offset(core.center, core.major, core.minor, distanceAlong, offshore)
                land += Footprint(islandCenter, core.major, islandCenter.cross(core.major).normalized(), size * 1.6, size)
            }
        }
    }

    fun generate(continentalFraction: DoubleArray? = null): DoubleArray {
        val elevation = DoubleArray(surface.tileCount) { tile ->
            sample(surface.coordinate(tile), continentalFraction, tile)
        }
        if (settings.erosionStrength > 0) erode(elevation)
        return elevation
    }

    private fun offset(center: Vector3, major: Vector3, minor: Vector3, along: Double, across: Double): Vector3 =
        (center + major * (along / PLANET_RADIUS) + minor * (across / PLANET_RADIUS)).normalized()

    private fun sample(coordinate: SphericalCoordinate, continentalFraction: DoubleArray?, tile: Int): Double {
        val longitude = coordinate.longitudeRadians
        val latitude = coordinate.latitudeRadians
        val latCos = cos(latitude)
        val point = Vector3(latCos * cos(longitude), latCos * sin(longitude), sin(latitude))
        val broad = noise.spherical(longitude, latitude, noiseSalt, settings.continentOctaves, settings.continentScale)
        val regional = noise.spherical(longitude, latitude, noiseSalt + 71, settings.regionalOctaves, settings.regionalScale)
        val detail = noise.spherical(longitude, latitude, noiseSalt + 191, settings.detailOctaves, settings.detailScale)
        val scale = settings.continentScale
        var coast = -1.0
        for (shape in land) {
            val dot = shape.center.dot(point).coerceIn(-1.0, 1.0)
            val angle = acos(dot)
            val tangentLength = sqrt(max(0.0, 1 - dot * dot))
            val tangent = if (tangentLength > 1e-8) (point - shape.center * dot) * (1 / tangentLength) else Vector3(0.0, 0.0, 0.0)
            val along = angle * PLANET_RADIUS * tangent.dot(shape.major) / shape.length
            val across = angle * PLANET_RADIUS * tangent.dot(shape.minor) / shape.breadth
            coast = max(coast, (1 - sqrt(along * along + across * across)) * min(1.0, shape.breadth / (scale * 0.24)))
        }
        coast += 0.27 * broad + 0.10 * regional
        continentalFraction?.set(tile, ((coast + 0.34) / 0.28).coerceIn(0.0, 1.0))
        // Shelf and coastal plain share a gentle gradient, with a steeper drop into the basin.
        val platform = coast.coerceIn(-0.55, 0.60)
        val abyss = ((-coast - 0.13) / 0.60).coerceIn(0.0, 1.0)
        val interior = (coast / 0.34).coerceIn(0.0, 1.0)
        val base = 0.027 + 0.26 * platform - 0.21 * abyss * abyss + 0.06 * abyss * broad

        val ridge = (1 - abs(regional + 0.22 * detail)).coerceIn(0.0, 1.0).pow(2)
        val uplift = settings.mountainRelief * (settings.continentStrength / 0.56) *
            interior * (0.14 * abs(regional) + 0.10 * ridge)
        val roughness = 0.14 + 0.27 * interior + 0.5 * (uplift / 0.25).coerceIn(0.0, 1.0)
        return (settings.baseElevation + settings.continentStrength * base + uplift +
            regional * settings.regionalStrength * roughness + detail * settings.detailStrength * roughness)
            .coerceIn(0.0, 1.0)
    }

    private fun erode(elevation: DoubleArray) {
        val strength = settings.erosionStrength
        val radius = PlanetScale.RADIUS
        val averageTileArea = 4 * PI * radius * radius / surface.tileCount
        val delta = DoubleArray(elevation.size)
        // Short conservative talus relaxation: outgoing material is deposited locally.
        repeat(3) {
            delta.fill(0.0)
            for (i in elevation.indices) {
                if (elevation[i] <= settings.seaLevel) continue
                var destination = -1
                var excess = 0.0
                val neighbors = surface.neighborCount(i)
                for (index in 0 until neighbors) {
                    val next = surface.neighbor(i, index)
                    val distance = surface.distanceRadians(i, next) * radius
                    val drop = elevation[i] - elevation[next] - 0.035 * distance
                    if (drop > excess) { excess = drop; destination = next }
                }
                if (destination >= 0) {
                    // Limit the transfer according to the size of the vertex neighborhood.
                    val volume = excess * min(0.1, 0.8 / neighbors) * strength * surface.areaFraction(i)
                    delta[i] -= volume / surface.areaFraction(i)
                    delta[destination] += volume / surface.areaFraction(destination)
                }
            }
            for (i in elevation.indices) elevation[i] += delta[i]
        }
        // Incise on the same sphere graph used by the live world.
        val topology = HydrologyTopology(DoubleArray(elevation.size) {
            elevation[it] * PlanetScale.METRES_PER_TERRAIN_UNIT
        },
            BooleanArray(elevation.size) { elevation[it] < settings.seaLevel }, surface = surface)
        val original = elevation.copyOf()
        for (position in topology.processingOrder.indices.reversed()) {
            val i = topology.processingOrder[position]
            val downstream = topology.downstreamIndex[i]
            if (downstream < 0 || original[i] <= settings.seaLevel || original[downstream] >= original[i]) continue
            val distance = surface.distanceRadians(i, downstream) * radius
            val area = topology.upstreamLandTileCount[i] * averageTileArea
            val coefficient = strength * 0.12 * sqrt(area) / distance
            val target = (original[i] + coefficient * max(settings.seaLevel, elevation[downstream])) / (1 + coefficient)
            elevation[i] = max(settings.seaLevel, max(original[i] - 0.10 * strength, target))
        }
    }

    companion object {
        // Keep generation controls in world units, independent of display resolution.
        private val PLANET_RADIUS = PlanetScale.RADIUS
    }
}
