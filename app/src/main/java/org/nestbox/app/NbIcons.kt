package org.nestbox.app

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp

/**
 * Icons that Material's core set (which comes with material3) lacks. The
 * path data is Google's Material icons (Apache License 2.0), 24 × 24.
 */
object NbIcons {
    private fun icon(name: String, path: String): ImageVector =
        ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
            .addPath(addPathNodes(path), fill = SolidColor(Color.Black))
            .build()

    /** A phone: the Phones tab. */
    val Smartphone = icon(
        "Smartphone",
        "M16,1H8C6.34,1 5,2.34 5,4v16c0,1.66 1.34,3 3,3h8c1.66,0 3,-1.34 3,-3V4c0,-1.66 -1.34,-3 -3,-3z" +
            "M14,21h-4v-1h4v1zM17.25,18H6.75V4h10.5v14z",
    )

    /** Stacked layers: the Systems (ROMs) tab. */
    val Layers = icon(
        "Layers",
        "M11.99,18.54l-7.37,-5.73L3,14.07l9,7 9,-7 -1.63,-1.27 -7.38,5.74zM12,16l7.36,-5.73L21,9l-9,-7 -9,7 1.63,1.27L12,16z",
    )

    val Download = icon("Download", "M19,9h-4V3H9v6H5l7,7 7,-7zM5,18v2h14v-2H5z")

    val Stop = icon("Stop", "M6,6h12v12H6z")

    val FolderOpen = icon(
        "FolderOpen",
        "M20,6h-8l-2,-2H4c-1.1,0 -1.99,0.9 -1.99,2L2,18c0,1.1 0.9,2 2,2h16c1.1,0 2,-0.9 2,-2V8c0,-1.1 -0.9,-2 -2,-2z" +
            "M20,18H4V8h16v10z",
    )

    val Link = icon(
        "Link",
        "M3.9,12c0,-1.71 1.39,-3.1 3.1,-3.1h4V7H7c-2.76,0 -5,2.24 -5,5s2.24,5 5,5h4v-1.9H7c-1.71,0 -3.1,-1.39 -3.1,-3.1z" +
            "M8,13h8v-2H8v2zM17,7h-4v1.9h4c1.71,0 3.1,1.39 3.1,3.1s-1.39,3.1 -3.1,3.1h-4V17h4c2.76,0 5,-2.24 5,-5s-2.24,-5 -5,-5z",
    )

    /** A rounded square, as Android's Recents button. */
    val Recents = ImageVector.Builder("Recents", 24.dp, 24.dp, 24f, 24f)
        .addPath(
            addPathNodes("M7,4h10a3,3 0 0 1 3,3v10a3,3 0 0 1 -3,3H7a3,3 0 0 1 -3,-3V7a3,3 0 0 1 3,-3zM7,6a1,1 0 0 0 -1,1v10a1,1 0 0 0 1,1h10a1,1 0 0 0 1,-1V7a1,1 0 0 0 -1,-1z"),
            fill = SolidColor(Color.Black),
            pathFillType = PathFillType.EvenOdd,
        )
        .build()

    /** Four corners: a picture of the screen. */
    val Screenshot = icon(
        "Screenshot",
        "M3,3h6v2H5v4H3V3zM15,3h6v6h-2V5h-4V3zM3,15h2v4h4v2H3v-6zM19,15h2v6h-6v-2h4v-4zM9,9h6v6H9z",
    )

    /** An arrow out of a box: leave the virtual phone's screen. */
    val Leave = icon(
        "Leave",
        "M10.09,15.59L11.5,17l5,-5 -5,-5 -1.41,1.41L12.67,11H3v2h9.67l-2.58,2.59zM19,3H5c-1.11,0 -2,0.9 -2,2v4h2V5h14v14H5v-4H3v4c0,1.1 0.89,2 2,2h14c1.1,0 2,-0.9 2,-2V5c0,-1.1 -0.9,-2 -2,-2z",
    )

    /** Three bars: a virtual phone's stats. */
    val Stats = icon("Stats", "M5,9.2h3V19H5V9.2zM10.6,5h2.8v14h-2.8V5zM16.2,13H19v6h-2.8V13z")

    /** A speedometer: the FPS display. */
    val Speed = icon(
        "Speed",
        "m20.38 8.57-1.23 1.85a8 8 0 0 1-.22 7.58H5.07A8 8 0 0 1 15.58 6.85l1.85-1.23A10 10 0 0 0 3.35 19" +
            "a2 2 0 0 0 1.72 1h13.85a2 2 0 0 0 1.74-1 10 10 0 0 0-.27-10.44zm-9.79 6.84a2 2 0 0 0 2.83 0l5.66-8.49" +
            "-8.49 5.66a2 2 0 0 0 0 2.83z",
    )
}
