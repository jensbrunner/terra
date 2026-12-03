package terra

import korlibs.korge.view.renderToBitmap
import korlibs.math.geom.Rectangle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import terra.render.*
import terra.world.Vector3
import kotlin.math.*
import kotlin.time.TimeSource
import kotlin.time.measureTimedValue

internal suspend fun auditFlightRays(
    view: PlanetSurfaceView, fields: PhysicalGlobeFields, preset: ScenicView, regions: RegionalCoverage, sun: Vector3
) {
    val width = 640
    val height = 440
    val camera = PlanetCamera(preset.projection, width.toDouble(), height.toDouble(), preset.range, preset.tilt,
        fields, preset.heading, regions = regions)
    view.present(fields, camera, null, false, sun)
    val (_, warmup) = measureTimedValue { view.renderToBitmap(region = Rectangle(0, 0, width, height)) }
    val (depth, draw) = measureTimedValue { view.renderToBitmap(region = Rectangle(0, 0, width, height)) }
    println("RAY viewport=${depth.width}x${depth.height} gpuDrawAndRead=$draw firstDraw=$warmup")
    withContext(Dispatchers.Default) {
        if (System.getenv("FLIGHT_HIERARCHY") != null) {
            auditHeightHierarchy(camera, fields, depth)
            return@withContext
        }
        val mesh = if (System.getenv("FLIGHT_MESH") != null) FlightMeshProbe(camera, fields) else null
        val gpu = ErrorSummary()
        val cpu = ErrorSummary()
        val parity = ErrorSummary()
        val bounded = ErrorSummary()
        val raster = ErrorSummary()
        val eligible = regions.pages.map { it.landscape.address }.toSet()
        var boundedTimeNs = 0L
        var marchedTimeNs = 0L
        var marchSamples = 0
        val cpuOutcomes = IntArray(TerrainTraceKind.entries.size)
        val gpuOutcomes = IntArray(TerrainTraceKind.entries.size)
        for (y in 30 until height step 21) for (x in 20 until width step 37) {
            val ray = camera.ray(x + 0.5, y + 0.5)
            val expected = denseHit(camera, fields, ray)
            val start = TimeSource.Monotonic.markNow()
            val trace = camera.trace(ray)
            marchedTimeNs += start.elapsedNow().inWholeNanoseconds
            marchSamples += trace.samples
            val candidate = trace.distance
            cpuOutcomes[trace.kind.ordinal]++
            val value = depth.getRgba(x, y)
            gpuOutcomes[value.b]++
            val code = (value.r shl 8) or value.g
            val rendered = if (code != 65535) code * 0.01 else null
            if (expected != null && (candidate == null || rendered == null ||
                    abs(expected - candidate) >= 0.25 || abs(expected - rendered) >= 0.25)) {
                println("RAY outlier x=$x y=$y expected=$expected cpu=$candidate gpu=$rendered")
            }
            gpu.add(expected, rendered)
            cpu.add(expected, candidate)
            parity.add(candidate, rendered)
            if (mesh != null) {
                val meshStart = TimeSource.Monotonic.markNow()
                val hit = mesh.intersection(ray)
                boundedTimeNs += meshStart.elapsedNow().inWholeNanoseconds
                raster.add(hit, mesh.rasterDepth(x, y, ray))
                if (expected != null && LandscapeAddress.at((camera.eye + ray * expected).normalized()) in eligible) {
                    bounded.add(expected, hit)
                }
            }
        }
        println("RAY CPU vs dense $cpu")
        println("RAY GPU vs dense $gpu")
        println("RAY GPU vs CPU $parity")
        println("RAY CPU primary terrain samples=$marchSamples")
        for (kind in TerrainTraceKind.entries) {
            println("RAY outcome $kind cpu=${cpuOutcomes[kind.ordinal]} gpu=${gpuOutcomes[kind.ordinal]}")
        }
        for (pixel in System.getenv("FLIGHT_CHECK_PIXELS").orEmpty().split(';').filter(String::isNotEmpty)) {
            val (x, y) = pixel.split(',').map(String::toInt)
            val ray = camera.ray(x + 0.5, y + 0.5)
            val value = depth.getRgba(x, y)
            val code = (value.r shl 8) or value.g
            val rendered = if (code != 65535) code * 0.01 else null
            val nearGpu = rendered?.let { t ->
                (-200..200).minOf { referenceGap(camera, fields, ray, t + 0.0005 * it) }
            }
            val cpuTrace = camera.trace(ray)
            val reference = denseHit(camera, fields, ray, 0.005)
            println("RAY targeted $x,$y cpu=$cpuTrace gpu=$rendered dense5m=$reference minGapNearGpuKm=$nearGpu")
            if (System.getenv("FLIGHT_REQUIRE_ACCURACY") != null) {
                val cpuHit = cpuTrace.distance
                if (cpuHit == null || rendered == null || reference == null ||
                    abs(cpuHit - reference) > 0.04 || abs(rendered - reference) > 0.04) {
                    println("RAY ridge regression failed at $x,$y")
                    kotlin.system.exitProcess(1)
                }
                println("RAY ridge regression passed at $x,$y")
            }
        }
        if (mesh != null) {
            println("MESH bounded triangles vs dense inside resident pages $bounded")
            println("MESH CPU raster vs bounded triangles $raster")
            println("MESH sampled CPU bounded=${boundedTimeNs / 1e6}ms march=${marchedTimeNs / 1e6}ms")
            val out = checkNotNull(System.getenv("FLIGHT_OUT"))
            val site = System.getenv("FLIGHT_SITE") ?: "mountain"
            val seed = System.getenv("FLIGHT_SEED") ?: "31742"
            val outliers = mesh.saveComparison("$out/mesh-$seed-$site.png", depth)
            for (outlier in outliers) {
                val ray = camera.ray(outlier.x + 0.5, outlier.y + 0.5)
                println("MESH whole-frame outlier $outlier dense5m=${denseHit(camera, fields, ray, 0.005)}")
            }
        }
    }
}

