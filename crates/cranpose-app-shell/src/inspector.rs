//! Developer inspection drawn outside the application's composition and semantics.

use std::fmt::Debug;

use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_render_common::{RenderScene, Renderer};
use cranpose_ui::{Key, KeyEvent, KeyEventType, SemanticsTree};
use cranpose_ui_graphics::{EdgeInsets, Point, Rect, Size};

use crate::{AppShell, RootSurface, ShellApp, SurfaceMut};

#[path = "inspector_draw.rs"]
mod draw;

/// The application's visual presentation while inspecting accessibility.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InspectorMode {
    /// Draw the application normally.
    #[default]
    Normal,
    /// Draw accessibility bounds and reading-order numbers over the application.
    Overlay,
    /// Cover the application with its accessible controls and labels.
    Accessibility,
}

/// An inspector control, independent of the application's actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorAction {
    /// Open or close the inspector.
    Toggle,
    /// Drag the floating panel by its title bar.
    Move,
    /// Show the normal application.
    Normal,
    /// Show accessibility outlines.
    Overlay,
    /// Show only the accessibility representation.
    Accessibility,
    /// Select a control by its screen bounds without activating it.
    Pick,
    /// Select the previous accessible element.
    Previous,
    /// Select the next accessible element.
    Next,
    /// Scroll the selected element's properties toward the beginning.
    DetailsUp,
    /// Scroll the selected element's properties toward the end.
    DetailsDown,
    /// Select an element at its reading-order index.
    Select(usize),
}

/// A sanitized platform-projection element for developer inspection.
#[derive(Clone, Debug, PartialEq)]
pub struct InspectorNode {
    /// The application node owning this accessible element.
    pub node_id: NodeId,
    /// The identity of a virtual canvas child, when present.
    pub canvas_key: Option<u64>,
    /// Accessible bounds in surface-local logical pixels.
    pub bounds: Rect,
    /// Accessible name and role for the reading-order list.
    pub label: String,
    /// Accessible properties and actions, with password values excluded.
    pub details: String,
    /// Whether the application reports this element as focused.
    pub focused: bool,
    /// An actionable naming issue to mark in the overlay.
    pub issue: bool,
}

/// A visible inspector control and its logical hit bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct InspectorControl {
    /// The operation performed by this control.
    pub action: InspectorAction,
    /// Bounds shared by rendering and pointer dispatch.
    pub bounds: Rect,
}

/// A read-only snapshot of developer UI, separate from application semantics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InspectorState {
    /// Whether the inspector panel is open.
    pub open: bool,
    /// The selected visual mode.
    pub mode: InspectorMode,
    /// Whether the next application press selects an element.
    pub picking: bool,
    /// Elements in the shared projection's reading order.
    pub nodes: Vec<InspectorNode>,
    /// The selected element's index in `nodes`.
    pub selected: Option<usize>,
    /// The first visible line of the selected element's properties.
    pub detail_offset: usize,
    /// Visible developer controls for deterministic robot input.
    pub controls: Vec<InspectorControl>,
    /// User-positioned launcher origin in logical pixels, clamped to the surface.
    pub launcher_position: Option<Point>,
    /// User-positioned panel origin in logical pixels, clamped to the surface.
    pub panel_position: Option<Point>,
}

/// Projects a surface's semantics tree using the same policy as its platform bridge, given
/// the window bounds of each node the surface's scene draws: where its layers show it.
pub type InspectorProjector = fn(&SemanticsTree, &HashMap<NodeId, Rect>) -> Vec<InspectorNode>;

#[derive(Default)]
pub(crate) struct DeveloperInspector {
    pub(crate) state: InspectorState,
    revision: Option<u64>,
    viewport: Option<Size>,
    /// The window's edges the system draws on; the controls stay inside.
    insets: EdgeInsets,
    pub(crate) dirty: bool,
    pub(crate) pointer_captured: bool,
    keyboard: bool,
    installed: bool,
    drag: Option<InspectorDrag>,
}

