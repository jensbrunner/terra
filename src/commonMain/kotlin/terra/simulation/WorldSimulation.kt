package terra.simulation

import terra.MAP_WIDTH_TILES
import terra.MAP_HEIGHT_TILES
import terra.climate.ClimateSimulation
import terra.climate.EnvironmentSnapshot
import terra.climate.WEATHER_STEPS_PER_YEAR
import terra.climate.YEAR_SECONDS
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.TerrainGenerationSettings
import terra.world.World
import terra.world.WorldSnapshot
import terra.world.PhysicalGeography
import terra.world.TerrainGenerator
import terra.world.TectonicSnapshot
import terra.world.Tectonics
import terra.world.IcosphereSurface

data class WorldRequest(
    val generation: Long = 0, val seed: Int = 31742,
    val width: Int = MAP_WIDTH_TILES, val height: Int = MAP_HEIGHT_TILES,
    val terrain: TerrainGenerationSettings = TerrainGenerationSettings(),
    val frequency: Int = IcosphereSurface.DEFAULT_FREQUENCY
) {
    init {
        require(width > 0 && height > 0)
        require(frequency in 1..IcosphereSurface.MAX_FREQUENCY)
    }
}

data class SimulationProgress(
    val generation: Long, val completedSeconds: Double, val achievedSecondsPerWallSecond: Double,
    val pendingSeconds: Double, val paused: Boolean, val quantumSeconds: Double,
    val rateLimited: Boolean, val time: PlanetTime = PlanetTime(), val deepTime: Boolean = false
)

data class WorldPresentationSnapshot(
    val progress: SimulationProgress, val world: WorldSnapshot, val weather: EnvironmentSnapshot,
    val drainage: SurfaceWaterSnapshot, val tectonics: TectonicSnapshot? = null
)

data class WorldFileStatus(val message: String, val loaded: WorldRequest? = null)

/** Mutable physics belongs to one worker; only immutable snapshots leave it. */
internal class WorldSimulation(val request: WorldRequest, checkpoint: WorldCheckpoint? = null) {
    private val surface = IcosphereSurface(request.frequency)
    private val stepYears = IcosphereSurface.stepYears(request.frequency)
    private val tectonics: Tectonics
    private val world: World
    private var tectonicView: TectonicSnapshot
    private val climate: ClimateSimulation
    private val totalWaterCubicMetres: Double
    private var published: WorldSnapshot
    var time = checkpoint?.time ?: PlanetTime()
        private set
    val completedSeconds get() = time.totalSeconds
    val geologicalQuantumSeconds get() = stepYears * YEAR_SECONDS

    init {
        val state = checkpoint?.tectonics
        val continent = DoubleArray(if (state == null) surface.tileCount else 0)
        val initial = if (state == null) {
            val elevation = TerrainGenerator(request.seed, request.terrain, surface)
                .generate(continent)
            PhysicalGeography(elevation, request.terrain.seaLevel)
        } else null
        tectonics = Tectonics(surface, stepYears, request.seed, continent, { checkNotNull(initial).heightMetres(it) }, state)
        val geography = PhysicalGeography.fromMetres(tectonics.heights())
        world = World(request.seed, request.width, request.height, request.terrain, surface, geography)
        tectonicView = tectonics.snapshot()
        climate = ClimateSimulation(world, checkpoint?.climate)
        totalWaterCubicMetres = checkpoint?.totalWaterCubicMetres ?:
            (tectonics.oceanWaterCubicMetres + climate.retainedWaterCubicMetres())
        climate.restoreTime(time)
        published = world.snapshot(request.generation)
    }

    fun advance(seconds: Double, deepTime: Boolean = seconds > 10 * YEAR_SECONDS) {
        val target = time.advance(seconds)
        require(target.years < Long.MAX_VALUE / WEATHER_STEPS_PER_YEAR - 1)
        while (tectonics.nextStepYear <= target.years) {
            val stepTime = PlanetTime(tectonics.nextStepYear)
            climate.advanceTo(stepTime, deepTime)
            climate.evolveSlowClimate(stepYears.toDouble(), totalWaterCubicMetres)
            val erosionYears = tectonics.step()
            val oceanWater = totalWaterCubicMetres - climate.retainedWaterCubicMetres()
            if (erosionYears > 0L) {
                // Route the preceding geography's annual runoff over the newly displaced relief.
                tectonics.erode(climate.representativeRunoff(), erosionYears, oceanWater)
                tectonics.refreshView()
            }
            var heights = tectonics.heights(oceanWater)
            while (climate.calveFloodedIce(heights)) {
                heights = tectonics.heights(totalWaterCubicMetres - climate.retainedWaterCubicMetres())
            }
            world.replaceGeography(heights)
            climate.geographyChanged(stepTime, stepYears.toDouble())
            tectonicView = tectonics.snapshot()
            time = stepTime
        }
        climate.advanceTo(target, deepTime)
        time = target
    }

    fun snapshot(progress: SimulationProgress): WorldPresentationSnapshot {
        if (published.coverRevision != world.coverRevision || published.geographyRevision != world.geographyRevision)
            published = world.snapshot(request.generation)
        return WorldPresentationSnapshot(progress.copy(time = time), published, climate.snapshot(),
            climate.surfaceState.surfaceWater.snapshot(), tectonicView)
    }

    fun checkpoint() = WorldCheckpoint(request, time, tectonics.checkpoint(), climate.checkpoint(), totalWaterCubicMetres)

    companion object {
        fun restore(checkpoint: WorldCheckpoint) = WorldSimulation(checkpoint.request, checkpoint)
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
