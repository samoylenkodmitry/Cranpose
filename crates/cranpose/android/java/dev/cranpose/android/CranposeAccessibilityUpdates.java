package dev.cranpose.android;

import java.util.ArrayDeque;

/**
 * The accessibility updates that the app's thread wrote and the UI thread has
 * yet to read, oldest first. A service's read takes them in at once instead
 * of after the tasks that wait on the UI thread.
 */
final class CranposeAccessibilityUpdates {
    static final class Update {
        final byte[] message;
        final int length;
        /** Whether it holds the whole tree, or the focused control alone. */
        final boolean whole;

        Update(byte[] message, int length, boolean whole) {
            this.message = message;
            this.length = length;
            this.whole = whole;
        }
    }

    private final ArrayDeque<Update> waiting = new ArrayDeque<>();
    /**
     * The array the app writes its updates into, kept from one update to the
     * next while the UI thread is done reading it: a new array for every
     * update was garbage that the Java heap of a foreground process keeps
     * resident.
     */
    private byte[] kept;
    private boolean keptWaits;

    /** An array of at least {@code length} bytes for the next update. */
    synchronized byte[] buffer(int length) {
        if (keptWaits) return new byte[length];
        if (kept == null || kept.length < length) kept = new byte[length + length / 4];
        return kept;
    }

    synchronized void add(byte[] message, int length, boolean whole) {
        if (message == kept) keptWaits = true;
        waiting.add(new Update(message, length, whole));
    }

    /** The oldest update, or null. The caller hands it back to {@link #read}. */
    synchronized Update next() {
        return waiting.poll();
    }

    synchronized void read(Update update) {
        if (update.message == kept) keptWaits = false;
    }
}
