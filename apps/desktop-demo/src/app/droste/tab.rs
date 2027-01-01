// The Droste tab: the stage with the wall's copies, and what a person's
// hands and keys do to them.

use std::{
    rc::Rc,
    sync::{Arc, OnceLock},
};

use cranpose_core::{key, remember, LaunchedEffect};
use cranpose_foundation::text::TextFieldState;
use cranpose_ui::{
    composable, Alignment, Axis, Box, BoxSpec, BoxWithConstraints, BoxWithConstraintsScope, Color,
    FocusRequester, GraphicsLayer, Key, KeyEvent, KeyEventType, Modifier, PointerEventKind,
    PointerInputScope, RenderEffect, RuntimeShader, Size,
};

use super::{
    copies::Copies,
    fall::{rememberFall, Fall, RunFall},
    focus::take_focus,
    gallery::rememberGallery,
    gold_seam::GoldSeam,
    hanging::Hanging,
    hint::Hint,
    legend::Legend,
    loose::{rememberLoose, FireLoose, Loose, LooseTiles},
    numerals::{Numbering, Numerals},
    opening::{rememberOpening, Motion, Opening, PlayOpening},
    plan::WallPlan,
    ripples::{rememberRipples, Ripples, RunRipples},
    stage::{Stage, StageOrigin},
    view::{rememberView, View},
    visit::{rememberVisit, Visit},
    wall::Wall,
    wind_slider::WindSlider,
};

const NESTED_WGSL: &str = cranpose_ui::include_wgsl!("nested.wgsl");
// How many times larger than the window the wall is laid out: its copies
// show up to a step larger than it, so its painting holds more than the
// window shows at once.
const WALL_DENSITY: f32 = 1.5;
// How many steps a pointer's travel over one point makes.
const STEPS_PER_POINT: f32 = 0.0014;
// How much the wall is wound when the tab opens.
const WOUND: f32 = 2.0;

#[composable]
pub(crate) fn DrosteTab() {
    let motion = Motion::current();
    let view = rememberView(motion.first_depth(), WOUND);
    let words = remember(move || TextFieldState::new(motion.first_words())).with(|words| *words);
    let opening = rememberOpening(view, words, motion);
    let fall = rememberFall(view);
    RunFall(fall.clone());
    let pushed = fall.clone();
    let (key_ends, touch_ends) = (opening.clone(), opening.clone());
    let scroll = cranpose_ui::rememberScrollableState(move |delta| {
        pushed.push(-delta * STEPS_PER_POINT);
        delta
    });
    let ripples = rememberRipples(view);
    RunRipples(ripples.clone());
    let loose = rememberLoose();
    let visit = rememberVisit();
    FireLoose(loose.clone(), !fall.is_moving() && !ripples.is_running());
    let focus = remember(FocusRequester::new).with(FocusRequester::clone);
    // The wall takes the keys from the start, without a click.
    let takes_keys = Modifier::empty().focus_requester(&focus).focus_target();
    {
        let focus = focus.clone();
        LaunchedEffect((), async move |_| take_focus(&focus));
    }
    let (first_typed, typed) = (fall.clone(), fall.clone());
    BoxWithConstraints(
        Modifier::empty()
            .fill_max_size()
            .clip_to_bounds()
            .background(Color(0.11, 0.10, 0.10, 1.0))
            .on_preview_key_event(move |event| {
                key_ends.end();
                key_ends.is_awaiting_words() && take_key(event, &first_typed)
            })
            .on_key_event(move |event| take_key(event, &typed))
            .pointer_input((), move |scope: PointerInputScope| {
                let opening = touch_ends.clone();
                async move { end_at_touch(scope, opening).await }
            })
            .then(takes_keys)
            .scrollable(Axis::Vertical, scroll),
        move |constraints| {
            let constraints = constraints.constraints();
            let size = Size::new(constraints.max_width, constraints.max_height);
            if size.width >= 1.0 && size.height >= 1.0 && size.width.is_finite() {
                let hands = Hands {
                    opening: opening.clone(),
                    ripples: ripples.clone(),
                    loose: loose.clone(),
                    focus: focus.clone(),
                    fall: fall.clone(),
                    visit,
                };
                key((size.width.to_bits(), size.height.to_bits()), move || {
                    Endless(size, view, words, hands);
                });
            }
        },
    );
}

fn take_key(event: &KeyEvent, fall: &Fall) -> bool {
    let steps = match event.key() {
        Key::DirectionDown => 0.25,
        Key::DirectionUp => -0.25,
        Key::PageDown => 1.0,
        Key::PageUp => -1.0,
        _ => return false,
    };
    if event.type_() == KeyEventType::KeyDown {
        fall.push(steps);
    }
    true
}

