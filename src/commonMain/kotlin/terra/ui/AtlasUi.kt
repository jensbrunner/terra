package terra.ui

import korlibs.image.color.Colors
import korlibs.image.font.SystemFont
import korlibs.korge.input.mouse
import korlibs.korge.view.*
import korlibs.math.geom.RectCorners
import korlibs.math.geom.Size

/** Shared visual language; constructed once, with state changes kept out of layout code. */
internal object AtlasUi {
    val background = Colors["#0b111a"]
    val canvas = Colors["#0e1723"]
    val panel = Colors["#151f2c"]
    val line = Colors["#2b3e50"]
    val text = Colors["#edf0eb"]
    val muted = Colors["#acbecc"]
    val accent = Colors["#f2d39c"]
    val warm = Colors["#e9b773"]
}

internal fun Container.atlasCard(width: Double, height: Double) =
    roundRect(Size(width, height), RectCorners(9), fill = AtlasUi.panel,
        stroke = AtlasUi.line, strokeThickness = 1.0)

internal fun Container.atlasText(font: SystemFont, value: String, x: Double, y: Double,
    size: Double = 18.0, muted: Boolean = false) =
    text(value, font = font, textSize = size, color = if (muted) AtlasUi.muted else AtlasUi.text).xy(x, y)

internal class AtlasButton(parent: Container, font: SystemFont, label: String,
    x: Double, y: Double, width: Double, height: Double = 44.0, private val action: () -> Unit
) {
    val view = parent.container { }.xy(x, y)
    private val background = view.roundRect(Size(width, height), RectCorners(5), fill = Colors.WHITE)
    val caption = view.atlasText(font, label, 10.0, (height - 19) / 2, 16.5)
    private var hover = false
    var selected = false
        set(value) { if (field != value) { field = value; refresh() } }
    var enabled = true
        set(value) { if (field != value) { field = value; refresh() } }

    init {
        view.mouse {
            over { hover = true; refresh() }
            out { hover = false; refresh() }
            click { if (enabled) action() }
        }
        refresh()
    }

    private fun refresh() {
        background.color = Colors[when {
            selected && hover -> "#594a37"
            selected -> "#413a2e"
            hover && enabled -> "#2d4052"
            else -> "#202e3e"
        }]
        caption.color = if (selected) AtlasUi.accent else AtlasUi.text
        view.alpha = if (enabled) 1.0 else 0.4
    }
}
