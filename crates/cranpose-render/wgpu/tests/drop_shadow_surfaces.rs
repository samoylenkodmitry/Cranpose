// A drop shadow whose colour changes every frame blurs again each frame into
// the one surface its draw keeps: the renderer keeps no surface for each
// colour it showed, and after the first frames it creates no texture.

use std::{cell::RefCell, rc::Rc, sync::MutexGuard};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf};
use cranpose_render_wgpu::{RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{LayerShape, RoundedCornerShape};
use support::page::*;

use crate::support;

const FRAME: u32 = 160;
// The cards, each casting its own shadow.
const CARDS: usize = 3;
// The frames that change the shadows' colour.
const FRAMES: i32 = 12;

// `CARDS` white cards in a column, each casting a shadow blurred 8 points
// whose darkness `tint` picks.
#[composable]
fn Cards(tint: MutableState<i32>) {
    FramePage(FRAME, FRAME, Color(0.85, 0.85, 0.9, 1.0), move || {
        for card in 0..CARDS {
            Box(
                rect_modifier([30.0, 12.0 + card as f32 * 48.0, 90.0, 32.0])
                    .drop_shadow(
                        LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
                        move |shadow| {
                            shadow.radius = 8.0;
                            shadow.offset.y = 3.0;
                            shadow.color = Color(0.0, 0.0, 0.0, 0.3 + tint.get() as f32 * 0.03);
                        },
                    )
                    .background(Color::WHITE),
                BoxSpec::default(),
                || {},
            );
        }
    });
}

struct Page {
    shell: AppShell<WgpuRenderer>,
    tint: MutableState<i32>,
}

impl Page {
    // The cards on a headless renderer, behind the GPU test lock; `None`
    // where no GPU renders.
    fn open() -> Option<(MutexGuard<'static, ()>, Self)> {
        let (lock, renderer) = match support::headless_renderer_parts() {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return None;
            }
        };
        let remembered: Rc<RefCell<Option<MutableState<i32>>>> = Rc::new(RefCell::new(None));
        let remembered_by_app = Rc::clone(&remembered);
        let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
            move || {
                let tint = cranpose_core::remember(|| mutableStateOf(0)).with(|tint| *tint);
                *remembered_by_app.borrow_mut() = Some(tint);
                Cards(tint);
            }
        });
        shell.set_viewport(FRAME as f32, FRAME as f32);
        shell.set_buffer_size(FRAME, FRAME);
        shell.update();
        let tint = (*remembered.borrow()).expect("the page remembers its tint");
        Some((lock, Self { shell, tint }))
    }

    fn frame(&mut self) -> RenderStatsSnapshot {
        self.shell.update();
        self.shell
            .renderer()
            .capture_frame(FRAME, FRAME)
            .expect("the frame draws");
        self.shell
            .renderer()
            .last_frame_stats()
            .expect("frame stats")
    }
}

#[test]
fn drop_shadows_that_change_every_frame_create_no_textures() {
    let Some((_lock, mut page)) = Page::open() else {
        return;
    };
    page.frame();
    for tint in 1..=FRAMES {
        page.tint.set(tint);
        let stats = page.frame();
        assert_eq!(
            stats.shadow_shape_cache_misses, CARDS as u32,
            "frame {tint} blurs each changed shadow"
        );
        if tint > 2 {
            assert_eq!(
                stats.offscreen_news, 0,
                "frame {tint} creates {} textures",
                stats.offscreen_news
            );
        }
    }
}
