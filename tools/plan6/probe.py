"""Run PLAN-6 probes on a disposable copy. Arguments after the mode go to Gradle."""

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


TOOL = Path(__file__).resolve().parent
ROOT = TOOL.parent.parent
PROJECT_FILES = ("src", "gradle", "settings.gradle.kts", "gradle.properties", "build.gradle.kts")


def replace(path, old, new):
    content = path.read_text()
    if content.count(old) != 1:
        raise RuntimeError(f"Probe anchor changed in {path.name}: {old}")
    path.write_text(content.replace(old, new))


def main(mode, extra):
    valid = ("baseline", "fixed", "route", "route-footprint", "route-stress", "route-uncapped", "route-full-upload", "transitions", "water-audit", "benchmark-baseline", "benchmark",
             "interactive-baseline", "interactive", "dem", "cascade", "frame", "frame-uncapped",
             "frame-short", "frame-no-ocean-bound", "frame-no-ridge-guard", "rays", "rays-mesh", "rays-ridge", "rays-no-ocean-bound", "rays-legacy",
             "rays-grazing", "rays-uncapped", "rays-hierarchy", "gpu-mesh", "gpu-route")
    if mode not in valid:
        raise SystemExit("Mode must be one of " + ", ".join(valid))
    baseline = mode.endswith("baseline")
    out = ROOT / "build" / "plan6"
    out.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, FLIGHT_OUT=str(out))
    env.pop("FLIGHT_ROUTE", None)
    env.pop("FLIGHT_FOOTPRINT", None)
    env.pop("FLIGHT_STRESS", None)
    env.pop("FLIGHT_CASCADE", None)
    env.pop("FLIGHT_RAYS", None)
    env.pop("FLIGHT_MESH", None)
    env.pop("FLIGHT_GPU_MESH", None)
    env.pop("FLIGHT_GPU_ROUTE", None)
    env.pop("FLIGHT_HIERARCHY", None)
    env.pop("FLIGHT_REQUIRE_ACCURACY", None)
    if env.get("FLIGHT_LOG_RAY"):
        env.setdefault("FLIGHT_CHECK_PIXELS", env["FLIGHT_LOG_RAY"])
    env.pop("FLIGHT_RENDER_TIMES", None)
    env.pop("FLIGHT_TRANSITIONS", None)
    if mode == "water-audit":
        env.setdefault("FLIGHT_SITE", "estuary")
    if mode in ("cascade", "water-audit", "gpu-mesh") or mode.startswith(("rays", "frame")):
        env["FLIGHT_CASCADE"] = "1"
    if mode == "gpu-mesh":
        env["FLIGHT_GPU_MESH"] = "1"
    if mode == "gpu-route":
        env["FLIGHT_GPU_ROUTE"] = "1"
    if mode == "rays-hierarchy":
        env["FLIGHT_HIERARCHY"] = "1"
    if mode.startswith("frame"):
        env["FLIGHT_RENDER_TIMES"] = "1"
    if mode.startswith("rays"):
        env["FLIGHT_RAYS"] = "1"
    if mode == "rays-mesh":
        env["FLIGHT_MESH"] = "1"
    if mode == "rays-ridge":
        env.pop("FLIGHT_POSE", None)
        env.update(FLIGHT_SITE="mountain", FLIGHT_SEED="31742", FLIGHT_CHECK_PIXELS="586,197", FLIGHT_REQUIRE_ACCURACY="1")
    if mode.startswith("route") or mode == "transitions":
        env["FLIGHT_ROUTE"] = "1"
    if mode == "route-footprint":
        env["FLIGHT_FOOTPRINT"] = "1"
    if mode == "route-stress":
        env["FLIGHT_STRESS"] = "1"
    if mode == "transitions":
        env["FLIGHT_TRANSITIONS"] = "1"
    with tempfile.TemporaryDirectory(prefix="terra-plan6-") as directory:
        project = Path(directory)
        if baseline:
            archive = subprocess.check_output(
                ["git", "archive", "7965697", *PROJECT_FILES], cwd=ROOT
            )
            subprocess.run(["tar", "-xf", "-"], input=archive, cwd=project, check=True)
        else:
            for name in PROJECT_FILES:
                source = ROOT / name
                if source.is_dir():
                    shutil.copytree(source, project / name)
                else:
                    shutil.copyfile(source, project / name)
        if mode == "dem":
            test = project / "src/jvmTest/kotlin/terra/render/AlpineDemProbe.kt"
            shutil.copyfile(TOOL / test.name, test)
            tasks = ["jvmTest", "--tests", "terra.render.AlpineDemProbe"]
        elif mode.startswith("benchmark"):
            test = project / "src/jvmTest/kotlin/terra/simulation/MaxSpeedProbe.kt"
            shutil.copyfile(TOOL / test.name, test)
            tasks = ["jvmTest", "--tests", "terra.simulation.MaxSpeedProbe"]
        else:
            if mode.startswith("interactive"):
                desktop = project / "src/jvmMain/kotlin/terra"
                shutil.copyfile(TOOL / "InteractiveMaxProbe.kt", desktop / "InteractiveMaxProbe.kt")
                replace(desktop / "DesktopMain.kt", "sceneContainer().changeTo { AtlasScene() }", """
        benchmarkInteractiveMax(System.getenv("FLIGHT_AIRCRAFT") != "0")
        kotlin.system.exitProcess(0)""")
            else:
                prepare_flight(project, baseline)
                shader = project / "src/commonMain/kotlin/terra/render/PlanetFragment.kt"
                if mode == "route-stress":
                    prepare_memory_probe(shader.parent)
                if mode == "route-full-upload":
                    replace(shader.with_name("PlanetSurfaceView.kt"), "if (ag is AGOpengl && target != null) {",
                            "if (ag is AGOpengl && target != null && bitmap.width < 0) {")
                if mode == "water-audit":
                    prepare_water_audit(shader.with_name("CanonicalLandscape.kt"))
                    replace(shader.with_name("CanonicalLandscape.kt"),
                            "            val (path, level) = traceInlandRiver(size, spacing, finalBed, crossing, checkCancelled) ?: continue",
                            """            val river = traceInlandRiver(size, spacing, finalBed, crossing, checkCancelled)
            println("WATER inland tile=${address.index} aerial=$aerial crossing=$crossing resolved=${river?.first?.size ?: 0} " +
                "bed=${finalBed[crossing.startY * size + crossing.startX]},${finalBed[crossing.endY * size + crossing.endX]} " +
                "water=${river?.second?.firstOrNull()},${river?.second?.lastOrNull()}")
            val (path, level) = river ?: continue""")
                alternate_trace = {
                    "rays-legacy": (72, 0.50),
                    "rays-grazing": (180, 1.15),
                    "rays-uncapped": (112, 0.75),
                    "frame-uncapped": (112, 0.75),
                    "route-uncapped": (112, 0.75),
                }.get(mode)
                if alternate_trace:
                    steps, slope = alternate_trace
                    terrain = shader.with_name("PlanetTerrain.kt")
                    replace(terrain, "TRACE_NEAR_STEPS = 384", f"TRACE_NEAR_STEPS = {steps}")
                    replace(terrain, "TRACE_NEAR_SLOPE = 0.75", f"TRACE_NEAR_SLOPE = {slope}")
                    replace(terrain, "TRACE_NEAR_MAX_DESCENT = 0.20", "TRACE_NEAR_MAX_DESCENT = 0.0")
                if mode == "frame-short":
                    replace(shader.with_name("PlanetTerrain.kt"), "TRACE_NEAR_STEPS = 384", "TRACE_NEAR_STEPS = 256")
                if mode == "frame-no-ridge-guard":
                    replace(shader, "if (t > ridgeEnd && carefulTrace && descent < $TRACE_NEAR_MAX_DESCENT && ground > 0.0 && gap >= 0.0 &&",
                            "if (false && t > ridgeEnd && carefulTrace && descent < $TRACE_NEAR_MAX_DESCENT && ground > 0.0 && gap >= 0.0 &&")
                if mode.endswith("no-ocean-bound"):
                    replace(shader, "if (ground <= 0.0 && t > 12.0) step = max(step, safeOceanStep(position / radial, radial));", "")
                    replace(shader.with_name("PlanetCamera.kt"), """if (ground <= 0.0 && distance > 12.0) maxOf(shallowStep,
                    fields.safeOceanStep(position * (1 / radius), radius, regions.maxPositiveResidual)) else shallowStep""", "shallowStep")
                if os.getenv("FLIGHT_LOG_RAY"):
                    camera = shader.with_name("PlanetCamera.kt")
                    replace(camera, "            distance = minOf(stop, distance + cappedStep)", """            val debug = System.getenv("FLIGHT_LOG_RAY").split(',').map(String::toDouble)
            if (ray == ray(debug[0] + 0.5, debug[1] + 0.5)) {
                println("RAY step distance=$distance gap=$gap descent=$descent next=${distance + cappedStep}")
            }
            distance = minOf(stop, distance + cappedStep)""")
                if mode.startswith("rays"):
                    replace(shader, "float distance = trace.x;", """float distance = trace.x;
            float code = distance < 0.0 ? 65535.0 : min(65534.0, floor(distance * 100.0 + 0.5));
            gl_FragColor = vec4(floor(code / 256.0) / 255.0, mod(code, 256.0) / 255.0, trace.y / 255.0, 1.0);
            return;""")
            tasks = ["runJvm"]
        subprocess.run(["gradle", *extra, *tasks], cwd=project, env=env, check=True)


