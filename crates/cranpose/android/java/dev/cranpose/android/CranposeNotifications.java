package dev.cranpose.android;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;

/**
 * The notifications of {@code cranpose_services::Notifier}. They need only a
 * {@link Context}, so an application posts them also from a process that the
 * system started for a service, with no activity. A tap opens the application.
 */
final class CranposeNotifications {
    /** Launch-intent extra with the deep link of a tapped notification. */
    static final String EXTRA_DEEPLINK = "cranpose_deeplink";
    private static final String CHANNEL = "cranpose";
    private static final int NOTIFICATION_ID = 1;

    private CranposeNotifications() {}

    static boolean allowed(Context context) {
        NotificationManager manager = manager(context);
        if (manager != null && !manager.areNotificationsEnabled()) {
            return false;
        }
        return Build.VERSION.SDK_INT < 33
                || context.checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                        == PackageManager.PERMISSION_GRANTED;
    }

    /** Posts a notification, or replaces the one with this {@code tag}. */
    @SuppressWarnings("deprecation")
    static void post(Context context, String tag, String title, String body, boolean ongoing,
            String deeplink) {
        NotificationManager manager = manager(context);
        if (manager == null) {
            return;
        }
        if (Build.VERSION.SDK_INT >= 26 && manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(new NotificationChannel(
                    CHANNEL, "App", NotificationManager.IMPORTANCE_DEFAULT));
        }
        Notification.Builder builder = Build.VERSION.SDK_INT >= 26
                ? new Notification.Builder(context, CHANNEL)
                : new Notification.Builder(context);
        builder.setContentTitle(title)
                .setContentText(body)
                .setSmallIcon(context.getApplicationInfo().icon)
                .setOngoing(ongoing)
                .setAutoCancel(!ongoing);
        Intent launch = context.getPackageManager()
                .getLaunchIntentForPackage(context.getPackageName());
        if (launch != null) {
            if (!deeplink.isEmpty()) {
                launch.putExtra(EXTRA_DEEPLINK, deeplink);
            }
            launch.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                    | Intent.FLAG_ACTIVITY_SINGLE_TOP
                    | Intent.FLAG_ACTIVITY_CLEAR_TOP);
            builder.setContentIntent(PendingIntent.getActivity(
                    context,
                    tag.hashCode(),
                    launch,
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
        }
        manager.notify(tag, NOTIFICATION_ID, builder.build());
    }

    static void cancel(Context context, String tag) {
        NotificationManager manager = manager(context);
        if (manager != null) {
            manager.cancel(tag, NOTIFICATION_ID);
        }
    }

    private static NotificationManager manager(Context context) {
        return (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
    }
}
