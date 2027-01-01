package dev.cranpose.android;

import android.Manifest;
import android.app.Activity;
import android.app.Application;
import android.content.ContentResolver;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.database.ContentObserver;
import android.database.Cursor;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.provider.ContactsContract;

/**
 * Device address-book reader and change observer behind
 * {@code cranpose_services::contacts}, using AOSP {@link ContactsContract}
 * without Google Play Services.
 */
public final class CranposeContacts {
    private static final String PREFERENCES = "dev.cranpose.contacts";
    private static final String ASKED = "asked";
    private static final int REQUEST_CODE = 0x0C9A0000 + 0x206;

    private static native void nativeOnContacts(String payload);

    private static CranposeContacts session;

    private final Activity activity;
    private final ContentResolver resolver;
    private final HandlerThread workerThread;
    private final Handler workerHandler;
    private final ContentObserver observer;
    private final Application.ActivityLifecycleCallbacks lifecycle;
    private boolean registered;

    private CranposeContacts(Activity activity) {
        this.activity = activity;
        this.resolver = activity.getApplicationContext().getContentResolver();
        this.workerThread = new HandlerThread("cranpose-contacts");
        this.workerThread.start();
        this.workerHandler = new Handler(workerThread.getLooper());
        this.observer = new ContentObserver(workerHandler) {
            @Override
            public void onChange(boolean selfChange) {
                queryAndEmit();
            }
        };
        this.lifecycle = new Application.ActivityLifecycleCallbacks() {
            @Override
            public void onActivityDestroyed(Activity destroyed) {
                if (destroyed == CranposeContacts.this.activity) {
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

    private static boolean hasContactsPermission(Context context) {
        return context.checkSelfPermission(Manifest.permission.READ_CONTACTS)
                == PackageManager.PERMISSION_GRANTED;
    }

    /** Android devices with a ContentResolver can query ContactsContract. */
    public static boolean cranposeContactsAvailable(Context context) {
        return context != null && context.getContentResolver() != null;
    }

    /** 0 not asked, 1 granted, 2 refused. */
    public static int cranposeContactsPermission(Activity activity) {
        if (hasContactsPermission(activity)) {
            return 1;
        }
        SharedPreferences preferences =
                activity.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
        return preferences.getBoolean(ASKED, false) ? 2 : 0;
    }

    /** Prompts for READ_CONTACTS on explicit application action. */
    public static void cranposeContactsRequestPermission(Activity activity) {
        activity.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(ASKED, true)
                .apply();
        activity.runOnUiThread(() -> activity.requestPermissions(
                new String[] { Manifest.permission.READ_CONTACTS }, REQUEST_CODE));
    }

    /** Starts observing address-book edits and immediately loads current contacts. */
    public static void cranposeContactsStart(Activity activity) {
        activity.runOnUiThread(() -> {
            if (!hasContactsPermission(activity)) {
                return;
            }
            if (session == null) {
                session = new CranposeContacts(activity);
                activity.getApplication().registerActivityLifecycleCallbacks(session.lifecycle);
            }
            session.startInternal();
        });
    }

    /** Triggers a fresh query on the background contacts worker. */
    public static void cranposeContactsRefresh(Activity activity) {
        activity.runOnUiThread(() -> {
            if (!hasContactsPermission(activity)) {
                return;
            }
            if (session != null) {
                session.workerHandler.post(session::queryAndEmit);
            } else {
                cranposeContactsStart(activity);
            }
        });
    }

    /** Unregisters the ContentObserver and shuts down the background worker. */
    public static void cranposeContactsStop(Activity activity) {
        activity.runOnUiThread(() -> {
            if (session != null) {
                session.stopInternal();
            }
        });
    }

    private void startInternal() {
        if (!registered) {
            try {
                resolver.registerContentObserver(
                        ContactsContract.Contacts.CONTENT_URI, true, observer);
                registered = true;
            } catch (SecurityException ignored) {
                return;
            }
        }
        workerHandler.post(this::queryAndEmit);
    }

    private void stopInternal() {
        if (registered) {
            resolver.unregisterContentObserver(observer);
            registered = false;
        }
        activity.getApplication().unregisterActivityLifecycleCallbacks(lifecycle);
        workerThread.quitSafely();
        if (session == this) {
            session = null;
        }
    }

    private static String sanitizeField(String value) {
        if (value == null) {
            return "";
        }
        return value.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ').trim();
    }

    private void queryAndEmit() {
        if (!hasContactsPermission(activity)) {
            return;
        }
        StringBuilder out = new StringBuilder();
        String[] projection = new String[] {
            ContactsContract.CommonDataKinds.Phone.CONTACT_ID,
            ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME_PRIMARY,
            ContactsContract.CommonDataKinds.Phone.NUMBER,
        };
        try (Cursor cursor = resolver.query(
                ContactsContract.CommonDataKinds.Phone.CONTENT_URI,
                projection,
                null,
                null,
                ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME_PRIMARY + " ASC")) {
            if (cursor != null) {
                int idCol = cursor.getColumnIndex(
                        ContactsContract.CommonDataKinds.Phone.CONTACT_ID);
                int nameCol = cursor.getColumnIndex(
                        ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME_PRIMARY);
                int numCol = cursor.getColumnIndex(
                        ContactsContract.CommonDataKinds.Phone.NUMBER);
                while (cursor.moveToNext()) {
                    String id = idCol >= 0 ? sanitizeField(cursor.getString(idCol)) : "";
                    String name = nameCol >= 0 ? sanitizeField(cursor.getString(nameCol)) : "";
                    String number = numCol >= 0 ? sanitizeField(cursor.getString(numCol)) : "";
                    if (id.isEmpty() || name.isEmpty() || number.isEmpty()) {
                        continue;
                    }
                    out.append(id)
                            .append('\t')
                            .append(name)
                            .append('\t')
                            .append(number)
                            .append('\n');
                }
            }
        } catch (SecurityException ignored) {
            return;
        }
        nativeOnContacts(out.toString());
    }
}
