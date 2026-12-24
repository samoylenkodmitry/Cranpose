use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{MutableState, mutableStateOf};
use cranpose_foundation::{
    Constraints, DelegatableNode, DrawModifierNode, FocusState, InvalidationKind,
    LayoutModifierNode, Measurable, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState, PointerEvent, PointerInputNode, SemanticsConfiguration,
    SemanticsNode, Size,
    text::{OutputTransformation, TextFieldLineLimits, TextFieldState, TextRange},
};
use cranpose_ui_graphics::{Brush, Color, Point, Rect, WindowCoordinates};
use cranpose_ui_layout::ceil_to_px;

use crate::{
    text::TextStyle,
    text_field_handle_controller::{TextFieldHandleController, TextFieldHandleMetrics},
    text_field_lines::FieldLines,
    text_field_pan::{CURSOR_WIDTH, FieldPan, TextPanResolver, text_pan},
    text_field_pointer::{FieldGesture, FieldPointer, FieldTouch},
    text_field_presentation::{PresentationCache, TextFieldLayoutHandle},
};

const DEFAULT_CURSOR_COLOR: Color = Color(1.0, 1.0, 1.0, 1.0);
const DEFAULT_SELECTION_COLOR: Color =
    crate::text_selection_colors::DEFAULT_TEXT_SELECTION_COLORS.background_color;

const DEFAULT_LINE_HEIGHT: f32 = 20.0;

// The sizes that a field takes.
#[derive(Clone, Copy)]
struct SizeLimits {
    min: Size,
    max_height: f32,
}

/// What Compose's `textFieldMinSize` lays out to find a field's smallest
/// box: one line of ten 'H's.
const MIN_SIZE_TEXT: &str = "HHHHHHHHHH";

