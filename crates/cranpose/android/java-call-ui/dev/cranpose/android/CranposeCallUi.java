package dev.cranpose.android;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Person;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.telecom.Connection;
import android.telecom.DisconnectCause;
import android.telecom.PhoneAccount;
import android.telecom.PhoneAccountHandle;
import android.telecom.TelecomManager;
import android.telecom.VideoProfile;
import android.util.Log;

import java.util.concurrent.ConcurrentHashMap;

/**
 * Native incoming and active VoIP call UI bridge for Cranpose's `call_ui`
 * service. Registers a self-managed Telecom PhoneAccount when available and
 * mirrors call state onto high-priority `Notification.CallStyle` sheets so
 * Answer / Decline / End controls work from the lock screen on every Android
 * release.
 */
public final class CranposeCallUi {
    private static final String TAG = "CranposeCallUi";
    private static final String ACCOUNT_ID = "cranpose_voip";
    private static final String CHANNEL_ID = "cranpose_calls";
    private static final int NOTIFICATION_BASE_ID = 0x43410000;

    static final String EXTRA_CALL_ID = "dev.cranpose.android.CALL_ID";
    static final String EXTRA_DISPLAY_NAME = "dev.cranpose.android.CALL_DISPLAY_NAME";
    static final String EXTRA_HANDLE = "dev.cranpose.android.CALL_HANDLE";
    static final String EXTRA_HAS_VIDEO = "dev.cranpose.android.CALL_HAS_VIDEO";
    static final String EXTRA_EVENT_KIND = "dev.cranpose.android.CALL_EVENT_KIND";

    static final int EVENT_ANSWER = 0;
    static final int EVENT_DECLINE = 1;
    static final int EVENT_END = 2;
    static final int EVENT_SET_MUTED = 3;
    static final int EVENT_SET_HELD = 4;

    private static final int END_REMOTE = 0;
    private static final int END_LOCAL = 1;
    private static final int END_FAILED = 2;
    private static final int END_UNANSWERED = 3;
    private static final int END_ANSWERED_ELSEWHERE = 4;
    private static final int END_DECLINED_ELSEWHERE = 5;

    private static final class CallRecord {
        final long callId;
        final String displayName;
        final String handle;
        final boolean hasVideo;
        volatile boolean connected;
        volatile boolean muted;

        CallRecord(long callId, String displayName, String handle, boolean hasVideo) {
            this.callId = callId;
            this.displayName = displayName;
            this.handle = handle;
            this.hasVideo = hasVideo;
        }
    }

    private static final ConcurrentHashMap<Long, CallRecord> CALLS = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<Long, Connection> CONNECTIONS = new ConcurrentHashMap<>();

    private CranposeCallUi() {}

    private static native void nativeOnCallUiEvent(long callId, int eventKind, boolean flag);

    public static void cranposeCallUiReportIncoming(
            Activity activity,
            long callId,
            String displayName,
            String handle,
            boolean hasVideo
    ) {
        if (activity == null) {
            return;
        }
        Context app = activity.getApplicationContext();
        String safeName = sanitizeName(displayName);
        String safeHandle = handle != null ? handle : "";
        CallRecord record = new CallRecord(callId, safeName, safeHandle, hasVideo);
        CALLS.put(callId, record);
        tryAddTelecomIncoming(app, record);
        postCallNotification(app, record, true);
    }

    public static void cranposeCallUiReportOutgoing(
            Activity activity,
            long callId,
            String displayName,
            String handle,
            boolean hasVideo
    ) {
        if (activity == null) {
            return;
        }
        Context app = activity.getApplicationContext();
        String safeName = sanitizeName(displayName);
        String safeHandle = handle != null ? handle : "";
        CallRecord record = new CallRecord(callId, safeName, safeHandle, hasVideo);
        CALLS.put(callId, record);
        tryAddTelecomOutgoing(app, record);
        postCallNotification(app, record, false);
    }

    public static void cranposeCallUiReportConnected(Activity activity, long callId) {
        if (activity == null) {
            return;
        }
        Context app = activity.getApplicationContext();
        CallRecord record = CALLS.get(callId);
        if (record != null) {
            record.connected = true;
            postCallNotification(app, record, false);
        }
        Connection conn = CONNECTIONS.get(callId);
        if (conn != null) {
            try {
                conn.setActive();
            } catch (RuntimeException e) {
                Log.w(TAG, "setActive failed: " + e.getMessage());
            }
        }
    }

    public static void cranposeCallUiReportEnded(Activity activity, long callId, int reasonCode) {
        CALLS.remove(callId);
        Connection conn = CONNECTIONS.remove(callId);
        if (conn != null) {
            try {
                conn.setDisconnected(new DisconnectCause(mapDisconnectCause(reasonCode)));
                conn.destroy();
            } catch (RuntimeException e) {
                Log.w(TAG, "disconnect failed: " + e.getMessage());
            }
        }
        if (activity != null) {
            cancelNotification(activity.getApplicationContext(), callId);
        }
    }

    public static void cranposeCallUiSetMuted(Activity activity, long callId, boolean muted) {
        CallRecord record = CALLS.get(callId);
        if (record != null) {
            record.muted = muted;
        }
    }

