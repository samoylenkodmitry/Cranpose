package dev.cranpose.android;

import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.util.Log;
import java.io.IOException;
import java.util.concurrent.ConcurrentHashMap;

/** The documents behind {@code content://} addresses, read and written through
 * the content resolver. The Rust module {@code android::documents} of
 * {@code cranpose-services} calls it over JNI, from any thread. */
final class CranposeDocuments {
    /** How many times to try listing a folder before skipping it (slow cloud /
     * WebDAV shares fail transiently). */
    static final int FOLDER_QUERY_ATTEMPTS = 4;

    /** Base backoff between folder-listing retries, in ms (grows per attempt). */
    static final int FOLDER_QUERY_RETRY_MS = 250;

    /** How many times to re-query a folder whose cursor reports
     * {@link DocumentsContract#EXTRA_LOADING} before reporting that the provider
     * could not finish its listing. */
    private static final int FOLDER_LOADING_ATTEMPTS = 24;

    /** Delay between {@link DocumentsContract#EXTRA_LOADING} re-queries, in ms
     * ({@link #FOLDER_LOADING_ATTEMPTS} × this ≈ the time budget for one folder
     * to finish loading). */
    private static final int FOLDER_LOADING_POLL_MS = 250;

    private CranposeDocuments() {}

    /**
     * Opens a picked {@code content://} document for reading and returns a
     * detached file descriptor. The Rust caller owns and closes it. Called over
     * JNI when a track is played, so nothing is copied up front.
     */
    static int open(Context context, String uriString) throws IOException {
        ParcelFileDescriptor descriptor =
                context.getContentResolver().openFileDescriptor(Uri.parse(uriString), "r");
        if (descriptor == null) {
            throw new IOException("no descriptor for " + uriString);
        }
        return descriptor.detachFd();
    }

    /**
     * How many bytes the document at {@code uriString} is, or {@code -1} where
     * the provider does not say.
     *
     * <p>The provider's own answer, not the descriptor's: a provider that
     * fetches its bytes over a network hands back a pipe, which cannot be
     * stat-ed, while still listing a size for the document. A decoder that
     * knows the length can seek by it instead of reading to the end to find out
     * where the end is.
     */
    static long length(Context context, String uriString) {
        try (Cursor cursor = context.getContentResolver().query(
                Uri.parse(uriString),
                new String[] {OpenableColumns.SIZE},
                null,
                null,
                null)) {
            if (cursor == null || !cursor.moveToFirst()) {
                return -1;
            }
            int column = cursor.getColumnIndex(OpenableColumns.SIZE);
            if (column < 0 || cursor.isNull(column)) {
                return -1;
            }
            long size = cursor.getLong(column);
            return size > 0 ? size : -1;
        } catch (Exception error) {
            return -1;
        }
    }

    /** The provider's descriptors of the documents being written, by the
     * number of the copy that each Rust writer holds. */
    private static final ConcurrentHashMap<Integer, ParcelFileDescriptor> WRITES =
            new ConcurrentHashMap<>();

    /**
     * Opens a {@code content://} document for writing, truncating it first, and
     * returns a copy of its file descriptor that the Rust caller owns and
     * closes. Used to stream a saved document instead of buffering it.
     *
     * <p>The provider's own descriptor stays here until
     * {@link #finishWrite} closes it. A provider such as the media
     * store records the document's size when that descriptor closes; a detached
     * descriptor never closes, and the document kept the size of its first
     * bytes, or none.
     */
    static int openWrite(Context context, String uriString) throws IOException {
        ParcelFileDescriptor descriptor =
                context.getContentResolver().openFileDescriptor(Uri.parse(uriString), "rwt");
        if (descriptor == null) {
            throw new IOException("no writable descriptor for " + uriString);
        }
        int fd = descriptor.dup().detachFd();
        WRITES.put(fd, descriptor);
        return fd;
    }

    /**
     * Closes the provider's descriptor of the write whose copy is {@code fd},
     * before the Rust caller closes that copy. With {@code error} null the
     * document is complete; otherwise the provider hears why it is not.
     */
    static void finishWrite(int fd, String error) {
        ParcelFileDescriptor descriptor = WRITES.remove(fd);
        if (descriptor == null) {
            return;
        }
        try {
            if (error == null) {
                descriptor.close();
            } else {
                descriptor.closeWithError(error);
            }
        } catch (IOException failure) {
            Log.w("cranpose", "a written document did not close", failure);
        }
    }

    /** Metadata for one document as {@code name\tmime\tsize\tmodified}, or
     * {@code null} when the provider cannot describe it. */
    static String info(Context context, String uriString) {
        Uri uri = Uri.parse(uriString);
        String[] columns = {
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE,
                DocumentsContract.Document.COLUMN_LAST_MODIFIED,
        };
        try (Cursor cursor = context.getContentResolver().query(uri, columns, null, null, null)) {
            if (cursor == null || !cursor.moveToFirst()) {
                return null;
            }
            return sanitize(cursor.isNull(0) ? "" : cursor.getString(0))
                    + '\t' + (cursor.isNull(1) ? "" : cursor.getString(1))
                    + '\t' + (cursor.isNull(2) ? "" : Long.toString(cursor.getLong(2)))
                    + '\t' + (cursor.isNull(3) ? "" : Long.toString(cursor.getLong(3)));
        } catch (Exception error) {
            return null;
        }
    }

