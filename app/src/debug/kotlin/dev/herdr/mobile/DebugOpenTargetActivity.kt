package dev.herdr.mobile

import android.app.Activity
import android.content.Intent
import android.os.Bundle

/**
 * tools/smoke.sh only: opens a pane directly, the way a notification tap does
 * (same in-process handoff as [NotificationProxyActivity]), so the smoke does
 * not scroll Home and wait for a card to settle. Debug source set only.
 *
 *   adb shell am start -n <pkg>/dev.herdr.mobile.DebugOpenTargetActivity \
 *     --es workspace w1 --es tab w1:t1 --es pane w1:p1
 */
class DebugOpenTargetActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val workspaceId = intent.getStringExtra("workspace")
        if (workspaceId != null) {
            NotificationDeepLink.publish(
                NotificationDeepLink.Target(
                    workspaceId = workspaceId,
                    tabId = intent.getStringExtra("tab"),
                    paneId = intent.getStringExtra("pane"),
                ),
            )
            startActivity(
                Intent(this, MainActivity::class.java).addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or
                        Intent.FLAG_ACTIVITY_SINGLE_TOP or
                        Intent.FLAG_ACTIVITY_CLEAR_TOP,
                ),
            )
        }
        finish()
    }
}