pub(crate) fn intersect_rect(rect: Rect, bounds: Rect) -> Option<Rect> {
    let x0 = rect.x.max(bounds.x);
    let y0 = rect.y.max(bounds.y);
    let x1 = (rect.x + rect.width).min(bounds.x + bounds.width);
    let y1 = (rect.y + rect.height).min(bounds.y + bounds.height);
    (x1 > x0 && y1 > y0).then_some(Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

fn build_focus_handler(
    state: TextFieldState,
    refs: &TextFieldRefs,
    line_limits: TextFieldLineLimits,
    style: &TextStyle,
) -> Rc<dyn crate::text_field_focus::FocusedTextFieldHandler> {
    crate::text_field_handler::TextFieldHandler::new(
        state,
        refs.node_id.get(),
        refs.focus_node.get(),
        line_limits,
        refs.focus_options.get().show_keyboard_on_focus,
        crate::text_field_handler::InputRefs {
            keyboard_options: Rc::clone(&refs.keyboard_options),
            keyboard_action: Rc::clone(&refs.keyboard_action),
            transformation: Rc::clone(&refs.input_transformation),
            secure: refs.is_secure(),
        },
        crate::text_field_handler::CaretGeometryRefs {
            window: Rc::clone(&refs.window),
            content_origin: Rc::clone(&refs.content_origin),
            pan: Rc::clone(&refs.pan),
            wrap_width: Rc::clone(&refs.wrap_width),
            presentation: Rc::clone(&refs.presentation),
            style: style.clone(),
        },
    )
}

pub(crate) fn request_pointer_focus(
    state: TextFieldState,
    refs: &TextFieldRefs,
    line_limits: TextFieldLineLimits,
    style: &TextStyle,
    modal_depth: usize,
) {
    if modal_depth < crate::modal::current_modal_depth() {
        return;
    }
    let routed = refs
        .focus_node
        .get()
        .is_some_and(crate::focus_dispatch::request_focus_in_context);
    if !routed {
        crate::text_field_focus::request_focus(
            Rc::clone(&refs.is_focused),
            build_focus_handler(state, refs, line_limits, style),
            modal_depth,
        );
    }
    if !refs.focus_options.get().show_keyboard_on_focus && *refs.is_focused.borrow() {
        crate::text_input_session::notify_text_input_focus_gained();
    }
}

pub(crate) struct TextFieldFocusBridge {
    state: TextFieldState,
    refs: TextFieldRefs,
    style: TextStyle,
    line_limits: TextFieldLineLimits,
}

impl TextFieldFocusBridge {
    /// The focus target of the field with these refs.
    pub(crate) fn handle(
        state: TextFieldState,
        refs: TextFieldRefs,
        style: TextStyle,
        line_limits: TextFieldLineLimits,
    ) -> Rc<dyn crate::focus_dispatch::FocusTargetHandle> {
        Rc::new(Self {
            state,
            refs,
            style,
            line_limits,
        })
    }
}

impl crate::focus_dispatch::FocusTargetHandle for TextFieldFocusBridge {
    fn set_focus_state(&self, state: FocusState) {
        if state.is_focused() {
            crate::text_field_focus::request_focus(
                Rc::clone(&self.refs.is_focused),
                build_focus_handler(self.state, &self.refs, self.line_limits, &self.style),
                self.refs.focus_options.get().modal_depth,
            );
        } else if crate::text_field_focus::focused_field_node() == self.refs.node_id.get() {
            crate::text_field_focus::clear_focus();
        }
    }
}

#[derive(Clone, Copy)]
struct TextFieldFocusOptions {
    modal_depth: usize,
    show_keyboard_on_focus: bool,
    /// The field holds a secret: no copy or cut, masked semantics.
    secure: bool,
}

#[derive(Clone)]
pub(crate) struct TextFieldRefs {
    pub is_focused: Rc<RefCell<bool>>,
    /// Where the field's content sits in its node: the rect its layout
    /// placed the field at, after every layout modifier before it.
    pub content_origin: Rc<RefCell<crate::modifier::CoordinatorRect>>,
    pub(crate) gesture: Rc<FieldGesture>,
    pub(crate) touch: MutableState<FieldTouch>,
    pub node_id: Rc<Cell<Option<cranpose_core::NodeId>>>,
    /// The node focus and semantics know the field by: the decoration box
    /// around a decorated field, else the field's own node.
    pub focus_node: Rc<Cell<Option<cranpose_core::NodeId>>>,
    pub(crate) pan: Rc<FieldPan>,
    pub direct_manipulation: Rc<Cell<bool>>,
    /// The field's size and window transform, written by layout.
    pub window: Rc<Cell<WindowCoordinates>>,
    pub line_height: Rc<Cell<f32>>,
    pub wrap_width: Rc<Cell<Option<f32>>>,
    focus_options: Rc<Cell<TextFieldFocusOptions>>,
    /// The keyboard the field asks for, read when it gains focus and when
    /// its action runs.
    pub keyboard_options: Rc<Cell<crate::KeyboardOptions>>,
    pub keyboard_action: Rc<RefCell<Option<crate::KeyboardActionHandler>>>,
    pub input_transformation: Rc<RefCell<Option<cranpose_foundation::text::InputTransformation>>>,
    /// The field's text as shown, shared by its layout, drawing, pointer
    /// input, handles and platform caret geometry.
    pub(crate) presentation: Rc<PresentationCache>,
}

impl TextFieldRefs {
    pub(crate) fn new() -> Self {
        Self {
            is_focused: Rc::new(RefCell::new(false)),
            content_origin: Rc::default(),
            gesture: Rc::default(),
            touch: mutableStateOf(FieldTouch::default()),
            node_id: Rc::new(Cell::new(None::<cranpose_core::NodeId>)),
            focus_node: Rc::new(Cell::new(None::<cranpose_core::NodeId>)),
            pan: Rc::default(),
            direct_manipulation: Rc::new(Cell::new(false)),
            window: Rc::new(Cell::new(WindowCoordinates::default())),
            line_height: Rc::new(Cell::new(DEFAULT_LINE_HEIGHT)),
            wrap_width: Rc::new(Cell::new(None::<f32>)),
            focus_options: Rc::new(Cell::new(TextFieldFocusOptions {
                modal_depth: 0,
                show_keyboard_on_focus: true,
                secure: false,
            })),
            keyboard_options: Rc::default(),
            keyboard_action: Rc::default(),
            input_transformation: Rc::default(),
            presentation: Rc::default(),
        }
    }

    /// Tells these refs from any others, so the nodes sharing them can be
    /// keyed by them.
    pub(crate) fn key(&self) -> u64 {
        Rc::as_ptr(&self.is_focused) as usize as u64
    }

    /// Whether the field holds a secret.
    pub(crate) fn is_secure(&self) -> bool {
        self.focus_options.get().secure
    }
}

impl PartialEq for TextFieldRefs {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.is_focused, &other.is_focused)
    }
}

/// The modifier node behind an editable text field. It measures and draws the text, the cursor and
/// the selection, and handles pointer input.
pub struct TextFieldModifierNode {
    state: TextFieldState,
    refs: TextFieldRefs,
    style: TextStyle,
    cursor_brush: Brush,
    selection_brush: Brush,
    line_limits: TextFieldLineLimits,
    cached_revision: u64,
    cached_selection: TextRange,
    node_state: NodeState,
    measured_size: Rc<Cell<Size>>,
    /// [`Self::size_limits`] and the density they were taken at.
    size_limits: Cell<Option<(f32, SizeLimits)>>,
    measured_line_height: Rc<Cell<f32>>,
    measured_wrap_width: Rc<Cell<Option<f32>>>,
    cached_handler: Rc<dyn Fn(PointerEvent)>,
    cached_pan_resolver: TextPanResolver,
    handle_controller: Option<TextFieldHandleController>,
    modal_depth: usize,
    focus_bridge: Option<Rc<dyn crate::focus_dispatch::FocusTargetHandle>>,
    /// A decoration box around the field takes its input, focus and
    /// semantics, sharing its refs; the field only lays out and draws.
    decorated: bool,
    pub(crate) collect_slice: crate::modifier::TextFieldSliceCollector,
}

