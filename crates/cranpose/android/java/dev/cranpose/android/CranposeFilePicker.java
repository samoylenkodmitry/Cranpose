package dev.cranpose.android;

import android.app.Activity;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import java.util.ArrayList;
import java.util.List;

/** The system's choosers for files, folders and save destinations. The Rust
 * module {@code android::file_picker} of {@code cranpose-services} calls it
 * over JNI and registers its native methods at the first call. */
final class CranposeFilePicker {
    private static final int FLAG_FOLDER = 1;
    private static final int FLAG_WRITABLE = 4;
    private static final int FLAG_SAVE = 8;
    private static final int FLAG_MULTIPLE = 16;

    private CranposeFilePicker() {}

    /** The chosen documents. {@code entries} is newline-separated
     * {@code uri\tname\tmime\tsize\tmodified} rows, one for each. */
    private static native void nativeOnFilePicked(
            long token, String entries, boolean cancelled, String error);

    /** A folder was granted, or the request was cancelled or failed.
     * {@code uri} is the tree URI. */
    private static native void nativeOnFolderPicked(
            long token, String uri, boolean cancelled, String error);

    /** A save destination was created, or the request was cancelled or failed.
     * {@code uri} is the new document's URI, which the caller streams into. */
    private static native void nativeOnDocumentCreated(
            long token, String uri, boolean cancelled, String error);

    /** Opens the document picker for a single file. {@code mimeTypes} is a
     * newline-separated filter list, empty for any type. Called from Rust over
     * JNI. */
    static void pickFile(CranposeActivity activity, long token, String mimeTypes) {
        activity.cranposePickToken = token;
        launch(activity, openDocumentIntent(mimeTypes), token, 0);
    }

    /** Opens the document picker for several files at once. Called from Rust
     * over JNI. */
    static void pickFiles(CranposeActivity activity, long token, String mimeTypes) {
        activity.cranposePickToken = token;
        Intent intent = openDocumentIntent(mimeTypes);
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        launch(activity, intent, token, FLAG_MULTIPLE);
    }

    private static Intent openDocumentIntent(String mimeTypes) {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        String[] types = splitRows(mimeTypes);
        if (types.length == 1) {
            intent.setType(types[0]);
        } else if (types.length > 1) {
            intent.setType("*/*");
            intent.putExtra(Intent.EXTRA_MIME_TYPES, types);
        } else {
            intent.setType("*/*");
        }
        return intent;
    }

    private static String[] splitRows(String rows) {
        if (rows == null || rows.isEmpty()) {
            return new String[0];
        }
        return rows.split("\n");
    }

    /** Opens the document tree picker for a folder. The granted tree URI comes
     * back through {@link #nativeOnFolderPicked}; enumeration is a separate
     * request. Called from Rust over JNI. */
    static void pickFolder(CranposeActivity activity, long token) {
        activity.cranposePickToken = token;
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        launch(activity, intent, token, FLAG_FOLDER);
    }

    /** Opens the document tree picker for a <em>writable</em> folder, taking a
     * persistent read/write grant. The chosen tree URI comes back through
     * {@link #nativeOnFolderPicked}. Called from Rust over JNI. */
    static void pickWritableFolder(CranposeActivity activity, long token) {
        activity.cranposePickToken = token;
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        launch(activity, intent, token, FLAG_WRITABLE);
    }

    /** Presents ACTION_CREATE_DOCUMENT so the user names a destination. The new
     * document's URI comes back through {@link #nativeOnDocumentCreated}; the
     * caller then streams into it with {@link CranposeDocuments#openWrite}. Called
     * from Rust over JNI. */
    static void createDocument(CranposeActivity activity, final long token, final String fileName,
            final String mimeType) {
        activity.runOnUiThread(() -> {
            activity.cranposePickToken = token;
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType(mimeType == null || mimeType.isEmpty()
                    ? "application/octet-stream"
                    : mimeType);
            intent.putExtra(Intent.EXTRA_TITLE, fileName);
            launch(activity, intent, token, FLAG_SAVE);
        });
    }