    static void registerConnection(long callId, Connection connection) {
        CONNECTIONS.put(callId, connection);
        CallRecord record = CALLS.get(callId);
        if (record != null && record.connected) {
            connection.setActive();
        }
    }

    static void unregisterConnection(long callId) {
        CONNECTIONS.remove(callId);
    }

    static void dispatchEvent(Context context, long callId, int eventKind, boolean flag) {
        if (context != null) {
            if (eventKind == EVENT_ANSWER) {
                CallRecord record = CALLS.get(callId);
                if (record != null) {
                    record.connected = true;
                    postCallNotification(context.getApplicationContext(), record, false);
                }
                bringAppToForeground(context.getApplicationContext());
            } else if (eventKind == EVENT_DECLINE || eventKind == EVENT_END) {
                CALLS.remove(callId);
                cancelNotification(context.getApplicationContext(), callId);
            }
        }
        try {
            nativeOnCallUiEvent(callId, eventKind, flag);
        } catch (UnsatisfiedLinkError e) {
            Log.w(TAG, "native library not loaded for call event " + eventKind);
        }
    }

    private static String sanitizeName(String displayName) {
        if (displayName == null || displayName.trim().isEmpty()) {
            return "Incoming Call";
        }
        return displayName.trim();
    }

    private static int notificationId(long callId) {
        return NOTIFICATION_BASE_ID | (int) (callId & 0xFFFFL);
    }

    private static int mapDisconnectCause(int reasonCode) {
        switch (reasonCode) {
            case END_REMOTE:
                return DisconnectCause.REMOTE;
            case END_LOCAL:
                return DisconnectCause.LOCAL;
            case END_FAILED:
                return DisconnectCause.ERROR;
            case END_UNANSWERED:
                return DisconnectCause.MISSED;
            case END_ANSWERED_ELSEWHERE:
                return DisconnectCause.ANSWERED_ELSEWHERE;
            case END_DECLINED_ELSEWHERE:
                return DisconnectCause.REJECTED;
            default:
                return DisconnectCause.OTHER;
        }
    }

