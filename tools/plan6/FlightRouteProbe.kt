package terra

import korlibs.korge.view.Stage
import korlibs.korge.view.container
import korlibs.korge.view.renderToBitmap
import korlibs.math.geom.Rectangle
import jdk.jfr.Configuration
import jdk.jfr.Recording
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import terra.render.*
import terra.simulation.*
import terra.world.Vector3
import java.nio.file.Path
import kotlin.coroutines.coroutineContext
import kotlin.math.cos
import kotlin.math.sin
import kotlin.time.TimeSource

internal data class GpuRouteFrame(val camera: PlanetCamera, val cached: List<RegionalPage>)

internal suspend fun Stage.recordGpuRoute(snapshot: WorldPresentationSnapshot, start: ScenicView): List<GpuRouteFrame> {
    val root = container()
    val map = GlobeMapView(root, snapshot.world.surface, CoroutineScope(coroutineContext)) {}
    try {
        map.resize(1080.0, 760.0, 1.0)
        map.update(snapshot, GlobeLayer.Physical, false)
        repeat(300) { if (!map.hasFrame) delay(10) }
        check(map.hasFrame && map.mountainFlyover(false))
        val frames = ArrayList<GpuRouteFrame>()
        val recordCache = (System.getenv("FLIGHT_GPU_EXTRA_PAGES")?.toInt() ?: 0) > 0
        suspend fun sample(distanceKm: Int) {
            val angle = distanceKm / PLANET_RADIUS_KM
            map.probeTarget((start.projection.forward * cos(angle) + start.projection.right * sin(angle)).normalized())
            map.advanceCamera(0.04, SimulationSpeed.REALTIME, true)
            delay(18)
            val camera = checkNotNull(map.probeFlight())
            frames += GpuRouteFrame(camera, if (recordCache) map.probeCachedRegions() else emptyList())
        }
        repeat(35) { sample(0) }
        for (distance in 4..440 step 4) sample(distance)
        repeat(18) { sample(440) }
        for (distance in 436 downTo 0 step 4) sample(distance)
        val cameras = frames.map { it.camera }
        val addresses = cameras.flatMap { camera -> camera.regions.pages.map { it.landscape.address } }.toSet()
        val handoffs = cameras.zipWithNext().count { (a, b) ->
            a.regions.pages.map { it.landscape.address } != b.regions.pages.map { it.landscape.address }
        }
        check(addresses.size > 9 && handoffs > 3)
        println("GPU-ROUTE recorded frames=${cameras.size} routeLengthKm=880 uniquePages=${addresses.size} handoffs=$handoffs")
        return frames.dropWhile { it.camera.regions.pages.none { page -> page.opacity > 0.0 } }
    } finally {
        map.close()
        root.removeFromParent()
    }
}

