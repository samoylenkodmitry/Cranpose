package dev.cranpose.android;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.media.AudioAttributes;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;

import org.json.JSONException;
import org.json.JSONObject;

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

    static boolean openSettings(Activity activity) {
        if (activity.isFinishing() || activity.isDestroyed()) {
            return false;
        }
        String app = activity.getPackageName();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                && open(activity, new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                        .putExtra(Settings.EXTRA_APP_PACKAGE, app))) {
            return true;
        }
        return open(activity, new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", app, null)));
    }

    private static boolean open(Activity activity, Intent intent) {
        try {
            activity.startActivity(intent);
            return true;
        } catch (ActivityNotFoundException | SecurityException unavailable) {
            return false;
        }
    }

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
            String deeplink, String options) {
        NotificationManager manager = manager(context);
        if (manager == null) {
            return;
        }
        JSONObject settings;
        try {
            settings = new JSONObject(options);
        } catch (JSONException invalid) {
            return;
        }
        Notification.Builder builder = builder(context, manager, settings);
        CranposeNotificationResponse.add(context, builder, tag, settings.optJSONArray("actions"));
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
            // The system compares pending intents without their extras.
            launch.setAction(context.getPackageName() + ".OPEN." + tag);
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

    // Android keeps user choices on a channel even after the app registers it again.
    // Allocate one channel per installed sound, never one per message or conversation.
    @SuppressWarnings("deprecation")
    private static Notification.Builder builder(Context context, NotificationManager manager,
            JSONObject settings) {
        boolean quiet = settings.optBoolean("silent");
        String name = settings.optString("sound");
        int dot = name.lastIndexOf('.');
        String stem = dot < 0 ? name : name.substring(0, dot);
        String pkg = context.getPackageName();
        boolean bundled = !quiet && stem.matches("[a-z][a-z0-9_]*")
                && context.getResources().getIdentifier(stem, "raw", pkg) != 0;
        String clip = settings.optString("clip");
        Uri installed = quiet ? null : CranposeShareProvider.soundUri(context, clip);
        Uri uri = installed != null ? installed
                : bundled ? Uri.parse("android.resource://" + pkg + "/raw/" + stem) : null;
        if (Build.VERSION.SDK_INT < 26) {
            Notification.Builder builder = new Notification.Builder(context);
            if (uri != null) {
                builder.setSound(uri);
            } else if (!quiet) {
                builder.setDefaults(Notification.DEFAULT_SOUND);
            }
            return builder;
        }
        String id = installed != null ? CHANNEL + ".clip." + clip
                : quiet ? CHANNEL + ".silent" : bundled ? CHANNEL + ".sound." + stem : CHANNEL;
        if (manager.getNotificationChannel(id) == null) {
            String label = installed != null ? "Custom sound" : quiet ? "Silent" : bundled ? name : "App";
            NotificationChannel channel = new NotificationChannel(
                    id, label, quiet ? NotificationManager.IMPORTANCE_LOW
                                     : NotificationManager.IMPORTANCE_DEFAULT);
            if (quiet) {
                channel.setSound(null, null);
            } else if (uri != null) {
                channel.setSound(uri, new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_NOTIFICATION).build());
            }
            manager.createNotificationChannel(channel);
        }
        return new Notification.Builder(context, id);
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
