// ScreenWatch: starts an Android app once and prints what the screen showed and
// when the app presented, so first_content.py finds the app's first present
// with content. It runs beside no measured start: SurfaceFlinger draws the
// screen a second time for it.
//
// Usage: app_process / ScreenWatch
//        app_process / ScreenWatch LAYER_PATTERN SECONDS START...
// Without arguments it says whether it can watch this device's screen.
// Otherwise it runs `am start -W START...` without an opening animation, which
// would show the launcher around the app, and watches for SECONDS or until its
// output is closed. LAYER_PATTERN is a regular expression that the whole name
// of the app's buffer layer matches, as in perf_window.sh.
//
// Lines on standard output, times in nanoseconds of CLOCK_MONOTONIC, on which
// SurfaceFlinger dates presents:
//   ready                  the screen is mirrored
//   start TIME             right before the start command
//   picture TIME RANGE HASH
//                          a picture of the screen without the system's bars:
//                          its composition, the widest range of a channel over
//                          its pixels, and a hash of them
//   present TIME           a present of the app's layer
//   uncovered TIME         Android's starting window was gone by then
//   polled TIME REFRESH    every present up to TIME is printed; the display's
//                          refresh period
//
// Build: build.sh

import android.graphics.PixelFormat;
import android.graphics.Point;
import android.graphics.Rect;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Process;
import android.view.Surface;
import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public final class ScreenWatch {
    // The picture's scale, and the share of its height at the top and at the
    // bottom that can hold the system's own bars.
    private static final int SCALE = 20;
    private static final int BARS = 20;
    private static final int HELD_IMAGES = 32;
    private static final long POLL_MS = 100;

    public static void main(String[] args) throws Exception {
        Matcher size = Pattern.compile("(\\d+)x(\\d+)\\s*$").matcher(shell("wm", "size").trim());
        if (!size.find()) {
            throw new IOException("the screen has no size");
        }
        BlockingQueue<Image> taken = mirror(new Point(Integer.parseInt(size.group(1)), Integer.parseInt(size.group(2))));
        System.out.println("ready");
        if (args.length > 0) {
            List<String> start = Arrays.asList(args).subList(2, args.length);
            watch(taken, args[0], (long) (Double.parseDouble(args[1]) * 1e9), start);
        }
        System.out.flush();
        // Its display goes with the process.
        Runtime.getRuntime().halt(0);
    }

    // The pictures of a display that shows the whole screen, as a screen
    // recorder makes it. SurfaceFlinger draws it whenever it draws the screen
    // and replaces a picture that nobody took by the next one, so a thread
    // takes them that does nothing else.
    private static BlockingQueue<Image> mirror(Point screen) throws Exception {
        ImageReader reader = ImageReader.newInstance(
                screen.x / SCALE, screen.y / SCALE, PixelFormat.RGBA_8888, HELD_IMAGES);
        BlockingQueue<Image> taken = new LinkedBlockingQueue<>();
        HandlerThread taker = new HandlerThread("taker", Process.THREAD_PRIORITY_URGENT_DISPLAY);
        taker.start();
        reader.setOnImageAvailableListener(source -> {
            Image image = source.acquireNextImage();
            if (image != null) {
                taken.add(image);
            }
        }, new Handler(taker.getLooper()));
        Class<?> control = Class.forName("android.view.SurfaceControl");
        IBinder display = (IBinder) control.getMethod("createDisplay", String.class, boolean.class)
                .invoke(null, "ScreenWatch", false);
        control.getMethod("openTransaction").invoke(null);
        control.getMethod("setDisplaySurface", IBinder.class, Surface.class)
                .invoke(null, display, reader.getSurface());
        control.getMethod("setDisplayProjection", IBinder.class, int.class, Rect.class, Rect.class)
                .invoke(null, display, 0, new Rect(0, 0, screen.x, screen.y),
                        new Rect(0, 0, reader.getWidth(), reader.getHeight()));
        control.getMethod("setDisplayLayerStack", IBinder.class, int.class).invoke(null, display, 0);
        control.getMethod("closeTransaction").invoke(null);
        return taken;
    }

    private static void watch(BlockingQueue<Image> taken, String layerPattern, long span, List<String> start)
            throws Exception {
        List<String> command = new ArrayList<>(Arrays.asList("am", "start", "-W", "--activity-no-animation"));
        command.addAll(start);
        String activity = start.get(start.indexOf("-n") + 1);
        Presents presents = new Presents(layerPattern, "Splash Screen " + activity.split("/")[0]);
        long started = System.nanoTime();
        System.out.println("start " + started);
        java.lang.Process launch = new ProcessBuilder(command).redirectErrorStream(true).start();
        Thread poller = new Thread(presents, "poller");
        poller.start();
        while (System.nanoTime() < started + span && poller.isAlive() && !System.out.checkError()) {
            Image image = taken.poll(POLL_MS, TimeUnit.MILLISECONDS);
            if (image != null) {
                System.out.println(describe(image));
                image.close();
            }
        }
        launch.destroy();
    }

    private static String describe(Image image) {
        int width = image.getWidth(), height = image.getHeight(), bar = height / BARS;
        ByteBuffer pixels = image.getPlanes()[0].getBuffer();
        byte[] row = new byte[width * 4];
        int[] low = {255, 255, 255}, high = {0, 0, 0};
        int hash = 0;
        for (int y = bar; y < height - bar; y++) {
            pixels.position(y * image.getPlanes()[0].getRowStride());
            pixels.get(row);
            hash = 31 * hash + Arrays.hashCode(row);
            for (int at = 0; at < row.length; at++) {
                if (at % 4 < 3) {
                    low[at % 4] = Math.min(low[at % 4], row[at] & 255);
                    high[at % 4] = Math.max(high[at % 4], row[at] & 255);
                }
            }
        }
        int range = Math.max(high[0] - low[0], Math.max(high[1] - low[1], high[2] - low[2]));
        return "picture " + image.getTimestamp() + " " + range + " " + Integer.toHexString(hash);
    }

    // Asks SurfaceFlinger for the presents of the app's layer, and up to the
    // moment Android's starting window is gone, for its layers.
    private static final class Presents implements Runnable {
        private final Pattern layerPattern;
        private final String splash;
        private String layer;
        private boolean covered = true;
        private long newest;

        Presents(String layerPattern, String splash) {
            this.layerPattern = Pattern.compile(layerPattern);
            this.splash = splash;
        }

        @Override
        public void run() {
            try {
                while (true) {
                    if (layer == null || covered) {
                        findLayer();
                    }
                    if (layer != null) {
                        read();
                    }
                    Thread.sleep(POLL_MS);
                }
            } catch (IOException | InterruptedException failure) {
                System.out.println("failed " + failure);
            }
        }

        private void findLayer() throws IOException {
            long asked = System.nanoTime();
            covered = false;
            // Newer Android lists each layer as `RequestedLayerState{name parentId=...}`.
            for (String line : shell("dumpsys", "SurfaceFlinger", "--list").split("\n")) {
                String name = line.trim().replaceFirst("^RequestedLayerState[{]", "").replaceFirst(" parentId=.*", "");
                if (layer == null && layerPattern.matcher(name).matches()) {
                    layer = name;
                }
                covered |= name.startsWith(splash);
            }
            if (layer != null && !covered) {
                System.out.println("uncovered " + asked);
            }
        }

        private void read() throws IOException {
            long asked = System.nanoTime();
            String[] lines = shell("dumpsys", "SurfaceFlinger", "--latency", layer).split("\n");
            for (String line : lines) {
                String[] fields = line.trim().split("\\s+");
                long present = fields.length == 3 ? Long.parseLong(fields[1]) : 0;
                if (present > newest && present != Long.MAX_VALUE) {
                    System.out.println("present " + present);
                    newest = present;
                }
            }
            System.out.println("polled " + asked + " " + lines[0].trim());
        }
    }

    private static String shell(String... command) throws IOException {
        java.lang.Process process = new ProcessBuilder(command).start();
        StringBuilder output = new StringBuilder();
        try (BufferedReader lines = new BufferedReader(new InputStreamReader(process.getInputStream()))) {
            for (String line = lines.readLine(); line != null; line = lines.readLine()) {
                output.append(line).append('\n');
            }
        }
        return output.toString();
    }
}
