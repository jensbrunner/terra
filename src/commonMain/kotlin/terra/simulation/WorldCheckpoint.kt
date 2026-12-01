package terra.simulation

import terra.climate.ClimateState
import terra.world.TectonicState

/** A committed calendar and the physical inventories needed to continue from it. */
internal data class WorldCheckpoint(
    val request: WorldRequest, val time: PlanetTime,
    val tectonics: TectonicState, val climate: ClimateState, val totalWaterCubicMetres: Double? = null
) {
    companion object {
        const val VERSION = 7
    }
}