    @SuppressWarnings("deprecation")
    private static void launch(CranposeActivity activity, Intent intent, long token, int flags) {
        try {
            activity.startActivityForResult(intent, CranposeActivity.REQUEST_BASE | flags);
        } catch (Exception error) {
            answer(token, flags, null, error.toString());
        }
    }

    /** Hands an answer to the request {@code token}. An activity that the
     * system made again while the chooser covered it has no request: its token
     * is 0, and no native method may be there yet. What the person chose waits
     * in the inbox of {@link CranposeActivity#nativeRecordResumablePick} then. */
    private static void answer(long token, int flags, String chosen, String error) {
        if (token == 0) {
            return;
        }
        final boolean cancelled = chosen == null && error == null;
        if ((flags & (FLAG_FOLDER | FLAG_WRITABLE)) != 0) {
            nativeOnFolderPicked(token, chosen, cancelled, error);
        } else if ((flags & FLAG_SAVE) != 0) {
            nativeOnDocumentCreated(token, chosen, cancelled, error);
        } else {
            nativeOnFilePicked(token, chosen, cancelled, error);
        }
    }

    /** The answer of a chooser that this class started, with the request flags
     * in the low bits of {@code requestCode}. */
    static void onActivityResult(
            CranposeActivity activity, int requestCode, int resultCode, Intent data) {
        final long token = activity.cranposePickToken;
        final int flags = requestCode & 0x0000FFFF;
        final Uri primary = resultCode == Activity.RESULT_OK && data != null ? data.getData() : null;

        if ((flags & FLAG_SAVE) != 0) {
            answer(token, flags, primary == null ? null : primary.toString(), null);
            return;
        }
        if ((flags & (FLAG_FOLDER | FLAG_WRITABLE)) != 0) {
            if (primary == null) {
                answer(token, flags, null, null);
                return;
            }
            try {
                keepGrant(activity, primary, flags);
            } catch (Exception error) {
                answer(token, flags, null, error.toString());
                return;
            }
            CranposeActivity.nativeRecordResumablePick(flags, primary.toString());
            answer(token, flags, primary.toString(), null);
            return;
        }

        final List<Uri> documents = pickedDocuments(data, primary);
        if (documents.isEmpty()) {
            answer(token, flags, null, null);
            return;
        }
        // Describing documents only reads provider metadata, but a slow provider
        // can still take a moment, so never do it on the UI thread.
        new Thread(() -> {
            try {
                String entries = describeDocuments(activity, documents);
                CranposeActivity.nativeRecordResumablePick(flags, entries);
                answer(token, flags, entries, null);
            } catch (Exception error) {
                answer(token, flags, null, error.toString());
            }
        }, "cranpose-file-picker").start();
    }

    /** Keeps the grant on a folder past the end of this process. A folder to
     * write needs it; a folder to read is of use without it. */
    private static void keepGrant(Context context, Uri tree, int flags) {
        if ((flags & FLAG_WRITABLE) != 0) {
            context.getContentResolver().takePersistableUriPermission(tree,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            return;
        }
        CranposeDocuments.keepReadGrant(context, tree);
    }

    /** Every document the user chose: the {@code ClipData} items of a
     * multi-selection, or the single {@code getData()} URI. */
    private static List<Uri> pickedDocuments(Intent data, Uri primary) {
        List<Uri> documents = new ArrayList<>();
        ClipData clip = data == null ? null : data.getClipData();
        if (clip != null) {
            for (int index = 0; index < clip.getItemCount(); index++) {
                Uri uri = clip.getItemAt(index).getUri();
                if (uri != null) {
                    documents.add(uri);
                }
            }
        }
        if (documents.isEmpty() && primary != null) {
            documents.add(primary);
        }
        return documents;
    }

    private static String describeDocuments(Context context, List<Uri> documents) {
        StringBuilder out = new StringBuilder();
        for (Uri uri : documents) {
            CranposeDocuments.keepReadGrant(context, uri);
            if (out.length() > 0) {
                out.append('\n');
            }
            String info = CranposeDocuments.info(context, uri.toString());
            out.append(uri.toString()).append('\t')
                    .append(info == null
                            ? CranposeDocuments.displayName(context, uri, "file") + "\t\t\t"
                            : info);
        }
        return out.toString();
    }
}
