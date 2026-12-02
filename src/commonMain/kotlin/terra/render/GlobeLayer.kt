package terra.render

internal sealed interface GlobeLayer {
    data object Physical : GlobeLayer
    data object Elevation : GlobeLayer
    data class Climate(val field: ClimateLayer) : GlobeLayer
    data class Geology(val field: GeologyLayer) : GlobeLayer
}
