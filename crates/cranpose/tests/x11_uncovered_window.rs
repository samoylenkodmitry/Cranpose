// An X server without a compositor keeps no copy of a window: what another
// window covered is lost until the app presents again. An idle app does so as
// soon as the cover goes, for its first window and for each other one, also
// while a panel still covers a part of the window. The server reports a change
// of the window's visibility only when the last cover goes.

#![forbid(unsafe_code)]

#[path = "support/display_test.rs"]
mod display_test;
#[cfg(target_os = "linux")]
#[path = "support/x11_probe.rs"]
mod x11_probe;

fn main() {
    display_test::run(
        "an_idle_window_shows_its_picture_after_a_cover_goes",
        || {
            #[cfg(target_os = "linux")]
            linux::uncovers_both_windows();
        },
    );
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    use cranpose::{
        AppLauncher, Box as ComposeBox, BoxSpec, Color, Modifier, WindowConfig, WindowModifierExt,
    };
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConnectionExt as _, CreateWindowAux, ImageFormat, Window, WindowClass},
        rust_connection::RustConnection,
    };

    use super::x11_probe::{self, CloseOnDrop, POLL_STEP, TIMEOUT};

    const FIRST: &str = "x11-uncovered-first";
    const SECOND: &str = "x11-uncovered-second";
    const COVER_RED: u32 = 0x00ff_0000;
    const NO_WINDOW_YET: u32 = 0;

    fn pixel(conn: &RustConnection, root: Window, (x, y): (i16, i16)) -> Result<u32, String> {
        let image = conn
            .get_image(ImageFormat::Z_PIXMAP, root, x, y, 1, 1, !0)
            .map_err(|e| format!("get_image: {e}"))?
            .reply()
            .map_err(|e| format!("get_image reply: {e}"))?;
        let bytes = image.data.first_chunk::<4>().ok_or("a pixel of 32 bits")?;
        Ok(u32::from_ne_bytes(*bytes) & 0x00ff_ffff)
    }

    fn wait_for(
        conn: &RustConnection,
        (root, at): (Window, (i16, i16)),
        what: &str,
        wanted: impl Fn(u32) -> bool,
    ) -> Result<u32, String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let shown = pixel(conn, root, at)?;
            if wanted(shown) {
                return Ok(shown);
            }
            if Instant::now() >= deadline {
                return Err(format!("{what}: the screen shows {shown:06x} at {at:?}"));
            }
            x11_probe::pause(POLL_STEP);
        }
    }

    // Puts a red window on the screen at `(x, y)`.
    fn cover(
        conn: &RustConnection,
        root: Window,
        (x, y): (i16, i16),
        (width, height): (u16, u16),
    ) -> Result<Window, String> {
        let failed = |e| format!("the X server refused a cover: {e}");
        let cover = conn.generate_id().map_err(|e| format!("an id: {e}"))?;
        let looks = CreateWindowAux::new()
            .background_pixel(COVER_RED)
            .override_redirect(1);
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            cover,
            root,
            x,
            y,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &looks,
        )
        .map_err(failed)?;
        conn.map_window(cover).map_err(failed)?;
        conn.flush().map_err(failed)?;
        Ok(cover)
    }

    fn cover_and_uncover(conn: &RustConnection, root: Window, app: Window) -> Result<(), String> {
        let failed = |e| format!("the X server refused: {e}");
        let corner = conn
            .translate_coordinates(app, root, 0, 0)
            .map_err(failed)?
            .reply()
            .map_err(|e| format!("translate_coordinates: {e}"))?;
        let (x, y) = (corner.dst_x, corner.dst_y);
        let at = (x + 40, y + 40);
        let picture = wait_for(conn, (root, at), "no picture", |shown| {
            shown != NO_WINDOW_YET
        })?;
        cover(conn, root, (x, y), (10, 10))?;
        // The app presents its last frame of the start and falls idle.
        x11_probe::pause(Duration::from_millis(1000));

        let cover = cover(conn, root, (x + 20, y + 20), (60, 60))?;
        wait_for(conn, (root, at), "no cover", |shown| shown == COVER_RED)?;
        x11_probe::pause(Duration::from_millis(200));
        conn.destroy_window(cover).map_err(failed)?;
        conn.flush().map_err(failed)?;
        wait_for(conn, (root, at), "the cover stayed", |shown| {
            shown == picture
        })?;
        Ok(())
    }

    fn probe(conn: &RustConnection, root: Window, existing: &[Window]) -> Result<(), String> {
        let first = x11_probe::find_mapped_window(conn, root, existing, FIRST)?;
        let _close_guard = CloseOnDrop::new(conn, first);
        let second = x11_probe::find_mapped_window(conn, root, existing, SECOND)?;
        cover_and_uncover(conn, root, first).map_err(|e| format!("first window: {e}"))?;
        cover_and_uncover(conn, root, second).map_err(|e| format!("second window: {e}"))
    }

    pub(super) fn uncovers_both_windows() {
        let (conn, root, existing) = x11_probe::connect_display();
        let (sender, receiver) = mpsc::channel();
        let prober = thread::spawn(move || drop(sender.send(probe(&conn, root, &existing))));
        AppLauncher::new()
            .with_title(FIRST)
            .with_size(240, 200)
            .with_developer_inspector(false)
            .try_run(|| {
                let whole = Modifier::empty().fill_max_size();
                ComposeBox(
                    whole.background(Color(0.2, 0.4, 0.8, 1.0)),
                    BoxSpec::default(),
                    || {
                        let second = WindowConfig::borderless(SECOND, 160.0, 120.0)
                            .with_position(400.0, 320.0);
                        let own = Modifier::empty().window(second).size_points(160.0, 120.0);
                        ComposeBox(own, BoxSpec::default(), || {
                            let whole = Modifier::empty().fill_max_size();
                            ComposeBox(
                                whole.background(Color(0.2, 0.7, 0.3, 1.0)),
                                BoxSpec::default(),
                                || {},
                            );
                        });
                    },
                );
            })
            .expect("the app runs on X11");
        prober.join().expect("the probe ends");
        if let Err(message) = receiver.recv().expect("the probe reports") {
            panic!("{message}");
        }
    }
}