impl std::fmt::Debug for TextFieldModifierNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextFieldModifierNode")
            .field("text", &debug_text(self.state, self.refs.is_secure()))
            .field("style", &self.style)
            .field("is_focused", &*self.refs.is_focused.borrow())
            .finish()
    }
}

impl TextFieldModifierNode {
    /// Creates a new text field modifier node.
    pub fn new(state: TextFieldState, style: TextStyle) -> Self {
        Self::with_refs(state, style, TextFieldRefs::new(), false)
    }

    fn with_refs(
        state: TextFieldState,
        style: TextStyle,
        refs: TextFieldRefs,
        decorated: bool,
    ) -> Self {
        let refs_line_height = Rc::clone(&refs.line_height);
        let refs_wrap_width = Rc::clone(&refs.wrap_width);
        let line_limits = TextFieldLineLimits::default();
        let cached_handler = FieldPointer {
            state,
            refs: refs.clone(),
            line_limits,
            style: style.clone(),
            modal_depth: 0,
        }
        .handler();
        let cached_pan_resolver = text_pan(state, refs.clone(), line_limits, style.clone());

        Self {
            state,
            refs,
            style,
            cursor_brush: Brush::solid(DEFAULT_CURSOR_COLOR),
            selection_brush: Brush::solid(DEFAULT_SELECTION_COLOR),
            line_limits,
            cached_revision: state.text_revision(),
            cached_selection: state.selection(),
            node_state: NodeState::new(),
            measured_size: Rc::new(Cell::new(Size {
                width: 0.0,
                height: 0.0,
            })),
            size_limits: Cell::new(None),
            measured_line_height: refs_line_height,
            measured_wrap_width: refs_wrap_width,
            cached_handler,
            cached_pan_resolver,
            handle_controller: None,
            modal_depth: 0,
            focus_bridge: None,
            decorated,
            collect_slice: crate::modifier::collect_text_field_slice,
        }
    }

    /// Creates a node with custom line limits.
    pub fn with_line_limits(mut self, line_limits: TextFieldLineLimits) -> Self {
        self.line_limits = line_limits;
        self.rebuild_cached_closures();
        self
    }

    fn rebuild_cached_closures(&mut self) {
        self.cached_handler = FieldPointer {
            state: self.state,
            refs: self.refs.clone(),
            line_limits: self.line_limits,
            style: self.style.clone(),
            modal_depth: self.modal_depth,
        }
        .handler();
        self.cached_pan_resolver = text_pan(
            self.state,
            self.refs.clone(),
            self.line_limits,
            self.style.clone(),
        );
    }

    /// Installs the controller the field publishes live handle metrics to.
    pub fn with_handle_controller(mut self, controller: TextFieldHandleController) -> Self {
        self.handle_controller = Some(controller);
        self
    }

    /// Returns the resolver of how far the field moves its text, by which a renderer moves
    /// the glyphs as the field moves its cursor and its selection.
    pub fn text_pan_resolver(&self) -> TextPanResolver {
        Rc::clone(&self.cached_pan_resolver)
    }

    /// Returns how far the text is scrolled in px: a single line to the left, several lines up.
    pub fn scroll_offset(&self) -> Point {
        self.refs.pan.offset()
    }

    /// Returns the current line limits configuration.
    pub fn line_limits(&self) -> TextFieldLineLimits {
        self.line_limits
    }

    /// Sets the focus state.
    pub fn set_focused(&mut self, focused: bool) {
        let current = *self.refs.is_focused.borrow();
        if current != focused {
            *self.refs.is_focused.borrow_mut() = focused;
            if !focused {
                self.refs.direct_manipulation.set(false);
            }
        }
    }

    /// Returns whether the field is focused.
    pub fn is_focused(&self) -> bool {
        *self.refs.is_focused.borrow()
    }

    pub(crate) fn window_sink(&self) -> Rc<Cell<WindowCoordinates>> {
        Rc::clone(&self.refs.window)
    }

    pub(crate) fn layout_handle(&self) -> TextFieldLayoutHandle {
        TextFieldLayoutHandle::new(
            self.state,
            Rc::clone(&self.measured_wrap_width),
            Rc::clone(&self.refs.presentation),
        )
    }

    /// Returns the current text.
    pub fn text(&self) -> String {
        self.state.text()
    }

    /// The field's text as shown, shared rather than copied.
    pub(crate) fn shown_text(&self) -> crate::text::AnnotatedString {
        self.refs.presentation.get(self.state).shown.clone()
    }

    /// Returns the text style the field lays out and draws with.
    pub fn style(&self) -> &TextStyle {
        &self.style
    }

    /// Returns the current selection.
    pub fn selection(&self) -> TextRange {
        self.state.selection()
    }

    /// Returns the cursor brush for rendering.
    pub fn cursor_brush(&self) -> Brush {
        self.cursor_brush.clone()
    }

    /// Returns the selection brush for rendering selection highlight.
    pub fn selection_brush(&self) -> Brush {
        self.selection_brush.clone()
    }

