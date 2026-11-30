package terra.simulation

import java.nio.file.Path
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread
import terra.climate.YEAR_SECONDS

actual class SimulationWorker internal constructor(request: WorldRequest, private val saveSlot: WorldSaveFile) {
    actual constructor(request: WorldRequest) :
        this(request, WorldSaveFile(Path.of(System.getProperty("user.home"), ".terra", "world-v2.terra")))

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
        var rateStartSeconds = 0.0
        var achieved = 0.0
        var failedGeneration = -1L
        while (running.get()) {
            var requested = desiredWorld.get()
            var restored = false
            when (fileRequest.getAndSet(null)) {
                FileRequest.SAVE -> try {
                    val world = requireNotNull(owner?.takeIf { it.request == requested }) { "World is still loading." }
                    require(world.request.generation != failedGeneration) { "Cannot save a stopped simulation." }
                    saveSlot.write(world.checkpoint())
                    fileResult.set(WorldFileStatus("Saved world to ~/.terra/world-v2.terra"))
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
                        rateStartSeconds = requireNotNull(owner).completedSeconds
                        previousWall = System.nanoTime(); rateStarted = previousWall
                        changed = true
                    }
                    val simulation = requireNotNull(owner)
                    val now = System.nanoTime()
                    val command = controls.get()
                    val quantum = (command.speed.simulatedSecondsPerRealSecond * 0.05).coerceIn(1.0, YEAR_SECONDS)
                    val elapsed = (now - previousWall) / 1e9
                    previousWall = now
                    if (command != active) {
                        pending = 0.0; achieved = 0.0
                        rateStarted = now; rateStartSeconds = simulation.completedSeconds
                        active = command
                        changed = true
                    }
                    if (!active.paused) {
                        pending = minOf(quantum * 20,
                            pending + elapsed * command.speed.simulatedSecondsPerRealSecond)
                        if (pending >= quantum) {
                            simulation.advance(quantum)
                            pending -= quantum
                        }
                    }
                    val finished = System.nanoTime()
                    if (finished - rateStarted >= 1_000_000_000L) {
                        val elapsedSim = simulation.completedSeconds - rateStartSeconds
                        achieved = elapsedSim / ((finished - rateStarted) / 1e9)
                        rateStarted = finished; rateStartSeconds = simulation.completedSeconds
                    }
                    if ((changed || finished - publishedAt >= 200_000_000L) && desiredWorld.get() == requested && running.get()) {
                        val progress = SimulationProgress(requested.generation, simulation.completedSeconds,
                            if (active.paused) 0.0 else achieved, pending, active.paused, quantum,
                            !active.paused && achieved > 0 &&
                                achieved < active.speed.simulatedSecondsPerRealSecond * 0.9)
                        val previous = mailbox.get()
                        mailbox.set(if (!rebuilding && previous?.progress?.generation == requested.generation &&
                            previous.progress.completedSeconds == progress.completedSeconds)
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
