package terra.simulation

import java.nio.file.Path
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread
import terra.climate.YEAR_SECONDS

actual class SimulationWorker internal constructor(request: WorldRequest, private val saveSlot: WorldSaveFile) {
    actual constructor(request: WorldRequest) :
        this(request, WorldSaveFile(
            Path.of(System.getProperty("user.home"), ".terra", "world-v7.terra"),
            Path.of(System.getProperty("user.home"), ".terra", "world-v6.terra"),
            Path.of(System.getProperty("user.home"), ".terra", "world-v5.terra"),
            Path.of(System.getProperty("user.home"), ".terra", "world-v4.terra")
        ))

    private data class Controls(val speed: SimulationSpeed, val paused: Boolean)
    private enum class FileRequest { SAVE, LOAD }
    private val running = AtomicBoolean(true)
    private val desiredWorld = AtomicReference(request)
    private val controls = AtomicReference(Controls(SimulationSpeed.ONE_YEAR, false))
    private val mailbox = AtomicReference<WorldPresentationSnapshot?>()
    private val error = AtomicReference<String?>()
    private val fileRequest = AtomicReference<FileRequest?>()
    private val fileResult = AtomicReference<WorldFileStatus?>()
    private val wake = Object()

    init { thread(name = "terra-simulation", isDaemon = true) { runSimulation() } }

    actual val failure: String? get() = error.get()
    actual val worldFileStatus: WorldFileStatus? get() = fileResult.get()
    actual fun saveWorld() = requestFileOperation(FileRequest.SAVE)
    actual fun loadWorld() = requestFileOperation(FileRequest.LOAD)
    actual fun latestSnapshot(): WorldPresentationSnapshot? = mailbox.get()
    actual fun updateControls(speed: SimulationSpeed, paused: Boolean) {
        controls.set(Controls(speed, paused)); signal()
    }
    actual fun regenerate(request: WorldRequest) {
        desiredWorld.set(request); error.set(null); signal()
    }
    actual fun close() { running.set(false); signal() }
    private fun signal() { synchronized(wake) { wake.notifyAll() } }

    private fun requestFileOperation(request: FileRequest) {
        fileRequest.set(request)
        signal()
    }

    private fun runSimulation() {
        var owner: WorldSimulation? = null
        var active = controls.get()
        var pending = 0.0
        var previousWall = System.nanoTime()
        var publishedAt = 0L
        var rateStarted = previousWall
        var rateStartTime = PlanetTime()
        var achieved = 0.0
        var failedGeneration = -1L
        while (running.get()) {
            var advancedAtMax = false
            var requested = desiredWorld.get()
            var restored = false
            when (fileRequest.getAndSet(null)) {
                FileRequest.SAVE -> try {
                    val world = requireNotNull(owner?.takeIf { it.request == requested }) { "World is still loading." }
                    require(world.request.generation != failedGeneration) { "Cannot save a stopped simulation." }
                    saveSlot.write(world.checkpoint())
                    fileResult.set(WorldFileStatus("Saved world"))
                } catch (failure: Exception) {
                    fileResult.set(WorldFileStatus(failure.message ?: "Could not save world."))
                }
                FileRequest.LOAD -> try {
                    fileResult.set(WorldFileStatus("Loading saved world…"))
                    val loaded = WorldSimulation.restore(saveSlot.read(requested.generation + 1))
                    if (desiredWorld.compareAndSet(requested, loaded.request)) {
                        owner = loaded
                        requested = loaded.request
                        controls.updateAndGet { it.copy(paused = true) }
                        restored = true
                        failedGeneration = -1L
                        error.set(null)
                        fileResult.set(WorldFileStatus("Loaded saved world", requested))
                    } else fileResult.set(WorldFileStatus("The active world changed during loading."))
                } catch (failure: Exception) {
                    fileResult.set(WorldFileStatus(failure.message ?: "Could not load world."))
                }
                null -> Unit
            }
            try {
                if (requested.generation != failedGeneration) {
                    var changed = false
                    val rebuilding = owner?.request != requested
                    if (rebuilding || restored) {
                        if (rebuilding) owner = WorldSimulation(requested)
                        pending = 0.0; achieved = 0.0
                        rateStartTime = requireNotNull(owner).time
                        previousWall = System.nanoTime(); rateStarted = previousWall
                        changed = true
                    }
                    val simulation = requireNotNull(owner)
                    val now = System.nanoTime()
                    val command = controls.get()
                    val deepTime = command.speed.isDeepTime
                    val rate = command.speed.simulatedSecondsPerRealSecond
                    val quantum = if (rate == null) simulation.geologicalQuantumSeconds
                    else (rate * 0.05).coerceIn(1.0, if (deepTime) simulation.geologicalQuantumSeconds else YEAR_SECONDS)
                    val elapsed = if (command == active) (now - previousWall) / 1e9 else 0.0
                    previousWall = now
                    if (command != active) {
                        pending = 0.0; achieved = 0.0
                        rateStarted = now; rateStartTime = simulation.time
                        active = command
                        changed = true
                    }
                    if (!active.paused) {
                        if (rate == null) {
                            // Check controls and file requests between every geological step.
                            simulation.advance(quantum, deepTime)
                            advancedAtMax = true
                        } else {
                            pending = minOf(quantum * 20, pending + elapsed * rate)
                            if (pending >= quantum) {
                                simulation.advance(quantum, deepTime)
                                pending -= quantum
                            }
                        }
                    }
                    val finished = System.nanoTime()
                    if (finished - rateStarted >= 1_000_000_000L) {
                        val elapsedSim = simulation.time.secondsSince(rateStartTime)
                        achieved = elapsedSim / ((finished - rateStarted) / 1e9)
                        rateStarted = finished; rateStartTime = simulation.time
                    }
                    if ((changed || finished - publishedAt >= 200_000_000L) && desiredWorld.get() == requested && running.get()) {
                        val progress = SimulationProgress(requested.generation, simulation.completedSeconds,
                            if (active.paused) 0.0 else achieved, pending, active.paused, quantum,
                            rate != null && !active.paused && achieved > 0 && achieved < rate * 0.9,
                            simulation.time, deepTime)
                        val previous = mailbox.get()
                        mailbox.set(if (!rebuilding && previous?.progress?.generation == requested.generation &&
                            previous.progress.time == progress.time)
                            previous.copy(progress = progress) else simulation.snapshot(progress))
                        publishedAt = finished
                    }
                }
            } catch (failure: Exception) {
                if (desiredWorld.get() == requested) error.set(failure.message ?: failure.toString())
                failedGeneration = requested.generation
            }
            if (!advancedAtMax) synchronized(wake) { if (running.get()) wake.wait(5) }
        }
    }
}
