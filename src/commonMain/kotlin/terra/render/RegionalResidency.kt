package terra.render

import terra.climate.ClimateNormals
import terra.simulation.WorldPresentationSnapshot
import terra.world.PhysicalGeography

internal const val REGIONAL_CACHE_CAPACITY = 30
internal const val AERIAL_CACHE_CAPACITY = 10

internal data class LandscapeRevision(
    val generation: Long, val geography: PhysicalGeography, val climate: ClimateNormals
) {
    constructor(snapshot: WorldPresentationSnapshot) : this(
        snapshot.progress.generation, snapshot.world.geography, snapshot.weather.normals
    )
}

internal data class LandscapeKey(val revision: LandscapeRevision, val address: LandscapeAddress)

/** Owns the visible pages and their publication fade on the view thread. */
internal class RegionalResidency {
    private val pages = LinkedHashMap<LandscapeKey, RegionalPage>()

    fun clear() = pages.clear()

    fun contains(key: LandscapeKey) = key in pages
    fun regional(key: LandscapeKey) = pages[key]?.landscape
    fun hasAerial(key: LandscapeKey) = pages[key]?.aerial != null

    fun retain(revision: LandscapeRevision, wanted: Set<LandscapeAddress>): Boolean {
        val originalSize = pages.size
        pages.keys.retainAll { it.revision == revision && it.address in wanted }
        return originalSize != pages.size
    }

    fun advance(revision: LandscapeRevision, amount: Double): Boolean {
        var changed = false
        for ((key, page) in pages) {
            if (key.revision != revision) continue
            val opacity = minOf(1.0, page.opacity + amount)
            val aerialWeight = if (page.aerial == null) 0.0 else minOf(1.0, page.aerialWeight + amount * 0.58)
            if (opacity != page.opacity || aerialWeight != page.aerialWeight) {
                pages[key] = page.copy(opacity = opacity, aerialWeight = aerialWeight)
                changed = true
            }
        }
        return changed
    }

    fun publish(key: LandscapeKey, landscape: RegionalLandscape, revision: LandscapeRevision, opacity: Double = 0.0): Boolean {
        if (key.revision != revision || key.address != landscape.address || key in pages ||
            pages.size >= REGION_ATLAS_CAPACITY) return false
        pages[key] = RegionalPage(landscape, opacity)
        return true
    }

    fun refine(key: LandscapeKey, aerial: RegionalLandscape, opacity: Double = 0.0): Boolean {
        val page = pages[key] ?: return false
        if (page.aerial != null || aerial.address != key.address) return false
        pages[key] = page.copy(aerial = aerial, aerialWeight = opacity)
        return true
    }

    fun coverage(revision: LandscapeRevision, amount: Double): RegionalCoverage {
        if (pages.isEmpty()) return RegionalCoverage.Empty
        return RegionalCoverage(pages.entries.asSequence().filter { it.key.revision == revision }
            .map { it.value.copy(opacity = it.value.opacity * amount) }
            .sortedBy { it.landscape.address.index }.toList())
    }
}
