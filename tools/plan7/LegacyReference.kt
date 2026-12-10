/*
 * Reference harness for the archived Kotlin physics.
 *
 * Compiled by tools/plan7/legacy-reference.sh against the legacy sources at
 * commit f79fc431eeea7c4976345d6ce5ee6180095c79e2. It is not part of the Cargo
 * workspace and must not be restructured or retuned.
 *
 * Modes:
 * - `benchmark` — three 20–80 Myr trials at the default world; the 20 Myr
 *   warm-up is untimed and each trial prints its Myr/s rate.
 * - `export <directory>` — for (31742,1), (60821,2), (-17,8), (31742,35) and
 *   (60821,35), writes one gzip CSV per sampled time plus a `.terra` checkpoint
 *   when frequency <= 8. Frequencies 1, 2 and 35 sample year 0, one geological
 *   quantum and five quanta; frequency 8 also samples 100 Myr and 1 Gyr.
 *
 * The CSV has two `#` metadata lines and the 29-column schema consumed by
 * `terra-cli --reference` and documented in docs/07-data-formats.md §2. The six
 * small fixtures in tests/fixtures/legacy/ are copies of selected exports;
 * regenerating them needs a JDK/Kotlin toolchain and is outside normal
 * verification.
 *
 * Commands, inputs and environment: docs/06-cli-and-tools.md §3–4.
 */
package terra.simulation

import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.GZIPOutputStream
import terra.climate.YEAR_SECONDS
import terra.hydrology.HydrologyTopology
import terra.world.TerrainGenerator

/** Compile alongside the legacy physics sources. Keeps the reference independent of KorGE. */
fun main(args: Array<String>) {
    when (args.first()) {
        "benchmark" -> {
            repeat(3) {
                val simulation = WorldSimulation(WorldRequest())
                simulation.advance(20_000_000 * YEAR_SECONDS, deepTime = true)
                val start = System.nanoTime()
                simulation.advance(60_000_000 * YEAR_SECONDS, deepTime = true)
                println("legacy 20–80 Myr, run ${it + 1}: ${60e9 / (System.nanoTime() - start)} Myr/s")
            }
        }
        "export" -> {
            val folder = Files.createDirectories(Path.of(args[1]))
            for ((seed, frequency) in listOf(31742 to 1, 60821 to 2, -17 to 8, 31742 to 35, 60821 to 35)) {
                val request = WorldRequest(seed = seed, frequency = frequency)
                val simulation = WorldSimulation(request)
                val surface = simulation.snapshot(progress(simulation)).world.surface
                val continental = DoubleArray(surface.tileCount)
                val initial = TerrainGenerator(seed, request.terrain, surface).generate(continental)
                val step = simulation.geologicalQuantumSeconds
                var previous = 0.0
                val times = if (frequency == 8) listOf(0.0, step, 5 * step, 100e6 * YEAR_SECONDS, 1e9 * YEAR_SECONDS)
                    else listOf(0.0, step, 5 * step)
                for (target in times) {
                    if (target > previous) simulation.advance(target - previous, deepTime = true)
                    previous = target
                    val snap = simulation.snapshot(progress(simulation))
                    val geology = checkNotNull(snap.tectonics)
                    val world = snap.world
                    val weather = snap.weather
                    val normals = weather.normals
                    val topology = HydrologyTopology(DoubleArray(surface.tileCount, world::heightMetres),
                        BooleanArray(surface.tileCount, world::isOcean), surface)
                    val base = "${seed}-f${frequency}-y${simulation.time.years}"
                    val checkpoint = simulation.checkpoint()
                    if (frequency <= 8) WorldSaveFile(folder.resolve("$base.terra")).write(checkpoint)
                    GZIPOutputStream(Files.newOutputStream(folder.resolve("$base.csv.gz"))).bufferedWriter().use { out ->
                        out.appendLine("# seed=$seed frequency=$frequency years=${simulation.time.years} quantum_seconds=$step radius_m=6371000")
                        out.appendLine("# sea_m=${geology.seaLevelMetres} ocean_m3=${checkpoint.tectonics.oceanWaterCubicMetres} total_water_m3=${checkpoint.totalWaterCubicMetres} co2_ppm=${weather.carbonDioxidePpm}")
                        out.appendLine("cell,x,y,z,area_fraction,corner0,corner1,corner2,edge0,edge1,edge2,initial_height_above_sea_m,initial_continental_fraction,height_above_sea_m,ocean,plate,boundary,continental_fraction,crust_km,crust_age_myr,mean_c,annual_precip_mm,ice_m,annual_runoff_mm,receiver,upstream_first,soil_mm,tree_cover,grass_cover")
                        for (i in 0 until surface.tileCount) {
                            val p = surface.unitPosition(i)
                            out.appendLine(listOf(i, p.x, p.y, p.z, surface.areaFraction(i),
                                surface.vertexIndex(i, 0), surface.vertexIndex(i, 1), surface.vertexIndex(i, 2),
                                surface.neighbor(i, 0), surface.neighbor(i, 1), surface.neighbor(i, 2),
                                10000 * (initial[i] - request.terrain.seaLevel), continental[i],
                                world.heightMetres(i), world.isOcean(i), geology.plateId(i), geology.boundary(i),
                                geology.continentalFraction(i), geology.thicknessKilometres(i), geology.crustAgeMyr(i),
                                normals.annualTemperatureC(i), normals.annualPrecipitationMm(i), weather.landIceMetresAtSurfaceTile(i),
                                weather.annualRunoffAtSurfaceTile(i), topology.downstreamIndex[i], topology.processingOrder[i],
                                weather.soilWaterAtSurfaceTile(i), world.treeCoverAtSurfaceTile(i), world.grassCoverAtSurfaceTile(i)).joinToString(","))
                        }
                    }
                }
            }
        }
        else -> error("Expected benchmark or export <directory>")
    }
}

private fun progress(simulation: WorldSimulation) = SimulationProgress(
    simulation.request.generation, simulation.completedSeconds, 0.0, 0.0,
    true, simulation.geologicalQuantumSeconds, false, simulation.time, true
)
