package terra.climate

import terra.hydrology.LandscapeWater
import terra.world.World
import kotlin.math.*

/** Bare bed, atmospheric surface and substrate wetness have distinct meanings at the coast. */
internal class ClimateSurface(world: World, reference: ClimateBoundary) {
    val ocean = BooleanArray(world.surface.tileCount) { !world.isLandTile(it) }
    val waterDepth = DoubleArray(ocean.size) { max(0.0, -world.heightMetres(it)) }
    val elevation = DoubleArray(ocean.size) { tile ->
        if (ocean[tile]) 0.0 else {
            val lake = reference.seasons.sumOf { it.lakeDepth[tile] } / SEASONS_PER_YEAR
            max(0.0, world.heightMetres(tile)) + max(lake, reference.ice[tile] / 900)
        }
    }
    val groundedIce = DoubleArray(ocean.size) { groundedIceFraction(reference.ice[it]) }
    val trees = reference.trees
    val grass = reference.grass

    fun updateSeason(boundary: SeasonBoundary, water: LandscapeWater, temperature: DoubleArray) {
        for (tile in ocean.indices) {
            val seaIce = if (ocean[tile]) seaIceFraction(temperature[tile]) else 0.0
            val lake = water.surfaceWater.lakeDepthMetres(tile)
            boundary.lakeDepth[tile] = lake
            boundary.albedo[tile] = when {
                ocean[tile] -> 0.275 + 0.17 * seaIce
                lake > 0 -> 0.278 + 0.18 * frozenPrecipitationFraction(temperature[tile])
                else -> {
                    val ice = groundedIce[tile]
                    val exposed = 1 - ice
                    val canopy = min(exposed, trees[tile])
                    val herbs = min(exposed - canopy, grass[tile])
                    val bare = exposed - canopy - herbs
                    val base = 0.325 * bare + 0.245 * canopy + 0.287 * herbs
                    val snow = snowCoverFraction(water.snowWaterMm(tile)) *
                        if (exposed > 0) 1 - 0.55 * canopy / exposed else 0.0
                    base * (1 - snow) + 0.51 * (ice + exposed * snow)
                }
            }
            boundary.landEvaporation[tile] = water.actualEvaporation[tile]
        }
    }
}

/** Saved surface boundary of the last climate solve, in seasonal depths and effective TOA albedo. */
internal class ClimateBoundary(count: Int) {
    val seasons = List(SEASONS_PER_YEAR) { SeasonBoundary(count) }
    val trees = DoubleArray(count)
    val grass = DoubleArray(count)
    val ice = DoubleArray(count)
    var carbonPpm = 280.0

    fun copy() = ClimateBoundary(seasons[0].albedo.size).also { duplicate ->
        duplicate.carbonPpm = carbonPpm
        trees.copyInto(duplicate.trees)
        grass.copyInto(duplicate.grass)
        ice.copyInto(duplicate.ice)
        for (i in seasons.indices) {
            seasons[i].albedo.copyInto(duplicate.seasons[i].albedo)
            seasons[i].landEvaporation.copyInto(duplicate.seasons[i].landEvaporation)
            seasons[i].lakeDepth.copyInto(duplicate.seasons[i].lakeDepth)
        }
    }
}

internal class SeasonBoundary(count: Int) {
    val albedo = DoubleArray(count) { 0.29 }
    val landEvaporation = DoubleArray(count)
    val lakeDepth = DoubleArray(count)
}

internal fun snowCoverFraction(snowMm: Double) = 1 - exp(-snowMm / 24)
internal fun groundedIceFraction(iceMm: Double) = 1 - exp(-iceMm / 2500)
internal fun seaIceFraction(temperatureC: Double) = ((-1.8 - temperatureC) / 10).coerceIn(0.0, 1.0)
internal fun frozenPrecipitationFraction(temperatureC: Double) = (0.5 - temperatureC / 4).coerceIn(0.0, 1.0)