    /** Keeps the right to read {@code uri} past the end of this process, where the
     * provider gives it. */
    static void keepReadGrant(Context context, Uri uri) {
        try {
            context.getContentResolver().takePersistableUriPermission(
                    uri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
        } catch (SecurityException ignored) {
            // Some providers only grant access for the current session.
        }
    }

    /** The document id of the folder at {@code folder}: a granted tree, or a
     * folder inside it. {@code getTreeDocumentId} names the tree for both. */
    static String folderId(Context context, Uri folder) {
        return DocumentsContract.isDocumentUri(context, folder)
                ? DocumentsContract.getDocumentId(folder)
                : DocumentsContract.getTreeDocumentId(folder);
    }

    /** Lists the immediate children of a granted tree, or of a folder inside
     * it, as {@code uri\tname\tmime\tsize\tmodified} rows.
     * Directories carry the {@code vnd.android.document/directory} MIME type so
     * the caller can tell them apart. Returns {@code null} on a read failure.
     * Called from Rust over JNI. */
    static String children(Context context, String folderUriString) {
        try {
            Uri folder = Uri.parse(folderUriString);
            Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(
                    folder, folderId(context, folder));
            Cursor cursor = queryChildren(context, childrenUri);
            if (cursor == null) {
                return null;
            }
            StringBuilder out = new StringBuilder();
            try {
                while (cursor.moveToNext()) {
                    Uri childUri =
                            DocumentsContract.buildDocumentUriUsingTree(folder, cursor.getString(0));
                    appendRow(out, childUri, cursor);
                }
            } finally {
                cursor.close();
            }
            return out.toString();
        } catch (Exception error) {
            return null;
        }
    }

    /** Lists a folder's children, retrying transient provider failures (a slow
     * cloud/WebDAV share throws intermittently). A persistent failure is
     * reported to the collector. Interruption returns {@code null}. */
    static Cursor queryChildren(Context context, Uri childrenUri) {
        String[] columns = {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE,
                DocumentsContract.Document.COLUMN_LAST_MODIFIED,
        };
        int errorAttempt = 0;
        int loadingAttempt = 0;
        while (true) {
            Cursor cursor;
            try {
                cursor = context.getContentResolver().query(childrenUri, columns, null, null, null);
                if (cursor == null) {
                    throw new IllegalStateException("Document provider returned no folder cursor");
                }
            } catch (Exception error) {
                errorAttempt++;
                if (errorAttempt >= FOLDER_QUERY_ATTEMPTS) {
                    throw new IllegalStateException(
                            "Cannot read folder after " + errorAttempt + " attempts: " + childrenUri, error);
                }
                if (!sleepQuietly((long) FOLDER_QUERY_RETRY_MS * errorAttempt)) {
                    return null;
                }
                continue;
            }
            // A slow network document provider (RoundSync/rclone, a mounted WebDAV
            // share) returns an EMPTY cursor immediately with EXTRA_LOADING=true
            // while it fetches the real listing over the wire, then notifies and
            // serves the cached result on the next query. Reading the cursor right
            // now yields zero children, so the folder — even the picked root — looks
            // empty ("adds nothing"). Re-query until it stops loading (or we run out
            // of patience) instead of trusting the placeholder.
            if (isLoading(cursor)) {
                cursor.close();
                if (loadingAttempt >= FOLDER_LOADING_ATTEMPTS) {
                    throw new IllegalStateException("Document provider is still loading the folder: " + childrenUri);
                }
                loadingAttempt++;
                if (!sleepQuietly(FOLDER_LOADING_POLL_MS)) {
                    return null;
                }
                continue;
            }
            return cursor;
        }
    }

    /** True if the provider flagged this cursor as still fetching its results. */
    private static boolean isLoading(Cursor cursor) {
        Bundle extras = cursor.getExtras();
        return extras != null && extras.getBoolean(DocumentsContract.EXTRA_LOADING, false);
    }

    /** Sleeps, returning {@code false} (so callers can bail) if interrupted. */
    static boolean sleepQuietly(long millis) {
        try {
            Thread.sleep(millis);
            return true;
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    /** Appends one {@code uri\tname\tmime\tsize\tmodified} row read from a
     * children cursor positioned on the document. The projection is the one
     * {@link #queryChildren} requests. */
    static void appendRow(StringBuilder out, Uri uri, Cursor cursor) {
        if (out.length() > 0) {
            out.append('\n');
        }
        out.append(uri.toString())
                .append('\t').append(sanitize(cursor.isNull(1) ? "" : cursor.getString(1)))
                .append('\t').append(cursor.isNull(2) ? "" : cursor.getString(2))
                .append('\t').append(cursor.isNull(3) ? "" : Long.toString(cursor.getLong(3)))
                .append('\t').append(cursor.isNull(4) ? "" : Long.toString(cursor.getLong(4)));
    }

    /** The name that the provider shows for a document, else {@code fallback}. */
    static String displayName(Context context, Uri uri, String fallback) {
        try (Cursor cursor = context.getContentResolver().query(uri, null, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (column >= 0) {
                    String name = cursor.getString(column);
                    if (name != null && !name.isEmpty()) {
                        return sanitize(name);
                    }
                }
            }
        } catch (Exception ignored) {
        }
        return fallback;
    }

    /** The transport joins rows with newlines and fields with tabs, so strip
     * those from display names. */
    static String sanitize(String name) {
        if (name == null) {
            return "";
        }
        return name.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ');
    }
}
