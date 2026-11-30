package terra.simulation

import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import terra.world.TerrainGenerationSettings

/** On-disk world format. A completed write replaces the slot only after its stream is closed. */
internal class WorldSaveFile(private val path: Path) {
    fun write(checkpoint: WorldCheckpoint) {
        val destination = path.toAbsolutePath()
        Files.createDirectories(destination.parent)
        val temporary = Files.createTempFile(destination.parent, "terra-", ".tmp")
        try {
            DataOutputStream(Files.newOutputStream(temporary).buffered()).use { output ->
                output.writeInt(MAGIC)
                output.writeInt(WorldCheckpoint.VERSION)
                val request = checkpoint.request
                output.writeInt(request.seed)
                output.writeInt(request.width)
                output.writeInt(request.height)
                output.writeInt(request.faceSize)
                output.writeTerrain(request.terrain)
                output.writeLong(checkpoint.elapsedMillis)
            }
            try {
                Files.move(temporary, destination, StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
            } catch (_: AtomicMoveNotSupportedException) {
                Files.move(temporary, destination, StandardCopyOption.REPLACE_EXISTING)
            }
        } finally {
            Files.deleteIfExists(temporary)
        }
    }

    fun read(generation: Long): WorldCheckpoint {
        require(Files.exists(path)) { "No saved world yet." }
        return DataInputStream(Files.newInputStream(path).buffered()).use { input ->
            require(input.readInt() == MAGIC) { "Invalid world save." }
            require(input.readInt() == WorldCheckpoint.VERSION) { "Unsupported world save version." }
            val seed = input.readInt()
            val width = input.readInt()
            val height = input.readInt()
            val faceSize = input.readInt()
            val request = WorldRequest(generation, seed, width, height, input.readTerrain(), faceSize)
            val elapsedMillis = input.readLong()
            require(elapsedMillis >= 0) { "Invalid world date." }
            require(input.read() == -1) { "Unexpected data after the world save." }
            WorldCheckpoint(request, elapsedMillis)
        }
    }

    private fun DataOutputStream.writeTerrain(settings: TerrainGenerationSettings) {
        writeDouble(settings.baseElevation)
        writeDouble(settings.continentScale)
        writeInt(settings.continentOctaves)
        writeDouble(settings.continentStrength)
        writeDouble(settings.regionalScale)
        writeInt(settings.regionalOctaves)
        writeDouble(settings.regionalStrength)
        writeDouble(settings.detailScale)
        writeInt(settings.detailOctaves)
        writeDouble(settings.detailStrength)
        writeDouble(settings.noisePersistence)
        writeDouble(settings.noiseLacunarity)
        writeDouble(settings.seaLevel)
        writeDouble(settings.mountainThreshold)
        writeDouble(settings.mountainRelief)
        writeDouble(settings.erosionStrength)
    }

    private fun DataInputStream.readTerrain() = TerrainGenerationSettings(
        baseElevation = readDouble(), continentScale = readDouble(), continentOctaves = readInt(),
        continentStrength = readDouble(), regionalScale = readDouble(), regionalOctaves = readInt(),
        regionalStrength = readDouble(), detailScale = readDouble(), detailOctaves = readInt(),
        detailStrength = readDouble(), noisePersistence = readDouble(), noiseLacunarity = readDouble(),
        seaLevel = readDouble(), mountainThreshold = readDouble(), mountainRelief = readDouble(),
        erosionStrength = readDouble()
    )

    private companion object { const val MAGIC = 0x54455241 }
}
