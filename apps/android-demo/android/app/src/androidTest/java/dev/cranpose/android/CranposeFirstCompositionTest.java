package dev.cranpose.android;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import androidx.test.ext.junit.runners.AndroidJUnit4;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/** The order in which the native loop hears the activity's calls around its first composition. */
@RunWith(AndroidJUnit4.class)
public final class CranposeFirstCompositionTest {
    private final ArrayDeque<Runnable> posted = new ArrayDeque<>();
    private final CranposeFirstComposition composition = new CranposeFirstComposition(posted::add);
    private final List<String> heard = new ArrayList<>();

    @Before
    public void expectWindow() {
        composition.expectWindow(1080, 2143);
    }

    private void runPosted() {
        for (Runnable call = posted.poll(); call != null; call = posted.poll()) {
            call.run();
        }
    }

    private boolean holdBack(String name) {
        return composition.holdBack(() -> heard.add(name));
    }

    private void assertHeard(String... names) {
        assertEquals(Arrays.asList(names), heard);
    }

    @Test
    public void callsWaitForTheCompositionAndRunOnceInTheirOrder() {
        assertEquals(1080L << 32 | 2143, composition.begin());
        assertTrue(holdBack("queue"));
        assertTrue(holdBack("created"));
        assertTrue(holdBack("changed"));
        runPosted();
        assertHeard();
        composition.end();
        assertHeard();
        runPosted();
        assertHeard("queue", "created", "changed");
        assertFalse(holdBack("redraw"));
        runPosted();
        assertHeard("queue", "created", "changed", "redraw");
    }

    @Test
    public void aCallThatTakesTheWindowAwayComesAfterThoseThatGaveIt() {
        composition.begin();
        holdBack("queue");
        holdBack("created");
        // The composition still runs: the pause waits for the loop itself.
        composition.awaitLoop(() -> heard.add("pause"));
        composition.awaitLoop(() -> heard.add("destroyed"));
        assertHeard("queue", "created", "pause", "destroyed");
        composition.end();
        runPosted();
        assertHeard("queue", "created", "pause", "destroyed");
    }

    @Test
    public void aCallBetweenTheEndAndTheReleaseComesAfterThoseHeldBack() {
        composition.begin();
        holdBack("created");
        composition.end();
        assertFalse(holdBack("changed"));
        assertHeard("created", "changed");
        runPosted();
        assertHeard("created", "changed");
    }

    @Test
    public void noCompositionBeginsWhileACallWaitsForTheLoop() {
        composition.holdBack(() -> assertEquals(CranposeFirstComposition.LOOP_AWAITED,
                composition.begin()));
        composition.awaitLoop(() -> assertEquals(CranposeFirstComposition.LOOP_AWAITED,
                composition.begin()));
        assertTrue(composition.begin() > 0);
        assertTrue(holdBack("created"));
    }

    @Test
    public void aWindowOfUnknownSizeHoldsNothingBack() {
        CranposeFirstComposition unknown = new CranposeFirstComposition(posted::add);
        assertEquals(CranposeFirstComposition.NO_SIZE, unknown.begin());
        assertFalse(unknown.holdBack(() -> heard.add("created")));
        assertHeard("created");
    }
}
