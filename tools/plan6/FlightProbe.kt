package terra

import korlibs.korge.view.Stage
import korlibs.korge.view.renderToBitmap
import korlibs.math.geom.Rectangle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import terra.climate.YEAR_SECONDS
import terra.render.*
import terra.simulation.*
import terra.world.Vector3
import terra.world.coordinate
import kotlin.math.PI
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.sin
import kotlin.time.measureTime
import kotlin.time.measureTimedValue

internal suspend fun Stage.captureFlight() {
    val seed = System.getenv("FLIGHT_SEED")?.toInt() ?: WorldRequest().seed
    val site = System.getenv("FLIGHT_SITE") ?: "mountain"
    val ageMyr = System.getenv("FLIGHT_AGE_MYR")?.toLong() ?: if (site == "polar") 1L else 0L
    require(ageMyr >= 0)
    val snapshot = withContext(Dispatchers.Default) {
        val simulation = WorldSimulation(WorldRequest(seed = seed))
        if (ageMyr > 0) simulation.advance(ageMyr * 1_000_000.0 * YEAR_SECONDS)
        simulation.snapshot(SimulationProgress(0, simulation.completedSeconds, 0.0, 0.0, true, 0.0, false))
    }
    val surface = snapshot.world.surface
    val fields = withContext(Dispatchers.Default) { GlobeFields(surface).physical(snapshot) }
    val aircraft = checkNotNull(MountainFlyover.find(snapshot, fields)).aircraft()
    val scenic = when (site) {
        "mountain" -> aircraft
        "nadir" -> aircraft.copy(tilt = 0.0)
        "coast" -> coastAtCruise(snapshot, fields)
        "ocean" -> oceanAtCruise(snapshot)
        "estuary" -> estuaryAtCruise(fields)
        "outlet" -> riverOutletAtCruise()
        "lake" -> lakeAtCruise(snapshot)
        "upland", "polar", "glacier" -> broadTerrainAtCruise(snapshot, site)
        "glacier-margin" -> glacierMarginAtCruise(snapshot)
        "lowland", "lowland-oblique" -> lowlandAtCruise(snapshot, fields, across = site == "lowland-oblique")
        else -> error("Unknown FLIGHT_SITE $site")
    }
    val preset = System.getenv("FLIGHT_POSE")?.let { encoded ->
        val numbers = encoded.split(',').map(String::toDouble)
        require(numbers.size == 6) { "Expected x,y,z,altitude,heading,tilt" }
        val point = Vector3(numbers[0], numbers[1], numbers[2]).normalized()
        val coordinates = point.coordinate()
        val clearance = numbers[3] - fields.referenceHeight(point, scenic.range)
        ScenicView(GlobeProjection(coordinates.longitudeRadians, coordinates.latitudeRadians), clearance,
            numbers[5], numbers[4])
    } ?: scenic
    if (System.getenv("FLIGHT_ROUTE") != null) {
        probeFlightRoute(snapshot, preset)
        kotlin.system.exitProcess(0)
    }
    val view = PlanetSurfaceView(surface)
    addChild(view)
    val lowSun = System.getenv("FLIGHT_SUN") == "low"
    val sunTangent = preset.projection.up * 0.5 - preset.projection.right * 0.6
    val sun = if (lowSun) (sunTangent.normalized() + preset.projection.forward * kotlin.math.tan(8 * PI / 180)).normalized()
        else (preset.projection.forward * 0.5 + sunTangent).normalized()
    if (System.getenv("FLIGHT_GPU_ROUTE") != null) {
        val frames = recordGpuRoute(snapshot, preset)
        auditGpuTerrain(fields, preset, frames.first().camera.regions, sun, frames)
        kotlin.system.exitProcess(0)
    }
    fun camera(regions: RegionalCoverage) = PlanetCamera(preset.projection, 1080.0, 760.0, preset.range, preset.tilt,
        fields, preset.heading, regions = regions)
    val reference = camera(RegionalCoverage.Empty)
    val addresses = linkedSetOf(LandscapeAddress.at(reference.zenith))
    for (y in 4 downTo 1) for (x in 0..4) {
        val hit = reference.pointAt(x * 270.0, y * 190.0) ?: continue
        addresses += LandscapeAddress.at(hit)
    }
    val useAerial = System.getenv("FLIGHT_CASCADE") != null
    val tiles = withContext(Dispatchers.Default) {
        val builder = CanonicalLandscapeBuilder()
        addresses.take(REGION_ATLAS_CAPACITY).map {
            val (tile, seconds) = measureTimedValue { builder.build(it, fields, snapshot) {} }
            println("FLIGHT tile=${it.index} spacing=${it.spacing(REGIONAL_SIZE)} km build=$seconds")
            if (!useAerial) RegionalPage(tile, 1.0) else {
                val (aerial, elapsed) = measureTimedValue { builder.build(it, fields, snapshot, aerial = true, regional = tile) {} }
                println("FLIGHT aerial tile=${it.index} spacing=${it.spacing(AERIAL_SIZE)} km build=$elapsed")
                RegionalPage(tile, 1.0, aerial, 1.0)
            }
        }
    }
    if (System.getenv("FLIGHT_GPU_MESH") != null) {
        auditGpuTerrain(fields, preset, RegionalCoverage(tiles.take(4)), sun)
        kotlin.system.exitProcess(0)
    }
    val wetNodes = tiles.sumOf { page ->
        val texture = (page.aerial ?: page.landscape).texture
        texture.ints.count { color ->
            val code = korlibs.image.color.RGBA(color)
            255 - code.a < FIRST_LAKE_CODE && (code.b and 15) != 0
        }
    }
    val lakeNodes = tiles.sumOf { page ->
        (page.aerial ?: page.landscape).texture.ints.count { 255 - korlibs.image.color.RGBA(it).a >= FIRST_LAKE_CODE }
    }
    println("FLIGHT stream coverage nodes=$wetNodes")
    println("FLIGHT connected lake candidate nodes=$lakeNodes")
    if (useAerial) reportAerialGeometry(tiles)
    if (site == "lake") reportLakeLevels(fields, RegionalCoverage(tiles))
    if (System.getenv("FLIGHT_RAYS") != null) {
        auditFlightRays(view, fields, preset, RegionalCoverage(tiles), sun)
        kotlin.system.exitProcess(0)
    }
    if (System.getenv("FLIGHT_RENDER_TIMES") != null) {
        view.present(fields, camera(RegionalCoverage(tiles)), null, false, sun)
        val viewport = Rectangle(0, 0, 1080, 760)
        val timings = List(40) { measureTime { view.renderToBitmap(region = viewport) } }.drop(10).sorted()
        println("FLIGHT fully refined render p50=${timings[15]} p95=${timings[28]}")
        kotlin.system.exitProcess(0)
    }
    println("FLIGHT pose=${preset.projection.forward} altitude=${reference.altitude} heading=${preset.heading} tilt=${preset.tilt} sun=$sun")
    if (site.startsWith("glacier")) reportVisibleGlacier(snapshot, camera(RegionalCoverage(tiles)))
    val version = if (System.getenv("FLIGHT_CASCADE") != null) "cascade" else "canonical"
    val scene = if (site == "mountain") "" else "-$site"
    val age = if (System.getenv("FLIGHT_AGE_MYR") != null) "-${ageMyr}myr" else ""
    val prefix = "${checkNotNull(System.getenv("FLIGHT_OUT"))}/$version-$seed$scene$age${if (lowSun) "-low-sun" else ""}"
    suspend fun capture(label: String, pages: List<RegionalPage>) =
        view.run {
            present(fields, camera(RegionalCoverage(pages)), null, false, sun)
            captureFixedFrame("$prefix-$label.png")
        }
    capture("fallback", emptyList())
    val first = capture("first", tiles.take(1))
    val publication = capture("publication", tiles.mapIndexed { index, page -> if (index == 0) page else page.copy(opacity = 0.0) })
    compareFlightFrames("pre-publication vs publication", first, publication)
    if (useAerial) {
        val regional = capture("regional", tiles.map { it.copy(aerial = null, aerialWeight = 0.0) })
        val pending = capture("aerial-publication", tiles.map { it.copy(aerialWeight = 0.0) })
        compareFlightFrames("regional vs aerial at publication", regional, pending)
    }
    val ready = capture("ready", tiles)
    view.present(fields, camera(RegionalCoverage.Empty), null, false, sun)
    val reversed = capture("reverse-order", tiles.reversed())
    compareFlightFrames("canonical atlas order", ready, reversed)
    kotlin.system.exitProcess(0)
}