    /// Where the field's content sits in its node, set by slice collection
    /// and placed by layout; clicks, the caret and the handles map through it.
    pub(crate) fn set_content_origin(&self, origin: crate::modifier::CoordinatorRect) {
        *self.refs.content_origin.borrow_mut() = origin;
    }

    fn wrap_width(&self, available_width: f32) -> Option<f32> {
        (!self.line_limits.is_single_line() && available_width.is_finite() && available_width > 0.0)
            .then_some(available_width)
    }

    // The text laid out, and its size on `density`'s grid: Compose sizes a
    // field's layout as its paragraph's size, `ceil`ed to whole pixels.
    fn text_size(
        &self,
        wrap_width: Option<f32>,
        density: f32,
    ) -> (Size, Rc<crate::text::PreparedTextLayout>) {
        let prepared = crate::text::prepare_text_layout(
            &self.refs.presentation.get(self.state).shown,
            &self.style,
            crate::text::TextLayoutOptions::default(),
            wrap_width,
        );
        let metrics = prepared.metrics();
        self.measured_line_height.set(metrics.line_height);
        (
            Size {
                width: ceil_to_px(metrics.width, density),
                height: ceil_to_px(metrics.height, density),
            },
            prepared,
        )
    }

    // The sizes the field takes. Compose's `textFieldMinSize` gives the
    // smallest: a line of ten 'H's in its style, so an empty field is as tall as
    // a line and wide enough to type into. The limits of its lines count each
    // further line as Compose's `heightInLines` does, by what a second line adds.
    fn size_limits(&self, density: f32) -> SizeLimits {
        if let Some((taken_at, limits)) = self.size_limits.get()
            && taken_at == density
        {
            return limits;
        }
        let measure = |text: &str| {
            crate::text::measure_text(&crate::text::AnnotatedString::from(text), &self.style)
        };
        let first = measure(MIN_SIZE_TEXT);
        let (min_lines, max_lines) = (self.line_limits.min_lines(), self.line_limits.max_lines());
        let limited = !self.line_limits.is_single_line() && max_lines != usize::MAX;
        let further = if min_lines > 1 || limited {
            measure("H\nH").height - measure("H").height
        } else {
            0.0
        };
        let height = |lines: usize| {
            ceil_to_px(
                first.height + further * lines.saturating_sub(1) as f32,
                density,
            )
        };
        let limits = SizeLimits {
            min: Size {
                width: ceil_to_px(first.width, density),
                height: height(min_lines),
            },
            max_height: if limited {
                height(max_lines)
            } else {
                f32::INFINITY
            },
        };
        self.size_limits.set(Some((density, limits)));
        limits
    }

    fn update_cached_state(&mut self) -> bool {
        let revision = self.state.text_revision();
        let selection = self.state.selection();
        let changed = revision != self.cached_revision || selection != self.cached_selection;
        self.cached_revision = revision;
        self.cached_selection = selection;
        changed
    }

    fn intrinsic_height(&self, width: f32, density: f32) -> f32 {
        let limits = self.size_limits(density);
        let text = self.text_size(self.wrap_width(width), density).0;
        text.height.max(limits.min.height).min(limits.max_height)
    }
}

impl DelegatableNode for TextFieldModifierNode {
    fn node_state(&self) -> &NodeState {
        &self.node_state
    }
}

impl ModifierNode for TextFieldModifierNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        self.refs.node_id.set(context.node_id());

        context.invalidate(InvalidationKind::Layout);
        context.invalidate(InvalidationKind::Draw);
        if self.decorated {
            return;
        }
        context.invalidate(InvalidationKind::Semantics);
        self.refs.focus_node.set(context.node_id());

        if let Some(node_id) = context.node_id() {
            let bridge = TextFieldFocusBridge::handle(
                self.state,
                self.refs.clone(),
                self.style.clone(),
                self.line_limits,
            );
            self.focus_bridge = Some(Rc::clone(&bridge));
            crate::focus_dispatch::register_focus_target(node_id, bridge);
        }
    }

    fn on_detach(&mut self) {
        if let (Some(node_id), Some(bridge)) = (self.refs.node_id.get(), self.focus_bridge.take()) {
            crate::focus_dispatch::unregister_focus_target(node_id, &bridge);
        }
    }

    fn as_draw_node(&self) -> Option<&dyn DrawModifierNode> {
        Some(self)
    }

    fn as_draw_node_mut(&mut self) -> Option<&mut dyn DrawModifierNode> {
        Some(self)
    }

    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }

    cranpose_foundation::impl_semantics_node!();

    fn as_pointer_input_node(&self) -> Option<&dyn PointerInputNode> {
        (!self.decorated).then_some(self)
    }

    fn as_pointer_input_node_mut(&mut self) -> Option<&mut dyn PointerInputNode> {
        if self.decorated { None } else { Some(self) }
    }
}