internal suspend fun Stage.probeFlightRoute(snapshot: WorldPresentationSnapshot, start: ScenicView) {
    val root = container()
    val map = GlobeMapView(root, snapshot.world.surface, CoroutineScope(coroutineContext)) {}
    try {
        map.resize(1080.0, 760.0, 1.0)
        map.update(snapshot, GlobeLayer.Physical, false)
        repeat(300) { if (!map.hasFrame) delay(10) }
        check(map.hasFrame)
        check(map.mountainFlyover(false))
        if (System.getenv("FLIGHT_TRANSITIONS") != null) {
            checkRefinementTransitions(map, start)
            return
        }
        if (System.getenv("FLIGHT_STRESS") != null) {
            if (System.getenv("FLIGHT_ALLOC_PROFILE") != null) {
                Recording(Configuration.getConfiguration("profile")).use { recording ->
                    recording.enable("jdk.ObjectAllocationSample").withStackTrace()
                    recording.start()
                    stressTerrainCaches(map, start, root)
                    recording.stop()
                    recording.dump(Path.of(checkNotNull(System.getenv("FLIGHT_OUT")), "terrain-allocation.jfr"))
                }
            } else stressTerrainCaches(map, start, root)
            return
        }
        val auditFootprint = System.getenv("FLIGHT_FOOTPRINT") != null
        suspend fun sampleRoute(speed: SimulationSpeed, paused: Boolean, name: String) {
            val timings = ArrayList<Double>()
            var fullyRefined = 0
            var minimumCoverage = 1.0
            val arc = (0..110).toList() + (110 downTo 0)
            var last = emptyList<Int>()
            var firstHeight: Double? = null
            var revisitedHeight: Double? = null
            var handoffs = 0
            var foregroundPoints = 0
            var foregroundCovered = 0
            var foregroundRefined = 0
            for ((frame, step) in arc.withIndex()) {
                val distance = step * 4.0
                map.probeTarget((start.projection.forward + start.projection.right * (distance / PLANET_RADIUS_KM)).normalized())
                map.advanceCamera(0.04, speed, paused)
                delay(18)
                val flight = checkNotNull(map.probeFlight())
                val coverage = flight.regions
                val ids = coverage.pages.map { it.landscape.address.index }
                if (ids != last) {
                    println("ROUTE $name residency changed at $frame ($distance km) tiles=$ids")
                    handoffs++
                    last = ids
                }
                val ground = coverage.sample(flight.zenith)
                if (frame == 0) firstHeight = ground?.height
                if (frame == arc.lastIndex) revisitedHeight = ground?.height
                val weight = ground?.weight ?: 0.0
                if (weight >= 0.99) fullyRefined++
                minimumCoverage = minOf(minimumCoverage, weight)
                if (auditFootprint && frame % 6 == 0) {
                    for (v in listOf(0.62, 0.78, 0.94)) for (u in listOf(0.12, 0.31, 0.50, 0.69, 0.88)) {
                        val hit = flight.pointAt(flight.width * u, flight.height * v) ?: continue
                        if ((hit - flight.zenith).length() * PLANET_RADIUS_KM > 85.0) continue
                        foregroundPoints++
                        val weight = coverage.sample(hit)?.weight ?: 0.0
                        if (weight > 0.0) foregroundCovered++
                        if (weight >= 0.99) foregroundRefined++
                        if (weight == 0.0 && speed != SimulationSpeed.MAX) {
                            val address = LandscapeAddress.at(hit)
                            println("ROUTE $name missing foreground frame=$frame screen=$u,$v page=${address.index} " +
                                "offsetKm=${(hit - flight.zenith).length() * PLANET_RADIUS_KM} ${map.probeTerrainRequest(address)}")
                        }
                    }
                }
                if (frame % 6 == 0) {
                    val startTime = TimeSource.Monotonic.markNow()
                    root.renderToBitmap(region = Rectangle(0, 0, 1080, 760))
                    timings += startTime.elapsedNow().inWholeNanoseconds / 1e6
                }
            }
            repeat(30) {
                map.advanceCamera(0.03, speed, paused)
                delay(12)
            }
            if (firstHeight != null && revisitedHeight != null)
                println("ROUTE $name revisit delta ${(revisitedHeight - firstHeight) * 1000} m")
            val sorted = timings.drop(3).sorted()
            println("ROUTE $name fully refined nadir $fullyRefined/${arc.size}, minimum coverage=$minimumCoverage, handoffs=$handoffs, sync render p50=${sorted[sorted.size / 2]} ms p95=${sorted[(sorted.size * 0.95).toInt()]} ms")
            if (auditFootprint) println("ROUTE $name near foreground samples=$foregroundPoints covered=$foregroundCovered fullyRefined=$foregroundRefined")
        }
        repeat(35) {
            map.advanceCamera(0.04, SimulationSpeed.REALTIME, true)
            delay(15)
        }
        sampleRoute(SimulationSpeed.REALTIME, true, "paused")
        check(checkNotNull(map.probeFlight()).regions.pages.isNotEmpty())
        sampleRoute(SimulationSpeed.REALTIME, false, "realtime")
        val settle = TimeSource.Monotonic.markNow()
        while (true) {
            val flight = checkNotNull(map.probeFlight())
            val owner = LandscapeAddress.at(flight.zenith)
            val page = flight.regions.pages.firstOrNull { it.landscape.address == owner }
            if (page?.aerialWeight == 1.0) break
            check(settle.elapsedNow().inWholeSeconds < 12) { "Aerial overlay never settled" }
            map.advanceCamera(0.03, SimulationSpeed.REALTIME, false)
            delay(18)
        }
        val out = checkNotNull(System.getenv("FLIGHT_OUT"))
        root.captureFixedFrame("$out/progressive-ready.png")
        println("ROUTE after pan aerial terrain settled in ${settle.elapsedNow().inWholeMilliseconds} ms including capture")
        sampleRoute(SimulationSpeed.MAX, false, "max")
        val simulation = withContext(Dispatchers.Default) { WorldSimulation(WorldRequest(generation = 1)) }
        val newWorld = simulation.snapshot(snapshot.progress.copy(generation = 1))
        map.update(newWorld, GlobeLayer.Physical, false)
        repeat(45) {
            map.advanceCamera(0.035, SimulationSpeed.MAX, false)
            delay(10)
        }
        check(checkNotNull(map.probeFlight()).regions.pages.isEmpty())
        println("ROUTE no stale region in new generation")
    } finally {
        map.close()
        root.removeFromParent()
    }
}

