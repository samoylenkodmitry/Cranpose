// The paintings, each fired once in the size it hangs in and then shared by
// every tile that shows it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    collections::map::HashMap, remember, rememberMutableStateOf, LaunchedEffect, MutableState,
};
use cranpose_ui::{composable, ImageBitmap};

use super::{
    cartouche::cartouche,
    glaze::{joint, slab_white, whites},
    motifs::{corner_flower, harbour, vase, Motif, CORNER_UNITS, TILE_UNITS},
    moulding::{moulding, Side},
    painter::Painter,
    plan::WallPlan,
    slab::SlabKind,
    visit::{Hand, Visit},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Painting {
    Tile(Motif, Hand),
    CornerFlower,
    Vase,
    Harbour,
    Border(SlabKind),
    // A side of the picture frame.
    Moulding(Side),
    // The white of every tile of the wall, and that of a slab.
    Whites,
    White(SlabKind),
    // What lies between a tile and the next one.
    Joint,
}

// The sizes the wall's paintings are fired in.
#[derive(Clone, Copy)]
struct Kiln {
    plan: WallPlan,
    // Pixels to a point of the wall.
    density: f32,
}

impl Kiln {
    fn fire(&self, painting: Painting) -> Option<ImageBitmap> {
        let painted_by = |hand, size: (f32, f32), paint: &dyn Fn(&mut Painter)| {
            let mut painter = Painter::new(size, self.plan.tile * self.density / TILE_UNITS, hand);
            paint(&mut painter);
            painter.fired()
        };
        let painted = |size, paint: &dyn Fn(&mut Painter)| painted_by(Hand::Steady, size, paint);
        match painting {
            Painting::Tile(motif, hand) => {
                painted_by(hand, (TILE_UNITS, TILE_UNITS), &|sheet| motif.paint(sheet))
            }
            Painting::CornerFlower => painted((CORNER_UNITS, CORNER_UNITS), &corner_flower),
            Painting::Vase => painted((2.0 * TILE_UNITS, 3.0 * TILE_UNITS), &vase),
            Painting::Harbour => painted((2.0 * TILE_UNITS, 3.0 * TILE_UNITS), &harbour),
            Painting::Border(slab) => {
                let rect = slab.place(&self.plan);
                let units = slab.lines(&self.plan).units();
                let size = (rect.width / rect.height * units, units);
                let mut painter =
                    Painter::new(size, rect.height * self.density / units, Hand::Steady);
                cartouche(&mut painter, size);
                painter.fired()
            }
            Painting::Moulding(side) => {
                let frame = self.plan.frame();
                let long = if side.upright() {
                    frame.height
                } else {
                    frame.width
                };
                moulding(side, self.pixels(long), self.pixels(self.plan.band))
            }
            Painting::Whites => whites(self.plan.grid()),
            Painting::White(slab) => {
                let rect = slab.place(&self.plan);
                slab_white((rect.width / self.plan.tile, rect.height / self.plan.tile))
            }
            Painting::Joint => joint(usize::from(self.pixels(self.plan.tile))),
        }
    }

    fn pixels(&self, length: f32) -> u16 {
        u16::try_from(super::painter::pixels(length * self.density)).unwrap_or(u16::MAX)
    }
}

// What every tile and slab shows from the first frame on.
fn ground() -> impl Iterator<Item = Painting> {
    [Painting::Whites, Painting::Joint]
        .into_iter()
        .chain(SlabKind::ALL.map(Painting::White))
}

// Every other painting of the wall, the ones that show largest first.
fn commissions() -> [Vec<Painting>; 4] {
    let frame = Side::ALL.map(Painting::Moulding);
    let slabs = SlabKind::ALL.map(Painting::Border);
    let [steady, loose] = Hand::ALL.map(|hand| Motif::ALL.map(|motif| Painting::Tile(motif, hand)));
    [
        vec![Painting::Vase, Painting::Harbour, Painting::CornerFlower],
        steady.to_vec(),
        loose.to_vec(),
        frame.into_iter().chain(slabs).collect(),
    ]
}

#[derive(Clone)]
pub(super) struct Gallery {
    pub visit: Visit,
    fired: Rc<RefCell<HashMap<Painting, ImageBitmap>>>,
    // How many batches are still in the kiln.
    awaited: Rc<Cell<usize>>,
    // Whether all came in. The wall takes them together, for each redraw of
    // it takes longer than a frame.
    complete: MutableState<bool>,
}

// Glazes the wall at once and fires its paintings away from the frame.
#[composable(no_skip)]
pub(super) fn rememberGallery(plan: WallPlan, density: f32, visit: Visit) -> Gallery {
    let complete = rememberMutableStateOf(|| false);
    let kiln = Kiln { plan, density };
    let gallery = remember(move || Gallery {
        visit,
        fired: Rc::new(RefCell::new(
            ground()
                .filter_map(|painting| Some((painting, kiln.fire(painting)?)))
                .collect(),
        )),
        awaited: Rc::new(Cell::new(commissions().len())),
        complete,
    })
    .with(Clone::clone);
    let hung = gallery.clone();
    LaunchedEffect((), async move |scope| {
        for batch in commissions() {
            #[cfg(not(any(
                target_arch = "wasm32",
                target_os = "zkvm",
                all(target_os = "hermit", target_vendor = "cranos")
            )))]
            {
                let hung = hung.clone();
                scope.launch_background(
                    async move |_| {
                        batch
                            .into_iter()
                            .filter_map(|painting| Some((painting, kiln.fire(painting)?)))
                            .collect::<Vec<_>>()
                    },
                    move |fired| hung.take_in(fired),
                );
            }
            // With one thread, each painting takes a frame of its own.
            #[cfg(any(
                target_arch = "wasm32",
                target_os = "zkvm",
                all(target_os = "hermit", target_vendor = "cranos")
            ))]
            {
                let mut fired = Vec::with_capacity(batch.len());
                for painting in batch {
                    fired.extend(kiln.fire(painting).map(|image| (painting, image)));
                    scope.with_frame_nanos(|_| ()).await;
                }
                hung.take_in(fired);
            }
        }
    });
    gallery
}

impl Gallery {
    pub(super) fn painting(&self, painting: Painting) -> Option<ImageBitmap> {
        // Read for the redraw once all are there.
        self.complete.get();
        self.fired.borrow().get(&painting).cloned()
    }

    fn take_in(&self, fired: Vec<(Painting, ImageBitmap)>) {
        self.fired.borrow_mut().extend(fired);
        self.awaited.set(self.awaited.get() - 1);
        self.complete.set(self.awaited.get() == 0);
    }

    // Whether the wall shows all its paintings.
    pub(super) fn is_complete(&self) -> bool {
        self.complete.get()
    }
}
