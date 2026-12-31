package dev.cranpose.android;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Build;

/**
 * Pins home-screen shortcuts on Android API 26+ through {@link ShortcutManager}.
 */
final class CranposeHomeShortcut {
    static final int RESULT_PINNED = 0;
    static final int RESULT_PENDING_CONFIRMATION = 1;
    static final int RESULT_UNSUPPORTED = 2;
    static final int RESULT_FAILED = 3;

    private CranposeHomeShortcut() {}

    static boolean cranposeHomeShortcutSupported(Activity activity) {
        if (activity == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return false;
        }
        try {
            ShortcutManager manager = activity.getSystemService(ShortcutManager.class);
            return manager != null && manager.isRequestPinShortcutSupported();
        } catch (Throwable ignored) {
            return false;
        }
    }

    static int cranposePinHomeShortcut(
            Activity activity, String id, String label, String uri, byte[] iconPng) {
        if (!cranposeHomeShortcutSupported(activity)) {
            return RESULT_UNSUPPORTED;
        }
        try {
            ShortcutManager manager = activity.getSystemService(ShortcutManager.class);
            if (manager == null || !manager.isRequestPinShortcutSupported()) {
                return RESULT_UNSUPPORTED;
            }
            Intent launchIntent = new Intent(Intent.ACTION_VIEW, Uri.parse(uri));
            launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);

            ShortcutInfo.Builder builder = new ShortcutInfo.Builder(activity, id)
                    .setShortLabel(label)
                    .setLongLabel(label)
                    .setIntent(launchIntent);

            Icon icon = decodeShortcutIcon(activity, iconPng);
            if (icon != null) {
                builder.setIcon(icon);
            }

            boolean accepted = manager.requestPinShortcut(builder.build(), null);
            return accepted ? RESULT_PENDING_CONFIRMATION : RESULT_FAILED;
        } catch (Throwable ignored) {
            return RESULT_FAILED;
        }
    }

    private static Icon decodeShortcutIcon(Activity activity, byte[] iconPng) {
        if (iconPng != null && iconPng.length > 0) {
            Bitmap bitmap = BitmapFactory.decodeByteArray(iconPng, 0, iconPng.length);
            if (bitmap != null) {
                return Icon.createWithBitmap(bitmap);
            }
        }
        int appIcon = activity.getApplicationInfo().icon;
        if (appIcon != 0) {
            return Icon.createWithResource(activity, appIcon);
        }
        return null;
    }
}
