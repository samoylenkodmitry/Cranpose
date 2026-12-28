// An app with a held button asks the X server for the button's state only now
// and then: the event loop waits for each answer between two frames. The app
// still hears of the release.

#![forbid(unsafe_code)]

#[path = "support/display_test.rs"]
mod display_test;
#[cfg(target_os = "linux")]
#[path = "support/x11_probe.rs"]
mod x11_probe;

fn main() {
    display_test::run("a_held_button_does_not_ask_the_server_each_frame", || {
        #[cfg(target_os = "linux")]
        linux::counts_the_questions_of_a_held_press();
    });
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        fmt::Display,
        sync::atomic::{AtomicU32, Ordering},
        thread,
        time::{Duration, Instant},
    };

    use cranpose::{
        AppLauncher, Box as ComposeBox, BoxSpec, Color, LaunchedEffect, Modifier, mutableStateOf,
        remember,
    };
    use x11rb::{
        connection::Connection,
        protocol::{
            record::{self, ConnectionExt as _},
            xproto::{
                BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, MOTION_NOTIFY_EVENT,
                QUERY_POINTER_REQUEST, Window,
            },
            xtest::ConnectionExt as _,
        },
        rust_connection::RustConnection,
    };

    use super::x11_probe::{self, CloseOnDrop, POLL_STEP, TIMEOUT};

    const TITLE: &str = "x11-held-button";
    const QUERY_POINTER_BYTES: usize = 8;
    const FROM_CLIENT: u8 = 1;
    const WATCHED: Duration = Duration::from_millis(1500);
    // The app may ask 20 times a second.
    const QUESTIONS: usize = 40;

    static FRAMES: AtomicU32 = AtomicU32::new(0);
    static CLICKS: AtomicU32 = AtomicU32::new(0);

    fn failed(what: &str) -> impl Fn(&dyn Display) -> String {
        move |error| format!("{what}: {error}")
    }

    fn wait_until(what: &str, holds: impl Fn() -> bool) -> Result<(), String> {
        let deadline = Instant::now() + TIMEOUT;
        while !holds() {
            if Instant::now() >= deadline {
                return Err(format!("timed out: {what}"));
            }
            x11_probe::pause(POLL_STEP);
        }
        Ok(())
    }

    fn fake(conn: &RustConnection, root: Window, event: u8, at: (i16, i16)) -> Result<(), String> {
        let button = u8::from(event != MOTION_NOTIFY_EVENT);
        conn.xtest_fake_input(event, button, x11rb::CURRENT_TIME, root, at.0, at.1, 0)
            .map_err(|e| failed("xtest")(&e))?;
        conn.flush().map_err(|e| failed("flush")(&e))
    }

    // How often the clients of the X server ask for the pointer in `WATCHED`.
    fn pointer_questions(conn: &RustConnection) -> Result<usize, String> {
        let refused = |e: &dyn Display| failed("record")(e);
        let context = conn.generate_id().map_err(|e| refused(&e))?;
        let questions = record::Range {
            core_requests: record::Range8 {
                first: QUERY_POINTER_REQUEST,
                last: QUERY_POINTER_REQUEST,
            },
            ..record::Range::default()
        };
        conn.record_create_context(context, 0, &[record::CS::ALL_CLIENTS.into()], &[questions])
            .map_err(|e| refused(&e))?
            .check()
            .map_err(|e| refused(&e))?;
        let listener = thread::spawn(move || {
            let (listener, ..) = x11_probe::connect_display();
            let recorded = listener
                .record_enable_context(context)
                .map_err(|e| format!("record: {e}"))?;
            let mut bytes = 0;
            for reply in recorded {
                let reply = reply.map_err(|e| format!("record: {e}"))?;
                if reply.category == FROM_CLIENT {
                    bytes += reply.data.len();
                }
            }
            Ok::<_, String>(bytes / QUERY_POINTER_BYTES)
        });
        x11_probe::pause(WATCHED);
        conn.record_disable_context(context)
            .map_err(|e| refused(&e))?;
        conn.flush().map_err(|e| refused(&e))?;
        listener.join().expect("the listener ends")
    }

    fn probe(conn: &RustConnection, root: Window, existing: &[Window]) -> Result<(), String> {
        let window = x11_probe::find_mapped_window(conn, root, existing, TITLE)?;
        let _close_guard = CloseOnDrop::new(conn, window);
        wait_until("no frames", || FRAMES.load(Ordering::Relaxed) > 10)?;
        let middle = conn
            .translate_coordinates(window, root, 120, 100)
            .map_err(|e| failed("translate_coordinates")(&e))?
            .reply()
            .map_err(|e| failed("translate_coordinates")(&e))?;
        let at = (middle.dst_x, middle.dst_y);
        fake(conn, root, MOTION_NOTIFY_EVENT, at)?;
        fake(conn, root, BUTTON_PRESS_EVENT, (0, 0))?;
        x11_probe::pause(Duration::from_millis(300));

        let before = FRAMES.load(Ordering::Relaxed);
        let questions = pointer_questions(conn);
        let frames = FRAMES.load(Ordering::Relaxed) - before;
        fake(conn, root, BUTTON_RELEASE_EVENT, (0, 0))?;
        let questions = questions?;
        println!("{questions} questions in {frames} frames");
        wait_until("the app hears of no release", || {
            CLICKS.load(Ordering::Relaxed) == 1
        })?;
        if questions == 0 {
            return Err("nobody looks for a release that no event tells of".to_owned());
        }
        if questions > QUESTIONS {
            return Err(format!(
                "{questions} questions about the pointer in {frames} frames"
            ));
        }
        Ok(())
    }

    pub(super) fn counts_the_questions_of_a_held_press() {
        let (conn, root, existing) = x11_probe::connect_display();
        let prober = thread::spawn(move || probe(&conn, root, &existing));
        AppLauncher::new()
            .with_title(TITLE)
            .with_size(240, 200)
            .with_developer_inspector(false)
            .try_run(|| {
                let left = remember(|| mutableStateOf(0.0_f32)).with(|state| *state);
                LaunchedEffect((), move |scope| async move {
                    loop {
                        let frame = FRAMES.fetch_add(1, Ordering::Relaxed);
                        scope
                            .with_frame_nanos(|_| left.set((frame % 200) as f32))
                            .await;
                    }
                });
                let pressed = Modifier::empty().fill_max_size().clickable(|_| {
                    CLICKS.fetch_add(1, Ordering::Relaxed);
                });
                ComposeBox(pressed, BoxSpec::default(), move || {
                    ComposeBox(
                        Modifier::empty()
                            .offset(left.value(), 20.0)
                            .size_points(40.0, 40.0)
                            .background(Color(0.2, 0.4, 0.8, 1.0)),
                        BoxSpec::default(),
                        || {},
                    );
                });
            })
            .expect("the app runs on X11");
        let found = prober.join().expect("the probe ends");
        found.unwrap_or_else(|message| panic!("{message}"));
    }
}
