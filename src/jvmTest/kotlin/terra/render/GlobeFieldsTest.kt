package terra.render

import korlibs.image.color.RGBA
import terra.simulation.SimulationProgress
import terra.simulation.WorldRequest
import terra.simulation.WorldSimulation
import terra.world.IcosphereSurface
import terra.world.SphericalCoordinate
import terra.world.unitVector
import kotlin.math.PI
import kotlin.test.Test
import kotlin.test.assertEquals

class GlobeFieldsTest {
    @Test fun signedHeightsFollowTheSurfaceReconstructionAndWrapInLongitude() {
        val simulation = WorldSimulation(WorldRequest(width = 72, height = 54, frequency = 12))
        val snapshot = simulation.snapshot(SimulationProgress(0, 0.0, 0.0, 0.0, true, 0.0, false))
        val surface = snapshot.world.surface
        val fields = GlobeFields(surface)
        val atlas = fields.physical(snapshot)

        for (row in 0 until atlas.height) {
            val offset = row * atlas.width
            assertEquals(atlas.ints[offset + fields.columns], atlas.ints[offset])
            assertEquals(atlas.ints[offset + 1], atlas.ints[offset + fields.columns + 1])
        }

        val tiles = IntArray(IcosphereSurface.MAX_SAMPLES)
        val weights = DoubleArray(tiles.size)
        for (row in listOf(0, fields.rows / 4, fields.rows / 2, fields.rows - 1)) {
            for (column in listOf(0, 15, fields.columns / 3, fields.columns - 1)) {
                val coordinate = SphericalCoordinate(
                    2 * PI * column / fields.columns - PI, PI * (0.5 - row.toDouble() / (fields.rows - 1))
                )
                val count = surface.sample(coordinate.unitVector(), tiles, weights)
                val metres = (0 until count).sumOf { snapshot.world.heightMetres(tiles[it]) * weights[it] }
                val texel = RGBA(atlas.ints[(fields.rows + row) * atlas.width + column + 1])
                val decodedMetres = ((texel.r shl 8) + texel.g - 32768) / 2.0
                assertEquals(metres, decodedMetres, 22.0)
            }
        }
    }
}