private suspend fun Stage.stressTerrainCaches(map: GlobeMapView, start: ScenicView, root: korlibs.korge.view.Container) {
    val cacheLimit = (REGIONAL_CACHE_CAPACITY * REGIONAL_SIZE * REGIONAL_SIZE + AERIAL_CACHE_CAPACITY * AERIAL_SIZE * AERIAL_SIZE) * 4L
    var largestCache = 0L
    val viewport = Rectangle(0, 0, 1080, 760)
    val runtime = Runtime.getRuntime()
    fun sample(label: String) {
        val cache = map.probeTerrainCache()
        largestCache = maxOf(largestCache, cache)
        check(cache <= cacheLimit)
        val context = views.renderContext
        val gpu = context.ag.getStats()
        val heap = runtime.totalMemory() - runtime.freeMemory()
        println("MEMORY $label cache=$cache heap=$heap managedTextureBytes=${context.agBitmapTextureManager.managedTextureMemory} " +
            "textures=${gpu.texturesCount} trackedTextureMemory=${gpu.texturesMemory} " +
            "created=${gpu.texturesCreated} deleted=${gpu.texturesDeleted} target=${map.probeTerrainTarget()}")
    }
    suspend fun settle() {
        repeat(35) {
            map.advanceCamera(0.04, SimulationSpeed.REALTIME, true)
            delay(18)
        }
    }
    settle()
    root.renderToBitmap(region = viewport)
    sample("first")
    val leg = (0..260).toList() + (259 downTo 0)
    repeat(2) { pass ->
        for ((frame, step) in leg.withIndex()) {
            val angle = step * 5.0 / PLANET_RADIUS_KM
            map.probeTarget((start.projection.forward * cos(angle) + start.projection.right * sin(angle)).normalized())
            map.advanceCamera(0.04, SimulationSpeed.REALTIME, true)
            delay(15)
            if (frame % 40 == 0) {
                root.renderToBitmap(region = viewport)
                sample("pass=${pass + 1} km=${(pass * 520 + frame) * 5}")
            }
        }
        settle()
        System.gc()
        delay(150)
        root.renderToBitmap(region = viewport)
        sample("settled-pass=${pass + 1}")
    }
    println("MEMORY travel=5200km peakSampledCache=$largestCache residentCacheLimit=$cacheLimit")
}

private suspend fun checkRefinementTransitions(map: GlobeMapView, start: ScenicView) {
    fun move(km: Double) = map.probeTarget((start.projection.forward + start.projection.right * (km / PLANET_RADIUS_KM)).normalized())
    repeat(5) { trial ->
        val distance = trial * 250.0
        move(distance)
        map.advanceCamera(0.16, SimulationSpeed.REALTIME, false)
        val running = checkNotNull(map.probeTerrainJob()).also { check(!it.isCompleted) }
        delay(10)
        move(distance + 12.0)
        val cancellation = TimeSource.Monotonic.markNow()
        map.advanceCamera(0.04, SimulationSpeed.MAX, false)
        while (!running.isCompleted) {
            check(cancellation.elapsedNow().inWholeSeconds < 2) { "Terrain worker did not stop at Max" }
            delay(2)
        }
        val cancellationMs = cancellation.elapsedNow().inWholeMilliseconds
        val resident = checkNotNull(map.probeFlight()).regions.pages.map { it.landscape.address }
        repeat(5) { frame ->
            move(distance + 12.0 + frame * 2.0)
            map.advanceCamera(0.04, SimulationSpeed.MAX, false)
            delay(12)
            check(map.probeTerrainJob() === running)
            check(checkNotNull(map.probeFlight()).regions.pages.map { it.landscape.address } == resident)
        }
        val recovery = TimeSource.Monotonic.markNow()
        while (true) {
            move(distance + 23.0 + recovery.elapsedNow().inWholeMilliseconds.coerceAtMost(850) / 850.0)
            map.advanceCamera(0.04, SimulationSpeed.REALTIME, false)
            val flight = checkNotNull(map.probeFlight())
            if ((flight.regions.sample(flight.zenith)?.weight ?: 0.0) >= 0.99) break
            check(recovery.elapsedNow().inWholeSeconds < 8) { "Terrain worker did not restore near coverage" }
            delay(14)
        }
        println("TRANSITION trial=$trial cancellation=${cancellationMs}ms recovery=${recovery.elapsedNow().inWholeMilliseconds}ms cache=${map.probeTerrainCache()} bytes")
    }
}
