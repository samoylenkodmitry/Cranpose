use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot};

pub(crate) type FrameSample = (CapturedFrame, RenderStatsSnapshot);

// How a page is drawn: `toggle` is a debug toggle that is on meanwhile, and
// `folds` sets whether glass materials fold.
pub(crate) struct PageRun {
    pub(crate) page: fn(),
    pub(crate) toggle: Option<&'static str>,
    pub(crate) folds: Option<bool>,
}

// One frame of each page at one pixel a dp, or nothing where no GPU answers.
pub(crate) fn capture_page_pair(
    (width, height): (u32, u32),
    first: PageRun,
    second: PageRun,
) -> Option<(FrameSample, FrameSample)> {
    let (_lock, first_renderer, second_renderer) =
        match super::headless_renderer_pair_on_shared_device(wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return None;
            }
        };
    let run = |renderer, spec: PageRun| {
        let _folds = spec.folds.map(super::glass_page::GlassFolds::set);
        if let Some(toggle) = spec.toggle {
            cranpose_core::debug_toggles::set_debug_toggle(toggle, Some("1"));
        }
        let root_key = cranpose_core::location_key(file!(), line!(), column!());
        let mut shell = cranpose_app_shell::AppShell::new(renderer, root_key, spec.page);
        shell.set_viewport(width as f32, height as f32);
        shell.set_buffer_size(width, height);
        shell.update();
        shell.update();
        let frame = super::settle(|| {
            let (frame, stats) = super::warm_shell_frame(&mut shell, width, height);
            (stats, (frame, stats))
        });
        if let Some(toggle) = spec.toggle {
            cranpose_core::debug_toggles::set_debug_toggle(toggle, None);
        }
        frame
    };
    Some((run(first_renderer, first), run(second_renderer, second)))
}
