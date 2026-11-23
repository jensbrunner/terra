package terra.simulation

/** Live controls, independent of world generation and calendar playback speed. */
data class GeologySettings(val speedMultiplier: Int = 100_000, val updateYears: Int = 10) {
    init {
        require(speedMultiplier in MIN_SPEED..MAX_SPEED)
        require(updateYears in MIN_INTERVAL..MAX_INTERVAL)
    }
    companion object {
        const val MIN_SPEED = 1_000
        const val MAX_SPEED = 200_000
        const val MIN_INTERVAL = 5
        const val MAX_INTERVAL = 100
    }
}

data class GeologyStatus(val settings: GeologySettings, val effectiveYears: Double)
