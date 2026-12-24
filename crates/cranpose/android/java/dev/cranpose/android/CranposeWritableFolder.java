package dev.cranpose.android;

import android.content.Context;
import android.content.UriPermission;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;

/** A folder that the person granted for writing, as a flat store of named
 * files. The Rust module {@code android::writable_folder} of
 * {@code cranpose-services} calls it over JNI, from its worker threads. */
final class CranposeWritableFolder {
    /** A fixed-name probe used by {@link #writable}; created and
     * deleted immediately, and ignored by listings. */
    private static final String WRITABLE_PROBE_NAME = ".cranpose-write-probe";

    private CranposeWritableFolder() {}

    /** Writes (overwriting) {@code contents} to a file named {@code name} in the
     * writable tree. Returns 0 on success, 1 on permission failure (read-only),
     * 2 on any other error. Called from the Rust sync worker thread over JNI. */
    static int write(Context context, String treeUriString, String name, byte[] contents) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            Uri parent = DocumentsContract.buildDocumentUriUsingTree(tree, treeDocId);
            String docId = findChild(context, tree, treeDocId, name);
            Uri docUri;
            if (docId != null) {
                docUri = DocumentsContract.buildDocumentUriUsingTree(tree, docId);
            } else {
                docUri = create(context, parent, name);
                if (docUri == null) {
                    return 2;
                }
            }
            try (OutputStream output = context.getContentResolver().openOutputStream(docUri, "wt")) {
                if (output == null) {
                    return 2;
                }
                output.write(contents);
            }
            return 0;
        } catch (SecurityException error) {
            return 1;
        } catch (Exception error) {
            return 2;
        }
    }

    /** Lists immediate child files (directories excluded) as
     * {@code name\tsize\tmodified} rows, newline-joined. Returns {@code null}
     * only on a hard read failure (an empty folder is ""). */
    static String list(Context context, String treeUriString) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(tree, treeDocId);
            Cursor cursor = CranposeDocuments.queryChildren(context, childrenUri);
            if (cursor == null) {
                return null;
            }
            StringBuilder out = new StringBuilder();
            try {
                while (cursor.moveToNext()) {
                    String name = cursor.getString(1);
                    String mime = cursor.getString(2);
                    if (name == null || DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                        continue;
                    }
                    if (out.length() > 0) {
                        out.append('\n');
                    }
                    out.append(CranposeDocuments.sanitize(name))
                            .append('\t').append(cursor.isNull(3) ? "" : Long.toString(cursor.getLong(3)))
                            .append('\t').append(cursor.isNull(4) ? "" : Long.toString(cursor.getLong(4)));
                }
            } finally {
                cursor.close();
            }
            return out.toString();
        } catch (Exception error) {
            return null;
        }
    }

    /** Opens a child of the writable tree for reading and returns a detached
     * descriptor, or -1 when the file is absent or unreadable. Called from the
     * Rust worker thread over JNI so a large file streams instead of being
     * buffered. */
    static int openRead(Context context, String treeUriString, String name) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String docId = findChild(context, tree, DocumentsContract.getTreeDocumentId(tree), name);
            if (docId == null) {
                return -1;
            }
            Uri docUri = DocumentsContract.buildDocumentUriUsingTree(tree, docId);
            ParcelFileDescriptor descriptor =
                    context.getContentResolver().openFileDescriptor(docUri, "r");
            return descriptor == null ? -1 : descriptor.detachFd();
        } catch (Exception error) {
            return -1;
        }
    }

    /** Creates (or truncates) a child of the writable tree and returns a
     * detached write descriptor, or -1 on failure. Callers stage under a
     * temporary name and commit with {@link #commit}. */
    static int openWrite(Context context, String treeUriString, String name) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            Uri parent = DocumentsContract.buildDocumentUriUsingTree(tree, treeDocId);
            String docId = findChild(context, tree, treeDocId, name);
            Uri docUri = docId != null
                    ? DocumentsContract.buildDocumentUriUsingTree(tree, docId)
                    : create(context, parent, name);
            if (docUri == null) {
                return -1;
            }
            ParcelFileDescriptor descriptor =
                    context.getContentResolver().openFileDescriptor(docUri, "rwt");
            return descriptor == null ? -1 : descriptor.detachFd();
        } catch (Exception error) {
            return -1;
        }
    }

    /** Replaces {@code finalName} with the staged {@code stagingName}. Returns 0
     * on success, 1 when the tree is read-only, 2 otherwise. */
    static int commit(Context context, String treeUriString, String stagingName, String finalName) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            String stagingId = findChild(context, tree, treeDocId, stagingName);
            if (stagingId == null) {
                return 2;
            }
            String existingId = findChild(context, tree, treeDocId, finalName);
            if (existingId != null) {
                DocumentsContract.deleteDocument(context.getContentResolver(),
                        DocumentsContract.buildDocumentUriUsingTree(tree, existingId));
            }
            Uri staged = DocumentsContract.buildDocumentUriUsingTree(tree, stagingId);
            return DocumentsContract.renameDocument(context.getContentResolver(), staged, finalName) == null
                    ? 2
                    : 0;
        } catch (SecurityException error) {
            return 1;
        } catch (Exception error) {
            return 2;
        }
    }

    /** Reads the file {@code name} as bytes, or {@code null} if absent/unreadable. */
    static byte[] read(Context context, String treeUriString, String name) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            String docId = findChild(context, tree, treeDocId, name);
            if (docId == null) {
                return null;
            }
            Uri docUri = DocumentsContract.buildDocumentUriUsingTree(tree, docId);
            try (InputStream input = context.getContentResolver().openInputStream(docUri)) {
                if (input == null) {
                    return null;
                }
                ByteArrayOutputStream buffer = new ByteArrayOutputStream();
                byte[] chunk = new byte[8192];
                int read;
                while ((read = input.read(chunk)) >= 0) {
                    buffer.write(chunk, 0, read);
                }
                return buffer.toByteArray();
            }
        } catch (Exception error) {
            return null;
        }
    }

    /** Deletes the file {@code name}. Returns 0 on success (or already gone), 2 otherwise. */
    static int remove(Context context, String treeUriString, String name) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            String docId = findChild(context, tree, treeDocId, name);
            if (docId == null) {
                return 0;
            }
            Uri docUri = DocumentsContract.buildDocumentUriUsingTree(tree, docId);
            return DocumentsContract.deleteDocument(context.getContentResolver(), docUri) ? 0 : 2;
        } catch (Exception error) {
            return 2;
        }
    }

    /** Whether the tree is writable now: a persisted write grant exists AND a
     * probe document can be created and deleted (catching a read-only backing
     * store such as a read-only WebDAV mount). */
    static boolean writable(Context context, String treeUriString) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            Uri parent = DocumentsContract.buildDocumentUriUsingTree(tree, treeDocId);
            // Ground truth: actually create (then delete) a probe document. We do
            // NOT pre-gate on UriPermission.isWritePermission(): some third-party
            // document providers (rclone / WebDAV via RoundSync) grant working
            // write access while the persisted permission reads back WITHOUT the
            // write flag, which produced false "read-only" results on folders the
            // user can demonstrably write to. create rides out a
            // cold/slow network provider; a genuinely read-only folder throws
            // SecurityException and returns null promptly.
            String existing = findChild(context, tree, treeDocId, WRITABLE_PROBE_NAME);
            if (existing != null) {
                DocumentsContract.deleteDocument(
                        context.getContentResolver(),
                        DocumentsContract.buildDocumentUriUsingTree(tree, existing));
            }
            Uri probe = create(context, parent, WRITABLE_PROBE_NAME);
            if (probe == null) {
                return false;
            }
            DocumentsContract.deleteDocument(context.getContentResolver(), probe);
            return true;
        } catch (Exception error) {
            return false;
        }
    }

    /** Whether the app still holds the persisted grant on the tree. Only the
     * read flag counts: rclone through RoundSync writes to trees whose grant
     * reads back without the write flag. Called from the Rust worker thread
     * after a folder call fails, to tell a lost grant from other failures. */
    static boolean accessible(Context context, String treeUriString) {
        Uri tree = Uri.parse(treeUriString);
        for (UriPermission permission : context.getContentResolver().getPersistedUriPermissions()) {
            if (permission.isReadPermission() && tree.equals(permission.getUri())) {
                return true;
            }
        }
        return false;
    }

    /** Creates a document, retrying a slow/flaky network provider (a WebDAV /
     * cloud share mounted through RoundSync can transiently return {@code null}
     * or throw before it settles, just like a folder listing). Returns the new
     * document URI, or {@code null} if it never succeeded. A
     * {@link SecurityException} means the tree is genuinely read-only, so we stop
     * immediately rather than retry. */
    private static Uri create(Context context, Uri parent, String name) {
        for (int attempt = 1; ; attempt++) {
            try {
                Uri doc = DocumentsContract.createDocument(
                        context.getContentResolver(), parent, "application/octet-stream", name);
                if (doc != null) {
                    return doc;
                }
            } catch (SecurityException readOnly) {
                return null;
            } catch (Exception transientError) {
                // Slow/flaky provider — fall through and retry.
            }
            if (attempt >= CranposeDocuments.FOLDER_QUERY_ATTEMPTS
                    || !CranposeDocuments.sleepQuietly((long) CranposeDocuments.FOLDER_QUERY_RETRY_MS * attempt)) {
                return null;
            }
        }
    }

    /** Finds the document id of a direct child by display name, or {@code null}. */
    private static String findChild(Context context, Uri treeUri, String treeDocId, String name) {
        Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, treeDocId);
        Cursor cursor = CranposeDocuments.queryChildren(context, childrenUri);
        if (cursor == null) {
            return null;
        }
        try {
            while (cursor.moveToNext()) {
                if (name.equals(cursor.getString(1))) {
                    return cursor.getString(0);
                }
            }
        } finally {
            cursor.close();
        }
        return null;
    }
}
