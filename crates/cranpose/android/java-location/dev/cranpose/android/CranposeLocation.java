package dev.cranpose.android;

import android.Manifest;
import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;

import java.util.ArrayList;
import java.util.List;

/**
 * Geographic location behind {@code cranpose_services::location}, using AOSP
 * {@link LocationManager} without Google Play Services.
 */
public final class CranposeLocation implements LocationListener {
    static final int ACQUIRING = 0;
    static final int LIVE = 1;

    private static final String PREFERENCES = "dev.cranpose.location";
    private static final String ASKED = "asked";
    private static final int REQUEST_CODE = 0x0C9A0000 + 0x205;

    private static native void nativeOnLocation(String payload, int status);

    private static CranposeLocation session;

    private final Activity activity;
    private final LocationManager manager;
    private final Application.ActivityLifecycleCallbacks lifecycle;
    private boolean fine;
    private boolean listening;

    private CranposeLocation(Activity activity, LocationManager manager, boolean fine) {
        this.activity = activity;
        this.manager = manager;
        this.fine = fine;
        this.lifecycle = new Application.ActivityLifecycleCallbacks() {
            @Override
            public void onActivityDestroyed(Activity destroyed) {
                if (destroyed == CranposeLocation.this.activity) {
                    stopInternal();
                }
            }

            @Override
            public void onActivityCreated(Activity a, Bundle b) {}
            @Override
            public void onActivityStarted(Activity a) {}
            @Override
            public void onActivityResumed(Activity a) {}
            @Override
            public void onActivityPaused(Activity a) {}
            @Override
            public void onActivityStopped(Activity a) {}
            @Override
            public void onActivitySaveInstanceState(Activity a, Bundle b) {}
        };
    }

    private static boolean hasAnyLocationPermission(Context context) {
        return context.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION)
                        == PackageManager.PERMISSION_GRANTED
                || context.checkSelfPermission(Manifest.permission.ACCESS_COARSE_LOCATION)
                        == PackageManager.PERMISSION_GRANTED;
    }

    /** Whether the device has at least one location provider. */
    public static boolean cranposeLocationAvailable(Context context) {
        LocationManager manager =
                (LocationManager) context.getSystemService(Context.LOCATION_SERVICE);
        if (manager == null) {
            return false;
        }
        try {
            return !manager.getAllProviders().isEmpty();
        } catch (SecurityException ignored) {
            return true;
        }
    }

    /** 0 not asked, 1 granted, 2 refused. */
    public static int cranposeLocationPermission(Activity activity) {
        if (hasAnyLocationPermission(activity)) {
            return 1;
        }
        SharedPreferences preferences =
                activity.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
        return preferences.getBoolean(ASKED, false) ? 2 : 0;
    }

    /** Requests runtime location permission on explicit application action. */
    public static void cranposeLocationRequestPermission(Activity activity) {
        activity.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(ASKED, true)
                .apply();
        activity.runOnUiThread(() -> activity.requestPermissions(
                new String[] {
                    Manifest.permission.ACCESS_COARSE_LOCATION,
                    Manifest.permission.ACCESS_FINE_LOCATION,
                },
                REQUEST_CODE));
    }

    /** Starts or updates location delivery; fixes arrive through {@code nativeOnLocation}. */
    public static void cranposeLocationStart(Activity activity, boolean fine) {
        activity.runOnUiThread(() -> {
            if (!hasAnyLocationPermission(activity)) {
                return;
            }
            LocationManager manager =
                    (LocationManager) activity.getSystemService(Context.LOCATION_SERVICE);
            if (manager == null) {
                return;
            }
            if (session != null) {
                session.fine = fine;
                session.restartListening();
                return;
            }
            session = new CranposeLocation(activity, manager, fine);
            activity.getApplication().registerActivityLifecycleCallbacks(session.lifecycle);
            session.restartListening();
        });
    }

    /** Stops location updates and releases platform listeners. */
    public static void cranposeLocationStop(Activity activity) {
        activity.runOnUiThread(() -> {
            if (session != null) {
                session.stopInternal();
            }
        });
    }

    private List<String> candidateProviders() {
        List<String> providers = new ArrayList<>();
        boolean hasFine = activity.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION)
                == PackageManager.PERMISSION_GRANTED;
        if (Build.VERSION.SDK_INT >= 31 && manager.getAllProviders().contains("fused")) {
            providers.add("fused");
        }
        if (fine && hasFine && manager.getAllProviders().contains(LocationManager.GPS_PROVIDER)) {
            providers.add(LocationManager.GPS_PROVIDER);
        }
        if (manager.getAllProviders().contains(LocationManager.NETWORK_PROVIDER)) {
            providers.add(LocationManager.NETWORK_PROVIDER);
        }
        if (providers.isEmpty() && manager.getAllProviders().contains(LocationManager.PASSIVE_PROVIDER)) {
            providers.add(LocationManager.PASSIVE_PROVIDER);
        }
        return providers;
    }

    private void restartListening() {
        if (listening) {
            try {
                manager.removeUpdates(this);
            } catch (SecurityException ignored) {
            }
            listening = false;
        }
        long minTimeMs = fine ? 3_000L : 15_000L;
        float minDistanceM = fine ? 5.0f : 50.0f;
        Location bestCached = null;
        for (String provider : candidateProviders()) {
            try {
                Location last = manager.getLastKnownLocation(provider);
                if (last != null && (bestCached == null || last.getTime() > bestCached.getTime())) {
                    bestCached = last;
                }
                manager.requestLocationUpdates(
                        provider, minTimeMs, minDistanceM, this, Looper.getMainLooper());
                listening = true;
            } catch (SecurityException | IllegalArgumentException ignored) {
            }
        }
        if (bestCached != null) {
            emit(bestCached);
        } else {
            nativeOnLocation("", ACQUIRING);
        }
    }

    private void stopInternal() {
        if (listening) {
            try {
                manager.removeUpdates(this);
            } catch (SecurityException ignored) {
            }
            listening = false;
        }
        activity.getApplication().unregisterActivityLifecycleCallbacks(lifecycle);
        if (session == this) {
            session = null;
        }
    }

    private static void emit(Location loc) {
        String payload = Double.toString(loc.getLatitude())
                + '\t'
                + Double.toString(loc.getLongitude())
                + '\t'
                + (loc.hasAccuracy() ? Float.toString(loc.getAccuracy()) : "")
                + '\t'
                + (loc.hasAltitude() ? Double.toString(loc.getAltitude()) : "")
                + '\t'
                + (loc.hasBearing() ? Float.toString(loc.getBearing()) : "")
                + '\t'
                + (loc.hasSpeed() ? Float.toString(loc.getSpeed()) : "")
                + '\t'
                + Long.toString(loc.getTime());
        nativeOnLocation(payload, LIVE);
    }

    @Override
    public void onLocationChanged(Location location) {
        if (location != null) {
            emit(location);
        }
    }

    @Override
    public void onProviderEnabled(String provider) {}

    @Override
    public void onProviderDisabled(String provider) {}

    @Override
    @SuppressWarnings("deprecation")
    public void onStatusChanged(String provider, int status, Bundle extras) {}
}
