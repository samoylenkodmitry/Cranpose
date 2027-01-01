package dev.cranpose.android;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;

import java.util.ArrayList;

/**
 * Speech-to-text bridge behind {@code cranpose_services::speech}.
 *
 * <p>Carried only when the application's build script declares
 * {@code Use::speech_recognition(...)}, which adds {@code RECORD_AUDIO}, this
 * helper class, and the {@code android.speech.RecognitionService} query entry
 * required on Android 11+.
 */
public final class CranposeSpeech {
    private static final String PERMISSION = "android.permission.RECORD_AUDIO";
    private static final int REQUEST_CODE = 0x0C9A0000 + 0x310;

    private static final int AVAILABILITY_UNSUPPORTED = 0;
    private static final int AVAILABILITY_PERMISSION_REQUIRED = 1;
    private static final int AVAILABILITY_AVAILABLE = 2;

    private static final int ON_DEVICE_PREFER = 0;
    private static final int ON_DEVICE_ALLOW_CLOUD = 1;
    private static final int ON_DEVICE_REQUIRE = 2;

    private static final int EVENT_STARTED = 0;
    private static final int EVENT_PARTIAL = 1;
    private static final int EVENT_FINAL = 2;
    private static final int EVENT_ENDED = 3;
    private static final int EVENT_ERROR = 4;

    private static final int ERR_OK = 0;
    private static final int ERR_UNSUPPORTED = 1;
    private static final int ERR_PERMISSION = 2;
    private static final int ERR_BUSY = 3;
    private static final int ERR_NO_SPEECH = 4;
    private static final int ERR_NETWORK = 5;
    private static final int ERR_AUDIO = 6;
    private static final int ERR_FAILED = 7;

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static SpeechRecognizer activeRecognizer;
    private static volatile Object currentRequest;

    private CranposeSpeech() {}

    private static native void nativeOnSpeechEvent(int eventKind, int errorCode, String text);