private fun oceanAtCruise(snapshot: WorldPresentationSnapshot): ScenicView {
    val world = snapshot.world
    val surface = world.surface
    val tile = (0 until surface.tileCount).minBy(world::heightMetres)
    val point = surface.unitPosition(tile).coordinate()
    return ScenicView(GlobeProjection(point.longitudeRadians, point.latitudeRadians), 10.0, 80 * PI / 180)
}

private fun broadTerrainAtCruise(snapshot: WorldPresentationSnapshot, site: String): ScenicView {
    val surface = snapshot.world.surface
    val world = snapshot.world
    val normals = snapshot.weather.normals
    fun relief(tile: Int): Double {
        val base = world.heightMetres(tile)
        return (0 until surface.neighborCount(tile)).maxOf { edge ->
            kotlin.math.abs(world.heightMetres(surface.neighbor(tile, edge)) - base)
        }
    }
    val land = (0 until surface.tileCount).filter { !world.isOcean(it) }
    val maxIce = land.maxOf(snapshot.weather::landIceFractionAtSurfaceTile)
    val candidates = if (site == "glacier") land.filter { snapshot.weather.landIceMetresAtSurfaceTile(it) >= 5.0 } else land
    check(candidates.isNotEmpty()) { "No simulated grounded ice at least 5 m thick. Maximum ice fraction=$maxIce" }
    val tile = candidates.maxBy {
        val spread = relief(it)
        val height = world.heightMetres(it)
        if (site == "glacier") {
            val neighbors = (0 until surface.neighborCount(it)).map { edge -> surface.neighbor(it, edge) }
            val margin = 1 - neighbors.minOf(snapshot.weather::landIceFractionAtSurfaceTile)
            smoothRange(150.0, 900.0, spread) * smoothRange(200.0, 1600.0, height) * (0.3 + 0.7 * margin)
        } else if (site == "polar") {
            val cold = 1 - smoothRange(-6.0, 8.0, normals.warmestSeasonC(it))
            val ice = snapshot.weather.landIceFractionAtSurfaceTile(it)
            if (maxIce > 0.05) ice * (0.3 + 0.7 * smoothRange(80.0, 650.0, spread))
            else smoothRange(0.50, 0.91, kotlin.math.abs(surface.unitPosition(it).z)) *
                (0.4 + 0.6 * cold) * (0.5 + 0.5 * smoothRange(120.0, 850.0, height)) *
                (0.4 + 0.6 * smoothRange(100.0, 850.0, spread))
        } else {
            smoothRange(650.0, 1700.0, normals.annualPrecipitationMm(it)) *
                smoothRange(8.0, 19.0, normals.warmestSeasonC(it)) *
                smoothRange(140.0, 500.0, height) * (1 - smoothRange(950.0, 2200.0, height)) *
                smoothRange(70.0, 300.0, spread) * (1 - smoothRange(500.0, 1200.0, spread))
        }
    }
    println("FLIGHT $site tile=$tile elevation=${world.heightMetres(tile)} m, relief=${relief(tile)} m, " +
        "annual precipitation=${normals.annualPrecipitationMm(tile)} mm, " +
        "ice=${snapshot.weather.landIceFractionAtSurfaceTile(tile)}, max land ice=$maxIce, " +
        "ice thickness=${snapshot.weather.landIceMetresAtSurfaceTile(tile)} m, " +
        "latitude=${surface.unitPosition(tile).coordinate().latitudeRadians * 180 / PI} degrees")
    val uphill = (0 until surface.neighborCount(tile)).map { surface.neighbor(tile, it) }.maxBy(world::heightMetres)
    return terrainLook(surface.unitPosition(tile), surface.unitPosition(uphill))
}