impl LayoutModifierNode for TextFieldModifierNode {
    fn measure(
        &self,
        context: &mut dyn ModifierNodeContext,
        _measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        let density = context.density();
        let wrap_width = self.wrap_width(constraints.max_width);
        self.measured_wrap_width.set(wrap_width);
        let (text, laid) = self.text_size(wrap_width, density);
        self.refs.pan.set_text_height(text.height);
        let SizeLimits { min, max_height } = self.size_limits(density);
        // The minimum joins the constraints' own, as a floor they bound.
        let fit = |length: f32, min: f32, low: f32, high: f32| {
            length.max(min.max(low).min(high)).min(high)
        };
        let size = Size {
            width: fit(
                text.width,
                min.width,
                constraints.min_width,
                constraints.max_width,
            ),
            height: fit(
                text.height.min(max_height),
                min.height,
                constraints.min_height,
                constraints.max_height,
            ),
        };
        self.measured_size.set(size);

        let _ = (self.cached_pan_resolver)(size);

        cranpose_ui_layout::LayoutModifierMeasureResult::with_size(size)
            .with_alignment_lines(laid.alignment_lines())
    }

    // Compose's minimum size is a plain layout modifier, which leaves the
    // intrinsics to the text; an empty text is still a line tall.
    fn min_intrinsic_width(&self, _measurable: &dyn Measurable, _height: f32, density: f32) -> f32 {
        self.text_size(None, density).0.width
    }

    fn max_intrinsic_width(&self, _measurable: &dyn Measurable, _height: f32, density: f32) -> f32 {
        self.text_size(None, density).0.width
    }

    fn min_intrinsic_height(&self, _measurable: &dyn Measurable, width: f32, density: f32) -> f32 {
        self.intrinsic_height(width, density)
    }

    fn max_intrinsic_height(&self, _measurable: &dyn Measurable, width: f32, density: f32) -> f32 {
        self.intrinsic_height(width, density)
    }
}

/// The field's content viewport: its measured text area, or the draw
/// scope's size before the first measure. The draw scope is the field's
/// content rect, already inside the padding declared before the field.
fn content_viewport(measured: Size, size: Size) -> Size {
    let width = if measured.width > 0.0 {
        measured.width
    } else {
        size.width
    };
    let height = if measured.height > 0.0 {
        measured.height
    } else {
        size.height
    };
    Size { width, height }
}

impl DrawModifierNode for TextFieldModifierNode {
    fn create_draw_closure(
        &self,
    ) -> Option<Rc<dyn Fn(&mut cranpose_ui_graphics::DrawScopeDefault)>> {
        use cranpose_ui_graphics::{DrawPrimitive, DrawScope as _};

        let is_focused = Rc::clone(&self.refs.is_focused);
        let state = self.state;
        let content_origin = Rc::clone(&self.refs.content_origin);
        let cursor_brush = self.cursor_brush.clone();
        let style = self.style.clone();
        let cached_line_height = Rc::clone(&self.measured_line_height);
        let measured_size = Rc::clone(&self.measured_size);
        let measured_wrap_width = Rc::clone(&self.measured_wrap_width);
        let pan_resolver = Rc::clone(&self.cached_pan_resolver);
        let handle_controller = self.handle_controller.clone();
        let window = Rc::clone(&self.refs.window);
        let direct_manipulation = Rc::clone(&self.refs.direct_manipulation);
        let presentation_cache = Rc::clone(&self.refs.presentation);

        Some(Rc::new(move |scope| {
            let size = scope.size();
            if !*is_focused.borrow() {
                if let Some(controller) = &handle_controller {
                    controller.publish(TextFieldHandleMetrics {
                        focused: false,
                        direct_manipulation: false,
                        local_to_window: window.get().local_to_window,
                        padding_left: 0.0,
                        padding_top: 0.0,
                        scroll_offset: Point::ZERO,
                        line_height: cached_line_height.get(),
                        glyph_box: crate::text::glyph_line_box(&style, cached_line_height.get()),
                        wrap_width: measured_wrap_width.get(),
                    });
                }
                return;
            }

            let mut primitives = Vec::new();

            let presentation = presentation_cache.get(state);
            let text = presentation.text();
            let selection = state.selection();
            let line_height = cached_line_height.get();

            let viewport = content_viewport(measured_size.get(), size);
            let pan = pan_resolver(viewport).unwrap_or(Point::ZERO);

            if let Some(controller) = &handle_controller {
                controller.publish(TextFieldHandleMetrics {
                    focused: true,
                    direct_manipulation: direct_manipulation.get(),
                    local_to_window: window.get().local_to_window,
                    padding_left: content_origin.borrow().origin().x,
                    padding_top: content_origin.borrow().origin().y,
                    scroll_offset: pan,
                    line_height,
                    glyph_box: crate::text::glyph_line_box(&style, line_height),
                    wrap_width: measured_wrap_width.get(),
                });
            }
            let clip_bounds = Rect::from_size(viewport);

            if let Some(comp_range) = state.composition() {
                let (comp_start, comp_end) = presentation.range_to_shown(comp_range);

                if comp_start < comp_end && comp_end <= text.len() {
                    let underline_brush = Brush::solid(Color(0.8, 0.8, 0.8, 0.8));
                    let underline_height: f32 = 2.0;

                    let lines =
                        FieldLines::of(&presentation.shown, &style, measured_wrap_width.get());
                    for line_rect in lines.range_rects(comp_start..comp_end) {
                        let underline_rect = Rect {
                            x: line_rect.x - pan.x,
                            y: line_rect.y - pan.y + line_rect.height - underline_height,
                            width: line_rect.width,
                            height: underline_height,
                        };
                        if let Some(clipped) = intersect_rect(underline_rect, clip_bounds) {
                            primitives.push(DrawPrimitive::Rect {
                                rect: clipped,
                                brush: underline_brush.clone(),
                                stroke: None,
                            });
                        }
                    }
                }
            }

            if crate::cursor_animation::draws_caret(!selection.collapsed()) {
                let pos = presentation.to_shown(selection.start);
                let lines = FieldLines::of(&presentation.shown, &style, measured_wrap_width.get());
                let caret = lines.caret(pos, crate::text_selection::LineAffinity::Upstream);
                let cursor_rect = Rect {
                    x: caret.x - pan.x,
                    y: caret.y - pan.y,
                    width: CURSOR_WIDTH,
                    ..caret
                };

                if let Some(clipped) = intersect_rect(cursor_rect, clip_bounds) {
                    primitives.push(DrawPrimitive::Rect {
                        rect: clipped,
                        brush: cursor_brush.clone(),
                        stroke: None,
                    });
                }
            }

            scope.push_recorded(primitives);
        }))
    }

