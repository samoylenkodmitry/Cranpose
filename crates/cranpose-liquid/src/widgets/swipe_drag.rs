//! The drag of a row with swipe actions: how far the content stands aside, when
//! a swipe runs the first action, and how the pills follow the content.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationType, SpringSpec, spring};
use cranpose_core::{MutableState, RuntimeHandle};
use cranpose_ui::{AnchoredDraggableState, DraggableAnchors, Size};
use cranpose_ui_layout::Alignment;

use crate::motion::retarget;

// The iOS 27.2 swipe actions, measured on the simulator at 60 frames a second in
// a row 300 points wide. The pills sit 10 points from each other, from the row's
// edge and from the content.
pub(super) const GAP: f32 = 10.0;
// A released row goes to its place on this spring. Its rate is 12.8 a second.
const SETTLE_DAMPING: f32 = 1.0;
const SETTLE_STIFFNESS: f32 = 164.0;
// A row with a full swipe follows the finger past its pills. At 0.713 of its
// width it arms the first action: the content goes 55 points ahead and moves by
// 0.3 of the finger from there.
const ARM_SHARE: f32 = 0.713;
const ARMED_FOLLOW: f32 = 0.3;
const AHEAD: f32 = 55.0;
// The content of a row without a full swipe moves past its pills by this share
// of the finger. The pills grow with that way, by this share of what it adds to
// the open row.
const STRETCH: f32 = 0.27;
const PILL_STRETCH: f32 = 0.7;
// The first pill of a full swipe covers the others. They fade by the time the
// content passes them, and on from there over this way.
const FADE_BEFORE: f32 = 12.0;
const FADED_AT_REST: f32 = 0.42;
const FADE_AFTER: f32 = 110.0;
const FADED_AT_END: f32 = 0.7;

fn arming() -> AnimationType {
    spring(0.9, 1_936.0)
}

// The edge whose actions a row shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Edge {
    Leading,
    Trailing,
}

impl Edge {
    // The direction the content travels to show this edge's actions.
    pub(super) fn sign(self) -> f32 {
        match self {
            Self::Leading => 1.0,
            Self::Trailing => -1.0,
        }
    }

    pub(super) fn alignment(self) -> Alignment {
        match self {
            Self::Leading => Alignment::CENTER_START,
            Self::Trailing => Alignment::CENTER_END,
        }
    }
}

// Where the content of a row stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Place {
    Closed,
    Open(Edge),
    // Aside by the whole row. A finger can take it there and a release brings it
    // back.
    Across(Edge),
}

// The pills of one edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Reveal {
    pub(super) edge: Edge,
    pub(super) count: f32,
    pub(super) pill: f32,
    // Whether a swipe across the row runs the first action.
    pub(super) full_swipe: bool,
}

impl Reveal {
    // How far the content of the open row stands aside.
    pub(super) fn travel(self) -> f32 {
        self.count * (self.pill + GAP) + GAP
    }

    // The size of a pill with the content `travel` points aside, as a share of an
    // open row's.
    fn stretch(self, travel: f32) -> f32 {
        if self.full_swipe {
            return 1.0;
        }
        1.0 + PILL_STRETCH * (travel / self.travel() - 1.0).max(0.0)
    }
}

// Where a pill lies in points from the row's edge. Its node holds the label and
// is as wide as the pill of an open row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PillPlace {
    pub(super) node: f32,
    // How far the pill reaches past its node, toward the row's edge and toward
    // the content.
    pub(super) outer: f32,
    pub(super) inner: f32,
}

// The size and the opacity of one pill, as shares of an open row's.
pub(super) struct PillMotion {
    pub(super) size: RefCell<Animatable<f32>>,
    pub(super) light: RefCell<Animatable<f32>>,
}

impl PillMotion {
    pub(super) fn new(runtime: RuntimeHandle) -> Self {
        Self {
            size: RefCell::new(Animatable::new(0.0, runtime.clone())),
            light: RefCell::new(Animatable::new(0.0, runtime)),
        }
    }
}

