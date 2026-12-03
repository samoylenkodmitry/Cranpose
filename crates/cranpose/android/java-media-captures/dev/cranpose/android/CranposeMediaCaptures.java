package dev.cranpose.android;

import android.app.Activity;
import android.content.ContentUris;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.provider.MediaStore;
import android.provider.Settings;

import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.nio.ByteBuffer;
import java.nio.channels.FileChannel;

/**
 * Read-only access to the device's system screenshot and video library behind
 * {@code cranpose_services::media_captures}, using Android's {@link MediaStore}
 * with standard runtime media read permissions.
 */
public final class CranposeMediaCaptures {
    private static final int REQUEST_CODE = 0x534D;
    private static final int KIND_SCREENSHOT = 0;
    private static final int KIND_VIDEO = 1;

    private CranposeMediaCaptures() {}

    private static String[] requiredPermissions() {
        if (Build.VERSION.SDK_INT >= 33) {
            return new String[]{
                    "android.permission.READ_MEDIA_IMAGES",
                    "android.permission.READ_MEDIA_VIDEO",
            };
        }
        return new String[]{"android.permission.READ_EXTERNAL_STORAGE"};
    }

    /** 0 not asked, 1 granted, 2 denied, 3 blocked. */
    public static int cranposeMediaCapturesPermission(Activity activity) {
        if (activity == null) {
            return 0;
        }
        String[] perms = requiredPermissions();
        boolean allGranted = true;
        boolean anyRefused = false;
        boolean anyCanAskAgain = false;
        android.content.SharedPreferences refused =
                activity.getSharedPreferences(CranposeActivity.REFUSED_PERMISSIONS, Context.MODE_PRIVATE);
        for (String perm : perms) {
            if (activity.checkSelfPermission(perm) != PackageManager.PERMISSION_GRANTED) {
                allGranted = false;
                if (refused.getBoolean(perm, false)) {
                    anyRefused = true;
                }
                if (activity.shouldShowRequestPermissionRationale(perm)) {
                    anyCanAskAgain = true;
                }
            }
        }
        if (allGranted) {
            return 1;
        }
        if (!anyRefused) {
            return 0;
        }
        return anyCanAskAgain ? 2 : 3;
    }

    public static void cranposeMediaCapturesRequestPermission(Activity activity) {
        if (activity == null) {
            return;
        }
        activity.runOnUiThread(() -> activity.requestPermissions(requiredPermissions(), REQUEST_CODE));
    }

    public static void cranposeMediaCapturesOpenSettings(Activity activity) {
        if (activity == null) {
            return;
        }
        activity.runOnUiThread(() -> {
            Intent intent = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS);
            intent.setData(Uri.fromParts("package", activity.getPackageName(), null));
            activity.startActivity(intent);
        });
    }

    /**
     * Lists completed images and videos modified at or after {@code sinceSecs}.
     * Returns tab-separated lines: {@code id\tkind\tname\trelativePath\tsize\tmtime}.
     */
    public static String cranposeListMediaCaptures(Context context, long sinceSecs) {
        if (context == null) {
            return "";
        }
        StringBuilder out = new StringBuilder();
        queryCollection(context, MediaStore.Images.Media.EXTERNAL_CONTENT_URI, KIND_SCREENSHOT, sinceSecs, out);
        queryCollection(context, MediaStore.Video.Media.EXTERNAL_CONTENT_URI, KIND_VIDEO, sinceSecs, out);
        return out.toString();
    }

    private static void queryCollection(
            Context context, Uri uri, int kind, long sinceSecs, StringBuilder out) {
        boolean hasModernColumns = Build.VERSION.SDK_INT >= 29;
        String[] projection = hasModernColumns
                ? new String[]{
                        MediaStore.MediaColumns._ID,
                        MediaStore.MediaColumns.DISPLAY_NAME,
                        MediaStore.MediaColumns.RELATIVE_PATH,
                        MediaStore.MediaColumns.SIZE,
                        MediaStore.MediaColumns.DATE_MODIFIED,
                }
                : new String[]{
                        MediaStore.MediaColumns._ID,
                        MediaStore.MediaColumns.DISPLAY_NAME,
                        MediaStore.MediaColumns.DATA,
                        MediaStore.MediaColumns.SIZE,
                        MediaStore.MediaColumns.DATE_MODIFIED,
                };
        String selection = hasModernColumns
                ? MediaStore.MediaColumns.DATE_MODIFIED + " >= ? AND "
                        + MediaStore.MediaColumns.IS_PENDING + " = 0"
                : MediaStore.MediaColumns.DATE_MODIFIED + " >= ?";
        String[] args = new String[]{Long.toString(sinceSecs)};
        String sort = MediaStore.MediaColumns.DATE_MODIFIED + " ASC";
        try (Cursor cursor = context.getContentResolver()
                .query(uri, projection, selection, args, sort)) {
            if (cursor == null) {
                return;
            }
            while (cursor.moveToNext()) {
                long id = cursor.getLong(0);
                String name = sanitize(cursor.getString(1));
                String relPath = sanitize(cursor.getString(2));
                long size = cursor.getLong(3);
                long modified = cursor.getLong(4);
                if (name.isEmpty() || size <= 0) {
                    continue;
                }
                out.append(id).append('\t')
                        .append(kind).append('\t')
                        .append(name).append('\t')
                        .append(relPath).append('\t')
                        .append(size).append('\t')
                        .append(modified).append('\n');
            }
        } catch (SecurityException e) {
            throw e;
        } catch (Exception ignored) {
        }
    }

    private static String sanitize(String text) {
        if (text == null) {
            return "";
        }
        return text.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ');
    }

    /**
     * Reads up to {@code maxBytes} starting at {@code offset} from one MediaStore
     * item. Returns an empty array at EOF, or {@code null} if not found.
     */
    public static byte[] cranposeReadMediaCaptureChunk(
            Context context, String idStr, int kind, long offset, int maxBytes) throws Exception {
        if (context == null || idStr == null || maxBytes <= 0 || offset < 0) {
            return new byte[0];
        }
        long id = Long.parseLong(idStr);
        Uri base = kind == KIND_VIDEO
                ? MediaStore.Video.Media.EXTERNAL_CONTENT_URI
                : MediaStore.Images.Media.EXTERNAL_CONTENT_URI;
        Uri uri = ContentUris.withAppendedId(base, id);
        try (ParcelFileDescriptor pfd = context.getContentResolver().openFileDescriptor(uri, "r")) {
            if (pfd == null) {
                return null;
            }
            try (FileInputStream fis = new FileInputStream(pfd.getFileDescriptor())) {
                FileChannel channel = fis.getChannel();
                long size = channel.size();
                if (offset >= size) {
                    return new byte[0];
                }
                int want = (int) Math.min((long) maxBytes, size - offset);
                byte[] buf = new byte[want];
                ByteBuffer bb = ByteBuffer.wrap(buf);
                channel.position(offset);
                int total = 0;
                while (total < want) {
                    int n = channel.read(bb);
                    if (n < 0) {
                        break;
                    }
                    total += n;
                }
                if (total == want) {
                    return buf;
                }
                byte[] trimmed = new byte[total];
                System.arraycopy(buf, 0, trimmed, 0, total);
                return trimmed;
            }
        } catch (FileNotFoundException e) {
            return null;
        }
    }
}
