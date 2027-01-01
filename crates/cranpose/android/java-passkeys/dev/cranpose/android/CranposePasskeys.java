package dev.cranpose.android;

import android.annotation.TargetApi;
import android.app.Activity;
import android.credentials.CreateCredentialException;
import android.credentials.CreateCredentialRequest;
import android.credentials.CreateCredentialResponse;
import android.credentials.Credential;
import android.credentials.CredentialManager;
import android.credentials.CredentialOption;
import android.credentials.GetCredentialException;
import android.credentials.GetCredentialRequest;
import android.credentials.GetCredentialResponse;
import android.os.Build;
import android.os.Bundle;
import android.os.CancellationSignal;
import android.os.OutcomeReceiver;
import android.util.Log;

/**
 * WebAuthn passkey registration and sign-in on Android 14+ through the
 * framework {@link CredentialManager}, behind {@code cranpose_services::passkeys}.
 *
 * <p>Carried only when an application's build script declares
 * {@code Use::passkeys()}. Uses the platform SDK CredentialManager directly
 * with standard W3C WebAuthn JSON bundles so no extra Gradle dependency is
 * required.
 */
public final class CranposePasskeys {
    private static final String TAG = "CranposePasskeys";

    private static final String TYPE_PUBLIC_KEY_CREDENTIAL =
            "androidx.credentials.TYPE_PUBLIC_KEY_CREDENTIAL";
    private static final String BUNDLE_KEY_REQUEST_JSON =
            "androidx.credentials.BUNDLE_KEY_REQUEST_JSON";
    private static final String BUNDLE_KEY_REGISTRATION_RESPONSE_JSON =
            "androidx.credentials.BUNDLE_KEY_REGISTRATION_RESPONSE_JSON";
    private static final String BUNDLE_KEY_AUTHENTICATION_RESPONSE_JSON =
            "androidx.credentials.BUNDLE_KEY_AUTHENTICATION_RESPONSE_JSON";

    static final int KIND_SUCCEEDED = 0;
    static final int KIND_CANCELLED = 1;
    static final int KIND_NO_CREDENTIALS = 2;
    static final int KIND_UNSUPPORTED = 3;
    static final int KIND_FAILED = 4;

    private static native void nativeOnPasskeyRegistrationResult(
            long request, int kind, String payload);

    private static native void nativeOnPasskeyAssertionResult(
            long request, int kind, String payload);

    private CranposePasskeys() {}

    /** 0 unsupported, 1 CredentialManager passkeys available (Android 14+). */
    public static int cranposePasskeysAvailability(Activity activity) {
        if (Build.VERSION.SDK_INT < 34) {
            return 0;
        }
        return hasCredentialManager(activity) ? 1 : 0;
    }

    public static void cranposePasskeysRegister(
            Activity activity, long request, String optionsJson) {
        activity.runOnUiThread(() -> {
            if (Build.VERSION.SDK_INT < 34) {
                nativeOnPasskeyRegistrationResult(
                        request, KIND_UNSUPPORTED, "Android 14 or newer required");
                return;
            }
            try {
                createPasskey(activity, request, optionsJson);
            } catch (RuntimeException error) {
                Log.w(TAG, "passkey registration prompt did not open", error);
                nativeOnPasskeyRegistrationResult(
                        request, KIND_FAILED, safeMessage(error));
            }
        });
    }

    public static void cranposePasskeysAuthenticate(
            Activity activity, long request, String optionsJson) {
        activity.runOnUiThread(() -> {
            if (Build.VERSION.SDK_INT < 34) {
                nativeOnPasskeyAssertionResult(
                        request, KIND_UNSUPPORTED, "Android 14 or newer required");
                return;
            }
            try {
                getPasskey(activity, request, optionsJson);
            } catch (RuntimeException error) {
                Log.w(TAG, "passkey sign-in prompt did not open", error);
                nativeOnPasskeyAssertionResult(
                        request, KIND_FAILED, safeMessage(error));
            }
        });
    }

    @TargetApi(34)
    private static boolean hasCredentialManager(Activity activity) {
        return activity.getSystemService(CredentialManager.class) != null;
    }

