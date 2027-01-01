package dev.cranpose.android;

import android.app.KeyguardManager;
import android.app.Notification;
import android.app.PendingIntent;
import android.app.RemoteInput;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;

import java.util.List;

import org.json.JSONArray;
import org.json.JSONObject;

/** Receives explicit system notification actions without opening a launch URL. */
public final class CranposeNotificationResponse extends BroadcastReceiver {
    private static final String SCHEME = "cranpose-action";
    private static final String TEXT = "dev.cranpose.android.REPLY";

    private static native void nativeRespond(String tag, String action, String reply);

    static void add(Context context, Notification.Builder builder, String tag, JSONArray actions) {
        if (actions == null) {
            return;
        }
        for (int index = 0; index < actions.length(); index++) {
            JSONObject action = actions.optJSONObject(index);
            if (action == null) {
                continue;
            }
            boolean reply = action.has("placeholder");
            if (reply && Build.VERSION.SDK_INT < 24) {
                continue;
            }
            String title = action.optString("title");
            Uri identity = new Uri.Builder().scheme(SCHEME).authority(context.getPackageName())
                    .appendPath(tag).appendPath(action.optString("id"))
                    .appendPath(reply ? "reply" : "button").build();
            Intent intent = new Intent(context, CranposeNotificationResponse.class)
                    .setData(identity);
            int flags = PendingIntent.FLAG_ONE_SHOT | PendingIntent.FLAG_UPDATE_CURRENT;
            // Only RemoteInput needs a mutable pending intent. The component and data are fixed.
            if (!reply) {
                flags |= PendingIntent.FLAG_IMMUTABLE;
            } else if (Build.VERSION.SDK_INT >= 31) {
                flags |= PendingIntent.FLAG_MUTABLE;
            }
            PendingIntent pending = PendingIntent.getBroadcast(context, 0, intent, flags);
            Notification.Action.Builder control = new Notification.Action.Builder(
                    (Icon) null, title, pending);
            if (reply) {
                String hint = action.optString("placeholder");
                control.addRemoteInput(new RemoteInput.Builder(TEXT)
                        .setLabel(hint.isEmpty() ? title : hint).build());
            }
            if (Build.VERSION.SDK_INT >= 31) {
                control.setAuthenticationRequired(true);
            }
            builder.addAction(control.build());
        }
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        Uri data = intent.getData();
        if (data == null || !SCHEME.equals(data.getScheme())
                || !context.getPackageName().equals(data.getAuthority())) {
            return;
        }
        List<String> parts = data.getPathSegments();
        if (parts.size() != 3) {
            return;
        }
        KeyguardManager keyguard = context.getSystemService(KeyguardManager.class);
        if (keyguard == null || keyguard.isDeviceLocked()) {
            return;
        }
        String reply = null;
        if ("reply".equals(parts.get(2))) {
            Bundle values = RemoteInput.getResultsFromIntent(intent);
            CharSequence input = values == null ? null : values.getCharSequence(TEXT);
            if (input == null || input.toString().trim().isEmpty()) {
                return;
            }
            reply = input.toString();
        } else if (!"button".equals(parts.get(2))) {
            return;
        }
        if (CranposeProcess.start(context)) {
            nativeRespond(parts.get(0), parts.get(1), reply);
        }
    }
}