def prepare_water_audit(path):
    anchor = "        val water = landscapeWaterSurface(size, spacing, finalBed, grid.runoff, incoming, checkCancelled)"
    replace(path, anchor, anchor + """
        val outlets = coastalOutletClasses(size, finalBed, checkCancelled)
        val audit = routeLandscape(size, spacing, finalBed, outlets, grid.runoff, incoming, checkCancelled)
        val upstream = incoming.indices.filter { incoming[it] > 0.0 }.sortedByDescending { incoming[it] }
        println("WATER tile=${address.index} aerial=$aerial incoming=${incoming.sum() * CUBIC_METRES_PER_SECOND_PER_FLOW} m³/s")
        fun location(i: Int) = address.point((i % size - halo).toDouble() / intervals,
            (i / size - halo).toDouble() / intervals)
        for (start in upstream.take(6)) {
            var end = start
            var upstreamFromMouth = start
            var length = 0.0
            var maxRise = 0.0
            var low = finalBed[start]
            var rises = 0
            var connected = 0
            var links = 0
            while (audit.receiver[end] >= 0) {
                val next = audit.receiver[end]
                low = min(low, finalBed[end])
                maxRise = maxOf(maxRise, finalBed[end] - low)
                if (finalBed[end] < finalBed[next]) rises++
                if ((water.channelDepth?.get(end) ?: 0f) > 0f) connected++
                links++
                if (links > 23) upstreamFromMouth = audit.receiver[upstreamFromMouth]
                length += audit.length[end]
                end = next
            }
            println("WATER inlet ${start % size},${start / size} q=${incoming[start] * CUBIC_METRES_PER_SECOND_PER_FLOW} length=$length km start=${finalBed[start]} end=${finalBed[end]} rise=$maxRise uphill links=$rises connected=$connected/$links")
            if (connected == links && links > 23 && outlets[end] == 0.0) {
                val mouth = location(end)
                val inland = location(upstreamFromMouth)
                println("WATER outlet ${mouth.x},${mouth.y},${mouth.z},${inland.x},${inland.y},${inland.z}")
            }
        }
        """.rstrip())


