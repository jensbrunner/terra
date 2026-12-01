package terra.climate

import kotlin.math.*

internal const val HEAT_RADIATIVE_DAMPING = 2.1
internal const val HEAT_RESIDUAL_TOLERANCE = 0.025

/** Annual mean and first harmonic of a linear energy balance on the same spherical cells.
 * Heat exchange across each face is symmetric. Enhanced mixed-layer exchange is wet-edge only.
 */
internal class SeasonalHeat(private val mesh: ClimateMesh) {
    private val count = mesh.count
    private val solar = Array(SEASONS_PER_YEAR) { season ->
        DoubleArray(count) { tile ->
            val sinLatitude = mesh.position[tile].z
            val cosLatitude = hypot(mesh.position[tile].x, mesh.position[tile].y)
            (0..2).sumOf { month ->
                val seconds = (season + (month + 0.5) / 3) * SEASON_SECONDS
                1361 * dailyMeanSunlight(sinLatitude, cosLatitude, solarDeclinationSine(seconds)) / 3
            }
        }
    }
    private val phaseCos = DoubleArray(SEASONS_PER_YEAR) { cos((it + 0.5) * 2 * PI / SEASONS_PER_YEAR) }
    private val phaseSin = DoubleArray(SEASONS_PER_YEAR) { sin((it + 0.5) * 2 * PI / SEASONS_PER_YEAR) }
    private val diagonal = DoubleArray(count)
    private val storage = DoubleArray(count)
    private val exchange = DoubleArray(3 * count)
    private val rhs = DoubleArray(3 * count)
    private val balance = DoubleArray(3 * count)
    private val solution = DoubleArray(3 * count)
    private val residual = DoubleArray(3 * count)
    private val shadow = DoubleArray(3 * count)
    private val direction = DoubleArray(3 * count)
    private val image = DoubleArray(3 * count)
    private val next = DoubleArray(3 * count)
    private val update = DoubleArray(3 * count)
    private val preconditioner = HeatPreconditioner(mesh, diagonal, storage, exchange, ::apply)

    var equationResidual = 0.0
        private set
    var netRadiationWattsPerSquareMetre = 0.0
        private set

    fun insolation(season: Int, tile: Int) = solar[season][tile]

    fun solve(surface: ClimateSurface, boundary: ClimateBoundary, forcing: Double, temperatures: Array<DoubleArray>) {
        rhs.fill(0.0)
        for (tile in 0 until count) {
            val area = mesh.area[tile]
            val wet = if (surface.ocean[tile]) 1.0 else
                boundary.seasons.count { it.lakeDepth[tile] > 0 }.toDouble() / SEASONS_PER_YEAR
            storage[tile] = 2 * PI / YEAR_SECONDS * (1.4e7 + 1.46e8 * wet)
            diagonal[tile] = HEAT_RADIATIVE_DAMPING
            for (i in 3 * tile until 3 * tile + 3) {
                val other = mesh.neighbors[i]
                val sill = min(surface.waterDepth[tile], surface.waterDepth[other])
                val ocean = 2.8e13 * (sill / 250).coerceIn(0.0, 1.0)
                exchange[i] = (2.3e13 + ocean) * mesh.conductance[i] / area
                diagonal[tile] += exchange[i]
            }
            for (season in phaseCos.indices) {
                val absorbed = (1 - boundary.seasons[season].albedo[tile]) * solar[season][tile]
                rhs[tile] += (absorbed - 205.0 + forcing) / SEASONS_PER_YEAR
                rhs[count + tile] += 2 * absorbed * phaseCos[season] / SEASONS_PER_YEAR
                rhs[2 * count + tile] += 2 * absorbed * phaseSin[season] / SEASONS_PER_YEAR
            }
        }
        preconditioner.rebuild()
        solveBalance()
        netRadiationWattsPerSquareMetre = (0 until count).sumOf { tile ->
            mesh.surface.areaFraction(tile) * (rhs[tile] - HEAT_RADIATIVE_DAMPING * solution[tile])
        }
        for (season in phaseCos.indices) {
            val c = phaseCos[season]
            val s = phaseSin[season]
            for (tile in 0 until count) {
                temperatures[season][tile] = solution[tile] + solution[count + tile] * c +
                    solution[2 * count + tile] * s - 0.006 * surface.elevation[tile]
            }
        }
    }

