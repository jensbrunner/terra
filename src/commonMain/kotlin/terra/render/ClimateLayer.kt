package terra.render

enum class ClimateLayer(val key: Char, val usesClimateNormals: Boolean = false) {
    HUMIDITY('1'),
    CLOUDS('2'),
    PRECIPITATION('3'),
    PRESSURE('4'),
    TEMPERATURE('5'),
    ANNUAL_PRECIPITATION('6', usesClimateNormals = true),
    ANNUAL_TEMPERATURE('7', usesClimateNormals = true),
    DAY_NIGHT('8'),
    WIND('9'),
}
