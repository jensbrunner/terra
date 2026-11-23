package terra.world

import kotlin.math.abs
import kotlin.math.roundToInt

/** Reject cuts without substantial connected crust on both shoulders. */
internal class RiftGeometry(private val topology: PlateTopology, private val maxOffsetStep: Double) {
    private val side = ByteArray(topology.width * topology.height)
    private val queue = IntArray(side.size)

    fun inheritedCuts(tiles: List<Int>, offsets: DoubleArray, weakness: DoubleArray): List<Double> {
        val bands = mutableMapOf<Int, Double>()
        for ((index, tile) in tiles.withIndex()) {
            val strengthLost = weakness[tile]
            if (strengthLost < 0.60) continue
            val band = (offsets[index] / 6).roundToInt() * 6
            bands[band] = (bands[band] ?: 0.0) + strengthLost
        }
        val cuts = ArrayList<Double>(3)
        for ((band, _) in bands.entries.sortedByDescending { it.value }) {
            if (cuts.none { abs(it - band) <= 6 }) cuts += band.toDouble()
            if (cuts.size == 3) break
        }
        return cuts
    }

    fun daughter(tiles: List<Int>, owners: IntArray, offset: DoubleArray): IntArray? {
        side.fill(0)
        var far = 0
        for (i in tiles) {
            if (offset[i] > 0.0) {
                far++
                side[i] = 1
            } else {
                side[i] = -1
            }
            // The back of the wrapped coordinate system is not another fault.
            topology.neighbors(i) { j ->
                if (owners[j] == owners[i] && (offset[i] > 0.0) != (offset[j] > 0.0) &&
                    abs(offset[i] - offset[j]) > maxOffsetStep) return null
            }
        }

        var nearCore = 0
        var farCore = IntArray(0)
        for (start in tiles) {
            val shoulder = side[start]
            if (shoulder == 0.toByte()) continue
            side[start] = 0
            queue[0] = start
            var head = 0
            var size = 1
            while (head < size) topology.neighbors(queue[head++]) { j ->
                if (side[j] == shoulder) {
                    side[j] = 0
                    queue[size++] = j
                }
            }
            if (shoulder > 0 && size > farCore.size) farCore = queue.copyOf(size)
            if (shoulder < 0) nearCore = maxOf(nearCore, size)
        }
        if (minOf(farCore.size, nearCore) < tiles.size * 0.20) return null
        if (farCore.size < far * 0.85 || nearCore < (tiles.size - far) * 0.85) return null
        return farCore
    }
}
