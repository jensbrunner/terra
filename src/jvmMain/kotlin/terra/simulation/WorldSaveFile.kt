package terra.simulation

import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import terra.climate.WEATHER_STEPS_PER_YEAR
import terra.climate.WEATHER_STEPS_PER_SEASON
import terra.climate.ClimateState
import terra.climate.ClimateBoundary
import terra.climate.RepresentativeWater
import terra.hydrology.DrainageState
import terra.hydrology.LandscapeWaterState
import terra.world.CrustColumn
import terra.world.CrustPlate
import terra.world.PlateRotation
import terra.world.TectonicState
import terra.world.TerrainGenerationSettings
import terra.world.Vector3
import terra.world.VegetationState
import terra.world.IcosphereSurface
import kotlin.math.abs
import kotlin.math.min

/** On-disk world format. A completed write replaces the slot only after its stream is closed. */
internal class WorldSaveFile(private val path: Path, private vararg val previousSaves: Path) {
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
                output.writeInt(request.frequency)
                output.writeTerrain(request.terrain)
                output.writeLong(checkpoint.time.years)
                output.writeLong(checkpoint.time.millisOfYear)
                output.writeGeology(checkpoint.tectonics)
                output.writeClimate(checkpoint.climate)
                output.writeDouble(checkNotNull(checkpoint.totalWaterCubicMetres))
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
        val source = if (Files.exists(path)) path else previousSaves.firstOrNull { Files.exists(it) }
        requireNotNull(source) { "No saved world yet." }
        return DataInputStream(Files.newInputStream(source).buffered()).use { input ->
            require(input.readInt() == MAGIC) { "Invalid world save." }
            val version = input.readInt()
            require(version in LEGACY_GRID_VERSION..WorldCheckpoint.VERSION) {
                "Unsupported world save version."
            }
            val seed = input.readInt()
            val width = input.readInt()
            val height = input.readInt()
            if (version == LEGACY_GRID_VERSION) require(input.readInt() == ICOSPHERE_GRID_ID) {
                "This save uses an unsupported planet grid."
            }
            val frequency = input.readInt()
            val request = WorldRequest(generation, seed, width, height, input.readTerrain(version), frequency)
            val time = PlanetTime(input.readLong(), input.readLong())
            val count = IcosphereSurface.tileCount(frequency)
            val geology = input.readGeology(count, version)
            val step = IcosphereSurface.stepYears(frequency)
            require(time.years < Long.MAX_VALUE / WEATHER_STEPS_PER_YEAR - 1 &&
                geology.tick == time.years / step) { "Invalid geological date." }
            val climate = input.readClimate(count, version)
            val totalWater = if (version >= COUPLED_CLIMATE_VERSION) input.nonNegative() else null
            val interval = time.years * WEATHER_STEPS_PER_YEAR +
                time.millisOfYear / (PlanetTime.MILLIS_PER_YEAR / WEATHER_STEPS_PER_YEAR)
            require(climate.completedSteps in interval..interval + 1) { "Invalid weather date." }
            require(input.read() == -1) { "Unexpected data after the world save." }
            WorldCheckpoint(request, time, geology, climate, totalWater)
        }
    }

    private fun DataOutputStream.writeGeology(state: TectonicState) {
        writeLong(state.tick)
        writeDouble(checkNotNull(state.oceanWaterCubicMetres))
        writeInt(state.nextPlateId)
        writeInt(state.plates.size)
        for (plate in state.plates) {
            writeInt(plate.id)
            writeDouble(plate.born)
            val rotation = plate.rotation
            writeDouble(rotation.w)
            writeDouble(rotation.x)
            writeDouble(rotation.y)
            writeDouble(rotation.z)
            writeDouble(plate.omega.x)
            writeDouble(plate.omega.y)
            writeDouble(plate.omega.z)
            writeInt(plate.columns.count { it != null })
            for ((tile, column) in plate.columns.withIndex()) {
                if (column == null) continue
                writeInt(tile)
                writeDouble(column.continental)
                writeDouble(column.sediment)
                writeDouble(column.oceanFormed)
                writeDouble(column.relief)
                writeDouble(column.continentFormed)
                writeDouble(column.arc)
                writeDouble(column.overlapMyr)
            }
        }
    }

    private fun DataInputStream.readGeology(count: Int, version: Int): TectonicState {
        val tick = readLong()
        if (version == LEGACY_GRID_VERSION) require(readLong() == 0L) { "Invalid geological epoch." }
        val oceanWaterCubicMetres = if (version >= OCEAN_RESERVOIR_VERSION) nonNegative() else null
        val nextId = readInt()
        val plateCount = readInt()
        require(plateCount in 1..min(count, 128)) { "Invalid plate count." }
        val ids = HashSet<Int>()
        val plates = List(plateCount) {
            val id = readInt()
            require(id in 0 until nextId && ids.add(id)) { "Invalid plate identity." }
            val born = finite()
            val rotation = PlateRotation(finite(), finite(), finite(), finite())
            require(abs(rotation.w * rotation.w + rotation.x * rotation.x +
                rotation.y * rotation.y + rotation.z * rotation.z - 1) < 1e-6) { "Invalid plate rotation." }
            val omega = Vector3(finite(), finite(), finite())
            require(omega.length() < 0.1) { "Invalid plate motion." }
            val size = readInt()
            require(size in 1..count) { "Invalid plate footprint." }
            val columns = arrayOfNulls<CrustColumn>(count)
            repeat(size) {
                val tile = readInt()
                require(tile in columns.indices && columns[tile] == null) { "Invalid crust address." }
                val column = CrustColumn(nonNegative(), nonNegative(), finite(), finite(), finite(), nonNegative(), nonNegative())
                if (version < OCEAN_RESERVOIR_VERSION) {
                    // Retain the former elevation as inherited relief when opening older geology.
                    column.relief += column.sediment * column.sedimentUpliftFraction - column.sedimentElevation()
                }
                columns[tile] = column
            }
            CrustPlate(id, rotation, omega, born, columns)
        }
        return TectonicState(tick, nextId, plates, oceanWaterCubicMetres)
    }

    private fun DataOutputStream.writeClimate(state: ClimateState) {
        writeBoolean(state.representative)
        writeLong(state.completedSteps)
        writeField(state.rootDemand)
        writeField(state.rootSupply)
        val plants = state.vegetation
        writeField(plants.trees)
        writeField(plants.grasses)
        writeWater(state.water)
        writeField(checkNotNull(state.vapor))
        writeField(checkNotNull(state.queuedEvaporation))
        writeField(checkNotNull(state.ice))
        writeField(checkNotNull(state.runoff))
        writeField(checkNotNull(state.iceBalance))
        writeDouble(state.ordinaryYears)
        writeDouble(state.carbonPpm)
        writeDouble(state.equilibriumResidualMm)
        val boundary = checkNotNull(state.boundary)
        writeField(boundary.trees)
        writeField(boundary.grass)
        writeField(boundary.ice)
        writeDouble(boundary.carbonPpm)
        for (season in boundary.seasons) {
            writeField(season.albedo)
            writeField(season.landEvaporation)
            writeField(season.lakeDepth)
        }
        val base = state.representativeBase
        writeBoolean(base != null)
        if (base != null) {
            writeLong(base.startSeason)
            writeWater(base.water)
        }
    }

    private fun DataOutputStream.writeWater(water: LandscapeWaterState) {
        writeField(water.soil)
        writeField(water.snow)
        writeField(water.precipitation)
        writeField(water.drainage)
        writeField(water.overflow)
        val drainage = water.surfaceWater
        writeField(drainage.groundwater)
        writeField(drainage.channels)
        writeField(drainage.recharge)
        writeField(drainage.runoff)
        writeField(drainage.discharge)
        writeInt(drainage.lakes.size)
        writeField(drainage.lakes)
        writeDouble(drainage.pendingSeconds)
        writeField(water.actualEvaporation)
    }

    private fun DataInputStream.readClimate(count: Int, version: Int): ClimateState {
        val representative = readBoolean()
        val completed = readLong()
        val demand = readField(count)
        val supply = readField(count)
        val trees = readField(count)
        val grasses = readField(count)
        if (version < COUPLED_CLIMATE_VERSION) {
            repeat(count) { require(readUnsignedByte() < 7) { "Invalid legacy land cover." } }
            repeat(count) { require(readUnsignedByte() < 4) { "Invalid legacy growth limit." } }
        }
        val water = readWater(count, version)
        val plants = VegetationState(trees, grasses)
        if (version < COUPLED_CLIMATE_VERSION) return ClimateState(representative, completed, demand, supply, plants, water)
        val vapor = readInventory(count)
        val queued = readInventory(count)
        val ice = readInventory(count)
        val runoffMm = readInventory(count)
        val iceBalance = readField(count)
        val ordinaryYears = nonNegative()
        val carbon = nonNegative().also { require(it > 0) }
        val residual = nonNegative()
        val boundary = ClimateBoundary(count)
        readInventory(count).copyInto(boundary.trees)
        readInventory(count).copyInto(boundary.grass)
        readInventory(count).copyInto(boundary.ice)
        boundary.carbonPpm = nonNegative().also { require(it > 0) }
        for (season in boundary.seasons) {
            for (tile in 0 until count) season.albedo[tile] = finite().also { require(it in 0.0..1.0) }
            readInventory(count).copyInto(season.landEvaporation)
            readInventory(count).copyInto(season.lakeDepth)
        }
        val base = if (readBoolean()) {
            val start = readLong()
            require(representative && start in 0..completed / WEATHER_STEPS_PER_SEASON) { "Invalid seasonal epoch." }
            RepresentativeWater(start, readWater(count, version))
        } else null
        return ClimateState(representative, completed, demand, supply, plants, water, vapor, queued, ice,
            runoffMm, iceBalance, boundary, ordinaryYears, carbon, residual, base)
    }

    private fun DataInputStream.readWater(count: Int, version: Int): LandscapeWaterState {
        val soil = readField(count)
        val snow = readField(count)
        val precipitation = readField(count)
        val drainage = readField(count)
        val overflow = readField(count)
        val groundwater = readField(count)
        val channels = readField(count)
        val recharge = readField(count)
        val runoff = readField(count)
        val discharge = readField(count)
        val lakeCount = readInt()
        require(lakeCount in 0..count) { "Invalid lake count." }
        val surface = DrainageState(groundwater, channels, recharge, runoff, discharge,
            readField(lakeCount), nonNegative())
        val actual = if (version >= COUPLED_CLIMATE_VERSION) readInventory(count) else DoubleArray(count)
        return LandscapeWaterState(soil, snow, precipitation, drainage, overflow, surface, actual)
    }

    private fun DataOutputStream.writeField(values: DoubleArray) {
        for (value in values) writeDouble(value)
    }

    private fun DataInputStream.readField(size: Int) = DoubleArray(size) { finite() }

    private fun DataInputStream.readInventory(size: Int) = DoubleArray(size) { nonNegative() }

    private fun DataInputStream.finite() = readDouble().also {
        require(it.isFinite()) { "Invalid saved field." }
    }

    private fun DataInputStream.nonNegative() = finite().also {
        require(it >= 0.0) { "Invalid saved inventory." }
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
        writeDouble(settings.mountainRelief)
        writeDouble(settings.erosionStrength)
    }

    private fun DataInputStream.readTerrain(version: Int) = TerrainGenerationSettings(
        baseElevation = readDouble(), continentScale = readDouble(), continentOctaves = readInt(),
        continentStrength = readDouble(), regionalScale = readDouble(), regionalOctaves = readInt(),
        regionalStrength = readDouble(), detailScale = readDouble(), detailOctaves = readInt(),
        detailStrength = readDouble(), noisePersistence = readDouble(), noiseLacunarity = readDouble(),
        seaLevel = readDouble(),
        mountainRelief = if (version < COUPLED_CLIMATE_VERSION) {
            readDouble() // Former presentation cutoff.
            readDouble()
        } else readDouble(),
        erosionStrength = readDouble()
    )

    private companion object {
        const val MAGIC = 0x54455241
        const val LEGACY_GRID_VERSION = 4
        const val OCEAN_RESERVOIR_VERSION = 6
        const val COUPLED_CLIMATE_VERSION = 7
        const val ICOSPHERE_GRID_ID = 1
    }
}
