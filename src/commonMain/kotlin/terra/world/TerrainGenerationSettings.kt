package terra.world

data class TerrainGenerationSettings(
    val baseElevation: Double = 0.29,
    val continentScale: Double = 85.0,
    val continentOctaves: Int = 4,
    val continentStrength: Double = 0.56,
    val regionalScale: Double = 13.0,
    val regionalOctaves: Int = 4,
    val regionalStrength: Double = 0.08,
    val detailScale: Double = 6.0,
    val detailOctaves: Int = 3,
    val detailStrength: Double = 0.02,
    val noisePersistence: Double = 0.5,
    val noiseLacunarity: Double = 2.0,
    val seaLevel: Double = 0.32,
    val mountainRelief: Double = 0.32,
    val erosionStrength: Double = 0.45
)
