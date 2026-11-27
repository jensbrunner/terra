package terra.simulation

import terra.MAP_WIDTH_TILES
import terra.MAP_HEIGHT_TILES
import terra.climate.*
import terra.hydrology.SurfaceWaterSnapshot
import terra.render.RasterFrame
import terra.render.SurfaceWaterRasterizer
import terra.world.TerrainGenerationSettings
import terra.world.World
import terra.world.WorldSnapshot
import terra.world.Tectonics
import terra.world.TectonicSnapshot

internal const val MILLION_YEARS_SECONDS = 1_000_000 * YEAR_SECONDS

data class WorldRequest(
    val generation: Long = 0, val seed: Int = 31742,
    val width: Int = MAP_WIDTH_TILES, val height: Int = MAP_HEIGHT_TILES,
    val terrain: TerrainGenerationSettings = TerrainGenerationSettings()
)

data class SimulationProgress(
    val generation: Long, val completedSeconds: Double, val achievedSecondsPerWallSecond: Double,
    val pendingSeconds: Double, val paused: Boolean, val quantumSeconds: Double,
    val rateLimited: Boolean, val millionYears: Int = 0, val calendarSeconds: Double = completedSeconds
)

data class WorldPresentationSnapshot(
    val progress: SimulationProgress, val world: WorldSnapshot, val weather: EnvironmentSnapshot,
    val drainage: SurfaceWaterSnapshot, val surfaceWater: RasterFrame,
    val tectonics: TectonicSnapshot
)

/** Mutable physics belongs to one worker; only immutable snapshots leave it. */
internal class WorldSimulation(val request: WorldRequest) {
    private val world = World(request.seed, request.width, request.height, request.terrain)
    private val waterRasterizer = SurfaceWaterRasterizer(request.width, request.height)
    private var waterView: SurfaceWaterSnapshot? = null
    private lateinit var waterFrame: RasterFrame
    private var geologicalFastForward = false
    private val tectonics = Tectonics(request.width, request.height, request.seed,
        FloatArray(request.width * request.height) { i ->
            ((world[i % request.width, i / request.width].elevation - world.seaLevel) * 10_000).toFloat()
        })
    private var geologyView = tectonics.snapshot().also(world::applyTectonicTerrain)
    private val climate = ClimateSimulation(world)
    private var worldView = world.snapshot(request.generation)
    var calendarSeconds = 0.0
        private set
    val millionYears get() = tectonics.millionYears
    val completedSeconds get() = millionYears * MILLION_YEARS_SECONDS + calendarSeconds

    fun advanceTectonics(steps: Int) {
        repeat(steps) { tectonics.step() }
    }

    fun advanceGeological(seconds: Double) {
        require(seconds.isFinite() && seconds > 0)
        geologicalFastForward = true
        val target = calendarSeconds + seconds
        val steps = (target / MILLION_YEARS_SECONDS).toInt()
        if (steps > 0) advanceTectonics(steps)
        calendarSeconds = target - steps * MILLION_YEARS_SECONDS
    }

    private fun applyGeology() {
        if (geologyView.millionYears == millionYears) return
        geologyView = tectonics.snapshot()
        world.applyTectonicTerrain(geologyView)
        climate.refreshAfterTectonics(calendarSeconds)
    }

    fun advance(seconds: Double) {
        require(seconds.isFinite() && seconds > 0)
        if (geologicalFastForward) {
            applyGeology()
            if (climate.elapsedSeconds != calendarSeconds) climate.refreshAfterTectonics(calendarSeconds)
            geologicalFastForward = false
        }
        val target = calendarSeconds + seconds
        if (target >= MILLION_YEARS_SECONDS) {
            advanceTectonics((target / MILLION_YEARS_SECONDS).toInt())
            calendarSeconds = target % MILLION_YEARS_SECONDS
        } else {
            applyGeology()
            climate.advance(seconds)
            calendarSeconds = climate.elapsedSeconds
        }
    }

    fun snapshot(progress: SimulationProgress): WorldPresentationSnapshot {
        applyGeology()
        if (worldView.biomeRevision != world.biomeRevision) worldView = world.snapshot(request.generation, worldView)
        val drainage = climate.surfaceState.surfaceWater.snapshot()
        if (drainage !== waterView) {
            waterFrame = waterRasterizer.render(drainage)
            waterView = drainage
        }
        return WorldPresentationSnapshot(progress, worldView, climate.snapshot(completedSeconds), drainage, waterFrame, geologyView)
    }
}

expect class SimulationWorker(request: WorldRequest) {
    fun updateControls(speed: SimulationSpeed, paused: Boolean)
    fun regenerate(request: WorldRequest)
    fun latestSnapshot(): WorldPresentationSnapshot?
    val failure: String?
    fun close()
}
