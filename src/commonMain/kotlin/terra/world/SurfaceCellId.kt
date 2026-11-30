package terra.world

/** A cell address within a planet's fixed base grid. Each level bisects both face axes. */
data class SurfaceCellId(val face: Int, val column: Int, val row: Int, val level: Int = 0) {
    init {
        require(face in 0..5 && level in 0..20 && column >= 0 && row >= 0)
    }

    fun child(columnOffset: Int, rowOffset: Int): SurfaceCellId {
        require(level < 20 && columnOffset in 0..1 && rowOffset in 0..1)
        return SurfaceCellId(face, column * 2 + columnOffset, row * 2 + rowOffset, level + 1)
    }

    fun parent(): SurfaceCellId? =
        if (level == 0) null else SurfaceCellId(face, column / 2, row / 2, level - 1)
}
