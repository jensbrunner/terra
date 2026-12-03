package terra

import korlibs.korge.view.Stage
import korlibs.korge.view.container
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import terra.render.GlobeLayer
import terra.render.GlobeMapView
import terra.simulation.SimulationSpeed
import terra.simulation.SimulationWorker
import terra.simulation.WorldRequest
import kotlin.coroutines.coroutineContext
import kotlin.time.TimeSource

internal suspend fun Stage.benchmarkInteractiveMax(aircraft: Boolean) {
    val worker = SimulationWorker(WorldRequest())
    val root = container()
    val scope = CoroutineScope(coroutineContext)
    var map: GlobeMapView? = null
    try {
        worker.updateControls(SimulationSpeed.REALTIME, true)
        val initDeadline = TimeSource.Monotonic.markNow()
        var snapshot = worker.latestSnapshot()
        while (snapshot == null) {
            check(worker.failure == null) { worker.failure.orEmpty() }
            check(initDeadline.elapsedNow().inWholeSeconds < 30)
            delay(16)
            snapshot = worker.latestSnapshot()
        }
        val globe = GlobeMapView(root, snapshot.world.surface, scope) {}
        map = globe
        globe.resize(1080.0, 760.0, 1.0)
        globe.update(snapshot, GlobeLayer.Physical, false)
        while (!globe.hasFrame) {
            check(initDeadline.elapsedNow().inWholeSeconds < 30)
            delay(16)
        }
        if (aircraft) check(globe.mountainFlyover(false))
        worker.updateControls(SimulationSpeed.MAX, false)
        val deadline = TimeSource.Monotonic.markNow()
        var warm: TimeSource.Monotonic.ValueTimeMark? = null
        var lastTick = TimeSource.Monotonic.markNow()
        while (deadline.elapsedNow().inWholeSeconds < 120) {
            check(worker.failure == null) { worker.failure.orEmpty() }
            val current = checkNotNull(worker.latestSnapshot())
            val year = current.progress.time.years
            if (warm == null && year >= 20_000_000) warm = TimeSource.Monotonic.markNow()
            if (warm != null && year >= 80_000_000) {
                println("INTERACTIVE_MAX aircraft=$aircraft ${60e9 / warm.elapsedNow().inWholeNanoseconds} Myr/s")
                return
            }
            if (current !== snapshot) {
                snapshot = current
                globe.update(current, GlobeLayer.Physical, false)
            }
            globe.advanceCamera(lastTick.elapsedNow().inWholeNanoseconds / 1e9, SimulationSpeed.MAX, false)
            lastTick = TimeSource.Monotonic.markNow()
            delay(16)
        }
        error("Interactive Max did not reach 80 Myr")
    } finally {
        map?.close()
        root.removeFromParent()
        worker.close()
    }
}
