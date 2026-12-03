package terra.render

import korlibs.image.bitmap.Bitmap32
import korlibs.image.color.RGBA
import kotlinx.coroutines.CancellationException
import terra.simulation.SimulationProgress
import terra.simulation.WorldRequest
import terra.simulation.WorldSimulation
import terra.world.Vector3
import terra.world.coordinate
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class RegionalLandscapeTest {
    @Test fun wetterDrainageIncisesAndContinuesDownhill() {
        val size = 41
        val centre = size / 2
        val plane = DoubleArray(size * size) { i ->
            val x = i % size
            val y = i / size
            if (y == size - 1) -0.1 else 0.25 + (size - 2 - y) * 0.048 + abs(x - centre) * 0.22
        }
        val erodibility = DoubleArray(plane.size) { 0.8 }
        val dry = erodeLandscape(size, 1.0, plane, plane, DoubleArray(plane.size) { 0.02 }, erodibility) {}
        val wet = erodeLandscape(size, 1.0, plane, plane, DoubleArray(plane.size) { 1.3 }, erodibility) {}
        val middle = centre * size + centre
        assertTrue(wet.height[middle] + 0.01 < dry.height[middle], "Wet ${wet.height[middle]}, dry ${dry.height[middle]}")
        assertTrue(wet.alluvium[middle] > dry.alluvium[middle])
        for (y in 1 until size - 1) {
            assertTrue(wet.height[y * size + centre] > wet.height[(y + 1) * size + centre])
        }
        for (x in 0 until size) assertEquals(-0.1, wet.height[(size - 1) * size + x])
    }

    @Test fun renderedStreamsFollowTheFinalValleyAndRejectAnUphillSpill() {
        val size = 61
        val spacing = 0.14
        fun valley(channel: Int) = DoubleArray(size * size) { i ->
            val x = i % size
            val y = i / size
            if (y == size - 1) -0.01 else 0.015 * (size - 1 - y) + 0.030 * abs(x - channel)
        }
        val rainfall = DoubleArray(size * size) { 2.0 }
        val original = valley(20)
        val final = valley(38)
        val oldWater = landscapeWaterSurface(size, spacing, original, rainfall, null) {}
        val newWater = landscapeWaterSurface(size, spacing, final, rainfall, null) {}
        val row = size - 6
        assertTrue(oldWater.wet[row * size + 20] > 0f)
        assertTrue(newWater.wet[row * size + 38] > 0f)
        assertEquals(0f, newWater.wet[row * size + 20])

        val closed = DoubleArray(size * size) { 0.42 }
        val depression = size / 2 * size + size / 2
        closed[depression] = 0.10
        val inflow = DoubleArray(closed.size).apply { this[depression] = 1000.0 }
        val water = landscapeWaterSurface(size, spacing, closed, rainfall, inflow) {}
        assertEquals(0f, water.wet[depression])
    }

    @Test fun floodedDepressionDoesNotCutAnUphillOutlet() {
        val size = 13
        val centre = size / 2 * size + size / 2
        val basin = DoubleArray(size * size) { 1.25 }.apply { this[centre] = 0.5 }
        val result = erodeLandscape(size, 1.0, basin, basin, DoubleArray(basin.size) { 1.0 },
            DoubleArray(basin.size) { 1.0 }) {}
        assertTrue(result.height[centre] >= basin[centre])
        assertTrue(result.height.all { it.isFinite() && it in 0.5..1.27 })
    }

    @Test fun coastalBackwaterConnectsAcrossAShallowSillAtAMonotoneLevel() {
        val size = 21
        val centre = size / 2
        val channel = doubleArrayOf(0.034, 0.029, 0.024, 0.010, 0.011, 0.017, 0.009, 0.004, -0.002)
        val bed = DoubleArray(size * size) { 0.4 }
        val start = 5 * size + centre
        for ((y, height) in channel.withIndex()) bed[start + y * size] = height
        for (y in 5 + channel.size until size) bed[y * size + centre] = -0.002
        val runoff = DoubleArray(bed.size)
        val inflow = DoubleArray(bed.size).apply { this[start] = 40.0 / CUBIC_METRES_PER_SECOND_PER_FLOW }
        val connected = landscapeWaterSurface(size, 0.15, bed, runoff, inflow) {}
        val depth = assertNotNull(connected.channelDepth)
        for (y in 0 until channel.lastIndex) {
            val index = start + y * size
            assertTrue(connected.wet[index] > 0f)
            assertTrue(depth[index] > 0f)
            assertTrue(bed[index] + depth[index] >= bed[index + size] + depth[index + size] - 1e-8)
        }
        assertTrue(depth[start + 3 * size] > 0.007f)
        val blockedBed = bed.copyOf().apply { this[start + 5 * size] = 0.070 }
        val blocked = landscapeWaterSurface(size, 0.15, blockedBed, runoff, inflow) {}
        assertEquals(0f, assertNotNull(blocked.channelDepth)[start])
        assertEquals(0f, blocked.wet[start + 6 * size])
        val disconnectedSea = bed.copyOf().apply { this[(5 + channel.size) * size + centre] = 0.4 }
        val enclosed = landscapeWaterSurface(size, 0.15, disconnectedSea, runoff, inflow) {}
        assertEquals(1.0, coastalOutletClasses(size, disconnectedSea) {}[start + channel.lastIndex * size])
        assertEquals(0f, assertNotNull(enclosed.channelDepth)[start])
    }

    @Test fun seaLevelChannelReferenceKeepsTheAnalyticCoast() {
        val shore = 0.025
        val floor = shore * 0.04
        assertEquals(floor, resolvedLandscapeBed(shore, 0.0, 0.0))
        assertEquals(floor, resolvedLandscapeBed(shore, 0.0, -0.01))
        assertEquals(floor + 0.002, resolvedLandscapeBed(shore, 0.0, 0.002))
        assertTrue(resolvedLandscapeBed(-0.002, -0.002, 0.001) < 0.0)
        assertTrue(resolvedLandscapeBed(-0.002, -0.002, 0.003) > 0.0)
    }

    @Test fun lakeWaterEntersOnlyAfterAConnectedSillAndStaysInsideItsBasin() {
        val size = 9
        val bed = DoubleArray(size * size) { 0.8 }
        val owner = IntArray(bed.size)
        val bottom = 4 * size + 2
        val sill = bottom + 1
        val sidePool = bottom + 2
        val otherBasin = bottom + 3
        bed[bottom] = 0.10
        bed[sill] = 0.24
        bed[sidePool] = 0.16
        bed[otherBasin] = 0.14
        owner[otherBasin] = 1
        val seed = DoubleArray(bed.size) { Double.POSITIVE_INFINITY }.apply { this[bottom] = 0.10 }
        val gates = lakeGates(size, bed, owner, doubleArrayOf(0.40, 0.35), seed) {}
        assertEquals(0.10, gates[bottom])
        assertEquals(0.24, gates[sidePool])
        assertEquals(Double.POSITIVE_INFINITY, gates[otherBasin])
        val packedGate = decodeLakeGate(encodeLakeGate(gates[sidePool] - bed[sidePool]))
        assertTrue(packedGate >= 0.08 && packedGate < 0.086)
        val trapped = lakeGates(size, bed, owner, doubleArrayOf(0.22, 0.35), seed) {}
        assertEquals(Double.POSITIVE_INFINITY, trapped[sidePool])
    }

    @Test fun fullyRefinedDryCellDiscardsTheRegionalLakeSample() {
        val address = LandscapeAddress.at(Vector3(1.0, 0.0, 0.0))
        val wet = RegionalLandscape(address, Bitmap32(REGIONAL_SIZE, REGIONAL_SIZE, premultiplied = true).apply {
            ints.fill(RGBA(128, 0, encodeLakeGate(0.010), 255 - FIRST_LAKE_CODE).value)
        }, intArrayOf(7))
        val dry = RegionalLandscape(address, Bitmap32(REGIONAL_SIZE, REGIONAL_SIZE, premultiplied = true).apply {
            ints.fill(RGBA(128, 0, 0, 255).value)
        }, intArrayOf(7))
        val blend = RegionalCoverage(listOf(RegionalPage(wet, 1.0, dry, 0.5)))
        val sample = assertNotNull(blend.sample(address.centre))
        assertEquals(7, sample.lake.id)
        assertEquals(0.5, sample.lake.coverage)
        assertEquals(0.0, sample.wet)
        assertEquals(0.0, sample.channelDepth)
        val refined = RegionalCoverage(listOf(RegionalPage(wet, 1.0, dry, 1.0)))
        assertEquals(RegionalLandscape.LakeSample.Dry, refined.sample(address.centre)?.lake)
    }

    @Test fun majorRiverCrossingsAreSharedAcrossNeighboursAndResolutions() {
        val west = LandscapeAddress(LandscapeFace.POSITIVE_X, 63, 63)
        val east = west.offset(1, 0)
        val reach = PlanetChannels.Reach(west.point(-0.2, 0.31), west.point(2.2, 0.54),
            0.085, 0.052, 0.34, 8900.0, 0.0)
        val channels = PlanetChannels(Bitmap32(1, 1), 1, 1, 0, listOf(reach))
        val a = inlandRiverCrossings(west, REGIONAL_SIZE - 1, 15, channels).single()
        val b = inlandRiverCrossings(east, REGIONAL_SIZE - 1, 15, channels).single()
        val fine = inlandRiverCrossings(west, AERIAL_SIZE - 1, 30, channels).single()
        assertEquals(15 + REGIONAL_SIZE - 1, a.endX)
        assertEquals(15, b.startX)
        assertEquals(a.endY, b.startY)
        assertEquals(a.endY * 2, fine.endY)
        assertEquals(a.discharge, b.discharge)
    }

    @Test fun majorRiverUsesTheSupportedValleyAndRejectsADeepBarrier() {
        val size = 65
        val channel = RiverCrossing(5, 32, 59, 32, 8000.0, 0.35)
        val bed = DoubleArray(size * size) { i ->
            val x = i % size
            val valley = 32 + minOf(6, (x - 5).coerceAtLeast(0), (59 - x).coerceAtLeast(0))
            0.100 - x * 0.0006 + abs(i / size - valley) * 0.004
        }
        val (path, level) = assertNotNull(traceInlandRiver(size, 0.15, bed, channel) {})
        assertEquals(32 * size + 5, path.first())
        assertEquals(32 * size + 59, path.last())
        assertTrue(path[30] / size > 35)
        for (i in 0 until path.lastIndex) assertTrue(level[i] >= level[i + 1])
        val cover = FloatArray(bed.size)
        val depth = FloatArray(bed.size)
        val sediment = FloatArray(bed.size)
        paintInlandRiver(size, 0.15, bed, path, level, channel.width, cover, depth, sediment)
        assertTrue(path.all { cover[it] > 0.5f && depth[it] > 0f })
        assertTrue(sediment.any { it > 0f })
        assertEquals(0f, sediment[30])
        for (y in 0 until size) bed[y * size + 38] += 0.080
        assertNull(traceInlandRiver(size, 0.15, bed, channel) {})
    }

    @Test fun sedimentReachesShallowShelfNearTheMouth() {
        val size = 43
        val shoreline = 35
        val centre = size / 2
        val terrain = DoubleArray(size * size) { i ->
            val x = i % size
            val y = i / size
            when {
                y >= shoreline + 3 -> -0.2
                y >= shoreline -> -0.014
                else -> 0.2 + (shoreline - y) * 0.067 + abs(x - centre) * 0.23
            }
        }
        val result = erodeLandscape(size, 1.5, terrain, terrain, DoubleArray(terrain.size) { 2.0 },
            DoubleArray(terrain.size) { 0.9 }) {}
        val mouth = shoreline * size + centre
        assertTrue(result.height[mouth] > terrain[mouth])
        assertTrue(result.alluvium[mouth] > 0.0)
        assertEquals(terrain[mouth + size * 3], result.height[mouth + size * 3])
    }

    @Test fun neighbouringChildrenShareBorderDataRegardlessOfOrderAndWeather() {
        val simulation = WorldSimulation(WorldRequest(frequency = 8))
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val atlas = GlobeFields(surface)
        val fields = atlas.physical(snapshot)
        val summit = (0 until surface.tileCount).maxBy(snapshot.world::heightMetres)
        val address = LandscapeAddress.at(surface.unitPosition(summit))
        val west = address.copy(x = address.x and 1.inv())
        val east = west.copy(x = west.x + 1)
        val builder = CanonicalLandscapeBuilder()
        assertFailsWith<CancellationException> {
            builder.build(west, fields, snapshot) { throw CancellationException() }
        }
        val a = builder.build(west, fields, snapshot) {}
        val b = builder.build(east, fields, snapshot) {}
        var hasRelief = false
        for (y in 0 until REGIONAL_SIZE) {
            val i = y * REGIONAL_SIZE
            assertEquals(a.texture.ints[i + REGIONAL_SIZE - 1], b.texture.ints[i], "shared border row $y")
            hasRelief = hasRelief || RGBA(b.texture.ints[i]).r != 128 || RGBA(b.texture.ints[i]).g != 0
        }
        assertTrue(hasRelief, "The siblings should inherit a nonzero parent residual along this border")

        simulation.advance(snapshot.weather.updateSeconds * 4)
        val later = simulation.snapshot(snapshot.progress)
        assertEquals(LandscapeRevision(snapshot), LandscapeRevision(later))
        val rebuild = CanonicalLandscapeBuilder()
        val updated = atlas.physical(later)
        val newB = rebuild.build(east, updated, later) {}
        val newA = rebuild.build(west, updated, later) {}
        assertContentEquals(b.texture.ints, newB.texture.ints)
        assertContentEquals(a.texture.ints, newA.texture.ints)
    }

    @Test fun cubeFacesOwnCellsAcrossEdgesAndTheAntimeridian() {
        for (face in LandscapeFace.entries) {
            val address = LandscapeAddress(face, LANDSCAPE_FACE_TILES - 1, 54)
            assertEquals(address, LandscapeAddress.at(address.centre))
            val adjacent = address.offset(1, 0)
            assertTrue(address.face != adjacent.face)
            for (i in 0..16) {
                val t = i / 16.0
                val p = address.point(1.0, t)
                val q = if (face == LandscapeFace.POSITIVE_Z || face == LandscapeFace.NEGATIVE_Z) {
                    adjacent.point(t, if (face == LandscapeFace.POSITIVE_Z) 1.0 else 0.0)
                } else {
                    adjacent.point(if (face == LandscapeFace.POSITIVE_X || face == LandscapeFace.POSITIVE_Y) 1.0 else 0.0, t)
                }
                assertTrue((p - q).length() < 1e-12, "$address to $adjacent at $t")
            }
        }
        assertEquals(LandscapeFace.NEGATIVE_X, LandscapeAddress.at(Vector3(-1.0, 0.0, 0.0)).face)
        assertEquals(LandscapeFace.POSITIVE_Z, LandscapeAddress.at(Vector3(0.0, 0.0, 1.0)).face)
    }

    @Test fun macroBordersAndCubeSeamsReturnToTheSameGlobalBed() {
        val simulation = WorldSimulation(WorldRequest(frequency = 8))
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val fields = GlobeFields(snapshot.world.surface).physical(snapshot)
        val edge = LandscapeFace.entries.flatMap { face ->
            (0 until LANDSCAPE_FACE_TILES).map { LandscapeAddress(face, LANDSCAPE_FACE_TILES - 1, it) }
        }.maxBy { fields.coarse(it.point(1.0, 0.5)).first }
        val otherFace = edge.offset(1, 0)
        val otherParent = edge.copy(x = edge.x - 2)
        val builder = CanonicalLandscapeBuilder()
        val a = builder.build(edge, fields, snapshot) {}
        val b = builder.build(otherFace, fields, snapshot) {}
        val c = builder.build(otherParent, fields, snapshot) {}
        for (i in 0..20) {
            val t = i / 20.0
            val world = edge.point(1.0, t)
            assertEquals(a.sampleInChart(world, 1.0).height, b.sampleInChart(world, 1.0).height, 1e-9)
            assertEquals(0.0, a.sampleInChart(world, 1.0).height, 1e-9)
            assertEquals(0.0, c.sampleInChart(otherParent.point(1.0, t), 1.0).height, 1e-9)
        }
    }

    @Test fun exteriorRunoffStopsAtFirstEntryEvenWhenAReachLeavesAndReturns() {
        val size = 5
        val route = intArrayOf(5, 6, 7, 2, 3, 8, 9)
        val member = route.toSet()
        val receiver = IntArray(size * size) { -1 }
        for ((from, to) in route.toList().zipWithNext()) receiver[from] = to
        val order = (receiver.indices.filter { it !in member } + route.reversed()).toIntArray()
        val graph = LandscapeDrainage(order, receiver, DoubleArray(receiver.size), DoubleArray(receiver.size))
        val rain = DoubleArray(receiver.size) { if (it in member) 1.0 else 0.0 }
        val flow = transferExteriorRunoff(size, graph, rain, 21, 1, 1, 2) {}
        assertEquals(3.0, flow.sum())
        assertEquals(1.0, flow[1 * 21 + 1])
        assertEquals(2.0, flow[1 * 21 + 19])

        val external = DoubleArray(receiver.size).apply {
            this[5] = 9.0
            this[6] = 5.0
        }
        val fromParent = transferExteriorRunoff(size, graph, rain, 21, 1, 1, 2, external) {}
        assertEquals(17.0, fromParent.sum())
        assertEquals(15.0, fromParent[1 * 21 + 1])
        assertEquals(2.0, fromParent[1 * 21 + 19])
    }

    @Test fun neighboringPagesKeepTheirPositionAndFixedCameraWhenPublished() {
        val simulation = WorldSimulation(WorldRequest(frequency = 5))
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val fields = GlobeFields(snapshot.world.surface).physical(snapshot)
        val address = LandscapeAddress.at(Vector3(1.0, 0.0, 0.0))
        val next = address.offset(1, 0)
        fun patch(address: LandscapeAddress, height: Int) = RegionalLandscape(address,
            Bitmap32(REGIONAL_SIZE, REGIONAL_SIZE, premultiplied = true).apply {
                ints.fill(RGBA(height ushr 8, height and 255, 0, 255).value)
            })
        val first = patch(address, 33000)
        val neighbor = patch(next, 33500)
        val residency = RegionalResidency()
        val revision = LandscapeRevision(snapshot)
        val firstKey = LandscapeKey(revision, address)
        val neighborKey = LandscapeKey(revision, next)
        assertTrue(residency.publish(firstKey, first, revision))
        assertTrue(residency.advance(revision, 1.0))
        val resident = residency.coverage(revision, 1.0)
        val coordinate = address.centre.coordinate()
        val projection = GlobeProjection(coordinate.longitudeRadians, coordinate.latitudeRadians)
        val before = PlanetCamera(projection, 1080.0, 760.0, 10.0, 1.1, fields, regions = resident)
        val beforeHit = assertNotNull(before.pointAt(540.0, 670.0))
        assertNull(resident.sample(next.centre))
        val future = revision.copy(generation = revision.generation + 1)
        assertFalse(residency.publish(neighborKey, neighbor, future))
        assertEquals(resident, residency.coverage(revision, 1.0))
        assertTrue(residency.coverage(future, 1.0).pages.isEmpty())
        assertTrue(residency.publish(neighborKey, neighbor, revision))
        for (step in 0..4) {
            if (step > 0) assertTrue(residency.advance(revision, 0.25))
            val coverage = residency.coverage(revision, 1.0)
            val after = PlanetCamera(projection, 1080.0, 760.0, 10.0, 1.1, fields, regions = coverage)
            assertEquals(before.eye, after.eye)
            assertEquals(beforeHit, after.pointAt(540.0, 670.0))
            assertEquals(resident.sample(address.centre), coverage.sample(address.centre))
            assertEquals(if (step == 0) null else step * 0.25, coverage.sample(next.centre)?.weight)
            val reversed = RegionalCoverage(coverage.pages.reversed())
            assertEquals(coverage.sample(address.centre), reversed.sample(address.centre))
            assertEquals(coverage.sample(next.centre), reversed.sample(next.centre))
        }
        assertTrue(residency.retain(revision, setOf(next)))
        assertFalse(residency.contains(firstKey))
        assertTrue(residency.contains(neighborKey))
    }

    @Test fun aerialRefinementRetainsTheRegionalBorderAndUsesOnePublicationWeight() {
        val simulation = WorldSimulation(WorldRequest(frequency = 8))
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val fields = GlobeFields(surface).physical(snapshot)
        val summit = (0 until surface.tileCount).maxBy(snapshot.world::heightMetres)
        val address = LandscapeAddress.at(surface.unitPosition(summit))
        val builder = CanonicalLandscapeBuilder()
        val regional = builder.build(address, fields, snapshot) {}
        val aerial = builder.build(address, fields, snapshot, aerial = true, regional = regional) {}
        val coldAerial = CanonicalLandscapeBuilder().build(address, fields, snapshot, aerial = true) {}
        assertContentEquals(aerial.texture.ints, coldAerial.texture.ints)
        assertEquals(REGIONAL_SIZE, regional.texture.width)
        assertEquals(AERIAL_SIZE, aerial.texture.width)
        for (i in 0 until REGIONAL_SIZE) {
            assertEquals(regional.texture.ints[i], aerial.texture.ints[i * 2])
            assertEquals(regional.texture.ints[i * REGIONAL_SIZE], aerial.texture.ints[i * 2 * AERIAL_SIZE])
        }
        for (i in 0 until AERIAL_SIZE) {
            val t = i / (AERIAL_SIZE - 1.0)
            for (point in listOf(address.point(0.0, t), address.point(t, 0.0), address.point(1.0, t), address.point(t, 1.0))) {
                val a = regional.sampleInChart(point, 1.0)
                val b = aerial.sampleInChart(point, 1.0)
                assertEquals(a.height, b.height, 1e-9)
                assertEquals(a.alluvium, b.alluvium, 1e-9)
            }
        }
        val revision = LandscapeRevision(snapshot)
        val key = LandscapeKey(revision, address)
        val residency = RegionalResidency()
        assertTrue(residency.publish(key, regional, revision, opacity = 1.0))
        val point = address.centre
        val before = assertNotNull(residency.coverage(revision, 1.0).sample(point))
        assertTrue(residency.refine(key, aerial))
        assertEquals(before, residency.coverage(revision, 1.0).sample(point))
        assertTrue(residency.advance(revision, 0.5 / 0.58))
        val blend = assertNotNull(residency.coverage(revision, 1.0).sample(point))
        val fine = assertNotNull(aerial.sample(point, 1.0))
        assertEquals((before.height + fine.height) * 0.5, blend.height, 1e-9)
        assertEquals(1.0, blend.weight)
    }

    @Test fun aerialFilterPreservesTheParentRampAndRetainsLocalRelief() {
        val size = 19
        val centre = size * (size / 2) + size / 2
        val values = DoubleArray(size * size) { 3.0 + 0.2 * (it % size) - 0.15 * (it / size) }
        val ramp = aerialHighPass(size, 0.3, values) {}
        assertEquals(0.0, ramp[centre], 1e-9)
        values[centre] += 0.35
        val peak = aerialHighPass(size, 0.3, values) {}
        assertTrue(peak[centre] in 0.34..0.35)
    }

    @Test fun pickedSlantRayMeetsTheRefinedSurface() {
        val request = WorldRequest(frequency = 8)
        val simulation = WorldSimulation(request)
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val fields = GlobeFields(surface).physical(snapshot)
        val tile = (0 until surface.tileCount).maxBy(snapshot.world::heightMetres)
        val coordinate = surface.unitPosition(tile).coordinate()
        val projection = GlobeProjection(coordinate.longitudeRadians, coordinate.latitudeRadians)
        val address = LandscapeAddress.at(projection.forward)
        val builder = CanonicalLandscapeBuilder()
        val regions = RegionalCoverage(listOf(RegionalPage(builder.build(address, fields, snapshot) {}, 1.0)))
        val camera = PlanetCamera(projection, 1000.0, 720.0, 12.0, 0.96, fields, regions = regions)
        for (x in listOf(200.0, 500.0, 800.0)) {
            val ray = camera.ray(x, 400.0)
            val hit = assertNotNull(camera.pointAt(x, 400.0))
            var reference = 0.0
            while (reference < 60) {
                val position = camera.eye + ray * reference
                if (position.length() - PLANET_RADIUS_KM <= fields.height(position.normalized(), reference, regions)) break
                reference += 0.015
            }
            assertTrue(reference < 60)
            assertTrue((hit - (camera.eye + ray * reference).normalized()).length() * PLANET_RADIUS_KM < 0.06)
        }
    }
}