private fun lowlandAtCruise(snapshot: WorldPresentationSnapshot, fields: PhysicalGlobeFields, across: Boolean): ScenicView {
    val reach = fields.channels.reaches.maxBy { candidate ->
        val p = candidate.pointAt(0.5)
        val (coarse, ruggedness) = fields.coarse(p)
        val height = fields.coast(p, coarse, ruggedness)
        val tile = snapshot.world.surface.tileAtVector(p.x, p.y, p.z)
        smoothRange(0.035, 0.09, height) * (1 - smoothRange(0.3, 0.75, height)) *
            (1 - smoothRange(0.04, 0.24, ruggedness)) * smoothRange(250.0, 8000.0, candidate.discharge) *
            smoothRange(700.0, 1900.0, snapshot.weather.normals.annualPrecipitationMm(tile))
    }
    val target = reach.pointAt(0.5)
    println("FLIGHT lowland discharge=${reach.discharge} m³/s elevation=${fields.coarse(target).first * 1000} m " +
        "coarse reach levels=${reach.sourceLevel},${reach.outletLevel} km")
    val tangent = target.cross(reach.start).normalized()
    val ahead = if (across) (target + tangent).normalized() else reach.start
    return terrainLook(target, ahead)
}

private fun terrainLook(target: Vector3, ahead: Vector3): ScenicView {
    val tangent = (ahead - target * target.dot(ahead)).normalized()
    val eye = (target - tangent * (10.0 / PLANET_RADIUS_KM)).normalized().coordinate()
    val projection = GlobeProjection(eye.longitudeRadians, eye.latitudeRadians)
    return ScenicView(projection, 10.0, 55 * PI / 180,
        atan2(tangent.dot(projection.right), tangent.dot(projection.up)))
}

