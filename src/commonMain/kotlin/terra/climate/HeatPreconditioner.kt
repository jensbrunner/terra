package terra.climate

import terra.world.IcosphereSurface

/**
 * Approximate the inverse heat operator with a multigrid cycle. Coarser graphs aggregate
 * the fine cells, summing their face conductances and area-weighting their storage and
 * residuals. These graphs only precondition the solve on the original mesh.
 */
internal class HeatPreconditioner(
    private val mesh: ClimateMesh,
    private val diagonal: DoubleArray,
    private val storage: DoubleArray,
    private val exchange: DoubleArray,
    private val applyFine: (DoubleArray, DoubleArray) -> Unit
) {
    private val levels = ArrayList<Level>()
    private val residual = DoubleArray(3 * mesh.count)
    private val smoother = HeatSmoother(diagonal, storage)

    init {
        var fineSurface = mesh.surface
        var fineArea = mesh.area
        var offsets = IntArray(mesh.count + 1) { 3 * it }
        var neighbors = mesh.neighbors
        while (fineSurface.frequency > 2) {
            val coarse = IcosphereSurface(fineSurface.frequency / 2)
            val groups = IntArray(fineSurface.tileCount) { tile ->
                val center = fineSurface.unitPosition(tile)
                coarse.tileAtVector(center.x, center.y, center.z)
            }
            val spacingScale = coarse.frequency.toDouble() / fineSurface.frequency
            val level = Level(coarse.tileCount, groups, fineArea, offsets, neighbors, spacingScale)
            levels += level
            fineSurface = coarse
            fineArea = level.area
            offsets = level.offsets
            neighbors = level.neighbors
        }
    }

    fun rebuild() {
        smoother.rebuild()
        var fineStorage = storage
        var fineExchange = exchange
        for (level in levels) {
            level.rebuild(fineStorage, fineExchange)
            fineStorage = level.storage
            fineExchange = level.exchange
        }
    }

    fun apply(rhs: DoubleArray, result: DoubleArray) {
        smoother.apply(rhs, result)
        if (levels.isEmpty()) return
        applyFine(result, residual)
        correct(0, rhs, residual, result)
        applyFine(result, residual)
        smoother.correct(rhs, residual, result)
    }

    private fun correct(index: Int, rhs: DoubleArray, applied: DoubleArray, fineResult: DoubleArray) {
        val level = levels[index]
        level.restrictResidual(rhs, applied)
        level.smoother.apply(level.rhs, level.solution)
        level.apply()
        if (index + 1 < levels.size) {
            correct(index + 1, level.rhs, level.applied, level.solution)
            level.apply()
            level.smoother.correct(level.rhs, level.applied, level.solution)
        } else {
            repeat(4) {
                level.smoother.correct(level.rhs, level.applied, level.solution)
                if (it < 3) level.apply()
            }
        }
        level.prolong(fineResult)
    }

    private class Level(
        private val count: Int, private val groups: IntArray, fineArea: DoubleArray,
        fineOffsets: IntArray, fineNeighbors: IntArray, spacingScale: Double
    ) {
        val area = DoubleArray(count)
        private val restriction = DoubleArray(groups.size)
        private val edgeTargets = IntArray(fineNeighbors.size) { -1 }
        private val edgeWeights = DoubleArray(fineNeighbors.size)
        val offsets = IntArray(count + 1)
        val neighbors: IntArray
        val exchange: DoubleArray
        private val diagonal = DoubleArray(count)
        val storage = DoubleArray(count)
        val rhs = DoubleArray(3 * count)
        val solution = DoubleArray(rhs.size)
        val applied = DoubleArray(rhs.size)
        val smoother = HeatSmoother(diagonal, storage)

        init {
            val adjacent = Array(count) { linkedSetOf<Int>() }
            for (tile in groups.indices) {
                val group = groups[tile]
                area[group] += fineArea[tile]
                for (face in fineOffsets[tile] until fineOffsets[tile + 1]) {
                    val neighbor = groups[fineNeighbors[face]]
                    if (group != neighbor) adjacent[group].add(neighbor)
                }
            }
            for (group in adjacent.indices) offsets[group + 1] = offsets[group] + adjacent[group].size
            neighbors = IntArray(offsets.last())
            for (group in adjacent.indices) {
                var edge = offsets[group]
                for (neighbor in adjacent[group]) neighbors[edge++] = neighbor
            }
            exchange = DoubleArray(neighbors.size)
            for (tile in groups.indices) {
                val group = groups[tile]
                restriction[tile] = fineArea[tile] / area[group]
                for (face in fineOffsets[tile] until fineOffsets[tile + 1]) {
                    val neighbor = groups[fineNeighbors[face]]
                    if (group == neighbor) continue
                    val row = offsets[group] until offsets[group + 1]
                    edgeTargets[face] = row.first { neighbors[it] == neighbor }
                    // Coarse centers are farther apart than the fine centers that share this face.
                    edgeWeights[face] = restriction[tile] * spacingScale
                }
            }
        }

        fun rebuild(fineStorage: DoubleArray, fineExchange: DoubleArray) {
            storage.fill(0.0)
            for (tile in groups.indices) storage[groups[tile]] += fineStorage[tile] * restriction[tile]
            exchange.fill(0.0)
            for (face in edgeTargets.indices) {
                val edge = edgeTargets[face]
                if (edge >= 0) exchange[edge] += fineExchange[face] * edgeWeights[face]
            }
            for (tile in 0 until count) {
                var value = HEAT_RADIATIVE_DAMPING
                for (edge in offsets[tile] until offsets[tile + 1]) value += exchange[edge]
                diagonal[tile] = value
            }
            smoother.rebuild()
        }

        fun restrictResidual(fineRhs: DoubleArray, fineApplied: DoubleArray) {
            rhs.fill(0.0)
            for (component in 0..2) {
                val fineOffset = component * groups.size
                val offset = component * count
                for (tile in groups.indices) {
                    val i = fineOffset + tile
                    rhs[offset + groups[tile]] += restriction[tile] * (fineRhs[i] - fineApplied[i])
                }
            }
        }

        fun apply() {
            for (tile in 0 until count) {
                val cosine = count + tile
                val sine = 2 * count + tile
                val d = diagonal[tile]
                var mean = d * solution[tile]
                var c = d * solution[cosine]
                var s = d * solution[sine]
                for (edge in offsets[tile] until offsets[tile + 1]) {
                    val neighbor = neighbors[edge]
                    val weight = exchange[edge]
                    mean -= weight * solution[neighbor]
                    c -= weight * solution[count + neighbor]
                    s -= weight * solution[2 * count + neighbor]
                }
                applied[tile] = mean
                applied[cosine] = c + storage[tile] * solution[sine]
                applied[sine] = s - storage[tile] * solution[cosine]
            }
        }

        fun prolong(fineResult: DoubleArray) {
            for (component in 0..2) {
                val offset = component * count
                val fineOffset = component * groups.size
                for (tile in groups.indices) fineResult[fineOffset + tile] += solution[offset + groups[tile]]
            }
        }
    }
}

