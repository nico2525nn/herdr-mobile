package dev.herdr.mobile.feature.terminal

import android.content.Context
import android.view.View
import android.view.inputmethod.InputMethodManager
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalView
import dev.herdr.mobile.core.model.InputPanelPage
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

/**
 * The soft keyboard as the whole screen shares it: the tab rail's button asks
 * for it, the terminal surface answers, and the CJK page's draft field is the
 * other thing it can type into.
 *
 * Only an explicit [summon] shows the IME — no tap, no swipe, no focus change
 * (Termux behavior). Page swipes never hide it either: Extra Keys + soft
 * keyboard is the sticky-chord flow (arm CTRL, type C), and auto-hide broke it.
 */
@Stable
internal class TerminalKeyboard {
    /** The CJK draft field, focused by the surface and attached by the panel. */
    val cjkFocus = FocusRequester()
    var cjkFocused by mutableStateOf(false)

    /** A counter, not a flag: two consecutive requests must both fire. */
    var requests by mutableIntStateOf(0)
        private set

    /**
     * The highest request already delivered to a view. The surface is recreated
     * on every pane switch, so its effect restarts with the old count; without
     * this a tab switch summoned the keyboard again after every summon. A
     * request made while no backend is attached waits for the next one.
     */
    private var delivered = 0

    fun summon() {
        requests++
    }

    fun takeRequest(): Boolean {
        if (requests <= delivered) return false
        delivered = requests
        return true
    }
}

/**
 * Points a visible IME at the page's own input, and answers
 * [TerminalKeyboard.summon].
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun TerminalKeyboardEffects(
    controller: GhosttyTerminalController,
    keyboard: TerminalKeyboard,
    inputPage: InputPanelPage,
    /** The CJK field did not take the keyboard: leave its page. */
    onCjkUnavailable: () -> Unit,
) {
    val imeVisible = WindowInsets.isImeVisible
    // The CJK draft field and the terminal surface are distinct focus targets.
    LaunchedEffect(inputPage, imeVisible, controller) {
        if (!imeVisible) return@LaunchedEffect
        if (inputPage == InputPanelPage.CJK_INPUT) {
            // The terminal View owns Android focus while it is showing. Clear
            // it before focusing the field: some IMEs (the AOSP keyboard on a
            // fresh emulator) otherwise keep the terminal's input connection.
            controller.view.clearFocus()
            keyboard.cjkFocus.requestFocus()
        } else {
            controller.view.requestFocus()
        }
    }

    val softwareKeyboard = LocalSoftwareKeyboardController.current
    val imeVisibleNow = rememberUpdatedState(imeVisible)
    LaunchedEffect(keyboard.requests, controller) {
        if (!keyboard.takeRequest()) return@LaunchedEffect
        if (inputPage == InputPanelPage.CJK_INPUT) {
            // The CJK page owns a Compose text field, not the terminal: focus
            // it and let the window show the IME. If the keyboard still does
            // not appear (some IMEs ignore show() until the field is laid
            // out), move to the shortcut panel and raise the terminal IME.
            if (keyboard.focusCjkField(controller.view)) {
                softwareKeyboard?.show()
                // The first visible emission, not a fixed sleep: a user who
                // dismisses the keyboard is not overridden.
                val appeared = withTimeoutOrNull(500) { snapshotFlow { imeVisibleNow.value }.first { it } } != null
                if (appeared) return@LaunchedEffect
            }
            onCjkUnavailable()
        }
        controller.showKeyboard()
    }
}

/**
 * `requestFocus()` only throws when the target is uninitialised; on a slow
 * device it can return without the field taking focus. Retry against the focus
 * callback instead of trusting it.
 */
private suspend fun TerminalKeyboard.focusCjkField(terminal: View): Boolean {
    repeat(8) {
        runCatching {
            terminal.clearFocus()
            cjkFocus.requestFocus()
        }
        withFrameNanos { }
        if (cjkFocused) return true
        delay(50)
    }
    return false
}

/**
 * The keyboard must not outlive its pane: closing the last tab or leaving the
 * screen used to leave it floating over Home. A tab switch momentarily has no
 * backend, so only a missing target closes it.
 */
@Composable
internal fun HideKeyboardWithoutPane(hasTarget: Boolean) {
    val view = LocalView.current
    LaunchedEffect(hasTarget) {
        if (!hasTarget) view.hideIme()
    }
    DisposableEffect(view) {
        onDispose { view.hideIme() }
    }
}

private fun View.hideIme() {
    val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager ?: return
    imm.hideSoftInputFromWindow(windowToken, 0)
}