    private static boolean hasOnDeviceSupport(Context context) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && SpeechRecognizer.isOnDeviceRecognitionAvailable(context);
    }

    private static boolean hasAnySupport(Context context) {
        return SpeechRecognizer.isRecognitionAvailable(context) || hasOnDeviceSupport(context);
    }

    public static int cranposeSpeechAvailability(Activity activity) {
        if (activity == null) {
            return AVAILABILITY_UNSUPPORTED;
        }
        Context app = activity.getApplicationContext();
        if (!hasAnySupport(app)) {
            return AVAILABILITY_UNSUPPORTED;
        }
        if (activity.checkSelfPermission(PERMISSION) != PackageManager.PERMISSION_GRANTED) {
            return AVAILABILITY_PERMISSION_REQUIRED;
        }
        return AVAILABILITY_AVAILABLE;
    }

    public static int cranposeSpeechStart(
            Activity activity,
            String locale,
            boolean partialResults,
            int onDeviceMode,
            String prompt
    ) {
        if (activity == null) {
            return ERR_UNSUPPORTED;
        }
        Context app = activity.getApplicationContext();
        boolean onDeviceAvailable = hasOnDeviceSupport(app);
        boolean cloudAvailable = SpeechRecognizer.isRecognitionAvailable(app);
        if (onDeviceMode == ON_DEVICE_REQUIRE && !onDeviceAvailable) {
            return ERR_UNSUPPORTED;
        }
        if (!onDeviceAvailable && !cloudAvailable) {
            return ERR_UNSUPPORTED;
        }
        if (activity.checkSelfPermission(PERMISSION) != PackageManager.PERMISSION_GRANTED) {
            MAIN.post(() -> activity.requestPermissions(new String[] {PERMISSION}, REQUEST_CODE));
            return ERR_PERMISSION;
        }

        final boolean useOnDevice =
                onDeviceAvailable && (onDeviceMode == ON_DEVICE_REQUIRE || onDeviceMode == ON_DEVICE_PREFER);

        Object request = new Object();
        currentRequest = request;
        MAIN.post(() -> {
            if (currentRequest != request) {
                return;
            }
            destroyActive();
            SpeechRecognizer recognizer;
            try {
                if (useOnDevice && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(app);
                } else {
                    recognizer = SpeechRecognizer.createSpeechRecognizer(app);
                }
            } catch (RuntimeException ex) {
                emit(EVENT_ERROR, ERR_FAILED, messageOf(ex));
                emit(EVENT_ENDED, ERR_OK, "");
                return;
            }
            activeRecognizer = recognizer;

            Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
            intent.putExtra(
                    RecognizerIntent.EXTRA_LANGUAGE_MODEL,
                    RecognizerIntent.LANGUAGE_MODEL_FREE_FORM
            );
            intent.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, partialResults);
            intent.putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1);
            if (locale != null && !locale.isEmpty()) {
                intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, locale);
            }
            if (onDeviceMode != ON_DEVICE_ALLOW_CLOUD) {
                intent.putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true);
            }
            if (prompt != null && !prompt.isEmpty()) {
                intent.putExtra(RecognizerIntent.EXTRA_PROMPT, prompt);
            }

            recognizer.setRecognitionListener(new RecognitionListener() {
                @Override
                public void onReadyForSpeech(Bundle params) {
                    if (currentRequest == request && activeRecognizer == recognizer) {
                        emit(EVENT_STARTED, ERR_OK, "");
                    }
                }

                @Override
                public void onBeginningOfSpeech() {}

                @Override
                public void onRmsChanged(float rmsdB) {}

                @Override
                public void onBufferReceived(byte[] buffer) {}

                @Override
                public void onEndOfSpeech() {}

                @Override
                public void onError(int error) {
                    if (currentRequest != request || activeRecognizer != recognizer) {
                        return;
                    }
                    destroyActive();
                    emit(EVENT_ERROR, mapError(error), "SpeechRecognizer error " + error);
                    emit(EVENT_ENDED, ERR_OK, "");
                }

                @Override
                public void onResults(Bundle results) {
                    if (currentRequest != request || activeRecognizer != recognizer) {
                        return;
                    }
                    String text = extractFirstResult(results);
                    destroyActive();
                    if (!text.isEmpty()) {
                        emit(EVENT_FINAL, ERR_OK, text);
                    }
                    emit(EVENT_ENDED, ERR_OK, "");
                }

                @Override
                public void onPartialResults(Bundle partial) {
                    if (currentRequest != request || activeRecognizer != recognizer) {
                        return;
                    }
                    String text = extractFirstResult(partial);
                    if (!text.isEmpty()) {
                        emit(EVENT_PARTIAL, ERR_OK, text);
                    }
                }

                @Override
                public void onEvent(int eventType, Bundle params) {}
            });

            try {
                if (currentRequest != request) {
                    destroyActive();
                    return;
                }
                recognizer.startListening(intent);
            } catch (RuntimeException ex) {
                destroyActive();
                emit(EVENT_ERROR, ERR_FAILED, messageOf(ex));
                emit(EVENT_ENDED, ERR_OK, "");
            }
        });
        return ERR_OK;
    }

    public static void cranposeSpeechStop(Activity activity) {
        Object request = currentRequest;
        MAIN.post(() -> {
            if (request != null && currentRequest == request && activeRecognizer != null) {
                try {
                    activeRecognizer.stopListening();
                } catch (RuntimeException error) {
                    destroyActive();
                    emit(EVENT_ERROR, ERR_FAILED, messageOf(error));
                    emit(EVENT_ENDED, ERR_OK, "");
                }
            }
        });
    }

    public static void cranposeSpeechCancel(Activity activity) {
        currentRequest = null;
        MAIN.post(() -> {
            if (currentRequest == null) {
                destroyActive();
            }
        });
    }

    private static void destroyActive() {
        SpeechRecognizer prev = activeRecognizer;
        activeRecognizer = null;
        if (prev != null) {
            try {
                prev.cancel();
            } catch (RuntimeException ignored) {
                // Ignore recognizer cancel errors during teardown.
            }
            try {
                prev.destroy();
            } catch (RuntimeException ignored) {
                // Ignore recognizer destroy errors during teardown.
            }
        }
    }

    private static String extractFirstResult(Bundle bundle) {
        if (bundle == null) {
            return "";
        }
        ArrayList<String> matches = bundle.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        if (matches == null || matches.isEmpty()) {
            return "";
        }
        String first = matches.get(0);
        return first != null ? first.trim() : "";
    }

    private static int mapError(int error) {
        switch (error) {
            case SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS:
                return ERR_PERMISSION;
            case SpeechRecognizer.ERROR_RECOGNIZER_BUSY:
                return ERR_BUSY;
            case SpeechRecognizer.ERROR_NO_MATCH:
            case SpeechRecognizer.ERROR_SPEECH_TIMEOUT:
                return ERR_NO_SPEECH;
            case SpeechRecognizer.ERROR_NETWORK:
            case SpeechRecognizer.ERROR_NETWORK_TIMEOUT:
                return ERR_NETWORK;
            case SpeechRecognizer.ERROR_AUDIO:
                return ERR_AUDIO;
            default:
                return ERR_FAILED;
        }
    }

    private static String messageOf(RuntimeException ex) {
        String msg = ex.getMessage();
        return msg != null && !msg.isEmpty() ? msg : ex.getClass().getSimpleName();
    }

    private static void emit(int eventKind, int errorCode, String text) {
        try {
            nativeOnSpeechEvent(eventKind, errorCode, text != null ? text : "");
        } catch (UnsatisfiedLinkError ignored) {
            // Native library detached during teardown.
        }
    }
}
