package dev.herdr.mobile.feature.terminal

import android.view.View
import android.view.ViewGroup
import androidx.core.view.children
import io.github.sagernet.libghostty.GhosttyTerminalView

/** The text of the terminal under [root], as the engine holds it; for diagnostics. */
fun terminalTextIn(root: View): String? = findTerminal(root)?.session?.screenText()

private fun findTerminal(view: View): GhosttyTerminalView? = when (view) {
    is GhosttyTerminalView -> view
    is ViewGroup -> view.children.firstNotNullOfOrNull(::findTerminal)
    else -> null
}
