package terra.render

import korlibs.image.color.Colors
import korlibs.image.color.RGBA
import korlibs.image.vector.ShapeBuilder
import korlibs.korge.view.Graphics
import korlibs.korge.view.GraphicsRenderer
import terra.climate.EnvironmentSnapshot
import terra.world.IcosphereSurface
import terra.world.Vector3
import korlibs.math.geom.Point
import korlibs.math.geom.vector.LineCap
import kotlin.math.hypot
import kotlin.math.roundToInt

/** Vector glyphs share a fixed physical speed scale with the legend, including across worlds/zoom. */
internal object WindGlyph {
    private val palette = listOf("#b5f0ed", "#83dcb5", "#f3dc84", "#f59b64", "#ee6f70").map { Colors[it] }
    private val halo = Colors["#10252e"].withA(205)
    const val MAX_SPEED = 20.0

    private fun speedFraction(speed: Double) = (speed / MAX_SPEED).coerceIn(0.0, 1.0)

    fun length(speed: Double) = 1.5 + 9.0 * speedFraction(speed)

    fun color(speedMetersPerSecond: Double): RGBA {
        val position = speedFraction(speedMetersPerSecond) * (palette.size - 1)
        val index = position.toInt().coerceAtMost(palette.size - 2)
        val f = position - index
        val a = palette[index]; val b = palette[index + 1]
        return RGBA((a.r + (b.r - a.r) * f).roundToInt(), (a.g + (b.g - a.g) * f).roundToInt(),
            (a.b + (b.b - a.b) * f).roundToInt(), 255)
    }

    /** Length encodes m/s linearly; a small minimum keeps weak winds legible. */
    fun draw(builder: ShapeBuilder, x: Double, y: Double, u: Double, v: Double, speed: Double, scale: Double = 1.0) {
        if (!u.isFinite() || !v.isFinite() || !speed.isFinite()) return
        val direction = hypot(u, v)
        val strength = speedFraction(speed)
        val thickness = (0.52 + 0.28 * strength) * scale
        with(builder) {
            if (speed < 0.2 || direction < 1e-9) {
                // A small round mark distinguishes calm air from missing data.
                stroke(halo, 0.95 * scale, lineCap = LineCap.ROUND) { moveTo(Point(x, y)); lineTo(Point(x + 0.01 * scale, y)) }
                stroke(palette.first(), 0.4 * scale, lineCap = LineCap.ROUND) { moveTo(Point(x, y)); lineTo(Point(x + 0.01 * scale, y)) }
                return
            }
            val dx = u / direction; val dy = v / direction
            val length = length(speed) * scale
            val head = (0.8 + 1.1 * strength) * scale
            val halfHead = head * 0.65
            val tailX = x - dx * length / 2; val tailY = y - dy * length / 2
            val tipX = x + dx * length / 2; val tipY = y + dy * length / 2
            val neckX = tipX - dx * head; val neckY = tipY - dy * head
            val left = Point(neckX - dy * halfHead, neckY + dx * halfHead)
            val right = Point(neckX + dy * halfHead, neckY - dx * halfHead)
            stroke(halo, thickness + 0.3 * scale, lineCap = LineCap.ROUND) {
                moveTo(Point(tailX, tailY)); lineTo(Point(neckX, neckY))
            }
            stroke(halo, 0.5 * scale, lineCap = LineCap.ROUND) {
                moveTo(left); lineTo(Point(tipX, tipY)); lineTo(right); close()
            }
            val ink = color(speed)
            stroke(ink, thickness, lineCap = LineCap.ROUND) { moveTo(Point(tailX, tailY)); lineTo(Point(neckX, neckY)) }
            fill(ink) { moveTo(left); lineTo(Point(tipX, tipY)); lineTo(right); close() }
        }
    }
}

/** Wind vectors are sampled in world coordinates and drawn independently of the map colors. */
internal class GlobeWindView(private val surface: IcosphereSurface) {
    val view = Graphics(renderer = GraphicsRenderer.SYSTEM)

    private var lastCamera: GlobeProjection? = null
    private var lastViewport: GlobeViewport? = null
    private var lastFlight: PlanetCamera? = null
    private var lastWeather: EnvironmentSnapshot? = null

    fun point(camera: GlobeProjection, viewport: GlobeViewport, weather: EnvironmentSnapshot, flight: PlanetCamera?) {
        val previous = lastViewport
        if (camera === lastCamera && weather === lastWeather && flight === lastFlight && previous?.radius == viewport.radius &&
            previous.viewWidth == viewport.viewWidth && previous.viewHeight == viewport.viewHeight) return
        lastFlight = flight
        lastCamera = camera
        lastViewport = viewport
        lastWeather = weather
        val centreX = viewport.viewWidth * 0.5
        val centreY = viewport.viewHeight * 0.5
        val spacing = if (flight == null) 35 else (77 - 42 * smoothRange(70.0, 450.0, flight.altitude)).toInt()
        val samples = IntArray(IcosphereSurface.MAX_SAMPLES)
        val weights = DoubleArray(IcosphereSurface.MAX_SAMPLES)
        view.updateShape {
            for (y in spacing / 2 until viewport.viewHeight.toInt() step spacing) {
                for (x in spacing / 2 until viewport.viewWidth.toInt() step spacing) {
                    val sx = (x - centreX) / viewport.radius
                    val sy = (y - centreY) / viewport.radius
                    val point = (if (flight != null) flight.pointAt(x.toDouble(), y.toDouble())
                    else if (hypot(sx, sy) < 1 - 10 / viewport.radius) camera.pointAt(sx, sy) else null) ?: continue
                    val count = surface.sample(point, samples, weights)
                    var velocity = Vector3(0.0, 0.0, 0.0)
                    for (i in 0 until count) {
                        val tile = samples[i]
                        val p = surface.unitPosition(tile)
                        val horizontal = hypot(p.x, p.y)
                        if (horizontal < 1e-9) continue
                        val east = Vector3(-p.y / horizontal, p.x / horizontal, 0.0)
                        velocity += (east * weather.windEastAtSurfaceTile(tile) +
                            east.cross(p) * weather.windSouthAtSurfaceTile(tile)) * weights[i]
                    }
                    val tangent = velocity - point * velocity.dot(point)
                    val projected = flight?.projectDirection(point, tangent) ?: camera.project(tangent)
                    WindGlyph.draw(this, x.toDouble(), y.toDouble(), projected.x, projected.y, tangent.length(), scale = 1.8)
                }
            }
        }
    }
}