def prepare_memory_probe(render):
    view = render / "PlanetSurfaceView.kt"
    replace(view, "    private val savedTextures = AGTextureUnits()", """    private val savedTextures = AGTextureUnits()
    var probeTargetSize = "unrendered"
        private set""")
    replace(view, "            drawPlanet(ctx, pixelScale)", """            probeTargetSize = "${(camera.width * pixelScale).toInt()}x${(camera.height * pixelScale).toInt()}"
            drawPlanet(ctx, pixelScale)""")
    replace(view, "        ctx.renderToTexture(w, h, render = {", """        probeTargetSize = "${w}x$h"
        ctx.renderToTexture(w, h, render = {""")
    globe = render / "GlobeMapView.kt"
    replace(globe, '    fun probeTerrainTarget() = "unmeasured"', "    fun probeTerrainTarget() = planet.probeTargetSize")
    replace(globe, "                landscapeBuilder.build(address, atlas.fields, atlas.request.snapshot, aerial, basePage) { ensureActive() }", """                val meter = java.lang.management.ManagementFactory.getThreadMXBean() as? com.sun.management.ThreadMXBean
                val startBytes = meter?.currentThreadAllocatedBytes ?: -1
                val tile = landscapeBuilder.build(address, atlas.fields, atlas.request.snapshot, aerial, basePage) { ensureActive() }
                val endBytes = meter?.currentThreadAllocatedBytes ?: -1
                if (startBytes >= 0 && endBytes >= startBytes) {
                    println("MEMORY allocation tier=${if (aerial) "aerial" else "regional"} bytes=${endBytes - startBytes}")
                }
                tile""")