    private static boolean hasManageOwnCalls(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return false;
        }
        return context.checkSelfPermission(android.Manifest.permission.MANAGE_OWN_CALLS)
                == PackageManager.PERMISSION_GRANTED;
    }

    private static PhoneAccountHandle ensurePhoneAccount(Context context, TelecomManager tm) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return null;
        }
        ComponentName component = new ComponentName(context, CranposeCallConnectionService.class);
        PhoneAccountHandle handle = new PhoneAccountHandle(component, ACCOUNT_ID);
        try {
            CharSequence label = context.getApplicationInfo().loadLabel(context.getPackageManager());
            int caps = PhoneAccount.CAPABILITY_SELF_MANAGED
                    | PhoneAccount.CAPABILITY_VIDEO_CALLING;
            PhoneAccount account = PhoneAccount.builder(handle, label)
                    .setCapabilities(caps)
                    .build();
            tm.registerPhoneAccount(account);
            return handle;
        } catch (RuntimeException e) {
            Log.w(TAG, "registerPhoneAccount skipped: " + e.getMessage());
            return null;
        }
    }

    private static void tryAddTelecomIncoming(Context context, CallRecord record) {
        if (!hasManageOwnCalls(context)) {
            return;
        }
        TelecomManager tm = (TelecomManager) context.getSystemService(Context.TELECOM_SERVICE);
        if (tm == null) {
            return;
        }
        PhoneAccountHandle handle = ensurePhoneAccount(context, tm);
        if (handle == null) {
            return;
        }
        Bundle extras = new Bundle();
        extras.putLong(EXTRA_CALL_ID, record.callId);
        extras.putString(EXTRA_DISPLAY_NAME, record.displayName);
        extras.putString(EXTRA_HANDLE, record.handle);
        extras.putBoolean(EXTRA_HAS_VIDEO, record.hasVideo);
        if (record.hasVideo) {
            extras.putInt(TelecomManager.EXTRA_INCOMING_VIDEO_STATE, VideoProfile.STATE_BIDIRECTIONAL);
        }
        try {
            tm.addNewIncomingCall(handle, extras);
        } catch (RuntimeException e) {
            Log.w(TAG, "addNewIncomingCall fallback to CallStyle: " + e.getMessage());
        }
    }

    private static void tryAddTelecomOutgoing(Context context, CallRecord record) {
        if (!hasManageOwnCalls(context) || Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            return;
        }
        TelecomManager tm = (TelecomManager) context.getSystemService(Context.TELECOM_SERVICE);
        if (tm == null) {
            return;
        }
        PhoneAccountHandle handle = ensurePhoneAccount(context, tm);
        if (handle == null) {
            return;
        }
        Bundle callExtras = new Bundle();
        callExtras.putLong(EXTRA_CALL_ID, record.callId);
        callExtras.putString(EXTRA_DISPLAY_NAME, record.displayName);
        callExtras.putString(EXTRA_HANDLE, record.handle);
        callExtras.putBoolean(EXTRA_HAS_VIDEO, record.hasVideo);

        Bundle extras = new Bundle();
        extras.putParcelable(TelecomManager.EXTRA_PHONE_ACCOUNT_HANDLE, handle);
        extras.putBundle(TelecomManager.EXTRA_OUTGOING_CALL_EXTRAS, callExtras);
        if (record.hasVideo) {
            extras.putInt(TelecomManager.EXTRA_START_CALL_WITH_VIDEO_STATE, VideoProfile.STATE_BIDIRECTIONAL);
        }
        Uri address = Uri.fromParts("sip", record.handle.isEmpty() ? record.displayName : record.handle, null);
        try {
            tm.placeCall(address, extras);
        } catch (SecurityException | RuntimeException e) {
            Log.w(TAG, "placeCall fallback to CallStyle: " + e.getMessage());
        }
    }

    private static void ensureChannel(NotificationManager nm) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        NotificationChannel channel = new NotificationChannel(
                CHANNEL_ID,
                "Calls",
                NotificationManager.IMPORTANCE_HIGH
        );
        channel.setDescription("Incoming and active voice and video calls");
        channel.setLockscreenVisibility(Notification.VISIBILITY_PUBLIC);
        nm.createNotificationChannel(channel);
    }

    private static PendingIntent actionIntent(Context context, long callId, int eventKind) {
        Intent intent = new Intent(context, CranposeCallActionReceiver.class);
        intent.putExtra(EXTRA_CALL_ID, callId);
        intent.putExtra(EXTRA_EVENT_KIND, eventKind);
        int requestCode = ((int) (callId & 0x3FFF)) * 8 + eventKind;
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            flags |= PendingIntent.FLAG_IMMUTABLE;
        }
        return PendingIntent.getBroadcast(context, requestCode, intent, flags);
    }

    private static PendingIntent launchPendingIntent(Context context, long callId) {
        Intent launch = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName());
        if (launch == null) {
            launch = new Intent(context, CranposeActivity.class);
        }
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            flags |= PendingIntent.FLAG_IMMUTABLE;
        }
        return PendingIntent.getActivity(context, (int) (callId & 0x7FFF), launch, flags);
    }

    private static void bringAppToForeground(Context context) {
        Intent launch = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName());
        if (launch == null) {
            return;
        }
        launch.addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK
                        | Intent.FLAG_ACTIVITY_SINGLE_TOP
                        | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT
        );
        try {
            context.startActivity(launch);
        } catch (RuntimeException e) {
            Log.w(TAG, "bringAppToForeground failed: " + e.getMessage());
        }
    }

    private static void postCallNotification(Context context, CallRecord record, boolean incoming) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) {
            return;
        }
        ensureChannel(nm);

        PendingIntent contentIntent = launchPendingIntent(context, record.callId);
        int iconRes = context.getApplicationInfo().icon;
        if (iconRes == 0) {
            iconRes = android.R.drawable.sym_action_call;
        }

        Notification.Builder builder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(context, CHANNEL_ID)
                : new Notification.Builder(context);

        builder.setSmallIcon(iconRes)
                .setCategory(Notification.CATEGORY_CALL)
                .setOngoing(true)
                .setContentIntent(contentIntent)
                .setVisibility(Notification.VISIBILITY_PUBLIC);

        if (incoming) {
            builder.setFullScreenIntent(contentIntent, true);
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            Person caller = new Person.Builder()
                    .setName(record.displayName)
                    .setImportant(true)
                    .build();
            Notification.CallStyle style;
            if (incoming) {
                style = Notification.CallStyle.forIncomingCall(
                        caller,
                        actionIntent(context, record.callId, EVENT_DECLINE),
                        actionIntent(context, record.callId, EVENT_ANSWER)
                );
            } else {
                style = Notification.CallStyle.forOngoingCall(
                        caller,
                        actionIntent(context, record.callId, EVENT_END)
                );
            }
            style.setIsVideo(record.hasVideo);
            builder.setStyle(style);
        } else {
            String subtitle = incoming
                    ? (record.hasVideo ? "Incoming video call" : "Incoming voice call")
                    : (record.connected ? "Call in progress" : "Calling…");
            builder.setContentTitle(record.displayName).setContentText(subtitle);
            if (incoming) {
                builder.addAction(
                        android.R.drawable.ic_menu_call,
                        "Answer",
                        actionIntent(context, record.callId, EVENT_ANSWER)
                );
                builder.addAction(
                        android.R.drawable.ic_menu_close_clear_cancel,
                        "Decline",
                        actionIntent(context, record.callId, EVENT_DECLINE)
                );
            } else {
                builder.addAction(
                        android.R.drawable.ic_menu_close_clear_cancel,
                        "Hang Up",
                        actionIntent(context, record.callId, EVENT_END)
                );
            }
        }

        try {
            nm.notify(notificationId(record.callId), builder.build());
        } catch (SecurityException | RuntimeException e) {
            Log.w(TAG, "call notification skipped: " + e.getMessage());
        }
    }

    private static void cancelNotification(Context context, long callId) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm != null) {
            nm.cancel(notificationId(callId));
        }
    }
}
