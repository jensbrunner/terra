package terra.render

import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class IncisionPrototypeTest {
    @Test fun fixedOutletsAndStrongerWetIncisionAtBothSpacings() {
        for (size in listOf(81, 161)) {
            val spacing = 16.0 / (size - 1)
            val flank = DoubleArray(size * size) { i ->
                val x = (i % size - size / 2) * spacing
                val y = (size - 1 - i / size) * spacing
                0.1 + 0.052 * y + 0.28 * abs(x)
            }
            val erodibility = DoubleArray(flank.size) { 1.0 }
            fun solve(rain: Double) = amplifyIncision(size, spacing, flank, flank,
                DoubleArray(flank.size) { rain }, erodibility, 4) {}
            val dry = solve(0.08)
            val wet = solve(1.3)
            assertContentEquals(wet.height, solve(1.3).height)
            for (i in flank.indices) {
                assertTrue(wet.height[i].isFinite())
                if (i / size in listOf(0, size - 1) || i % size in listOf(0, size - 1)) {
                    assertEquals(flank[i], wet.height[i])
                }
            }
            val mid = size / 2 * size + size / 2
            assertTrue(dry.height[mid] - wet.height[mid] > 0.015)
            val routing = routeLandscape(size, spacing, wet.height, flank, DoubleArray(flank.size) { 1.3 }) {}
            val exported = routing.receiver.indices.filter { routing.receiver[it] < 0 }.sumOf { routing.flow[it] }
            assertEquals(flank.size * 1.3 * spacing * spacing, exported, 1e-8)
        }
    }
}
