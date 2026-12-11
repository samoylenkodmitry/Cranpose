// An app draws on an X server without DRI3, such as Xvfb, where the hardware
// Vulkan drivers cannot present and a software driver can. The test runs on
// the X display of its environment; `just x11` gives it Xvfb.

#![forbid(unsafe_code)]

const TEST_NAME: &str = "an_app_on_an_x_server_without_dri3_draws_a_frame";

#[path = "support/display_test.rs"]
mod display_test;

fn main() {
    display_test::run(TEST_NAME, || {
        #[cfg(target_os = "linux")]
        linux::draws_a_frame();
    });
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{path::Path, sync::mpsc};

    use cranpose::{AppLauncher, Box, BoxSpec, Color, Modifier};

    pub(super) fn draws_a_frame() {
        if !["/usr/share", "/usr/local/share", "/etc"]
            .iter()
            .any(|dir| Path::new(dir).join("vulkan/icd.d/lvp_icd.json").exists())
        {
            eprintln!("skipping: lavapipe, the software driver, is not installed");
            return;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        AppLauncher::new()
            .with_title("Software presentation")
            .with_size(320, 240)
            .with_developer_inspector(false)
            .with_test_driver(move |robot| {
                let drawn = robot.pump_frames(1);
                let exited = robot.exit();
                sender
                    .send(drawn.and(exited))
                    .expect("the launch waits for the driver's result");
            })
            .try_run(|| {
                Box(
                    Modifier::empty()
                        .fill_max_size()
                        .background(Color(0.2, 0.4, 0.8, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            })
            .expect("the app opens a GPU that presents to the X server");
        receiver
            .recv()
            .expect("the driver reports")
            .expect("the app draws a frame");
    }
}