    @TargetApi(34)
    private static void createPasskey(Activity activity, long request, String optionsJson) {
        CredentialManager manager = activity.getSystemService(CredentialManager.class);
        if (manager == null) {
            nativeOnPasskeyRegistrationResult(
                    request, KIND_UNSUPPORTED, "CredentialManager unavailable");
            return;
        }
        Bundle requestData = new Bundle();
        requestData.putString(BUNDLE_KEY_REQUEST_JSON, optionsJson);
        Bundle candidateQueryData = new Bundle();
        candidateQueryData.putString(BUNDLE_KEY_REQUEST_JSON, optionsJson);
        CreateCredentialRequest createReq = new CreateCredentialRequest.Builder(
                TYPE_PUBLIC_KEY_CREDENTIAL, requestData, candidateQueryData)
                .setIsSystemProviderRequired(false)
                .setAlwaysSendAppInfoToProvider(true)
                .build();
        manager.createCredential(
                activity,
                createReq,
                new CancellationSignal(),
                activity.getMainExecutor(),
                new OutcomeReceiver<CreateCredentialResponse, CreateCredentialException>() {
                    @Override
                    public void onResult(CreateCredentialResponse response) {
                        Bundle data = response.getData();
                        String json = data != null
                                ? data.getString(BUNDLE_KEY_REGISTRATION_RESPONSE_JSON)
                                : null;
                        if (json == null || json.isEmpty()) {
                            nativeOnPasskeyRegistrationResult(
                                    request, KIND_FAILED, "missing registration response JSON");
                        } else {
                            nativeOnPasskeyRegistrationResult(request, KIND_SUCCEEDED, json);
                        }
                    }

                    @Override
                    public void onError(CreateCredentialException error) {
                        int kind = classifyCreateError(error.getType());
                        nativeOnPasskeyRegistrationResult(request, kind, safeMessage(error));
                    }
                });
    }

    @TargetApi(34)
    private static void getPasskey(Activity activity, long request, String optionsJson) {
        CredentialManager manager = activity.getSystemService(CredentialManager.class);
        if (manager == null) {
            nativeOnPasskeyAssertionResult(
                    request, KIND_UNSUPPORTED, "CredentialManager unavailable");
            return;
        }
        Bundle requestData = new Bundle();
        requestData.putString(BUNDLE_KEY_REQUEST_JSON, optionsJson);
        Bundle candidateQueryData = new Bundle();
        candidateQueryData.putString(BUNDLE_KEY_REQUEST_JSON, optionsJson);
        CredentialOption option = new CredentialOption.Builder(
                TYPE_PUBLIC_KEY_CREDENTIAL, requestData, candidateQueryData)
                .setIsSystemProviderRequired(false)
                .build();
        GetCredentialRequest getReq = new GetCredentialRequest.Builder(new Bundle())
                .addCredentialOption(option)
                .build();
        manager.getCredential(
                activity,
                getReq,
                new CancellationSignal(),
                activity.getMainExecutor(),
                new OutcomeReceiver<GetCredentialResponse, GetCredentialException>() {
                    @Override
                    public void onResult(GetCredentialResponse response) {
                        Credential credential = response.getCredential();
                        Bundle data = credential != null ? credential.getData() : null;
                        String json = data != null
                                ? data.getString(BUNDLE_KEY_AUTHENTICATION_RESPONSE_JSON)
                                : null;
                        if (json == null || json.isEmpty()) {
                            nativeOnPasskeyAssertionResult(
                                    request, KIND_FAILED, "missing authentication response JSON");
                        } else {
                            nativeOnPasskeyAssertionResult(request, KIND_SUCCEEDED, json);
                        }
                    }

                    @Override
                    public void onError(GetCredentialException error) {
                        int kind = classifyGetError(error.getType());
                        nativeOnPasskeyAssertionResult(request, kind, safeMessage(error));
                    }
                });
    }

    @TargetApi(34)
    private static int classifyCreateError(String type) {
        if (CreateCredentialException.TYPE_USER_CANCELED.equals(type)
                || CreateCredentialException.TYPE_INTERRUPTED.equals(type)) {
            return KIND_CANCELLED;
        }
        if (CreateCredentialException.TYPE_NO_CREATE_OPTIONS.equals(type)) {
            return KIND_NO_CREDENTIALS;
        }
        return KIND_FAILED;
    }

    @TargetApi(34)
    private static int classifyGetError(String type) {
        if (GetCredentialException.TYPE_USER_CANCELED.equals(type)
                || GetCredentialException.TYPE_INTERRUPTED.equals(type)) {
            return KIND_CANCELLED;
        }
        if (GetCredentialException.TYPE_NO_CREDENTIAL.equals(type)) {
            return KIND_NO_CREDENTIALS;
        }
        return KIND_FAILED;
    }

    private static String safeMessage(Throwable error) {
        String msg = error != null ? error.getMessage() : null;
        return msg != null ? msg : "platform credential error";
    }
}
