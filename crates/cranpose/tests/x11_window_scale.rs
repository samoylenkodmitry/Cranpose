// An open window follows the DPI of its desktop: the next frame draws at the
// new scale, and a click lands on what that frame shows. The window keeps its
// size in pixels. GNOME's text scale adds nothing to the DPI, because GNOME
// has put it into the DPI and another desktop does not use it. A text scale
// that the environment names stays.

#![forbid(unsafe_code)]

const TEST_NAME: &str = "an_open_window_follows_the_dpi_of_its_desktop";

#[path = "support/display_test.rs"]
mod display_test;
#[cfg(target_os = "linux")]
#[path = "support/x11_picture.rs"]
mod x11_picture;
#[cfg(target_os = "linux")]
#[path = "support/x11_pointer.rs"]
mod x11_pointer;
#[cfg(target_os = "linux")]
#[path = "support/x11_probe.rs"]
mod x11_probe;

fn main() {
    display_test::run(TEST_NAME, || {
        #[cfg(target_os = "linux")]
        linux::changes_the_dpi_under_a_window();
    });
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::disallowed_methods,
    reason = "the test hands each of its runs its case in the environment"
)]
mod linux {
    use std::{
        env, fs,
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        process::Command,
        sync::atomic::{AtomicU32, Ordering},
        thread,
    };

    use cranpose::{AppLauncher, Box as ComposeBox, BoxSpec, Color, Modifier};
    use x11rb::{
        connection::Connection,
        protocol::xproto::{
            Atom, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, CreateWindowAux,
            MOTION_NOTIFY_EVENT, PropMode, Window, WindowClass,
        },
        rust_connection::RustConnection,
        wrapper::ConnectionExt as _,
    };

    use super::{
        x11_picture::wait_for,
        x11_pointer::{failed, fake, wait_until},
        x11_probe::{self, CloseOnDrop},
    };

    const TITLE: &str = "x11-window-scale";
    // The run that shows the window: the text scale it expects.
    const EXPECTED_TEXT_SCALE: &str = "X11_WINDOW_SCALE_TEXT";
    const SETTINGS_ASKED: &str = "X11_WINDOW_SCALE_ASKED";
    const BLUE: u32 = 0x0000_00ff;
    // The square covers 20 to 60 points on both axes.
    const ON_THE_SQUARE_AT_BOTH_SCALES: (i16, i16) = (50, 50);
    const ON_THE_SQUARE_AT_SCALE_2: (i16, i16) = (100, 100);

    static CLICKS: AtomicU32 = AtomicU32::new(0);
    static TEXT_SCALE: AtomicU32 = AtomicU32::new(0);

    // The settings manager of a desktop, which tells every client its DPI.
    struct DesktopSettings {
        conn: RustConnection,
        window: Window,
        settings: Atom,
    }

    impl DesktopSettings {
        fn start(root: Window) -> Result<Self, String> {
            let (conn, _) = x11rb::connect(None).map_err(|e| failed("connect")(&e))?;
            let window = conn.generate_id().map_err(|e| failed("window id")(&e))?;
            conn.create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                window,
                root,
                -10,
                -10,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new(),
            )
            .map_err(|e| failed("create_window")(&e))?;
            let selection = atom(&conn, b"_XSETTINGS_S0")?;
            conn.set_selection_owner(window, selection, x11rb::CURRENT_TIME)
                .map_err(|e| failed("set_selection_owner")(&e))?;
            let settings = atom(&conn, b"_XSETTINGS_SETTINGS")?;
            Ok(Self {
                conn,
                window,
                settings,
            })
        }

