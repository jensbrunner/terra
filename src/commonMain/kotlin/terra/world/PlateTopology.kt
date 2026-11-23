package terra.world

/** Four-connected neighbors on the wrapped geology grid. */
internal class PlateTopology(val width: Int, val height: Int) {
    private val count = width * height
    val east = IntArray(count) { worldIndex(it % width + 1, it / width, width, height) }
    val west = IntArray(count) { worldIndex(it % width - 1, it / width, width, height) }
    val south = IntArray(count) { worldIndex(it % width, it / width + 1, width, height) }
    val north = IntArray(count) { worldIndex(it % width, it / width - 1, width, height) }

    inline fun neighbors(i: Int, action: (Int) -> Unit) {
        action(east[i])
        action(west[i])
        action(south[i])
        action(north[i])
    }
}
