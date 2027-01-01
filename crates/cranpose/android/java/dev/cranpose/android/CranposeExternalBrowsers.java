package dev.cranpose.android;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.net.Uri;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * Discovers installed Android web browsers and opens links in a chosen browser package.
 */
public final class CranposeExternalBrowsers {
    private static final int RESULT_OK = 0;
    private static final int RESULT_UNKNOWN_BROWSER = 1;
    private static final int RESULT_FAILED = 2;

    private CranposeExternalBrowsers() {}

    /**
     * Lists installed browser handlers for https URLs as newline-separated records:
     * {@code <packageName>\t<displayLabel>\t<0|1>} (1 when default handler).
     */
    public static String cranposeListExternalBrowsers(Activity activity) {
        if (activity == null) {
            return "";
        }
        PackageManager pm = activity.getPackageManager();
        if (pm == null) {
            return "";
        }
        Intent probe = new Intent(Intent.ACTION_VIEW, Uri.parse("https://example.com"));
        probe.addCategory(Intent.CATEGORY_BROWSABLE);

        ResolveInfo defaultInfo = pm.resolveActivity(probe, PackageManager.MATCH_DEFAULT_ONLY);
        String defaultPkg = (defaultInfo != null && defaultInfo.activityInfo != null)
            ? defaultInfo.activityInfo.packageName
            : null;
        String selfPkg = activity.getPackageName();

        List<ResolveInfo> resolved = pm.queryIntentActivities(probe, PackageManager.MATCH_ALL);
        if (resolved == null || resolved.isEmpty()) {
            return "";
        }

        StringBuilder out = new StringBuilder();
        Set<String> seen = new HashSet<>();
        for (ResolveInfo info : resolved) {
            if (info == null || info.activityInfo == null) {
                continue;
            }
            String pkg = info.activityInfo.packageName;
            if (pkg == null || pkg.isEmpty() || pkg.equals(selfPkg) || !seen.add(pkg)) {
                continue;
            }
            CharSequence rawLabel = info.loadLabel(pm);
            String label = rawLabel != null ? rawLabel.toString().replace('\t', ' ').replace('\n', ' ').trim() : pkg;
            if (label.isEmpty()) {
                label = pkg;
            }
            boolean isDefault = pkg.equals(defaultPkg);
            if (out.length() > 0) {
                out.append('\n');
            }
            out.append(pkg).append('\t').append(label).append('\t').append(isDefault ? '1' : '0');
        }
        return out.toString();
    }

    /**
     * Opens a validated URI in the default handler (when {@code browserPackage} is null/empty)
     * or in the specific browser package.
     */
    public static int cranposeOpenUri(Activity activity, String uri, String browserPackage) {
        if (activity == null || uri == null || uri.isEmpty()) {
            return RESULT_FAILED;
        }
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(uri));
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            if (browserPackage != null && !browserPackage.isEmpty()) {
                intent.setPackage(browserPackage);
                PackageManager pm = activity.getPackageManager();
                if (pm == null || intent.resolveActivity(pm) == null) {
                    return RESULT_UNKNOWN_BROWSER;
                }
            }
            activity.startActivity(intent);
            return RESULT_OK;
        } catch (Throwable ignored) {
            return RESULT_FAILED;
        }
    }
}