private fun glacierMarginAtCruise(snapshot: WorldPresentationSnapshot): ScenicView {
    val surface = snapshot.world.surface
    val world = snapshot.world
    val weather = snapshot.weather
    val edges = sequence {
        for (tile in 0 until surface.tileCount) {
            if (world.isOcean(tile) || weather.landIceMetresAtSurfaceTile(tile) < 5.0) continue
            for (edge in 0 until surface.neighborCount(tile)) {
                val neighbor = surface.neighbor(tile, edge)
                if (!world.isOcean(neighbor) && weather.landIceFractionAtSurfaceTile(neighbor) < 0.05) yield(tile to neighbor)
            }
        }
    }
    val (frozen, dry) = checkNotNull(edges.maxByOrNull { (frozen, dry) ->
        val high = maxOf(world.heightMetres(frozen), world.heightMetres(dry))
        val relief = kotlin.math.abs(world.heightMetres(frozen) - world.heightMetres(dry))
        smoothRange(220.0, 1250.0, high) * smoothRange(75.0, 550.0, relief) * (1 - smoothRange(700.0, 1600.0, relief))
    }) { "No ice-to-land margin in this snapshot" }
    val icePoint = surface.unitPosition(frozen)
    val dryPoint = surface.unitPosition(dry)
    val margin = (icePoint + dryPoint).normalized()
    println("FLIGHT glacier margin ice tile=$frozen thickness=${weather.landIceMetresAtSurfaceTile(frozen)} m dry tile=$dry")
    return terrainLook(margin, (margin + icePoint.cross(dryPoint).normalized()).normalized())
}

private fun reportVisibleGlacier(snapshot: WorldPresentationSnapshot, camera: PlanetCamera) {
    val surface = snapshot.world.surface
    val weather = snapshot.weather
    var landSamples = 0
    var iceSamples = 0
    var maxThickness = 0.0
    for (y in 10 until 760 step 20) for (x in 10 until 1080 step 20) {
        val point = camera.pointAt(x.toDouble(), y.toDouble()) ?: continue
        val tile = surface.tileAtVector(point.x, point.y, point.z)
        if (snapshot.world.isOcean(tile)) continue
        landSamples++
        val thickness = weather.landIceMetresAtSurfaceTile(tile)
        if (thickness >= 5.0) iceSamples++
        maxThickness = maxOf(maxThickness, thickness)
    }
    println("FLIGHT glacier projected grid nearest-tile land samples=$landSamples thick ice samples=$iceSamples max thickness=$maxThickness m")
}

private fun reportAerialGeometry(tiles: List<RegionalPage>) {
    val pointChanges = ArrayList<Double>()
    val blockChanges = ArrayList<Double>()
    for (page in tiles) {
        val fine = page.aerial ?: continue
        for (by in 0 until 8) for (bx in 0 until 8) {
            var total = 0.0
            for (y in 0 until 8) for (x in 0 until 8) {
                val u = (bx * 8 + x + 0.5) / 64.0
                val v = (by * 8 + y + 0.5) / 64.0
                val delta = fine.heightAt(u, v) - page.landscape.heightAt(u, v)
                pointChanges += kotlin.math.abs(delta) * 1000.0
                total += delta
            }
            blockChanges += kotlin.math.abs(total) * 1000.0 / 64.0
        }
    }
    fun p95(values: List<Double>) = values.sorted().let { it[(it.size * 0.95).toInt()] }
    println("FLIGHT aerial displacement samples=${pointChanges.size} p95=${p95(pointChanges)} m max=${pointChanges.max()} m, block-mean p95=${p95(blockChanges)} m")
}


private fun coastAtCruise(snapshot: WorldPresentationSnapshot, fields: PhysicalGlobeFields): ScenicView {
    val coast = checkNotNull(CoastalFlyover.find(snapshot.world))
    val source = coast.projection
    val inward = source.up * cos(coast.heading) + source.right * sin(coast.heading)
    fun point(distance: Double) =
        source.forward * cos(distance / PLANET_RADIUS_KM) + inward * sin(distance / PLANET_RADIUS_KM)
    val shoreline = (0..450 step 2).first { distance ->
        val p = point(distance.toDouble())
        val (height, ruggedness) = fields.coarse(p)
        fields.coast(p, height, ruggedness) > 0.0
    }
    val eye = point(shoreline - 12.0).coordinate()
    val target = point(shoreline + 10.0)
    val projection = GlobeProjection(eye.longitudeRadians, eye.latitudeRadians)
    return ScenicView(projection, 10.0, 65 * PI / 180,
        atan2(target.dot(projection.right), target.dot(projection.up)))
}