async fn end_at_touch(scope: PointerInputScope, opening: Opening) {
    scope
        .await_pointer_event_scope(|scope| async move {
            loop {
                let event = scope.await_pointer_event().await;
                if matches!(
                    event.kind,
                    PointerEventKind::Down | PointerEventKind::Up | PointerEventKind::Scroll
                ) {
                    opening.end();
                }
            }
        })
        .await;
}

// What a touch of the wall changes.
#[derive(Clone)]
struct Hands {
    opening: Opening,
    ripples: Ripples,
    loose: Loose,
    focus: FocusRequester,
    fall: Fall,
    visit: Visit,
}

// The copies of the wall on a stage of `size`.
#[composable(no_skip)]
fn Endless(size: Size, view: View, words: TextFieldState, hands: Hands) {
    let density = cranpose_ui::current_density();
    let plan = WallPlan::new(
        Size::new(size.width * WALL_DENSITY, size.height * WALL_DENSITY),
        density,
    );
    let copies = remember(move || Rc::new(Copies::new(plan, size, view.wind.get_non_reactive())))
        .with(Rc::clone);
    let gallery = rememberGallery(plan, density, hands.visit);
    PlayOpening(hands.opening.clone(), gallery.clone());
    let origin = remember(StageOrigin::default).with(Clone::clone);
    let numbering = {
        let copies = Rc::clone(&copies);
        remember(move || Rc::new(Numbering::new(plan, copies))).with(Rc::clone)
    };
    let seam = Rc::clone(&copies);
    Stage(size, origin.clone(), move || {
        let falling = Rc::clone(&copies);
        let (copies, gallery, origin) = (Rc::clone(&copies), gallery.clone(), origin.clone());
        let (hands, numbering) = (hands.clone(), Rc::clone(&numbering));
        Box(
            Modifier::empty()
                .wrap_content_size(Alignment::TOP_START, true)
                .transform3d(move || falling.fall(view.within(), view.wind.get())),
            BoxSpec::default(),
            move || {
                let shown = Rc::clone(&copies);
                let (tiles, touched) = (gallery.clone(), hands.clone());
                Box(
                    Modifier::empty().size(plan.size).mesh_surfaces(move || {
                        shown.surfaces(view.level(), view.wind.get(), view.ripple.get())
                    }),
                    BoxSpec::default(),
                    move || {
                        let (tiles, touched) = (tiles.clone(), touched.clone());
                        Box(
                            Modifier::empty()
                                .size(plan.size)
                                .graphics_layer(move || nested_sizes(&plan)),
                            BoxSpec::default(),
                            move || {
                                let hands = touched.clone();
                                Wall(plan, tiles.clone(), move |placed, picture| {
                                    let Hands {
                                        ripples,
                                        loose,
                                        focus,
                                        ..
                                    } = &hands;
                                    // The legend gives the keys back.
                                    take_focus(focus);
                                    ripples.start(plan.share_of(placed.rect));
                                    loose.hang(placed, picture);
                                });
                            },
                        );
                    },
                );
                let (slab, keys) = (gallery.clone(), hands.opening.legend.clone());
                Hanging(plan, Rc::clone(&copies), view, plan.legend, move || {
                    Legend(plan, words, &keys, slab.clone());
                });
                let (slab, hold) = (gallery.clone(), (Rc::clone(&copies), origin.clone()));
                Hanging(plan, Rc::clone(&copies), view, plan.slider, move || {
                    WindSlider(plan, slab.clone(), view.wind, hold.clone());
                });
                Hint(
                    plan,
                    Rc::clone(&copies),
                    gallery.clone(),
                    view,
                    hands.fall.clone(),
                );
                Numerals(plan, Rc::clone(&numbering), view);
                LooseTiles(
                    plan,
                    Rc::clone(&copies),
                    gallery.clone(),
                    view,
                    hands.loose.clone(),
                );
            },
        );
    });
    GoldSeam(size, plan.u / WALL_DENSITY, seam, view);
}

// Puts the wall's smaller sizes into the picture in its frame.
fn nested_sizes(plan: &WallPlan) -> GraphicsLayer {
    let mut shader = RuntimeShader::from_shared_source(nested_wgsl());
    let (size, focus, opening) = (plan.size, plan.focus(), plan.opening);
    for (index, value) in [
        focus.x / size.width,
        focus.y / size.height,
        opening.x / size.width,
        opening.y / size.height,
        (opening.x + opening.width) / size.width,
        (opening.y + opening.height) / size.height,
    ]
    .into_iter()
    .enumerate()
    {
        shader.set_float(index, value);
    }
    GraphicsLayer {
        render_effect: Some(RenderEffect::runtime_shader(shader)),
        ..GraphicsLayer::default()
    }
}

fn nested_wgsl() -> Arc<str> {
    static SOURCE: OnceLock<Arc<str>> = OnceLock::new();
    Arc::clone(SOURCE.get_or_init(|| {
        Arc::from(format!(
            "{}{NESTED_WGSL}",
            cranpose_ui_graphics::RUNTIME_SHADER_PRELUDE_WGSL
        ))
    }))
}
