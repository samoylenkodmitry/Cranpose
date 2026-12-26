package dev.cranpose.android;

import android.app.Notification;
import android.app.PendingIntent;
import android.content.Context;
import android.content.pm.PackageManager;

import androidx.core.app.NotificationCompat;
import androidx.wear.ongoing.OngoingActivity;
import androidx.wear.ongoing.Status;

/**
 * Builds the microphone standby's notification as a Wear OS Ongoing Activity,
 * so the watch face and recents show an indicator while a session runs in the
 * background (Wear OS quality rule WO-V4).
 *
 * <p>Loaded reflectively by {@link CranposeMicrophoneStandby} only when the
 * application's Gradle build declares {@code cranpose { services.add("wear-ongoing") }},
 * keeping {@code androidx.wear:wear-ongoing} out of phone builds.
 */
final class CranposeWearOngoing {
    private CranposeWearOngoing() {}

    static Notification build(
            Context context,
            String channel,
            int notificationId,
            String text,
            String stopLabel,
            PendingIntent openApp,
            PendingIntent stopIntent) {
        if (!context.getPackageManager().hasSystemFeature(PackageManager.FEATURE_WATCH)) {
            return null;
        }
        int icon = context.getResources().getIdentifier(
                "cranpose_ongoing_mic", "drawable", context.getPackageName());
        if (icon == 0) {
            icon = android.R.drawable.ic_btn_speak_now;
        }
        CharSequence title = context.getPackageManager()
                .getApplicationLabel(context.getApplicationInfo());
        NotificationCompat.Builder builder = new NotificationCompat.Builder(context, channel)
                .setSmallIcon(icon)
                .setContentTitle(title)
                .setContentText(text)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setCategory(NotificationCompat.CATEGORY_SERVICE);
        if (openApp != null) {
            builder.setContentIntent(openApp);
        }
        if (stopLabel != null && stopIntent != null) {
            builder.addAction(0, stopLabel, stopIntent);
        }
        // Pass text through a TextPart so '#' characters are shown verbatim.
        Status status = new Status.Builder()
                .addTemplate("#text#")
                .addPart("text", new Status.TextPart(text))
                .build();
        OngoingActivity.Builder ongoing = new OngoingActivity.Builder(
                context.getApplicationContext(), notificationId, builder)
                .setStaticIcon(icon)
                .setStatus(status);
        if (openApp != null) {
            ongoing.setTouchIntent(openApp);
        }
        ongoing.build().apply(context.getApplicationContext());
        return builder.build();
    }
}