    fn create_behind_draw_closure(
        &self,
    ) -> Option<Rc<dyn Fn(&mut cranpose_ui_graphics::DrawScopeDefault)>> {
        use cranpose_ui_graphics::{DrawPrimitive, DrawScope as _};

        let is_focused = Rc::clone(&self.refs.is_focused);
        let state = self.state;
        let selection_brush = self.selection_brush.clone();
        let style = self.style.clone();
        let measured_size = Rc::clone(&self.measured_size);
        let measured_wrap_width = Rc::clone(&self.measured_wrap_width);
        let pan_resolver = Rc::clone(&self.cached_pan_resolver);
        let presentation_cache = Rc::clone(&self.refs.presentation);

        Some(Rc::new(move |scope| {
            let size = scope.size();
            if !*is_focused.borrow() {
                return;
            }
            let selection = state.selection();
            if selection.collapsed() {
                return;
            }
            let presentation = presentation_cache.get(state);
            let (selection_start, selection_end) = presentation.range_to_shown(selection);
            let viewport = content_viewport(measured_size.get(), size);
            let pan = pan_resolver(viewport).unwrap_or(Point::ZERO);
            let clip_bounds = Rect::from_size(viewport);

            let mut primitives = Vec::new();
            let lines = FieldLines::of(&presentation.shown, &style, measured_wrap_width.get());
            for sel_rect in lines.range_rects(selection_start..selection_end) {
                let sel_rect = Rect {
                    x: sel_rect.x - pan.x,
                    y: sel_rect.y - pan.y,
                    ..sel_rect
                };
                if let Some(clipped) = intersect_rect(sel_rect, clip_bounds) {
                    primitives.push(DrawPrimitive::Rect {
                        rect: clipped,
                        brush: selection_brush.clone(),
                        stroke: None,
                    });
                }
            }
            scope.push_recorded(primitives);
        }))
    }
}

impl SemanticsNode for TextFieldModifierNode {
    fn merge_semantics(&self, config: &mut SemanticsConfiguration) {
        if !self.decorated {
            merge_text_field_semantics(self.state, self.line_limits, self.refs.is_secure(), config);
        }
    }

    /// Neither modal nor hidden, but the field's text and selection are read
    /// live from its state, which an app may set without touching the node.
    fn reach(&self) -> cranpose_foundation::SemanticsReach {
        cranpose_foundation::SemanticsReach {
            merges_live_state: true,
            ..cranpose_foundation::SemanticsReach::default()
        }
    }
}

/// What an editable field tells accessibility, from the node that takes its
/// input.
/// A field's text for debug output: its length alone when it is a secret.
fn debug_text(state: TextFieldState, secure: bool) -> String {
    if secure {
        state.with_text(|text| format!("<{} secret bytes>", text.len()))
    } else {
        state.text()
    }
}

pub(crate) fn merge_text_field_semantics(
    state: TextFieldState,
    line_limits: TextFieldLineLimits,
    secure: bool,
    config: &mut SemanticsConfiguration,
) {
    if secure {
        // A reader hears one dot for each character, as native password
        // fields read, and never the text.
        config.password = true;
        config.text = Some(state.with_text(|text| {
            unicode_segmentation::UnicodeSegmentation::graphemes(text, true)
                .map(|_| '\u{2022}')
                .collect()
        }));
    } else {
        let text = state.text();
        if config.content_description.is_none() {
            config.content_description = Some(text.clone());
        }
        config.text = Some(text);
    }
    config.is_editable_text = true;
    config.is_clickable = true;
    config.multiline = !matches!(line_limits, TextFieldLineLimits::SingleLine);
    config.set_text = Some(cranpose_foundation::SemanticsSetText::new(move |text| {
        state.set_text(text)
    }));
    config.set_selection = Some(cranpose_foundation::SemanticsSetSelection::new(
        move |anchor, focus| {
            let (anchor, focus) = state.with_text(|text| {
                (
                    text.floor_char_boundary(anchor),
                    text.floor_char_boundary(focus),
                )
            });
            state.set_selection(TextRange::new(anchor, focus));
            crate::cursor_animation::reset_cursor_blink();
            crate::request_render_invalidation();
            true
        },
    ));
    config.text_selection = Some(state.selection());
}