private fun estuaryAtCruise(fields: PhysicalGlobeFields): ScenicView {
    fun shore(p: Vector3): Double {
        val (height, ruggedness) = fields.coarse(p)
        return fields.coast(p, height, ruggedness)
    }
    val reach = fields.channels.reaches.filter { it.outletLevel == 0.0 && shore(it.end) < 0.0 && shore(it.start) > 0.0 }
        .maxBy { it.width }
    var land = 0.0
    var sea = 1.0
    repeat(23) {
        val t = (land + sea) * 0.5
        if (shore(reach.pointAt(t)) > 0.0) land = t else sea = t
    }
    val mouth = reach.pointAt((land + sea) * 0.5)
    val inland = (reach.start - mouth * reach.start.dot(mouth)).normalized()
    val eye = (mouth - inland * (7.0 / PLANET_RADIUS_KM)).normalized().coordinate()
    val target = (mouth + inland * (11.0 / PLANET_RADIUS_KM)).normalized()
    val projection = GlobeProjection(eye.longitudeRadians, eye.latitudeRadians)
    return ScenicView(projection, 10.0, 62 * PI / 180,
        atan2(target.dot(projection.right), target.dot(projection.up)))
}

private fun lakeAtCruise(snapshot: WorldPresentationSnapshot): ScenicView {
    val water = snapshot.drainage
    val surface = snapshot.world.surface
    val bottom = (0 until surface.tileCount).filter { water.isLakeSurfaceTileWet(it) }
        .maxBy { (water.lakeLevelMetresAtSurfaceTile(it) ?: 0.0) - snapshot.world.heightMetres(it) }
    val point = surface.unitPosition(bottom).coordinate()
    println("FLIGHT lake=${water.lakeIdAtSurfaceTile(bottom)} level=${water.lakeLevelMetresAtSurfaceTile(bottom)} m")
    return ScenicView(GlobeProjection(point.longitudeRadians, point.latitudeRadians), 10.0, 54 * PI / 180)
}

private fun riverOutletAtCruise(): ScenicView {
    val values = checkNotNull(System.getenv("FLIGHT_OUTLET")).split(',').map(String::toDouble)
    val mouth = Vector3(values[0], values[1], values[2])
    val upstream = Vector3(values[3], values[4], values[5])
    val inland = (upstream - mouth * mouth.dot(upstream)).normalized()
    val eye = (mouth - inland * (6.0 / PLANET_RADIUS_KM)).normalized().coordinate()
    val projection = GlobeProjection(eye.longitudeRadians, eye.latitudeRadians)
    return ScenicView(projection, 10.0, 52 * PI / 180,
        atan2(inland.dot(projection.right), inland.dot(projection.up)))
}

private fun reportLakeLevels(fields: PhysicalGlobeFields, coverage: RegionalCoverage) {
    val counts = mutableMapOf<Int, Int>()
    var extension = 0.0
    var error = 0.0
    for (page in coverage.pages) for (y in 0..40) for (x in 0..40) {
        val point = page.landscape.address.point(x / 40.0, y / 40.0)
        val sample = coverage.sample(point) ?: continue
        if (sample.lake.id < 0 || sample.lakeWeight < 0.99999 || sample.lake.coverage < 0.99999) continue
        val texel = korlibs.image.color.RGBA(fields.appearance.ints[
            fields.terrain.height * APPEARANCE_BANDS * fields.appearance.width + sample.lake.id])
        val expected = ((texel.r shl 8) + texel.g - 32768) * 0.0005
        val (coarse, ruggedness) = fields.coarse(point)
        val shore = fields.coast(point, coarse, ruggedness)
        val base = fields.channels.bed(point, fields.proceduralBed(point, shore, ruggedness, 12.0), 12.0)
        val bed = resolvedLandscapeBed(shore, base, sample.height * sample.weight)
        if (shore <= 0.0 || expected - bed < sample.lake.gate / sample.lake.coverage + 0.001) continue
        val level = fields.height(point, 12.0, coverage)
        error = maxOf(error, kotlin.math.abs(level - expected))
        counts[sample.lake.id] = (counts[sample.lake.id] ?: 0) + 1
        extension = maxOf(extension, kotlin.math.abs(fields.height(point, 12.0) - expected))
    }
    println("FLIGHT flat lake samples=$counts max error=${error * 1000.0} m, max coarse deviation=${extension * 1000.0} m")
}