pub(super) struct SwipeDrag {
    pub(super) state: AnchoredDraggableState<Place>,
    pub(super) row: MutableState<Size>,
    reveals: Cell<[Option<Reveal>; 2]>,
    // Runs the first action of an edge.
    run_first: RefCell<Rc<dyn Fn(Edge)>>,
    // How far the content went ahead of the finger as the first action armed. It
    // stays there until the finger lifts.
    ahead: RefCell<Animatable<f32>>,
    // The way of the first pill's label from the middle of the pill, 0, to the
    // end beside the content, 1.
    label: RefCell<Animatable<f32>>,
}

impl SwipeDrag {
    pub(super) fn new(runtime: RuntimeHandle, row: MutableState<Size>) -> Self {
        Self {
            state: AnchoredDraggableState::with_snap_animation_spec(
                Place::Closed,
                DraggableAnchors::new([(Place::Closed, 0.0)]),
                SpringSpec::new(SETTLE_DAMPING, SETTLE_STIFFNESS),
            ),
            row,
            reveals: Cell::new([None; 2]),
            run_first: RefCell::new(Rc::new(|_| {})),
            ahead: RefCell::new(Animatable::new(0.0, runtime.clone())),
            label: RefCell::new(Animatable::new(0.0, runtime)),
        }
    }

    // Takes over what the row shows now.
    pub(super) fn update(&self, reveals: [Option<Reveal>; 2], run_first: Rc<dyn Fn(Edge)>) {
        self.reveals.set(reveals);
        *self.run_first.borrow_mut() = run_first;
        let width = self.row.get().width;
        let places = reveals.into_iter().flatten().flat_map(|reveal| {
            let (edge, open) = (reveal.edge, reveal.travel());
            let across = (width > open).then_some((Place::Across(edge), edge.sign() * width));
            std::iter::once((Place::Open(edge), edge.sign() * open)).chain(across)
        });
        self.state.update_anchors(DraggableAnchors::new(
            std::iter::once((Place::Closed, 0.0)).chain(places),
        ));
    }

    fn reveal(&self, edge: Edge) -> Option<Reveal> {
        self.reveals
            .get()
            .into_iter()
            .flatten()
            .find(|reveal| reveal.edge == edge)
    }

    // The edge that the finger drags the content away from, and how far.
    fn finger(&self) -> (Edge, f32) {
        let offset = self.state.offset().unwrap_or(0.0);
        let edge = if offset > 0.0 {
            Edge::Leading
        } else {
            Edge::Trailing
        };
        (edge, offset.abs())
    }

    fn arms_at(&self) -> f32 {
        self.row.get().width * ARM_SHARE
    }

    // The edge whose content stands aside, and how far.
    fn travel(&self) -> (Edge, f32) {
        let (edge, finger) = self.finger();
        let Some(reveal) = self.reveal(edge) else {
            return (edge, finger);
        };
        if self.state.is_animation_running() {
            return (edge, finger);
        }
        let (free, follow) = if reveal.full_swipe {
            (self.arms_at().max(reveal.travel()), ARMED_FOLLOW)
        } else {
            (reveal.travel(), STRETCH)
        };
        let ahead = self.ahead.borrow().state().value().min(finger);
        let travel = finger.min(free) + (finger - free).max(0.0) * follow + ahead;
        (edge, travel)
    }

    // The content's offset from its rest.
    pub(super) fn offset(&self) -> f32 {
        let (edge, travel) = self.travel();
        edge.sign() * travel
    }

    pub(super) fn shows(&self, edge: Edge) -> bool {
        let (shown, travel) = self.travel();
        shown == edge && travel > 0.0
    }

    // Whether a finger holds the row past the point from which its lift runs the
    // first action.
    pub(super) fn is_armed(&self) -> bool {
        let (edge, finger) = self.finger();
        !self.state.is_animation_running()
            && finger > 0.0
            && self.reveal(edge).is_some_and(|reveal| {
                reveal.full_swipe && finger >= self.arms_at().max(reveal.travel())
            })
    }

    // Moves the content and the label as the first action arms or disarms.
    // Returns whether it armed now.
    pub(super) fn arm(&self, armed: bool) -> bool {
        if self.state.is_animation_running() {
            return false;
        }
        let mut label = self.label.borrow_mut();
        let arms = armed && label.target() == 0.0;
        retarget(&mut label, f32::from(armed), arming(), None);
        if armed {
            retarget(&mut self.ahead.borrow_mut(), AHEAD, arming(), None);
        }
        arms
    }

