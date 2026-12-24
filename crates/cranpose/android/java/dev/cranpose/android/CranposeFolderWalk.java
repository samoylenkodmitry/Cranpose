package dev.cranpose.android;

import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.provider.DocumentsContract;

/** A walk through all files of a granted folder, which reports them in batches
 * as it finds them, so the first files of a large folder on a slow share show
 * while the rest arrive. The Rust module {@code android::folder_walk} of
 * {@code cranpose-services} calls it over JNI and registers its native methods
 * at the first call. */
final class CranposeFolderWalk {
    /** Number of files to accumulate before a batch goes to Rust. */
    private static final int FOLDER_BATCH_SIZE = 32;

    private CranposeFolderWalk() {}

    /** A batch of the files that a walk through a folder found. Returns
     * {@code false} once the consumer has gone away, so the walk can stop. */
    private static native boolean nativeOnFolderEntries(long token, String entries);

    /** The walk through a folder finished, with an optional error. */
    private static native void nativeOnFolderFinished(long token, String error);

    /** Streams every file under an already-granted tree URI. Called from Rust
     * over JNI once the application collects the folder's files. */
    static void stream(Context context, long token, String uriString) {
        final Uri uri = Uri.parse(uriString);
        new Thread(() -> {
            String error = null;
            try {
                streamTree(context, uri, token);
            } catch (Exception failure) {
                error = failure.toString();
            }
            nativeOnFolderFinished(token, error);
        }, "cranpose-folder-stream").start();
    }

    /** Walks {@code treeUri} depth-first, flushing files to Rust in batches as
     * they are found. Stops early if the consumer drops the stream. */
    private static void streamTree(Context context, Uri treeUri, long token) {
        CranposeDocuments.keepReadGrant(context, treeUri);
        Batch batch = new Batch(token);
        collectTree(context, treeUri, CranposeDocuments.folderId(context, treeUri), batch);
        batch.flush();
    }

    /** Returns {@code false} once the consumer has gone away, so recursion can
     * unwind without finishing the walk. */
    private static boolean collectTree(Context context, Uri treeUri, String documentId, Batch batch) {
        if (batch.stopped()) {
            return false;
        }
        Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, documentId);
        // Provider failures must reach the collector; an unreadable listing
        // does not mean that the folder is empty.
        Cursor cursor = CranposeDocuments.queryChildren(context, childrenUri);
        if (cursor == null) {
            return !batch.stopped();
        }
        try {
            while (cursor.moveToNext()) {
                if (batch.stopped()) {
                    return false;
                }
                String childId = cursor.getString(0);
                String mime = cursor.getString(2);
                if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                    if (!collectTree(context, treeUri, childId, batch)) {
                        return false;
                    }
                } else {
                    Uri childUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, childId);
                    batch.add(childUri, cursor);
                }
            }
        } finally {
            cursor.close();
        }
        return !batch.stopped();
    }

    /** Accumulates {@code uri\tname} rows and flushes them to Rust every
     * {@link #FOLDER_BATCH_SIZE} files, recording when the consumer stops. */
    private static final class Batch {
        private final long token;
        private final StringBuilder rows = new StringBuilder();
        private int count;
        private boolean stopped;

        Batch(long token) {
            this.token = token;
        }

        void add(Uri uri, Cursor cursor) {
            if (stopped) {
                return;
            }
            CranposeDocuments.appendRow(rows, uri, cursor);
            count++;
            if (count >= FOLDER_BATCH_SIZE) {
                flush();
            }
        }

        void flush() {
            if (stopped || rows.length() == 0) {
                return;
            }
            boolean keepGoing = nativeOnFolderEntries(token, rows.toString());
            rows.setLength(0);
            count = 0;
            if (!keepGoing) {
                stopped = true;
            }
        }

        boolean stopped() {
            return stopped;
        }
    }
}
