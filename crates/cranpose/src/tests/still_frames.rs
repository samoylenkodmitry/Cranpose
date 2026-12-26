//! The loop of a page at rest whose renderer asks for frames to end its own work.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MemoryApplier, NodeId, location_key};
use cranpose_render_common::Renderer;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::Size;

use super::*;

// What the renderer asks a frame for.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    // It works on, and the frame draws nothing.
    WorksOn,
    // A pipeline landed, and the frame draws it.
    Draws,
}

struct AskingRenderer {
    inner: WgpuRenderer,
    ask: Rc<Cell<Ask>>,
}

impl Renderer for AskingRenderer {
    type Scene = <WgpuRenderer as Renderer>::Scene;
    type Error = <WgpuRenderer as Renderer>::Error;

    fn attach_app_context_services(&mut self, app_context: &cranpose_ui::AppContext) {
        self.inner.attach_app_context_services(app_context);
    }

    fn scene(&self) -> &Self::Scene {
        self.inner.scene()
    }

    fn scene_mut(&mut self) -> &mut Self::Scene {
        self.inner.scene_mut()
    }

    fn rebuild_scene_from_applier(
        &mut self,
        applier: &mut MemoryApplier,
        root: NodeId,
        viewport: Size,
    ) -> Result<(), Self::Error> {
        self.inner
            .rebuild_scene_from_applier(applier, root, viewport)
    }

    fn needs_frame_warmup(&self) -> bool {
        true
    }

    fn warmup_draws(&self) -> bool {
        self.ask.get() == Ask::Draws
    }
}

// A page that has drawn its frame, and what its renderer asks for.
fn page_at_rest() -> (AppShell<AskingRenderer>, Rc<Cell<Ask>>) {
    let ask = Rc::new(Cell::new(Ask::WorksOn));
    let renderer = AskingRenderer {
        inner: WgpuRenderer::new(&[]),
        ask: Rc::clone(&ask),
    };
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), || {});
    shell.update();
    assert!(shell.needs_redraw(), "the renderer asks for frames");
    (shell, ask)
}

// The times of the frames that the loop of Android starts from `from` to
// `until`, with a vsync at `from`. Each draws nothing and ends 0.2 ms later.
fn starts(
    pacer: &mut FramePacer,
    shell: &AppShell<AskingRenderer>,
    (from, until): (i64, i64),
) -> Vec<i64> {
    let mut starts = Vec::new();
    let mut now = from;
    while now < until {
        let vsync = from + (now - from) / VSYNC * VSYNC;
        pacer.note_work_of(shell);
        if shell.needs_update_without_frame() && pacer.begin_frame(now, vsync, VSYNC) {
            starts.push(now);
            pacer.note_empty_frame(now + 200_000, vsync, VSYNC);
        }
        now += 200_000;
    }
    starts
}

#[test]
fn a_renderer_that_works_on_gets_one_frame_for_each_vsync() {
    let (mut pacer, now) = unpaced();
    let (shell, _) = page_at_rest();
    let vsync = now + VSYNC;
    let starts = starts(&mut pacer, &shell, (vsync, vsync + 60 * VSYNC));
    assert_eq!(starts.len(), 60, "frames in 60 refreshes");
}

#[test]
fn a_frame_that_draws_something_new_starts_at_once() {
    let (mut pacer, now) = unpaced();
    let (mut shell, ask) = page_at_rest();
    let vsync = now + VSYNC;
    let half = vsync + VSYNC / 2;
    assert_eq!(starts(&mut pacer, &shell, (vsync, half)).len(), 1);

    ask.set(Ask::Draws);
    pacer.note_work_of(&shell);
    assert!(
        pacer.begin_frame(half, vsync, VSYNC),
        "a pipeline that landed is drawn at once"
    );

    ask.set(Ask::WorksOn);
    pacer.note_empty_frame(half, vsync, VSYNC);
    pacer.note_work_of(&shell);
    assert!(!pacer.begin_frame(half, vsync, VSYNC));
    shell.mark_dirty();
    pacer.note_work_of(&shell);
    assert!(
        pacer.begin_frame(half, vsync, VSYNC),
        "a change of the page is drawn at once"
    );
}
