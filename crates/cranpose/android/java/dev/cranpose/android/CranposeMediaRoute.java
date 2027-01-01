package dev.cranpose.android;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.media.MediaRouter;
import android.os.Build;
import android.provider.Settings;

/**
 * Enumerates and switches media output routes through Android's public
 * {@link MediaRouter} API and launches the system media output switcher when
 * requested.
 */
final class CranposeMediaRoute {
    private static final int ROUTE_TYPES =
            MediaRouter.ROUTE_TYPE_LIVE_AUDIO | MediaRouter.ROUTE_TYPE_LIVE_VIDEO;

    static final int RESULT_OK = 0;
    static final int RESULT_NOT_FOUND = 1;
    static final int RESULT_UNSUPPORTED = 2;
    static final int RESULT_FAILED = 3;

    private CranposeMediaRoute() {}

    static String cranposeMediaRouteSnapshot(Activity activity) {
        if (activity == null) {
            return "";
        }
        try {
            MediaRouter router =
                    (MediaRouter) activity.getSystemService(Context.MEDIA_ROUTER_SERVICE);
            if (router == null) {
                return "";
            }
            MediaRouter.RouteInfo selected = router.getSelectedRoute(ROUTE_TYPES);
            int count = router.getRouteCount();
            StringBuilder out = new StringBuilder();
            for (int i = 0; i < count; i++) {
                MediaRouter.RouteInfo route = router.getRouteAt(i);
                if (route == null) {
                    continue;
                }
                if (out.length() > 0) {
                    out.append('\n');
                }
                boolean isSelected = route.equals(selected);
                boolean supportsVideo =
                        (route.getSupportedTypes() & MediaRouter.ROUTE_TYPE_LIVE_VIDEO) != 0
                                || route.getPresentationDisplay() != null;
                String kind = classifyKind(route, supportsVideo);
                CharSequence rawName = route.getName(activity);
                String name = sanitizeField(rawName == null ? "Audio Output" : rawName.toString());
                out.append("route-")
                        .append(i)
                        .append('\t')
                        .append(kind)
                        .append('\t')
                        .append(isSelected ? '1' : '0')
                        .append('\t')
                        .append(supportsVideo ? '1' : '0')
                        .append('\t')
                        .append(name);
            }
            return out.toString();
        } catch (Throwable ignored) {
            return "";
        }
    }

    static int cranposeSelectMediaRoute(Activity activity, String routeId) {
        if (activity == null || routeId == null || !routeId.startsWith("route-")) {
            return RESULT_NOT_FOUND;
        }
        try {
            int index = Integer.parseInt(routeId.substring("route-".length()));
            MediaRouter router =
                    (MediaRouter) activity.getSystemService(Context.MEDIA_ROUTER_SERVICE);
            if (router == null) {
                return RESULT_UNSUPPORTED;
            }
            if (index < 0 || index >= router.getRouteCount()) {
                return RESULT_NOT_FOUND;
            }
            MediaRouter.RouteInfo route = router.getRouteAt(index);
            if (route == null) {
                return RESULT_NOT_FOUND;
            }
            router.selectRoute(ROUTE_TYPES, route);
            return RESULT_OK;
        } catch (NumberFormatException ignored) {
            return RESULT_NOT_FOUND;
        } catch (Throwable ignored) {
            return RESULT_FAILED;
        }
    }

    static int cranposeShowMediaRoutePicker(Activity activity) {
        if (activity == null) {
            return RESULT_UNSUPPORTED;
        }
        try {
            Intent mediaOutput =
                    new Intent("com.android.systemui.action.LAUNCH_MEDIA_OUTPUT_DIALOG");
            mediaOutput.putExtra(
                    "com.android.settings.panel.extra.PACKAGE_NAME", activity.getPackageName());
            mediaOutput.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            if (mediaOutput.resolveActivity(activity.getPackageManager()) != null) {
                activity.startActivity(mediaOutput);
                return RESULT_OK;
            }
            Intent sound = new Intent(Settings.ACTION_SOUND_SETTINGS);
            sound.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            if (sound.resolveActivity(activity.getPackageManager()) != null) {
                activity.startActivity(sound);
                return RESULT_OK;
            }
            return RESULT_UNSUPPORTED;
        } catch (Throwable ignored) {
            return RESULT_FAILED;
        }
    }

    private static String classifyKind(MediaRouter.RouteInfo route, boolean supportsVideo) {
        if (route.getPresentationDisplay() != null) {
            return "external_display";
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            int type = route.getDeviceType();
            if (type == MediaRouter.RouteInfo.DEVICE_TYPE_TV) {
                return "cast";
            }
            if (type == MediaRouter.RouteInfo.DEVICE_TYPE_BLUETOOTH) {
                return "bluetooth";
            }
            if (type == MediaRouter.RouteInfo.DEVICE_TYPE_SPEAKER) {
                return "local_speaker";
            }
        }
        return supportsVideo ? "cast" : "other";
    }

    private static String sanitizeField(String value) {
        return value.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ').trim();
    }
}
