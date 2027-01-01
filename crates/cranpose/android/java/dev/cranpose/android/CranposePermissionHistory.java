package dev.cranpose.android;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;

/** Evidence for the permission states read by the Android service bindings. */
final class CranposePermissionHistory {
    static final int NOT_ASKED = 0;
    static final int GRANTED = 1;
    static final int DENIED = 2;
    static final int BLOCKED = 3;

    // Earlier versions counted Back as a refusal. Those entries cannot tell
    // us whether Android ever offered a rationale for this permission.
    private static final String HISTORY = "dev.cranpose.permission_rationales";

    private CranposePermissionHistory() {}

    static void answered(Activity activity, String permission, boolean granted) {
        if (granted) {
            forget(activity, permission);
        } else if (activity.shouldShowRequestPermissionRationale(permission)) {
            remember(activity, permission);
        }
        // Back can return PERMISSION_DENIED without a change in permission.
        // A result alone cannot establish that the system suppressed the prompt.
    }

    static int state(Activity activity, String permission) {
        PackageManager packages = activity.getPackageManager();
        if (activity.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED) {
            forget(activity, permission);
            return GRANTED;
        }
        if (packages.isPermissionRevokedByPolicy(permission, activity.getPackageName())) {
            return BLOCKED;
        }
        if (activity.shouldShowRequestPermissionRationale(permission)) {
            remember(activity, permission);
            return DENIED;
        }
        return history(activity).getBoolean(permission, false) ? BLOCKED : NOT_ASKED;
    }

    private static SharedPreferences history(Activity activity) {
        return activity.getSharedPreferences(HISTORY, Context.MODE_PRIVATE);
    }

    private static void remember(Activity activity, String permission) {
        SharedPreferences history = history(activity);
        if (!history.contains(permission)) {
            history.edit().putBoolean(permission, true).apply();
        }
    }

    private static void forget(Activity activity, String permission) {
        SharedPreferences history = history(activity);
        if (history.contains(permission)) {
            history.edit().remove(permission).apply();
        }
    }
}