def prepare_flight(project, baseline):
    desktop = project / "src/jvmMain/kotlin/terra"
    common = project / "src/commonMain/kotlin/terra/render"
    replace(desktop / "DesktopMain.kt", "sceneContainer().changeTo { AtlasScene() }", "captureFlight()")
    shutil.copyfile(TOOL / "FixedCapture.kt", desktop / "FixedCapture.kt")
    if baseline:
        shutil.copyfile(TOOL / "BaselineFlight.kt", desktop / "FlightProbe.kt")
        return
    for name in ("FlightProbe.kt", "FlightRouteProbe.kt", "FlightRayProbe.kt", "FlightMeshProbe.kt", "FlightGpuMeshProbe.kt",
                 "FlightHierarchyProbe.kt"):
        shutil.copyfile(TOOL / name, desktop / name)
    surface = common / "PlanetSurfaceView.kt"
    before, atlas = surface.read_text().split("private class RegionalTerrainAtlas", 1)
    body, after = atlas.split("internal fun IcosphereSurface.selectionEdges", 1)
    atlas_body = body.replace("REGION_ATLAS_CAPACITY", "capacity")
    surface.write_text(before + "internal class RegionalTerrainAtlas(private val capacity: Int = REGION_ATLAS_CAPACITY)" +
                       atlas_body + "internal fun IcosphereSurface.selectionEdges" + after)
    fragment = common / "PlanetFragment.kt"
    replace(fragment, "fun planetFragment(regionalDetail: Boolean)",
            "fun planetFragment(regionalDetail: Boolean, capacity: Int = REGION_ATLAS_CAPACITY)")
    contents = fragment.read_text()
    first, rest = contents.split("capacity: Int = REGION_ATLAS_CAPACITY", 1)
    fragment.write_text(first + "capacity: Int = REGION_ATLAS_CAPACITY" + rest.replace("REGION_ATLAS_CAPACITY", "capacity"))
    replace(common / "PlanetSurfaceView.kt", "    fun page(slot: Int) = slots[slot]", """    fun page(slot: Int) = slots[slot]

    fun probeTakeUploads(apply: (Bitmap32, Int, Int, Int, Int) -> Unit) {
        for (page in pending) if (page != null) apply(page.bitmap, page.x, page.y, page.table, page.tableWidth)
        pending.fill(null)
    }""")
    replace(common / "GlobeMapView.kt", "    val hasFrame get()", """    fun probeTarget(point: Vector3) {
        target(point)
        render()
    }
    fun probeFlight() = displayed?.flight
    fun probeCachedRegions(): List<RegionalPage> {
        val revision = presentation?.let(::LandscapeRevision) ?: return emptyList()
        return cachedRegions.entries.mapNotNull { (key, regional) ->
            if (key.revision != revision) null else {
                val aerial = cachedAerial[key]
                RegionalPage(regional, 1.0, aerial, if (aerial != null) 1.0 else 0.0)
            }
        }
    }
    fun probeTerrainJob() = regionalJob
    fun probeTerrainTarget() = "unmeasured"
    fun probeTerrainCache() = (cachedRegions.values + cachedAerial.values).sumOf { it.texture.area * 4L }
    fun probeTerrainRequest(address: LandscapeAddress) = "wanted=${address in neededRegions} " +
        "cached=${cachedRegions.keys.any { it.address == address }} building=${regionalRequest?.address?.index}"
    val hasFrame get()""")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("Usage: python3 tools/plan6/probe.py MODE [GRADLE OPTIONS]")
    main(sys.argv[1], sys.argv[2:])
