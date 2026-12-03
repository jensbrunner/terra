package terra

import java.awt.image.BufferedImage
import korlibs.korge.view.Stage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import terra.render.*
import terra.simulation.*
import terra.world.Vector3
import terra.world.coordinate

internal suspend fun Stage.captureFlight() {
    val snapshot = withContext(Dispatchers.Default) {
        WorldSimulation(WorldRequest()).snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
    }
    val surface = snapshot.world.surface
    val fields = withContext(Dispatchers.Default) { GlobeFields(surface).physical(snapshot) }
    val mountain = checkNotNull(MountainFlyover.find(snapshot, fields)).aircraft()
    val view = PlanetSurfaceView(surface)
    addChild(view)
    val sun = (mountain.projection.forward * 0.5 - mountain.projection.right * 0.6 + mountain.projection.up * 0.5).normalized()
    val target = PlanetCamera(mountain.projection, 1080.0, 760.0, mountain.range, mountain.tilt, fields, mountain.heading)
        .pointAt(540.0, 380.0) ?: mountain.projection.forward
    fun patch(point: Vector3): RegionalLandscape {
        val c = point.coordinate()
        val projection = GlobeProjection(c.longitudeRadians, c.latitudeRadians)
        val anchor = surface.tileAtVector(point.x, point.y, point.z)
        return buildRegionalLandscape(projection, fields, snapshot, anchor) {}
    }
    val home = withContext(Dispatchers.Default) { patch(target) }
    val other = withContext(Dispatchers.Default) { patch((target + mountain.projection.right * (98.0 / PLANET_RADIUS_KM)).normalized()) }
    println("FLIGHT preset=$mountain target=$target sun=$sun")
    var fallback: BufferedImage? = null
    var settled: BufferedImage? = null
    for ((label, region, opacity) in listOf(
        Triple("fallback", null, 0.0), Triple("old", home, 1.0),
        Triple("publication", other, 0.0), Triple("half", other, 0.5), Triple("neighbor", other, 1.0)
    )) {
        val pose = PlanetCamera(mountain.projection, 1080.0, 760.0, mountain.range, mountain.tilt, fields,
            mountain.heading, region = region, refinement = opacity)
        view.present(fields, pose, null, false, sun, region = region, refinement = opacity)
        val screenshot = view.captureFixedFrame("${checkNotNull(System.getenv("FLIGHT_OUT"))}/baseline-$label.png")
        if (label == "old") settled = screenshot
        if (label == "publication") compareFlightFrames("pre-publication vs publication", checkNotNull(settled), screenshot)
        if (label == "fallback") fallback = screenshot
        if (label == "publication") compareFlightFrames("fallback vs publication", checkNotNull(fallback), screenshot)
        println("FLIGHT $label altitude=${pose.altitude}")
    }
    kotlin.system.exitProcess(0)
}
