package dev.cranpose.android;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileNotFoundException;

/**
 * A minimal read-only {@link ContentProvider} serving the files that
 * {@link CranposeActivity#cranposeShare} stages under
 * {@code cacheDir/cranpose_share/}, so the system share sheet can hand them to
 * other apps without a {@code file://} URI (forbidden since Android 7) and
 * without an androidx FileProvider dependency.
 *
 * <p>The library's own manifest declares it, with the authority
 * {@code <applicationId>.cranpose.share}, so an application that shares a file
 * declares nothing.
 */
public class CranposeShareProvider extends ContentProvider {
    /** The staging directory under the app's cache dir. */
    static final String SHARE_DIR = "cranpose_share";

    static Uri uriFor(Context context, File staged) {
        return new Uri.Builder()
                .scheme("content")
                .authority(context.getPackageName() + ".cranpose.share")
                .appendPath(staged.getName())
                .build();
    }

    // Keep durable sounds separate from files staged for a single share. The
    // system can reopen the same content URI when this application restarts.
    private static final String SOUND_PATH = "notification-sounds";

    static Uri soundUri(Context context, String name) {
        if (!soundName(name)) {
            return null;
        }
        File directory = new File(context.getFilesDir(), SOUND_PATH);
        if (!new File(directory, name).isFile()) {
            return null;
        }
        return new Uri.Builder().scheme("content")
                .authority(context.getPackageName() + ".cranpose.share")
                .appendPath(SOUND_PATH).appendPath(name).build();
    }

    private static boolean soundName(String name) {
        return name != null && name.matches("cranpose_[a-f0-9]{64}\\.wav");
    }

    private static boolean isSound(Uri uri) {
        return uri.getPathSegments().size() == 2
                && SOUND_PATH.equals(uri.getPathSegments().get(0))
                && soundName(uri.getLastPathSegment());
    }

    private File resolve(Uri uri) throws FileNotFoundException {
        Context context = getContext();
        String name = uri.getLastPathSegment();
        if (context == null || name == null || name.contains("/") || name.contains("..")) {
            throw new FileNotFoundException(String.valueOf(uri));
        }
        File directory;
        if (isSound(uri)) {
            directory = new File(context.getFilesDir(), SOUND_PATH);
        } else if (uri.getPathSegments().size() == 1) {
            directory = new File(context.getCacheDir(), SHARE_DIR);
        } else {
            throw new FileNotFoundException(String.valueOf(uri));
        }
        File file = new File(directory, name);
        if (!file.isFile()) {
            throw new FileNotFoundException(String.valueOf(uri));
        }
        return file;
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) {
            throw new FileNotFoundException("read-only provider");
        }
        return ParcelFileDescriptor.open(resolve(uri), ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection,
            String[] selectionArgs, String sortOrder) {
        File file;
        try {
            file = resolve(uri);
        } catch (FileNotFoundException missing) {
            return null;
        }
        if (projection == null) {
            projection = new String[] {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
        }
        MatrixCursor cursor = new MatrixCursor(projection, 1);
        Object[] row = new Object[projection.length];
        for (int i = 0; i < projection.length; i++) {
            if (OpenableColumns.DISPLAY_NAME.equals(projection[i])) {
                row[i] = file.getName();
            } else if (OpenableColumns.SIZE.equals(projection[i])) {
                row[i] = file.length();
            }
        }
        cursor.addRow(row);
        return cursor;
    }

    @Override
    public String getType(Uri uri) {
        return isSound(uri) ? "audio/wav" : "application/octet-stream";
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        return null;
    }

    @Override
    public int delete(Uri uri, String selection, String[] selectionArgs) {
        return 0;
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection, String[] selectionArgs) {
        return 0;
    }
}
