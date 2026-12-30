package dev.cranpose.android;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/**
 * Receives Answer / Decline / Hang Up intents from Android `Notification.CallStyle`
 * buttons and forwards them to `CranposeCallUi`.
 */
public final class CranposeCallActionReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        if (intent == null) {
            return;
        }
        long callId = intent.getLongExtra(CranposeCallUi.EXTRA_CALL_ID, 0L);
        int eventKind = intent.getIntExtra(CranposeCallUi.EXTRA_EVENT_KIND, -1);
        if (callId == 0L || eventKind < 0) {
            return;
        }
        CranposeCallUi.dispatchEvent(context, callId, eventKind, false);
    }
}