    // The annual mean has no storage term. The harmonic couples its two quadratures through dT/dt.
    private fun apply(field: DoubleArray, result: DoubleArray) {
        for (tile in 0 until count) {
            val i = 3 * tile
            val a = mesh.neighbors[i]
            val b = mesh.neighbors[i + 1]
            val c = mesh.neighbors[i + 2]
            val d = diagonal[tile]
            val ea = exchange[i]
            val eb = exchange[i + 1]
            val ec = exchange[i + 2]
            val cosine = count + tile
            val sine = 2 * count + tile
            result[tile] = d * field[tile] - ea * field[a] - eb * field[b] - ec * field[c]
            result[cosine] = d * field[cosine] - ea * field[count + a] - eb * field[count + b] -
                ec * field[count + c] + storage[tile] * field[sine]
            result[sine] = d * field[sine] - ea * field[2 * count + a] - eb * field[2 * count + b] -
                ec * field[2 * count + c] - storage[tile] * field[cosine]
        }
    }

    private fun dot(a: DoubleArray, b: DoubleArray): Double {
        var sum = 0.0
        for (i in a.indices) sum += a[i] * b[i]
        return sum
    }

    /** Preconditioned BiCGSTAB with a deterministic initial estimate from the coarse solve. */
    private fun solveBalance() {
        preconditioner.apply(rhs, solution)
        apply(solution, balance)
        repeat(3) {
            // Recompute the true residual before accepting convergence or restarting a stalled iteration.
            iterateBalance()
            apply(solution, balance)
            equationResidual = sqrt(rhs.indices.sumOf { i ->
                val delta = rhs[i] - balance[i]
                delta * delta
            } / rhs.size)
            if (equationResidual <= HEAT_RESIDUAL_TOLERANCE) return
        }
        error("Seasonal heat balance did not converge ($equationResidual W/m² residual).")
    }

    private fun iterateBalance() {
        for (i in rhs.indices) residual[i] = rhs[i] - balance[i]
        residual.copyInto(shadow)
        direction.fill(0.0)
        image.fill(0.0)
        var previous = 1.0
        var alpha = 1.0
        var omega = 1.0
        val toleranceSquared = rhs.size * HEAT_RESIDUAL_TOLERANCE * HEAT_RESIDUAL_TOLERANCE
        var residualSquared = dot(residual, residual)
        var projection = residualSquared
        repeat(10 + 5 * mesh.surface.frequency) {
            if (residualSquared <= toleranceSquared) return
            val beta = projection / previous * (alpha / omega)
            for (i in rhs.indices) direction[i] = residual[i] + beta * (direction[i] - omega * image[i])
            preconditioner.apply(direction, update)
            apply(update, image)
            alpha = projection / dot(shadow, image)
            if (!alpha.isFinite()) return
            var nextSquared = 0.0
            for (i in rhs.indices) {
                solution[i] += alpha * update[i]
                val value = residual[i] - alpha * image[i]
                next[i] = value
                nextSquared += value * value
            }
            if (nextSquared <= toleranceSquared) return
            preconditioner.apply(next, update)
            apply(update, balance)
            var omegaNumerator = 0.0
            var omegaDenominator = 0.0
            for (i in rhs.indices) {
                omegaNumerator += balance[i] * next[i]
                omegaDenominator += balance[i] * balance[i]
            }
            omega = omegaNumerator / omegaDenominator
            if (!omega.isFinite() || omega == 0.0) return
            previous = projection
            projection = 0.0
            residualSquared = 0.0
            for (i in rhs.indices) {
                solution[i] += omega * update[i]
                val value = next[i] - omega * balance[i]
                residual[i] = value
                projection += shadow[i] * value
                residualSquared += value * value
            }
        }
    }
}
