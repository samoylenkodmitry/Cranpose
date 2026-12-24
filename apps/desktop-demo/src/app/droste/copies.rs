// The copies of the wall that show, each on its own ring of the spiral.

use std::{
    cell::{Ref, RefCell},
    ops::RangeInclusive,
    sync::Arc,
};

use cranpose_ui::{
    space::{Mat4, Material, Mesh, MeshSurface, MeshSurfaces, TextureEdges, Vec3},
    Point, Rect, Size,
};

use super::{
    hours::{copy_material, digit_material, slab_material, Ripple},
    plan::WallPlan,
    spiral::{Sheet, Spiral},
};

// The angles and distances of the grid the largest copies are drawn on. Its
// straight lines then bend less than a third of a pixel on a window 1440
// points wide. A copy a step in shows that much smaller, so each second one
// takes half the grid.
const FINE_GRID: (u16, u16) = (192, 18);
// The parts of the fine grid the copies take, from the largest to the
// smallest, and how many steps each goes on under the copy inside it: the
// smallest ones far enough to close the middle.
const GRIDS: [(u16, f32); 3] = [(1, 0.05), (2, 0.12), (4, 2.0)];
// The size at which a copy is too small to show, in points.
const LEAST_COPY: f32 = 1.2;
// How wide the cells of a patch are, in tiles.
const PATCH_CELL: f32 = 0.2;
// How many steps in the last copy with a number on its plate stands.
pub(super) const NUMBERED: i32 = 4;

// The rings for one winding of the wall.
struct Wound {
    wind: f32,
    spiral: Spiral,
    // From the finest grid to the coarsest.
    rings: [Sheet; 3],
}

impl Wound {
    fn new(plan: &WallPlan, window: Size, wind: f32) -> Self {
        let spiral = Spiral::new(plan, window, wind);
        let (around, across) = FINE_GRID;
        Self {
            wind,
            spiral,
            rings: GRIDS
                .map(|(part, under)| Sheet::ring(&spiral, (around / part, across / part), under)),
        }
    }

    fn rewound(&self, plan: &WallPlan, window: Size, wind: f32) -> Self {
        let spiral = Spiral::new(plan, window, wind);
        let [fine, middle, coarse] = &self.rings;
        Self {
            wind,
            spiral,
            rings: [
                fine.rewound(&spiral),
                middle.rewound(&spiral),
                coarse.rewound(&spiral),
            ],
        }
    }
}

// The place just over the copy `inward` steps in.
fn over(spiral: &Spiral, inward: i32) -> Mat4 {
    spiral
        .copy(inward)
        .then(&Mat4::translation(Vec3::new(0.0, 0.0, -0.05)))
}

// The surface of each copy of `inward`, the one most in view first.
fn on_each(inward: RangeInclusive<i32>, surface: impl Fn(i32) -> MeshSurface) -> MeshSurfaces {
    MeshSurfaces::new(
        surface(0),
        inward.filter(|inward| *inward != 0).map(&surface).collect(),
    )
}

// A part of the wall on a sheet of its own that follows the wall's wind.
pub(super) struct Patch {
    wind: f32,
    sheet: Sheet,
}

// Lays the wall's copies out over one step of the fall.
pub(super) struct Copies {
    plan: WallPlan,
    window: Size,
    wound: RefCell<Wound>,
}

impl Copies {
    pub(super) fn new(plan: WallPlan, window: Size, wind: f32) -> Self {
        Self {
            plan,
            window,
            wound: RefCell::new(Wound::new(&plan, window, wind)),
        }
    }

    // The copies that show from `level` steps in to the next step, wound by
    // `wind`, the one most in view first.
    pub(super) fn surfaces(&self, level: i32, wind: f32, ripple: Ripple) -> MeshSurfaces {
        let wound = self.wound_by(wind);
        let Wound { spiral, rings, .. } = &*wound;
        let surface = |inward: i32| {
            let detail = usize::from(inward > 1) + usize::from(inward > 3);
            MeshSurface {
                mesh: rings[detail].mesh(),
                transform: spiral.copy(inward),
                material: copy_material(&self.plan, level + inward, wind, ripple),
                casts_shadow: false,
                solid: true,
            }
        };
        on_each(self.in_view(&wound), surface)
    }