impl PointerInputNode for TextFieldModifierNode {
    fn on_pointer_event(
        &mut self,
        _context: &mut dyn ModifierNodeContext,
        _event: &PointerEvent,
    ) -> bool {
        false
    }

    fn hit_test(&self, x: f32, y: f32) -> bool {
        let size = self.measured_size.get();
        x >= 0.0 && x <= size.width && y >= 0.0 && y <= size.height
    }

    fn pointer_input_handler(&self) -> Option<Rc<dyn Fn(PointerEvent)>> {
        Some(Rc::clone(&self.cached_handler))
    }
}

/// Element that creates and updates `TextFieldModifierNode` instances.
///
/// This follows the modifier element pattern where the element is responsible for:
/// - Creating new nodes (via `create`)
/// - Updating existing nodes when properties change (via `update`)
/// - Declaring capabilities (LAYOUT | DRAW | SEMANTICS)
#[derive(Clone)]
pub struct TextFieldElement {
    state: TextFieldState,
    style: TextStyle,
    cursor_color: Color,
    selection_color: Color,
    line_limits: TextFieldLineLimits,
    show_keyboard_on_focus: bool,
    keyboard_options: crate::KeyboardOptions,
    /// Left out of equality and hashing: the element updates its node in
    /// every composition, which hands the node the latest closure.
    keyboard_action: Option<crate::KeyboardActionHandler>,
    /// Left out of equality and hashing, as `keyboard_action` is.
    input_transformation: Option<cranpose_foundation::text::InputTransformation>,
    /// Compared by identity and left out of hashing.
    output_transformation: Option<OutputTransformation>,
    secure: bool,
    handle_controller: Option<TextFieldHandleController>,
    modal_depth: usize,
    decorator: Option<TextFieldRefs>,
}

impl TextFieldElement {
    /// Creates a new text field element.
    pub fn new(state: TextFieldState, style: TextStyle) -> Self {
        Self {
            state,
            style,
            cursor_color: DEFAULT_CURSOR_COLOR,
            selection_color: DEFAULT_SELECTION_COLOR,
            line_limits: TextFieldLineLimits::default(),
            show_keyboard_on_focus: true,
            keyboard_options: crate::KeyboardOptions::default(),
            keyboard_action: None,
            input_transformation: None,
            output_transformation: None,
            secure: false,
            handle_controller: None,
            modal_depth: 0,
            decorator: None,
        }
    }

    /// Hands the field's input, focus and semantics to the decoration box
    /// that shares `refs`.
    pub(crate) fn decorated_by(mut self, refs: TextFieldRefs) -> Self {
        self.decorator = Some(refs);
        self
    }

    /// Creates an element with custom cursor color.
    pub fn with_cursor_color(mut self, color: Color) -> Self {
        self.cursor_color = color;
        self
    }

    /// Creates an element whose selection highlight is drawn in `color`.
    pub fn with_selection_color(mut self, color: Color) -> Self {
        self.selection_color = color;
        self
    }

    /// Creates an element with custom line limits.
    pub fn with_line_limits(mut self, line_limits: TextFieldLineLimits) -> Self {
        self.line_limits = line_limits;
        self
    }

    /// Sets whether focus opens the software keyboard. A pointer tap always
    /// requests it, including when the field is already focused.
    pub fn with_show_keyboard_on_focus(mut self, show: bool) -> Self {
        self.show_keyboard_on_focus = show;
        self
    }

    /// Sets the software keyboard the field asks for, and what runs its
    /// action key.
    pub fn with_keyboard(
        mut self,
        options: crate::KeyboardOptions,
        action: Option<crate::KeyboardActionHandler>,
    ) -> Self {
        self.keyboard_options = options;
        self.keyboard_action = action;
        self
    }

    /// Sets what changes or rejects each edit the person makes.
    pub fn with_input_transformation(
        mut self,
        transformation: Option<cranpose_foundation::text::InputTransformation>,
    ) -> Self {
        self.input_transformation = transformation;
        self
    }

    /// Sets how the field shows its text.
    pub fn with_output_transformation(
        mut self,
        transformation: Option<OutputTransformation>,
    ) -> Self {
        self.output_transformation = transformation;
        self
    }

    /// Marks the field as holding a secret: no copy or cut, semantics and
    /// debug output without its text.
    pub(crate) fn secure(mut self, secure: bool) -> Self {
        self.secure = secure;
        self
    }

