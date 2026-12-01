package terra.render

import korlibs.image.color.Colors
import terra.hydrology.SurfaceWaterSnapshot
import terra.world.Terrain
import terra.world.WorldSnapshot

internal object LandscapeColors {
    val forest = Colors["#285c43"]
    val grass = Colors["#93a35c"]
    val steppe = Colors["#a89656"]
    val sand = Colors["#d5ad75"]
    val tundra = Colors["#879b8b"]
    val stone = Colors["#96877b"]
    val deep = Colors["#193f5c"]
    val shelf = Colors["#68a698"]
    val lake = Colors["#468caa"]
    val river = Colors["#87c0d7"]
}

internal fun landscapeColor(world: WorldSnapshot, water: SurfaceWaterSnapshot, tile: Int) = with(LandscapeColors) {
    when {
        world.isOcean(tile) -> if (world.heightMetres(tile) >= -200) shelf else deep
        water.isLakeSurfaceTileWet(tile) -> lake
        water.isStreamSurfaceTile(tile) -> river
        else -> when (world.terrainAtSurfaceTile(tile)) {
            Terrain.PLAINS -> grass
            Terrain.STEPPE -> steppe
            Terrain.MOUNTAINS -> stone
            Terrain.WOODS -> forest
            Terrain.DESERT -> sand
            Terrain.TUNDRA -> tundra
            Terrain.OCEAN -> deep
        }
    }
}
