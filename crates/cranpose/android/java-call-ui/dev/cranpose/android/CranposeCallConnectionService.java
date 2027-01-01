package dev.cranpose.android;

import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.telecom.Connection;
import android.telecom.ConnectionRequest;
import android.telecom.ConnectionService;
import android.telecom.DisconnectCause;
import android.telecom.PhoneAccountHandle;
import android.telecom.TelecomManager;

/**
 * Self-managed Android Telecom ConnectionService bridging OS call controls
 * (lock-screen, Bluetooth headset, Android Auto) back into `CranposeCallUi`.
 */
public final class CranposeCallConnectionService extends ConnectionService {
    @Override
    public Connection onCreateIncomingConnection(
            PhoneAccountHandle connectionManagerPhoneAccount,
            ConnectionRequest request
    ) {
        return createManagedConnection(request, true);
    }

    @Override
    public Connection onCreateOutgoingConnection(
            PhoneAccountHandle connectionManagerPhoneAccount,
            ConnectionRequest request
    ) {
        return createManagedConnection(request, false);
    }

    private Connection createManagedConnection(ConnectionRequest request, boolean incoming) {
        Bundle extras = request != null ? request.getExtras() : null;
        long callId = extras != null ? extras.getLong(CranposeCallUi.EXTRA_CALL_ID, 0L) : 0L;
        String displayName = extras != null
                ? extras.getString(CranposeCallUi.EXTRA_DISPLAY_NAME, "")
                : "";
        String handle = extras != null ? extras.getString(CranposeCallUi.EXTRA_HANDLE, "") : "";
        CranposeConnection conn = new CranposeConnection(this, callId);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            conn.setConnectionProperties(Connection.PROPERTY_SELF_MANAGED);
        }
        conn.setConnectionCapabilities(
                Connection.CAPABILITY_MUTE | Connection.CAPABILITY_SUPPORT_HOLD | Connection.CAPABILITY_HOLD
        );
        if (displayName != null && !displayName.isEmpty()) {
            conn.setCallerDisplayName(displayName, TelecomManager.PRESENTATION_ALLOWED);
        }
        if (handle != null && !handle.isEmpty()) {
            conn.setAddress(Uri.fromParts("sip", handle, null), TelecomManager.PRESENTATION_ALLOWED);
        }
        if (incoming) {
            conn.setRinging();
        } else {
            conn.setDialing();
        }
        if (callId != 0L) {
            CranposeCallUi.registerConnection(callId, conn);
        }
        return conn;
    }

    private static final class CranposeConnection extends Connection {
        private final ConnectionService service;
        private final long callId;

        CranposeConnection(ConnectionService service, long callId) {
            this.service = service;
            this.callId = callId;
        }

        @Override
        public void onAnswer() {
            setActive();
            CranposeCallUi.dispatchEvent(service, callId, CranposeCallUi.EVENT_ANSWER, false);
        }

        @Override
        public void onReject() {
            CranposeCallUi.unregisterConnection(callId);
            setDisconnected(new DisconnectCause(DisconnectCause.REJECTED));
            destroy();
            CranposeCallUi.dispatchEvent(service, callId, CranposeCallUi.EVENT_DECLINE, false);
        }

        @Override
        public void onDisconnect() {
            CranposeCallUi.unregisterConnection(callId);
            setDisconnected(new DisconnectCause(DisconnectCause.LOCAL));
            destroy();
            CranposeCallUi.dispatchEvent(service, callId, CranposeCallUi.EVENT_END, false);
        }

        @Override
        public void onAbort() {
            onDisconnect();
        }

        @Override
        public void onHold() {
            setOnHold();
            CranposeCallUi.dispatchEvent(service, callId, CranposeCallUi.EVENT_SET_HELD, true);
        }

        @Override
        public void onUnhold() {
            setActive();
            CranposeCallUi.dispatchEvent(service, callId, CranposeCallUi.EVENT_SET_HELD, false);
        }
    }
}