    // What `patch`, which lies over `place`, shows on each of those copies.
    pub(super) fn hung(
        &self,
        (patch, place): (&mut Patch, Rect),
        (level, wind, ripple): (i32, f32, Ripple),
    ) -> MeshSurfaces {
        let mesh = self.wound_patch(patch, wind);
        let wound = self.wound_by(wind);
        on_each(self.in_view(&wound), |inward| MeshSurface {
            mesh: Arc::clone(&mesh),
            transform: over(&wound.spiral, inward),
            material: slab_material(&self.plan, place, (level + inward, wind, ripple)),
            casts_shadow: false,
            solid: true,
        })
    }

    // The part `place` of the wall, which shows the part `shown` of its
    // content.
    pub(super) fn patch(&self, place: Rect, shown: (Rect, TextureEdges)) -> Patch {
        let wind = 0.0;
        let spiral = Spiral::new(&self.plan, self.window, wind);
        Patch {
            wind,
            sheet: Sheet::over(&spiral, place, self.plan.tile * PATCH_CELL, shown),
        }
    }

    pub(super) fn wound_patch(&self, patch: &mut Patch, wind: f32) -> Arc<Mesh> {
        if patch.wind.to_bits() != wind.to_bits() {
            let spiral = Spiral::new(&self.plan, self.window, wind);
            patch.sheet = patch.sheet.rewound(&spiral);
            patch.wind = wind;
        }
        patch.sheet.mesh()
    }

    // The rings for a wall wound by `wind`.
    fn wound_by(&self, wind: f32) -> Ref<'_, Wound> {
        if self.wound.borrow().wind.to_bits() != wind.to_bits() {
            let wound = self.wound.borrow().rewound(&self.plan, self.window, wind);
            self.wound.replace(wound);
        }
        self.wound.borrow()
    }

    // How many steps in the copies stand that show during a step of the
    // fall.
    fn in_view(&self, wound: &Wound) -> RangeInclusive<i32> {
        let Wound { spiral, rings, .. } = wound;
        let (first, last) = rings[0].shown(spiral, self.reach(spiral), LEAST_COPY);
        first..=last
    }

    // How far the window's farthest corner lies from the copies' centre.
    fn reach(&self, spiral: &Spiral) -> f32 {
        let centre = spiral.centre();
        (centre.x.max(self.window.width - centre.x))
            .hypot(centre.y.max(self.window.height - centre.y))
    }

    // The copies whose plates show a number a person can read.
    pub(super) fn numbered(&self, wind: f32) -> RangeInclusive<i32> {
        *self.in_view(&self.wound_by(wind)).start()..=NUMBERED
    }

    // A digit's place on the copy `inward` steps from `level`.
    pub(super) fn digit_place(&self, (level, inward): (i32, i32), wind: f32) -> (Mat4, Material) {
        let spiral = Spiral::new(&self.plan, self.window, wind);
        (over(&spiral, inward), digit_material(level + inward))
    }

    // The cut of a wall wound by `wind`, from the centre past the window's
    // edge.
    pub(super) fn cut(&self, wind: f32) -> impl Iterator<Item = Point> {
        let spiral = Spiral::new(&self.plan, self.window, wind);
        spiral.cut(LEAST_COPY, self.reach(&spiral))
    }

    // How the point `at` of a copy, which shows at `shown`, moves on the
    // window for each point it moves right on a wall wound by `wind`.
    pub(super) fn step_right(&self, wind: f32, at: Point, shown: Point) -> Point {
        Spiral::new(&self.plan, self.window, wind).step_right(at, shown)
    }

    // Where the fall within a step puts the copies.
    pub(super) fn fall(&self, within: f32, wind: f32) -> Mat4 {
        Spiral::new(&self.plan, self.window, wind).fall(within)
    }
}
