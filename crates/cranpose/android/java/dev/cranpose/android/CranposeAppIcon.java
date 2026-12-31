package dev.cranpose.android;

import android.app.Activity;
import android.content.ComponentName;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.os.Bundle;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * Runtime launcher icon switching through declared {@code <activity-alias>} entries
 * carrying {@code <meta-data android:name="cranpose.app_icon" android:value="..." />}.
 *
 * <p>The primary alias uses {@code "default"} (or an empty string); alternate icons use
 * their unique name.
 */
final class CranposeAppIcon {
    private static final String META_KEY = "cranpose.app_icon";
    private static final String DEFAULT_NAME = "default";

    static final int RESULT_APPLIED = 0;
    static final int RESULT_UNKNOWN_ICON = 1;
    static final int RESULT_UNSUPPORTED = 2;
    static final int RESULT_FAILED = 3;

    private CranposeAppIcon() {}

    private static final class AliasEntry {
        final ComponentName component;
        final String iconName;
        final boolean isDefault;

        AliasEntry(ComponentName component, String iconName, boolean isDefault) {
            this.component = component;
            this.iconName = iconName;
            this.isDefault = isDefault;
        }
    }

    private static List<AliasEntry> findAliases(Activity activity) {
        List<AliasEntry> result = new ArrayList<>();
        if (activity == null) {
            return result;
        }
        try {
            PackageManager pm = activity.getPackageManager();
            String pkg = activity.getPackageName();
            int flags = PackageManager.GET_ACTIVITIES
                    | PackageManager.GET_META_DATA
                    | PackageManager.MATCH_DISABLED_COMPONENTS;
            PackageInfo info = pm.getPackageInfo(pkg, flags);
            if (info == null || info.activities == null) {
                return result;
            }
            for (ActivityInfo ai : info.activities) {
                Bundle meta = ai.metaData;
                if (meta == null || !meta.containsKey(META_KEY)) {
                    continue;
                }
                String raw = meta.getString(META_KEY, "");
                String trimmed = raw == null ? "" : raw.trim();
                boolean isDefault = trimmed.isEmpty() || DEFAULT_NAME.equalsIgnoreCase(trimmed);
                result.add(new AliasEntry(
                        new ComponentName(pkg, ai.name),
                        isDefault ? "" : trimmed,
                        isDefault));
            }
        } catch (Throwable ignored) {
            return result;
        }
        return result;
    }

    static String cranposeAvailableAppIcons(Activity activity) {
        List<AliasEntry> aliases = findAliases(activity);
        List<String> names = new ArrayList<>();
        for (AliasEntry entry : aliases) {
            if (!entry.isDefault && !entry.iconName.isEmpty() && !names.contains(entry.iconName)) {
                names.add(entry.iconName);
            }
        }
        Collections.sort(names);
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < names.size(); i++) {
            if (i > 0) {
                out.append('\n');
            }
            out.append(names.get(i));
        }
        return out.toString();
    }

    static String cranposeActiveAppIcon(Activity activity) {
        List<AliasEntry> aliases = findAliases(activity);
        if (aliases.isEmpty() || activity == null) {
            return "";
        }
        PackageManager pm = activity.getPackageManager();
        for (AliasEntry entry : aliases) {
            int state = pm.getComponentEnabledSetting(entry.component);
            if (!entry.isDefault && state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED) {
                return entry.iconName;
            }
        }
        return "";
    }

    static int cranposeSetAppIcon(Activity activity, String requested) {
        List<AliasEntry> aliases = findAliases(activity);
        if (aliases.isEmpty() || activity == null) {
            return RESULT_UNSUPPORTED;
        }
        String target = requested == null ? "" : requested.trim();
        boolean wantDefault = target.isEmpty() || DEFAULT_NAME.equalsIgnoreCase(target);
        AliasEntry matched = null;
        for (AliasEntry entry : aliases) {
            if (wantDefault ? entry.isDefault : target.equals(entry.iconName)) {
                matched = entry;
                break;
            }
        }
        if (matched == null) {
            return RESULT_UNKNOWN_ICON;
        }
        try {
            PackageManager pm = activity.getPackageManager();
            pm.setComponentEnabledSetting(
                    matched.component,
                    PackageManager.COMPONENT_ENABLED_STATE_ENABLED,
                    PackageManager.DONT_KILL_APP);
            for (AliasEntry entry : aliases) {
                if (!entry.component.equals(matched.component)) {
                    pm.setComponentEnabledSetting(
                            entry.component,
                            PackageManager.COMPONENT_ENABLED_STATE_DISABLED,
                            PackageManager.DONT_KILL_APP);
                }
            }
            return RESULT_APPLIED;
        } catch (Throwable ignored) {
            return RESULT_FAILED;
        }
    }
}