    /// Installs the finger-handle metrics channel shared with the composable.
    pub fn with_handle_controller(mut self, controller: TextFieldHandleController) -> Self {
        self.handle_controller = Some(controller);
        self
    }

    /// Sets the modal depth this field was composed at (see
    /// [`crate::modal::local_modal_depth`]).
    pub fn with_modal_depth(mut self, depth: usize) -> Self {
        self.modal_depth = depth;
        self
    }

    /// Gives the field's refs what its input reads when it runs: keyboard,
    /// action handler and transformations.
    fn hand_input_options_to(&self, refs: &TextFieldRefs) {
        refs.keyboard_options.set(self.keyboard_options);
        refs.keyboard_action.replace(self.keyboard_action.clone());
        refs.input_transformation
            .replace(self.input_transformation.clone());
        refs.presentation
            .set_transformation(self.output_transformation.clone());
        if let Some(controller) = &self.handle_controller {
            controller.adopt_refs(refs);
        }
    }
}

impl std::fmt::Debug for TextFieldElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextFieldElement")
            .field("text", &debug_text(self.state, self.secure))
            .field("style", &self.style)
            .field("cursor_color", &self.cursor_color)
            .finish()
    }
}

impl Hash for TextFieldElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.state.id().hash(state);
        for color in [self.cursor_color, self.selection_color] {
            [color.0, color.1, color.2, color.3]
                .map(f32::to_bits)
                .hash(state);
        }
        self.style.render_hash().hash(state);
        self.line_limits.hash(state);
        self.show_keyboard_on_focus.hash(state);
        self.keyboard_options.hash(state);
        self.secure.hash(state);
        self.modal_depth.hash(state);
        self.decorator.as_ref().map(TextFieldRefs::key).hash(state);
    }
}

impl PartialEq for TextFieldElement {
    fn eq(&self, other: &Self) -> bool {
        self.state == other.state
            && self.style == other.style
            && self.cursor_color == other.cursor_color
            && self.selection_color == other.selection_color
            && self.line_limits == other.line_limits
            && self.show_keyboard_on_focus == other.show_keyboard_on_focus
            && self.keyboard_options == other.keyboard_options
            && self.output_transformation == other.output_transformation
            && self.secure == other.secure
            && self.modal_depth == other.modal_depth
            && self.decorator == other.decorator
    }
}

impl Eq for TextFieldElement {}

impl ModifierNodeElement for TextFieldElement {
    type Node = TextFieldModifierNode;

    fn create(&self) -> Self::Node {
        let refs = self.decorator.clone().unwrap_or_else(TextFieldRefs::new);
        let decorated = self.decorator.is_some();
        let mut node =
            TextFieldModifierNode::with_refs(self.state, self.style.clone(), refs, decorated)
                .with_line_limits(self.line_limits);
        node.cursor_brush = Brush::solid(self.cursor_color);
        node.selection_brush = Brush::solid(self.selection_color);
        node.modal_depth = self.modal_depth;
        node.refs.focus_options.set(TextFieldFocusOptions {
            modal_depth: self.modal_depth,
            show_keyboard_on_focus: self.show_keyboard_on_focus,
            secure: self.secure,
        });
        self.hand_input_options_to(&node.refs);
        if let Some(controller) = self.handle_controller.clone() {
            node = node.with_handle_controller(controller);
        }
        node.rebuild_cached_closures();
        node
    }

    fn update(&self, node: &mut Self::Node) {
        node.state = self.state;
        if node.style != self.style {
            node.size_limits.set(None);
            node.style = self.style.clone();
        }
        node.cursor_brush = Brush::solid(self.cursor_color);
        node.selection_brush = Brush::solid(self.selection_color);
        if node.line_limits != self.line_limits {
            node.size_limits.set(None);
            node.line_limits = self.line_limits;
        }
        node.handle_controller.clone_from(&self.handle_controller);
        node.modal_depth = self.modal_depth;
        let previous_focus_options = node.refs.focus_options.replace(TextFieldFocusOptions {
            modal_depth: self.modal_depth,
            show_keyboard_on_focus: self.show_keyboard_on_focus,
            secure: self.secure,
        });
        if self.show_keyboard_on_focus
            && !previous_focus_options.show_keyboard_on_focus
            && *node.refs.is_focused.borrow()
        {
            crate::text_input_session::notify_text_input_focus_gained();
        }
        self.hand_input_options_to(&node.refs);
        node.rebuild_cached_closures();

        if node.update_cached_state() {}
    }

    /// A decorated field's node shares its decoration's refs, so it is
    /// never handed to a field decorated by another.
    fn key(&self) -> Option<u64> {
        self.decorator.as_ref().map(TextFieldRefs::key)
    }

    fn capabilities(&self) -> NodeCapabilities {
        let drawn = NodeCapabilities::LAYOUT | NodeCapabilities::DRAW | NodeCapabilities::SEMANTICS;
        if self.decorator.is_some() {
            drawn
        } else {
            drawn | NodeCapabilities::POINTER_INPUT
        }
    }

    fn always_update(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "tests/text_field_modifier_node_tests.rs"]
mod tests;
