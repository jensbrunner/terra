package terra.simulation

import terra.MAP_WIDTH_TILES
import terra.MAP_HEIGHT_TILES
import terra.climate.ClimateSimulation
import terra.climate.EnvironmentSnapshot
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.TerrainGenerationSettings
import terra.world.World
import terra.world.WorldSnapshot
import terra.world.CubedSphereSurface
import terra.world.PlanetScale

data class WorldRequest(
    val generation: Long = 0, val seed: Int = 31742,
    val width: Int = MAP_WIDTH_TILES, val height: Int = MAP_HEIGHT_TILES,
    val terrain: TerrainGenerationSettings = TerrainGenerationSettings(),
    val faceSize: Int = PlanetScale.DEFAULT_FACE_SIZE
) {
    init {
        require(width > 0 && height > 0)
        require(faceSize in 2..256)
    }
}

data class SimulationProgress(
    val generation: Long, val completedSeconds: Double, val achievedSecondsPerWallSecond: Double,
    val pendingSeconds: Double, val paused: Boolean, val quantumSeconds: Double,
    val rateLimited: Boolean
)

data class WorldPresentationSnapshot(
    val progress: SimulationProgress, val world: WorldSnapshot, val weather: EnvironmentSnapshot,
    val drainage: SurfaceWaterSnapshot
)

data class WorldFileStatus(val message: String, val loaded: WorldRequest? = null)

/** Mutable physics belongs to one worker; only immutable snapshots leave it. */
internal class WorldSimulation(val request: WorldRequest) {
    private val world = World(request.seed, request.width, request.height, request.terrain, CubedSphereSurface(request.faceSize))
    private val climate = ClimateSimulation(world)
    private var published = world.snapshot(request.generation)
    private var elapsedMillis = 0L
    val completedSeconds get() = elapsedMillis / 1000.0

    fun advance(seconds: Double) {
        val duration = durationMillis(seconds)
        require(duration <= Long.MAX_VALUE - elapsedMillis)
        advanceTo(elapsedMillis + duration)
    }

    private fun advanceTo(millis: Long) {
        require(millis >= elapsedMillis)
        climate.advanceTo(millis / 1000.0)
        elapsedMillis = millis
    }

    fun snapshot(progress: SimulationProgress): WorldPresentationSnapshot {
        if (published.biomeRevision != world.biomeRevision) published = world.snapshot(request.generation)
        return WorldPresentationSnapshot(progress, published, climate.snapshot(), climate.surfaceState.surfaceWater.snapshot())
    }

    fun checkpoint() = WorldCheckpoint(request, elapsedMillis)

    companion object {
        fun restore(checkpoint: WorldCheckpoint): WorldSimulation =
            WorldSimulation(checkpoint.request).apply { advanceTo(checkpoint.elapsedMillis) }
    }
}

expect class SimulationWorker(request: WorldRequest) {
    fun updateControls(speed: SimulationSpeed, paused: Boolean)
    fun regenerate(request: WorldRequest)
    fun latestSnapshot(): WorldPresentationSnapshot?
    fun saveWorld()
    fun loadWorld()
    val worldFileStatus: WorldFileStatus?
    val failure: String?
    fun close()
}