struct InspectorDrag {
    action: InspectorAction,
    start: Point,
    origin: Point,
    moved: bool,
}

impl DeveloperInspector {
    /// The part of the window outside the system's edges, where the
    /// controls go.
    fn area(&self) -> Rect {
        let viewport = self.viewport.unwrap_or_default();
        let insets = self.insets;
        Rect {
            x: insets.left.min(viewport.width),
            y: insets.top.min(viewport.height),
            width: (viewport.width - insets.left - insets.right).max(0.0),
            height: (viewport.height - insets.top - insets.bottom).max(0.0),
        }
    }

    fn apply(&mut self, action: InspectorAction) {
        match action {
            InspectorAction::Move => return,
            InspectorAction::Toggle => {
                self.state.open = !self.state.open;
                self.state.picking = false;
                self.keyboard = self.state.open;
                if !self.state.open {
                    self.state.mode = InspectorMode::Normal;
                    self.state.nodes.clear();
                    self.state.selected = None;
                    self.revision = None;
                }
            }
            InspectorAction::Normal => self.state.mode = InspectorMode::Normal,
            InspectorAction::Overlay => self.state.mode = InspectorMode::Overlay,
            InspectorAction::Accessibility => self.state.mode = InspectorMode::Accessibility,
            InspectorAction::Pick => self.state.picking = !self.state.picking,
            InspectorAction::Previous => self.select_relative(false),
            InspectorAction::Next => self.select_relative(true),
            InspectorAction::DetailsUp => {
                self.state.detail_offset = self.state.detail_offset.saturating_sub(3);
            }
            InspectorAction::DetailsDown => {
                let count = draw::detail_line_count(&self.state, self.area());
                self.state.detail_offset =
                    (self.state.detail_offset + 3).min(count.saturating_sub(1));
            }
            InspectorAction::Select(index) => {
                self.state.selected = (index < self.state.nodes.len()).then_some(index);
                self.state.detail_offset = 0;
            }
        }
        self.dirty = true;
    }

    fn select_relative(&mut self, forward: bool) {
        self.state.detail_offset = 0;
        let len = self.state.nodes.len();
        if len == 0 {
            self.state.selected = None;
            return;
        }
        self.state.selected = Some(match self.state.selected {
            Some(index) if forward => (index + 1) % len,
            Some(index) => (index + len - 1) % len,
            None if forward => 0,
            None => len - 1,
        });
    }

    fn replace_nodes(&mut self, nodes: Vec<InspectorNode>) {
        if self.state.nodes == nodes {
            return;
        }
        let identity = self
            .state
            .selected
            .and_then(|index| self.state.nodes.get(index))
            .map(|node| (node.node_id, node.canvas_key));
        self.state.selected = identity.and_then(|identity| {
            nodes
                .iter()
                .position(|node| (node.node_id, node.canvas_key) == identity)
        });
        self.state.detail_offset = 0;
        self.state.nodes = nodes;
        self.dirty = true;
    }

