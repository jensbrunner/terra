package terra.simulation

import kotlin.test.Test
import terra.climate.YEAR_SECONDS

class MaxSpeedProbe {
    @Test fun measureDefaultGrid() {
        repeat(3) { measure(it + 1) }
    }

    private fun measure(run: Int) {
        val worker = SimulationWorker(WorldRequest())
        try {
            worker.updateControls(SimulationSpeed.MAX, false)
            val deadline = System.nanoTime() + 100_000_000_000L
            var warm = 0L
            while (System.nanoTime() < deadline) {
                check(worker.failure == null) { worker.failure.orEmpty() }
                val progress = worker.latestSnapshot()?.progress
                if (progress != null) {
                    if (warm == 0L && progress.time.years >= 20_000_000) warm = System.nanoTime()
                    if (warm != 0L && progress.time.years >= 80_000_000) {
                        println("MAX_WORKER $run ${60e9 / (System.nanoTime() - warm)} Myr/s")
                        return
                    }
                }
                Thread.sleep(25)
            }
            error("Max worker did not reach 25 Myr")
        } finally {
            worker.close()
        }
    }
}