    // The finger lifted at `velocity`.
    pub(super) fn release(&self, velocity: f32) {
        let armed = self.is_armed();
        let (edge, finger) = self.finger();
        let (_, travel) = self.travel();
        // From here on the state holds the place of the content.
        self.ahead.borrow_mut().snapTo(0.0);
        self.state
            .dispatch_raw_delta(edge.sign() * (travel - finger));
        if armed {
            let run_first = Rc::clone(&self.run_first.borrow());
            run_first(edge);
            self.state.animate_to(Place::Closed);
            return;
        }
        self.state.settle(velocity);
        if let Place::Across(edge) = self.state.target_value() {
            self.state.animate_to(Place::Open(edge));
        }
    }

    // How far the content stands past the pills of an open row.
    fn past(&self, reveal: Reveal) -> f32 {
        let (edge, travel) = self.travel();
        if edge == reveal.edge {
            (travel - reveal.travel()).max(0.0)
        } else {
            0.0
        }
    }

    pub(super) fn pill_place(&self, reveal: Reveal, index: f32) -> PillPlace {
        let rest = GAP + index * (reveal.pill + GAP);
        let past = self.past(reveal);
        if !reveal.full_swipe {
            // The pills grow about their middles. The gaps share the rest of the
            // way evenly.
            let travel = reveal.travel() + past;
            let grown = reveal.pill * reveal.stretch(travel);
            let gap = (travel - reveal.count * grown) / (reveal.count + 1.0);
            return PillPlace {
                node: gap + index * (grown + gap) + (grown - reveal.pill) * 0.5,
                outer: 0.0,
                inner: 0.0,
            };
        }
        // The first pill takes all of it and pushes the others.
        let outer = if index > 0.0 {
            0.0
        } else {
            past * (0.5 + 0.5 * self.label.borrow().state().value())
        };
        PillPlace {
            node: rest + if index > 0.0 { past } else { outer },
            outer,
            inner: if index > 0.0 { 0.0 } else { past - outer },
        }
    }

    // Whether the row stands open without a finger on it.
    fn rests_open(&self, reveal: Reveal, travel: f32) -> bool {
        (travel - reveal.travel()).abs() < 0.1
            && self.state.settled_value() == Place::Open(reveal.edge)
    }

    // Moves one pill to the size and the opacity that it has with the content
    // where it is. A release takes all pills in or out together.
    pub(super) fn move_pill(&self, motion: &PillMotion, reveal: Reveal, index: f32) {
        let (mut size, mut light) = (motion.size.borrow_mut(), motion.light.borrow_mut());
        if self.state.is_animation_running() {
            let open = f32::from(self.state.target_value() == Place::Open(reveal.edge));
            retarget(&mut size, open, spring(0.7, 169.0), None);
            retarget(&mut light, open, spring(1.05, 182.0), None);
            return;
        }
        let (edge, travel) = self.travel();
        let travel = if edge == reveal.edge { travel } else { 0.0 };
        let uncovered = (travel - GAP) / (reveal.pill + GAP) - index;
        let target = ((uncovered - 0.4) / 0.6).clamp(0.0, 1.0);
        let target = target * reveal.stretch(travel);
        retarget(&mut size, target, spring(0.8, 515.0), None);
        let covered = index > 0.0 && reveal.full_swipe && !self.rests_open(reveal, travel);
        let faded = if covered {
            let past = travel - reveal.travel();
            let before = ((past + FADE_BEFORE) / FADE_BEFORE).clamp(0.0, 1.0);
            let after = (past / FADE_AFTER).clamp(0.0, 1.0);
            before * FADED_AT_REST + after * (FADED_AT_END - FADED_AT_REST)
        } else {
            0.0
        };
        let target = ((uncovered - 0.48) / 0.51).clamp(0.0, 1.0) * (1.0 - faded);
        retarget(&mut light, target, spring(1.0, 10_000.0), None);
    }
}
