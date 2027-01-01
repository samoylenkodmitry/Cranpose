// A frame hands its copies and its passes to the GPU in one submission. The
// window's image is ready to present after it, so presenting it submits no
// more work: each submission costs a call into the driver and the kernel.

#![forbid(unsafe_code)]

#[path = "support/display_test.rs"]
mod display_test;
#[cfg(target_os = "linux")]
#[path = "support/x11_probe.rs"]
mod x11_probe;

fn main() {
    display_test::run("a_presented_frame_is_one_submission", || {
        #[cfg(target_os = "linux")]
        linux::counts_the_submissions_of_moving_frames();
    });
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{sync::mpsc, thread};

    use cranpose::{
        AppLauncher, Box as ComposeBox, BoxSpec, Color, LaunchedEffect, Modifier, gpu_context,
        mutableStateOf, remember,
    };

    use super::x11_probe::{self, CloseOnDrop, TIMEOUT};

    const TITLE: &str = "x11-one-submission";
    const FRAMES_BEFORE: u32 = 20;
    const FRAMES: u32 = 60;

    // The number of the submission that this call makes.
    fn submission_number(queue: &wgpu::Queue) -> u64 {
        let index = queue.submit([]).expect("an open device numbers its work");
        let digits: String = format!("{index:?}")
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        digits.parse().expect("a submission has a number")
    }

    pub(super) fn counts_the_submissions_of_moving_frames() {
        let (conn, root, existing) = x11_probe::connect_display();
        let (counted, count) = mpsc::channel();
        let prober = thread::spawn(move || {
            let window = x11_probe::find_mapped_window(&conn, root, &existing, TITLE)?;
            let _close_guard = CloseOnDrop::new(&conn, window);
            count
                .recv_timeout(TIMEOUT)
                .map_err(|_| "the app counts no submissions".to_owned())
        });
        AppLauncher::new()
            .with_title(TITLE)
            .with_size(240, 200)
            .with_developer_inspector(false)
            .try_run(move || {
                let left = remember(|| mutableStateOf(0.0_f32)).with(|state| *state);
                let gpu = gpu_context().expect("a desktop app has a GPU");
                let counted = counted.clone();
                LaunchedEffect((), move |scope| async move {
                    let mut first = 0;
                    for frame in 0..=FRAMES_BEFORE + FRAMES {
                        scope.with_frame_nanos(|_| left.set(frame as f32)).await;
                        if frame == FRAMES_BEFORE {
                            first = submission_number(&gpu.queue);
                        }
                    }
                    let made = submission_number(&gpu.queue) - first - 1;
                    counted.send(made).expect("the probe waits");
                });
                ComposeBox(
                    Modifier::empty()
                        .offset(left.value(), 20.0)
                        .size_points(40.0, 40.0)
                        .background(Color(0.2, 0.4, 0.8, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            })
            .expect("the app runs on X11");
        let made: Result<u64, String> = prober.join().expect("the probe ends");
        let made = made.unwrap_or_else(|message| panic!("{message}"));
        let frames = u64::from(FRAMES);
        assert!(
            (frames / 2..=frames * 3 / 2).contains(&made),
            "{frames} frames made {made} submissions"
        );
    }
}