        // One integer setting of the XSETTINGS format, little-endian: a DPI
        // times 1,024.
        fn set_dpi(&self, dpi: u32) -> Result<(), String> {
            const NAME: &[u8; 7] = b"Xft/DPI";
            let mut settings = vec![0, 0, 0, 0];
            settings.extend(dpi.to_le_bytes());
            settings.extend(1u32.to_le_bytes());
            settings.extend([0, 0, 7, 0]);
            settings.extend(NAME);
            settings.push(0);
            settings.extend(dpi.to_le_bytes());
            settings.extend((dpi * 1024).to_le_bytes());
            self.conn
                .change_property8(
                    PropMode::REPLACE,
                    self.window,
                    self.settings,
                    self.settings,
                    &settings,
                )
                .map_err(|e| failed("change_property")(&e))?;
            self.conn.flush().map_err(|e| failed("flush")(&e))
        }
    }

    fn atom(conn: &RustConnection, name: &[u8]) -> Result<Atom, String> {
        conn.intern_atom(false, name)
            .map_err(|e| failed("intern_atom")(&e))?
            .reply()
            .map(|reply| reply.atom)
            .map_err(|e| failed("intern_atom")(&e))
    }

    fn click(conn: &RustConnection, root: Window, at: (i16, i16)) -> Result<(), String> {
        fake(conn, root, MOTION_NOTIFY_EVENT, at)?;
        fake(conn, root, BUTTON_PRESS_EVENT, (0, 0))?;
        fake(conn, root, BUTTON_RELEASE_EVENT, (0, 0))
    }

    fn wait_for_clicks(what: &str, clicks: u32) -> Result<(), String> {
        wait_until(what, || CLICKS.load(Ordering::Relaxed) == clicks)
    }

    fn on_screen(
        conn: &RustConnection,
        root: Window,
        window: Window,
        (x, y): (i16, i16),
    ) -> Result<(i16, i16), String> {
        let place = conn
            .translate_coordinates(window, root, x, y)
            .map_err(|e| failed("translate_coordinates")(&e))?
            .reply()
            .map_err(|e| failed("translate_coordinates")(&e))?;
        Ok((place.dst_x, place.dst_y))
    }

    fn check_text_scale() -> Result<(), String> {
        let asked = env::var_os(SETTINGS_ASKED).ok_or("no path for the settings")?;
        wait_until("nobody reads the desktop's settings", || {
            fs::exists(&asked).is_ok_and(|asked| asked)
        })?;
        x11_probe::pause(std::time::Duration::from_millis(300));
        let expected = env::var(EXPECTED_TEXT_SCALE).map_err(|e| failed("scale")(&e))?;
        let scale = f32::from_bits(TEXT_SCALE.load(Ordering::Relaxed)).to_string();
        if scale == expected {
            Ok(())
        } else {
            Err(format!("text at scale {scale} in place of {expected}"))
        }
    }

    fn probe(
        conn: &RustConnection,
        root: Window,
        existing: &[Window],
        desktop: &DesktopSettings,
    ) -> Result<(), String> {
        let window = x11_probe::find_mapped_window(conn, root, existing, TITLE)?;
        let _close_guard = CloseOnDrop::new(conn, window);
        let near = on_screen(conn, root, window, ON_THE_SQUARE_AT_BOTH_SCALES)?;
        let far = on_screen(conn, root, window, ON_THE_SQUARE_AT_SCALE_2)?;
        // A pointer over the square darkens it.
        let red = |shown: u32| shown >> 16 > 200 && shown & 0xffff == 0;
        wait_for(conn, (root, far), "no square at scale 2", red)?;
        click(conn, root, far)?;
        wait_for_clicks("the square at scale 2 hears of no click", 1)?;

        desktop.set_dpi(96)?;
        wait_for(conn, (root, far), "the square keeps scale 2", |shown| {
            shown == BLUE
        })?;
        wait_for(conn, (root, near), "no square at scale 1", red)?;
        click(conn, root, far)?;
        click(conn, root, near)?;
        wait_for_clicks("the square at scale 1 hears of no click", 2)?;

        check_text_scale()
    }

    fn show_the_window() {
        let (conn, root, existing) = x11_probe::connect_display();
        let desktop = DesktopSettings::start(root).expect("the settings manager starts");
        desktop.set_dpi(192).expect("the X server takes the DPI");
        let prober = thread::spawn(move || probe(&conn, root, &existing, &desktop));
        AppLauncher::new()
            .with_title(TITLE)
            .with_size(150, 100)
            .with_developer_inspector(false)
            .try_run(|| {
                TEXT_SCALE.store(
                    cranpose_ui::density().font_scale().to_bits(),
                    Ordering::Relaxed,
                );
                let whole = Modifier::empty().fill_max_size();
                ComposeBox(
                    whole.background(Color(0.0, 0.0, 1.0, 1.0)),
                    BoxSpec::default(),
                    || {
                        ComposeBox(
                            Modifier::empty()
                                .offset(20.0, 20.0)
                                .size_points(40.0, 40.0)
                                .background(Color(1.0, 0.0, 0.0, 1.0))
                                .clickable(|_| {
                                    CLICKS.fetch_add(1, Ordering::Relaxed);
                                }),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            })
            .expect("the app runs on X11");
        let found = prober.join().expect("the probe ends");
        found.unwrap_or_else(|message| panic!("{message}"));
    }

    // A desktop whose GNOME settings scale text by 1.5.
    fn scaling_desktop() -> PathBuf {
        let folder = env::temp_dir().join(format!("x11-window-scale-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("a folder for the settings tool");
        let tool = folder.join("gsettings");
        fs::write(
            &tool,
            format!(
                "#!/bin/sh\n: > \"${SETTINGS_ASKED}\"\n\
                 echo 'org.gnome.desktop.interface text-scaling-factor 1.5'\n"
            ),
        )
        .expect("the settings tool");
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).expect("it can run");
        folder
    }

    pub(super) fn changes_the_dpi_under_a_window() {
        if env::var_os(EXPECTED_TEXT_SCALE).is_some() {
            show_the_window();
            return;
        }
        let folder = scaling_desktop();
        let path = env::var("PATH").unwrap_or_default();
        let run = |text_scale: &str, override_of_text_scale: Option<&str>| {
            let mut command = Command::new(env::current_exe().expect("the test's own path"));
            command
                .arg("--ignored")
                .env("PATH", format!("{}:{path}", folder.display()))
                .env(SETTINGS_ASKED, folder.join(text_scale))
                .env(EXPECTED_TEXT_SCALE, text_scale)
                .env_remove("CRANPOSE_FONT_SCALE");
            if let Some(scale) = override_of_text_scale {
                command.env("CRANPOSE_FONT_SCALE", scale);
            }
            command.status().expect("the run starts").success()
        };
        let runs = [run("1", None), run("1.25", Some("1.25"))];
        fs::remove_dir_all(&folder).expect("the folder goes");
        assert_eq!(
            runs,
            [true, true],
            "alone, then with a text scale of its own"
        );
    }
}
