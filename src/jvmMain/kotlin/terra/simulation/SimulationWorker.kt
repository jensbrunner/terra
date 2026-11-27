package terra.simulation

import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread
import terra.climate.YEAR_SECONDS

actual class SimulationWorker actual constructor(request: WorldRequest) {
    private data class Controls(val speed: SimulationSpeed, val paused: Boolean)
    private val running = AtomicBoolean(true)
    private val desiredWorld = AtomicReference(request)
    private val controls = AtomicReference(Controls(SimulationSpeed.ONE_YEAR, false))
    private val mailbox = AtomicReference<WorldPresentationSnapshot?>()
    private val error = AtomicReference<String?>()
    private val wake = Object()

    init { thread(name = "terra-simulation", isDaemon = true) { runSimulation() } }

    actual val failure: String? get() = error.get()
    actual fun latestSnapshot(): WorldPresentationSnapshot? = mailbox.get()
    actual fun updateControls(speed: SimulationSpeed, paused: Boolean) {
        controls.set(Controls(speed, paused)); signal()
    }
    actual fun regenerate(request: WorldRequest) {
        desiredWorld.set(request); error.set(null); signal()
    }
    actual fun close() { running.set(false); signal() }
    private fun signal() { synchronized(wake) { wake.notifyAll() } }

    private fun runSimulation() {
        var owner: WorldSimulation? = null
        var active = controls.get()
        var pending = 0.0
        var previousWall = System.nanoTime()
        var publishedAt = 0L
        var rateStarted = previousWall
        var rateStartMyr = 0
        var rateStartCalendar = 0.0
        var achieved = 0.0
        var failedGeneration = -1L
        while (running.get()) {
            val requested = desiredWorld.get()
            try {
                if (requested.generation != failedGeneration) {
                    var changed = false
                    val rebuilding = owner?.request != requested
                    if (rebuilding) {
                        owner = WorldSimulation(requested)
                        pending = 0.0; achieved = 0.0
                        rateStartMyr = 0; rateStartCalendar = 0.0
                        previousWall = System.nanoTime(); rateStarted = previousWall
                        changed = true
                    }
                    val simulation = owner!!
                    val now = System.nanoTime()
                    val command = controls.get()
                    val geological = command.speed.usesTectonicSteps
                    val quantum = (command.speed.simulatedSecondsPerRealSecond * 0.05).coerceIn(
                        1.0, if (geological) MILLION_YEARS_SECONDS * 16 else YEAR_SECONDS)
                    val elapsed = (now - previousWall) / 1e9
                    previousWall = now
                    if (command != active) {
                        pending = 0.0; achieved = 0.0
                        rateStarted = now; rateStartMyr = simulation.millionYears; rateStartCalendar = simulation.calendarSeconds
                        active = command
                        changed = true
                    }
                    if (!active.paused) {
                        pending = minOf(quantum * 20,
                            pending + elapsed * command.speed.simulatedSecondsPerRealSecond)
                        if (pending >= quantum) {
                            if (geological) simulation.advanceGeological(quantum) else simulation.advance(quantum)
                            pending -= quantum
                        }
                    }
                    val finished = System.nanoTime()
                    if (finished - rateStarted >= 1_000_000_000L) {
                        val elapsedSim = (simulation.millionYears - rateStartMyr) * MILLION_YEARS_SECONDS +
                            simulation.calendarSeconds - rateStartCalendar
                        achieved = elapsedSim / ((finished - rateStarted) / 1e9)
                        rateStarted = finished; rateStartMyr = simulation.millionYears; rateStartCalendar = simulation.calendarSeconds
                    }
                    if ((changed || finished - publishedAt >= 200_000_000L) && desiredWorld.get() == requested && running.get()) {
                        val progress = SimulationProgress(requested.generation, simulation.completedSeconds,
                            if (active.paused) 0.0 else achieved, pending, active.paused, quantum,
                            !active.paused && achieved > 0 &&
                                achieved < active.speed.simulatedSecondsPerRealSecond * 0.9,
                            simulation.millionYears, simulation.calendarSeconds)
                        val previous = mailbox.get()
                        mailbox.set(if (!rebuilding && previous?.progress?.generation == requested.generation &&
                            previous.progress.millionYears == progress.millionYears &&
                            previous.progress.calendarSeconds == progress.calendarSeconds)
                            previous.copy(progress = progress) else simulation.snapshot(progress))
                        publishedAt = finished
                    }
                }
            } catch (failure: Exception) {
                if (desiredWorld.get() == requested) error.set(failure.message ?: failure.toString())
                failedGeneration = requested.generation
            }
            synchronized(wake) { if (running.get()) wake.wait(5) }
        }
    }
}