    fn pick(&mut self, x: f32, y: f32) {
        self.state.selected = self
            .state
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.bounds.contains(x, y))
            .min_by(|(_, a), (_, b)| {
                (a.bounds.width * a.bounds.height).total_cmp(&(b.bounds.width * b.bounds.height))
            })
            .map(|(index, _)| index);
        self.state.picking = false;
        self.state.detail_offset = 0;
        self.keyboard = true;
        self.dirty = true;
    }

    fn start_drag(&mut self, action: InspectorAction, x: f32, y: f32) {
        let area = self.area();
        let bounds = if action == InspectorAction::Move {
            draw::panel_bounds(&self.state, area)
        } else {
            draw::launcher_bounds(&self.state, area)
        };
        self.drag = Some(InspectorDrag {
            action,
            start: Point { x, y },
            origin: Point {
                x: bounds.x,
                y: bounds.y,
            },
            moved: false,
        });
    }

    fn move_pointer(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.drag else {
            return false;
        };
        let dx = x - drag.start.x;
        let dy = y - drag.start.y;
        drag.moved |= dx * dx + dy * dy >= 16.0;
        if !drag.moved {
            return false;
        }
        let position = Some(Point {
            x: drag.origin.x + dx,
            y: drag.origin.y + dy,
        });
        if drag.action == InspectorAction::Move {
            self.state.panel_position = position;
        } else {
            self.state.launcher_position = position;
        }
        self.dirty = true;
        true
    }

    pub(crate) fn release_pointer(&mut self) -> bool {
        if !std::mem::take(&mut self.pointer_captured) {
            return false;
        }
        if let Some(drag) = self.drag.take()
            && !drag.moved
            && drag.action != InspectorAction::Move
        {
            self.apply(drag.action);
        }
        true
    }

    pub(crate) fn cancel_pointer(&mut self) {
        self.pointer_captured = false;
        self.drag = None;
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R: Renderer> AppShell<R>
where
    R::Error: Debug,
{
    /// Installs or disables the developer inspector without adding application nodes.
    ///
    /// Hosts install the platform projection in debug builds. `None` removes all
    /// inspector drawing and input handling, including on secondary surfaces.
    pub fn set_inspector_projector(&mut self, projector: Option<InspectorProjector>) {
        self.app.inspector_projector = projector;
        for surface in &mut self.surfaces {
            surface.inspector = DeveloperInspector {
                insets: surface.inspector.insets,
                dirty: true,
                ..Default::default()
            };
            if projector.is_none() {
                surface.renderer.set_inspector_overlay(None);
            }
            surface.is_dirty = true;
        }
    }

    /// The edges of the primary window the system draws on, such as a
    /// phone's status bar, its rounded corners and its home indicator. The
    /// developer inspector keeps its controls inside them, where they can be
    /// reached.
    pub fn set_safe_area(&mut self, insets: EdgeInsets) {
        let surface = &mut self.surfaces[0];
        if surface.inspector.insets != insets {
            surface.inspector.insets = insets;
            surface.inspector.dirty = true;
            surface.is_dirty = true;
        }
    }

    /// The primary surface's inspector state, independent of application semantics.
    pub fn inspector_state(&self) -> &InspectorState {
        &self.surfaces[0].inspector.state
    }
}

impl<R: Renderer> SurfaceMut<'_, R>
where
    R::Error: Debug,
{
    /// This surface's developer UI and projected application elements.
    pub fn inspector_state(&self) -> &InspectorState {
        &self.surface().inspector.state
    }

    pub(crate) fn inspector_owns_keyboard(&self) -> bool {
        let inspector = &self.surface().inspector;
        inspector.state.open && inspector.keyboard
    }

    pub(crate) fn inspector_blocks_pointer(&self, x: f32, y: f32) -> bool {
        let inspector = &self.surface().inspector;
        self.shell_app_ref().inspector_projector.is_some()
            && (inspector.pointer_captured
                || inspector.state.picking
                || inspector
                    .state
                    .controls
                    .iter()
                    .any(|control| control.bounds.contains(x, y))
                || (inspector.state.open
                    && draw::panel_bounds(&inspector.state, inspector.area()).contains(x, y)))
    }

    pub(crate) fn inspector_move(&mut self, x: f32, y: f32) -> bool {
        self.surface_mut().inspector.move_pointer(x, y)
    }

    pub(crate) fn inspector_scroll(&mut self, delta: f32) -> bool {
        let (x, y) = self.surface().cursor;
        if !self.inspector_blocks_pointer(x, y) {
            return false;
        }
        let inspector = &mut self.surface_mut().inspector;
        if inspector.state.open && delta != 0.0 {
            inspector.apply(if delta < 0.0 {
                InspectorAction::DetailsDown
            } else {
                InspectorAction::DetailsUp
            });
            self.mark_dirty();
        }
        true
    }

    pub(crate) fn inspector_press(&mut self, x: f32, y: f32) -> bool {
        if self.shell_app_ref().inspector_projector.is_none() {
            return false;
        }
        let inspector = &mut self.surface_mut().inspector;
        let action = inspector
            .state
            .controls
            .iter()
            .find(|control| control.bounds.contains(x, y))
            .map(|control| control.action);
        let consumed = if let Some(action) = action {
            if action == InspectorAction::Move || !inspector.state.open || inspector.state.picking {
                inspector.start_drag(action, x, y);
            } else {
                inspector.apply(action);
            }
            inspector.keyboard = inspector.state.open;
            true
        } else if inspector.state.open && inspector.state.picking {
            inspector.pick(x, y);
            true
        } else {
            inspector.keyboard = false;
            inspector.state.open
                && draw::panel_bounds(&inspector.state, inspector.area()).contains(x, y)
        };
        if consumed {
            inspector.keyboard = inspector.state.open;
            inspector.pointer_captured = true;
            self.mark_dirty();
        }
        consumed
    }

    pub(crate) fn inspector_key(&mut self, event: &KeyEvent) -> bool {
        if self.shell_app_ref().inspector_projector.is_none() {
            return false;
        }
        let inspector = &mut self.surface_mut().inspector;
        let action = if inspector.state.open && inspector.keyboard {
            match event.key() {
                Key::Escape => Some(InspectorAction::Toggle),
                Key::DirectionUp | Key::DirectionLeft => Some(InspectorAction::Previous),
                Key::DirectionDown | Key::DirectionRight => Some(InspectorAction::Next),
                Key::One => Some(InspectorAction::Normal),
                Key::Two => Some(InspectorAction::Overlay),
                Key::Three => Some(InspectorAction::Accessibility),
                Key::P => Some(InspectorAction::Pick),
                Key::PageUp => Some(InspectorAction::DetailsUp),
                Key::PageDown => Some(InspectorAction::DetailsDown),
                _ => None,
            }
        } else {
            None
        };
        let Some(action) = action else {
            return inspector.state.open && inspector.keyboard;
        };
        if event.type_() == KeyEventType::KeyDown {
            inspector.apply(action);
            self.mark_dirty();
        }
        true
    }
}

pub(crate) fn refresh<R: Renderer>(
    app: &mut ShellApp,
    surface: &mut RootSurface<R>,
    revision: u64,
) -> bool {
    match app.inspector_projector {
        Some(projector) => refresh_with(app, surface, revision, projector),
        None => false,
    }
}

/// Brings the inspector overlay of `surface` up to date. Out of line, as an
/// app seldom installs the inspector.
#[inline(never)]
fn refresh_with<R: Renderer>(
    app: &mut ShellApp,
    surface: &mut RootSurface<R>,
    revision: u64,
    projector: InspectorProjector,
) -> bool {
    let viewport = surface.viewport_size();
    if surface.inspector.viewport != Some(viewport) {
        surface.inspector.viewport = Some(viewport);
        surface.inspector.dirty = true;
    }
    if surface.inspector.state.open && surface.inspector.revision != Some(revision) {
        surface.semantics_tree_in_context(app);
        let mut bounds = HashMap::default();
        surface
            .renderer
            .scene()
            .node_window_bounds(&mut |node_id, rect| {
                bounds.insert(node_id, rect);
            });
        let nodes = surface
            .semantics_tree
            .as_ref()
            .map_or_else(Vec::new, |tree| projector(tree, &bounds));
        surface.inspector.replace_nodes(nodes);
        surface.inspector.revision = Some(revision);
    }
    if !surface.inspector.dirty && surface.inspector.installed {
        return false;
    }
    let area = surface.inspector.area();
    let layer = draw::build(&mut surface.inspector.state, viewport, area);
    surface.renderer.set_inspector_overlay(Some(layer));
    surface.inspector.installed = true;
    surface.inspector.dirty = false;
    true
}

#[cfg(test)]
#[path = "tests/inspector_tests.rs"]
mod tests;
