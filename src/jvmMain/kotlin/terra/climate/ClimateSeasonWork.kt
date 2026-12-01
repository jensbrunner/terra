package terra.climate

import java.util.concurrent.ForkJoinPool
import java.util.stream.IntStream

internal actual fun forEachClimateSeason(tileCount: Int, solve: (Int) -> Unit) {
    if (tileCount < 10_000 || ForkJoinPool.getCommonPoolParallelism() < 2) {
        for (season in 0 until SEASONS_PER_YEAR) solve(season)
    } else {
        IntStream.range(0, SEASONS_PER_YEAR).parallel().forEach { solve(it) }
    }
}
