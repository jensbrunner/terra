package terra.render

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class WeatherPaletteTest {
    @Test
    fun rainViewSeparatesDryLightAndHeavyRainWithoutEarlySaturation() {
        val dry = precipitationColor(0.0).value
        assertEquals(dry, precipitationColor(0.0, snowFraction = 1.0).value)
        val light = precipitationColor(0.1).value
        assertTrue(dry != light)
        val moderate = precipitationColor(3.0).value
        val heavy = precipitationColor(12.0).value
        assertTrue(light != moderate)
        assertTrue(moderate != heavy)
        assertEquals(heavy, precipitationColor(30.0).value)
    }
}