private fun referenceGap(
    camera: PlanetCamera, fields: PhysicalGlobeFields, ray: Vector3, distance: Double,
    regions: RegionalCoverage = camera.regions
): Double {
    val p = camera.eye + ray * distance
    val radius = p.length()
    return radius - PLANET_RADIUS_KM - fields.height(p * (1 / radius), distance, regions)
}

internal fun denseHit(
    camera: PlanetCamera, fields: PhysicalGlobeFields, ray: Vector3, step: Double = 0.04,
    regions: RegionalCoverage = camera.regions
): Double? {
    val along = camera.eye.dot(ray)
    if (along >= 0.0) return null
    val bound = along * along - (camera.eye.dot(camera.eye) - PLANET_RADIUS_KM * PLANET_RADIUS_KM)
    val last = if (bound > 0) -along - sqrt(bound) + step else -along
    var previous = 0.0
    var t = step
    while (t <= last) {
        if (referenceGap(camera, fields, ray, t, regions) <= 0.0) {
            repeat(9) {
                val middle = (previous + t) * 0.5
                if (referenceGap(camera, fields, ray, middle, regions) > 0.0) previous = middle else t = middle
            }
            return (previous + t) * 0.5
        }
        previous = t
        t += step
    }
    return null
}

private class ErrorSummary {
    private val errors = ArrayList<Double>()
    private var missed = 0
    private var falseHits = 0
    private var samples = 0

    fun add(expected: Double?, measured: Double?) {
        samples++
        if (expected != null && measured != null) errors += abs(expected - measured)
        else if (expected != null) missed++
        else if (measured != null) falseHits++
    }

    override fun toString(): String {
        val sorted = errors.sorted()
        val p95 = sorted.getOrNull(floor(sorted.size * 0.95).toInt())
        return "rays=$samples compared=${errors.size} missed=$missed falseHits=$falseHits " +
            "p95=$p95 km max=${sorted.lastOrNull()} km over250m=${errors.count { it >= 0.25 }}"
    }
}