/** Block Jacobi treats each cell's pair of seasonal quadratures together. */
private class HeatSmoother(private val diagonal: DoubleArray, private val storage: DoubleArray) {
    private val count = diagonal.size
    private val meanScale = DoubleArray(count)
    private val inPhase = DoubleArray(count)
    private val quadrature = DoubleArray(count)

    fun rebuild() {
        for (tile in 0 until count) {
            val d = diagonal[tile]
            val w = storage[tile]
            val norm = d * d + w * w
            meanScale[tile] = 0.72 / d
            inPhase[tile] = 0.72 * d / norm
            quadrature[tile] = 0.72 * w / norm
        }
    }

    fun apply(rhs: DoubleArray, result: DoubleArray) {
        for (tile in 0 until count) {
            val cosine = count + tile
            val sine = 2 * count + tile
            result[tile] = meanScale[tile] * rhs[tile]
            result[cosine] = inPhase[tile] * rhs[cosine] - quadrature[tile] * rhs[sine]
            result[sine] = inPhase[tile] * rhs[sine] + quadrature[tile] * rhs[cosine]
        }
    }

    fun correct(rhs: DoubleArray, applied: DoubleArray, result: DoubleArray) {
        for (tile in 0 until count) {
            val cosine = count + tile
            val sine = 2 * count + tile
            val c = rhs[cosine] - applied[cosine]
            val s = rhs[sine] - applied[sine]
            result[tile] += meanScale[tile] * (rhs[tile] - applied[tile])
            result[cosine] += inPhase[tile] * c - quadrature[tile] * s
            result[sine] += inPhase[tile] * s + quadrature[tile] * c
        }
    }
}
