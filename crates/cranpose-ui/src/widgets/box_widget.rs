//! Box widget implementation

use cranpose_core::NodeId;
use cranpose_ui_layout::Alignment;

use super::layout::{LayoutEnvironment, compose_layout_dyn};
use crate::{layout::policies::BoxMeasurePolicy, modifier::Modifier};

/// Specification for Box layout behavior.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxSpec {
    /// Where children sit inside the box. Defaults to top start.
    pub content_alignment: Alignment,
    /// Whether the box's minimum constraints pass on to its children. Defaults to `false`.
    pub propagate_min_constraints: bool,
}

impl BoxSpec {
    /// Creates a spec with top start alignment and no minimum constraint propagation.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets where children sit inside the box.
    pub fn content_alignment(mut self, alignment: Alignment) -> Self {
        self.content_alignment = alignment;
        self
    }

    /// Sets whether the box's minimum constraints pass on to its children.
    pub fn propagate_min_constraints(mut self, propagate: bool) -> Self {
        self.propagate_min_constraints = propagate;
        self
    }
}

impl Default for BoxSpec {
    fn default() -> Self {
        Self {
            content_alignment: Alignment::TOP_START,
            propagate_min_constraints: false,
        }
    }
}

/// Places children over the same area. `content_alignment` selects each child's
/// position within the box; later children draw above earlier children.
/// Like Compose's, it is inline: a state its content reads recomposes the
/// composable that called it.
///
/// # Example
///
/// ```rust
/// use cranpose_ui::*;
///
/// #[composable]
/// fn Badge() {
///     Box(
///         Modifier::empty()
///             .size_points(100.0, 100.0)
///             .background(Color(0.1, 0.3, 0.9, 1.0)),
///         BoxSpec::default().content_alignment(Alignment::CENTER),
///         || {
///             Text("Centered", Modifier::empty(), TextStyle::default());
///         },
///     );
/// }
/// ```
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
#[inline]
pub fn Box<F>(modifier: Modifier, spec: BoxSpec, mut content: F) -> NodeId
where
    F: FnMut() + 'static,
{
    compose_box(modifier, spec, &mut content)
}

#[inline(never)]
fn compose_box(modifier: Modifier, spec: BoxSpec, content: &mut dyn FnMut()) -> NodeId {
    let _source_scope =
        cranpose_core::__inline_source_scope("Box", file!(), line!(), env!("CARGO_MANIFEST_DIR"));
    let environment = LayoutEnvironment::current();
    let mut policy = BoxMeasurePolicy::new(spec.content_alignment, spec.propagate_min_constraints);
    policy.layout_direction = environment.direction;
    compose_layout_dyn(modifier, &policy, environment, content)
}
