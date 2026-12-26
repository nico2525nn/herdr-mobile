package io.github.sagernet.libghostty

import android.view.KeyEvent
import android.view.inputmethod.BaseInputConnection

/**
 * What the soft keyboard types into. Composing text stays here (the view only
 * shows it at the cursor) and is sent once committed; edits become key events.
 */
internal class TerminalInputConnection(private val view: GhosttyTerminalView) : BaseInputConnection(view, true) {
    override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
        super.commitText(text, newCursorPosition)
        flushEditable()
        return true
    }

    override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
        super.setComposingText(text, newCursorPosition)
        view.updateComposingText(editable?.toString())
        return true
    }

    override fun finishComposingText(): Boolean {
        super.finishComposingText()
        flushEditable()
        return true
    }

    override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
        repeat(beforeLength) {
            sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL))
            sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL))
        }
        return super.deleteSurroundingText(beforeLength, afterLength)
    }

    private fun flushEditable() {
        view.updateComposingText(null)
        val content = editable ?: return
        if (content.isNotEmpty()) view.sendText(content.toString())
        content.clear()
    }

    override fun performEditorAction(actionCode: Int): Boolean {
        sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER))
        sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ENTER))
        return true
    }

    override fun sendKeyEvent(event: KeyEvent): Boolean {
        if (view.handleKeyEvent(event)) return true
        return super.sendKeyEvent(event)
    }
}
