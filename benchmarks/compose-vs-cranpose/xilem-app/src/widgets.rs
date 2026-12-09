//! Masonry widgets the gauntlet and the patchwork need and Xilem has none of,
//! each with its view: a frame clock, a row that wraps, a box that holds one
//! child (and measures, scrolls or turns it), a column that follows its end,
//! drawings, text in several colors or under a gradient, and a virtual list
//! that scrolls to an item.

use std::{ops::Range, sync::OnceLock};

use perf_data::{
    AVATAR_COUNT, AVATAR_SIZE, CHAT_GIF, GAUNTLET_SPARK_POINTS, PATCHWORK_CHART_POINTS,
    PATCHWORK_CHART_STROKE, WALL_GAP, avatar_rgba, patchwork_chart_rgb, patchwork_chart_value,
    spark_value,
};
use xilem::{
    Blob, Color, FontWeight, ImageBrush, ImageFormat, Pod, TextAlign, ViewCtx, WidgetView,
    core::{
        AppendVec, ElementSplice, MessageCtx, MessageResult, Mut, SuperElement, View, ViewElement,
        ViewId, ViewMarker, ViewPathTracker as _, ViewSequence,
    },
    masonry::{
        TextAlignOptions,
        accesskit::{Node, Role},
        core::{
            AccessCtx, BrushIndex, ChildrenIds, FromDynWidget, LayoutCtx, MeasureCtx, NewWidget,
            NoAction, PaintCtx, PropertiesMut, PropertiesRef, RegisterCtx, StyleProperty, Update,
            UpdateCtx, Widget, WidgetMut, WidgetPod, render_text,
        },
        imaging::Painter,
        kurbo::{
            Affine, Axis, BezPath, Circle, Point, Rect, RoundedRect, Shape as _, Size, Stroke, Vec2,
        },
        layout::{LayoutSize, LenDef, LenReq, Length, UnitPoint},
        parley::{FontContext, Layout, LayoutContext, LineHeight},
        peniko::{Brush, Gradient, ImageAlphaType, ImageData},
        widgets::VirtualScroll,
    },
};

const CHILD: ViewId = ViewId::new(0);

/// What a widget of no children and no accessibility of its own answers.
macro_rules! leaf {
    () => {
        fn register_children(&mut self, _: &mut RegisterCtx<'_>) {}

        fn accessibility_role(&self) -> Role {
            Role::GenericContainer
        }

        fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, _: &mut Node) {}

        fn children_ids(&self) -> ChildrenIds {
            ChildrenIds::new()
        }
    };
}

// The child's own size, at most `width` wide when one is given, as the box
// constraints of Masonry 0.4 that the app was written for let it choose: as
// wide as its content, up to `width`, and as tall as it needs at that width.
// Masonry's fit-content lets a row or a box take all the room instead.
macro_rules! natural_size {
    ($ctx:expr, $child:expr, $width:expr) => {{
        let context = LayoutSize::NONE;
        let content =
            $ctx.compute_length($child, LenDef::MaxContent, context, Axis::Horizontal, None);
        let width: Option<f64> = $width;
        let width = width.map_or(content, |width| content.min(Length::px(width.max(0.0))));
        let height = $ctx.compute_length(
            $child,
            LenDef::MaxContent,
            context,
            Axis::Vertical,
            Some(width),
        );
        Size::new(width.get(), height.get())
    }};
}

// ---------------------------------------------------------------- frame clock

/// Asks Masonry for every animation frame and reports each as an action.
pub struct FrameClock;

/// One animation frame.
#[derive(Debug)]
pub struct Tick;

impl Widget for FrameClock {
    type Action = Tick;

    fn on_anim_frame(&mut self, ctx: &mut UpdateCtx<'_>, _: &mut PropertiesMut<'_>, _: u64) {
        ctx.submit_action::<Tick>(Tick);
        ctx.request_anim_frame();
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _: &mut PropertiesMut<'_>, event: &Update) {
        if matches!(event, Update::WidgetAdded) {
            ctx.request_anim_frame();
        }
    }

    fn measure(
        &mut self,
        _: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        _: Axis,
        _: LenReq,
        _: Option<Length>,
    ) -> Length {
        Length::ZERO
    }

    fn layout(&mut self, _: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, _: Size) {}

    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, _: &mut Painter<'_>) {}

    leaf!();
}

/// Calls `on_frame` on every frame Masonry draws; it answers whether the
/// state changed.
pub fn frame_clock<State, F: Fn(&mut State) -> bool + 'static>(on_frame: F) -> FrameClockView<F> {
    FrameClockView { on_frame }
}

pub struct FrameClockView<F> {
    on_frame: F,
}

impl<F> ViewMarker for FrameClockView<F> {}
impl<State: 'static, F: Fn(&mut State) -> bool + 'static> View<State, (), ViewCtx>
    for FrameClockView<F>
{
    type Element = Pod<FrameClock>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, Self::ViewState) {
        (ctx.with_action_widget(|ctx| ctx.create_pod(FrameClock)), ())
    }

    fn rebuild(
        &self,
        _: &Self,
        (): &mut (),
        _: &mut ViewCtx,
        _: Mut<'_, Self::Element>,
        _: &mut State,
    ) {
    }

    fn teardown(&self, (): &mut (), ctx: &mut ViewCtx, element: Mut<'_, Self::Element>) {
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        (): &mut (),
        message: &mut MessageCtx,
        _: Mut<'_, Self::Element>,
        state: &mut State,
    ) -> MessageResult<()> {
        match message.take_message::<Tick>() {
            Some(_) if (self.on_frame)(state) => MessageResult::Action(()),
            Some(_) => MessageResult::Nop,
            None => MessageResult::Stale,
        }
    }
}

// ---------------------------------------------------------------- holder

/// How a [`Holder`] lays out and places its one child.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hold {
    /// As big as the child; reports each new height.
    Measure,
    /// As big as the parent allows; the child as tall as it needs, moved
    /// down by `shift` and clipped to the holder.
    Viewport { shift: f64 },
    /// As big as the parent allows, the child clipped to it.
    Clip,
    /// As big as the parent allows, the child at its own size, placed at
    /// `UnitPoint` of the room left: Masonry's sized box puts its child at
    /// the top left.
    Align(UnitPoint),
    /// As big as the child, at most `max` tall, clipped to that.
    Clamp { max: f64 },
    /// As big as the child, moved by `offset` and turned `radians` about its
    /// centre: only the holder's transform changes when these do.
    Turn { offset: Vec2, radians: f64 },
}

impl Hold {
    fn transform(self, size: Size) -> Affine {
        match self {
            Hold::Turn { offset, radians } => {
                Affine::translate(offset) * Affine::rotate_about(radians, size.to_rect().center())
            }
            Hold::Measure
            | Hold::Viewport { .. }
            | Hold::Clip
            | Hold::Align(_)
            | Hold::Clamp { .. } => Affine::IDENTITY,
        }
    }

    /// Whether the holder takes all the room its parent gives it.
    fn fills(self) -> bool {
        matches!(self, Hold::Viewport { .. } | Hold::Clip | Hold::Align(_))
    }
}

/// The child's height at `width`, as tall as it needs.
fn natural_height(
    ctx: &mut LayoutCtx<'_>,
    child: &mut WidgetPod<impl Widget + ?Sized>,
    width: f64,
) -> f64 {
    let width = Length::px(width);
    ctx.compute_length(
        child,
        LenDef::MaxContent,
        LayoutSize::one(Axis::Horizontal, width),
        Axis::Vertical,
        Some(width),
    )
    .get()
}

/// A box holding one child, placed as its [`Hold`] says.
pub struct Holder {
    child: WidgetPod<dyn Widget>,
    hold: Hold,
    /// The size of the last layout.
    size: Size,
}

/// A measured child's new height.
#[derive(Debug)]
pub struct Height(pub f64);

impl Holder {
    fn child_mut<'t>(this: &'t mut WidgetMut<'_, Self>) -> WidgetMut<'t, dyn Widget> {
        this.ctx.get_mut(&mut this.widget.child)
    }

    fn set_hold(this: &mut WidgetMut<'_, Self>, hold: Hold) {
        let moved_only = matches!(
            (this.widget.hold, hold),
            (Hold::Turn { .. }, Hold::Turn { .. })
        );
        this.widget.hold = hold;
        if moved_only {
            this.ctx.set_transform(hold.transform(this.widget.size));
        } else {
            this.ctx.request_layout();
        }
    }
}

impl Widget for Holder {
    type Action = Height;

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        let space = match len_req {
            LenReq::FitContent(space) if self.hold.fills() => return space,
            LenReq::FitContent(space) => Some(space),
            LenReq::MinContent | LenReq::MaxContent => None,
        };
        // The child at its own length, up to the space offered, as Masonry
        // 0.4's loose constraints let it be: Masonry's fit-content lets a
        // row or a column take all the space.
        let request = match len_req {
            LenReq::MinContent => LenDef::MinContent,
            LenReq::MaxContent | LenReq::FitContent(_) => LenDef::MaxContent,
        };
        let context = LayoutSize::maybe(axis.cross(), cross_length);
        let length = ctx.compute_length(&mut self.child, request, context, axis, cross_length);
        let length = space.map_or(length, |space| length.min(space));
        match (self.hold, axis) {
            (Hold::Clamp { max }, Axis::Vertical) => length.min(Length::px(max)),
            _ => length,
        }
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        match self.hold {
            Hold::Viewport { shift } => {
                let height = natural_height(ctx, &mut self.child, size.width);
                ctx.run_layout(&mut self.child, Size::new(size.width, height));
                ctx.place_child(&mut self.child, Point::new(0.0, shift));
                ctx.set_clip_path(size.to_rect());
            }
            Hold::Clip => {
                ctx.run_layout(&mut self.child, size);
                ctx.place_child(&mut self.child, Point::ORIGIN);
                ctx.set_clip_path(size.to_rect());
            }
            Hold::Align(point) => {
                let natural = natural_size!(ctx, &mut self.child, Some(size.width));
                let child = Size::new(natural.width, natural.height.min(size.height));
                ctx.run_layout(&mut self.child, child);
                let room = size - child;
                let origin = point.resolve(Rect::new(0.0, 0.0, room.width, room.height));
                ctx.place_child(&mut self.child, origin);
            }
            Hold::Clamp { .. } => {
                let height = natural_height(ctx, &mut self.child, size.width);
                ctx.run_layout(&mut self.child, Size::new(size.width, height));
                ctx.place_child(&mut self.child, Point::ORIGIN);
                ctx.set_clip_path(size.to_rect());
            }
            Hold::Measure | Hold::Turn { .. } => {
                ctx.run_layout(&mut self.child, size);
                ctx.place_child(&mut self.child, Point::ORIGIN);
                if size != self.size {
                    self.size = size;
                    match self.hold {
                        Hold::Measure => ctx.submit_action::<Height>(Height(size.height)),
                        // Layout cannot set a transform: the holder sets its
                        // own once the layout pass is over.
                        _ => ctx.mutate_self_later(move |mut this| {
                            let mut this = this.downcast::<Holder>();
                            let transform = this.widget.hold.transform(size);
                            this.ctx.set_transform(transform);
                        }),
                    }
                }
            }
        }
    }

    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, _: &mut Painter<'_>) {}

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }

    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }

    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, _: &mut Node) {}

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }
}

/// Holds `child` as `hold` says, calling `on_height` with each new height a
/// measured child reports.
pub fn hold<State, V, F>(child: V, hold: Hold, on_height: F) -> Held<V, F>
where
    State: 'static,
    V: WidgetView<State, ()>,
    F: Fn(&mut State, f64) + 'static,
{
    Held {
        child,
        hold,
        on_height,
    }
}

/// For a holder whose child's height nobody needs.
pub fn ignore_height<State>(_: &mut State, _: f64) {}

pub struct Held<V, F> {
    child: V,
    hold: Hold,
    on_height: F,
}

impl<V, F> ViewMarker for Held<V, F> {}
impl<State, V, F> View<State, (), ViewCtx> for Held<V, F>
where
    State: 'static,
    V: WidgetView<State, ()>,
    F: Fn(&mut State, f64) + 'static,
{
    type Element = Pod<Holder>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, state: &mut State) -> (Self::Element, Self::ViewState) {
        let (child, child_state) = ctx.with_id(CHILD, |ctx| self.child.build(ctx, state));
        let holder = Holder {
            child: child.new_widget.erased().to_pod(),
            hold: self.hold,
            size: Size::new(-1.0, -1.0),
        };
        (
            ctx.with_action_widget(|ctx| ctx.create_pod(holder)),
            child_state,
        )
    }

    fn rebuild(
        &self,
        prev: &Self,
        child_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        state: &mut State,
    ) {
        if self.hold != prev.hold {
            Holder::set_hold(&mut element, self.hold);
        }
        ctx.with_id(CHILD, |ctx| {
            self.child.rebuild(
                &prev.child,
                child_state,
                ctx,
                Holder::child_mut(&mut element).downcast(),
                state,
            );
        });
    }

    fn teardown(
        &self,
        child_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        ctx.with_id(CHILD, |ctx| {
            self.child
                .teardown(child_state, ctx, Holder::child_mut(&mut element).downcast());
        });
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        child_state: &mut Self::ViewState,
        message: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        state: &mut State,
    ) -> MessageResult<()> {
        match message.take_first() {
            Some(CHILD) => self.child.message(
                child_state,
                message,
                Holder::child_mut(&mut element).downcast(),
                state,
            ),
            Some(_) => MessageResult::Stale,
            None => match message.take_message::<Height>() {
                Some(height) => {
                    (self.on_height)(state, height.0);
                    MessageResult::Action(())
                }
                None => MessageResult::Stale,
            },
        }
    }
}

// ---------------------------------------------------------------- flow

/// How a [`Flow`] places its children.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Arrange {
    /// Left to right, wrapping, `gap` apart both ways, as Compose's `FlowRow`.
    Wrap,
    /// One under another, `gap` apart and `padding` from the edges: from the
    /// top while they are shorter than the flow, else with the last one at
    /// the bottom. Only the children the flow shows take part in layout and
    /// painting; the others are stashed.
    Tail { padding: f64 },
}

/// A widget that places its children as its [`Arrange`] says.
pub struct Flow {
    children: Vec<WidgetPod<dyn Widget>>,
    gap: f64,
    arrange: Arrange,
    /// While a tail lays out, the distance from the flow's bottom to the top
    /// of each child shown, the last child first.
    edges: Vec<f64>,
}

impl Flow {
    fn insert(this: &mut WidgetMut<'_, Self>, index: usize, child: NewWidget<dyn Widget>) {
        this.widget.children.insert(index, child.to_pod());
        this.ctx.children_changed();
        this.ctx.request_layout();
    }

    fn remove(this: &mut WidgetMut<'_, Self>, index: usize) {
        let child = this.widget.children.remove(index);
        this.ctx.remove_child(child);
        this.ctx.request_layout();
    }

    fn child_mut<'t>(this: &'t mut WidgetMut<'_, Self>, index: usize) -> WidgetMut<'t, dyn Widget> {
        this.ctx.get_mut(&mut this.widget.children[index])
    }
}

impl Flow {
    // Lays out the children from the last one up until they fill the flow;
    // the ones before are stashed, as they lie out of view.
    fn layout_tail(&mut self, ctx: &mut LayoutCtx<'_>, size: Size, padding: f64) {
        let width = size.width - 2.0 * padding;
        self.edges.clear();
        let mut below = padding;
        let mut full = false;
        for child in self.children.iter_mut().rev() {
            ctx.set_stashed(child, full);
            if full {
                continue;
            }
            // As wide as the flow lets it, as a column lays out its children:
            // a code panel takes the whole width, a prompt row its spare room.
            // The flow's width resolves a child's stretched width.
            let context = LayoutSize::one(Axis::Horizontal, Length::px(width.max(0.0)));
            let fit = LenDef::FitContent(Length::px(width.max(0.0)));
            let child_width = ctx.compute_length(child, fit, context, Axis::Horizontal, None);
            let child_height = ctx.compute_length(
                child,
                LenDef::MaxContent,
                context,
                Axis::Vertical,
                Some(child_width),
            );
            let child_size = Size::new(child_width.get(), child_height.get());
            ctx.run_layout(child, child_size);
            let edge = below + child_size.height;
            self.edges.push(edge);
            below = edge + self.gap;
            full = edge >= size.height;
        }
        let first = self.edges.last().copied().unwrap_or(padding);
        let base = if full { size.height } else { first + padding };
        for (child, edge) in self.children.iter_mut().rev().zip(&self.edges) {
            ctx.place_child(child, Point::new(padding, base - edge));
        }
        ctx.set_clip_path(size.to_rect());
    }

    // The height of the wrapped lines at `width`, each child as wide as it
    // needs up to it.
    fn wrapped_height(&mut self, ctx: &mut MeasureCtx<'_>, width: Option<f64>) -> f64 {
        let (mut x, mut y, mut line) = (0.0_f64, 0.0_f64, 0.0_f64);
        for child in &mut self.children {
            let size = natural_size!(ctx, child, width);
            if x > 0.0 && width.is_some_and(|width| x + size.width > width) {
                y += line + self.gap;
                (x, line) = (0.0, 0.0);
            }
            x += size.width + self.gap;
            line = line.max(size.height);
        }
        y + line
    }
}

impl Widget for Flow {
    type Action = NoAction;

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        match (self.arrange, axis, len_req) {
            // A tail and a wrapping row's width take what the parent gives.
            (Arrange::Tail { .. }, _, LenReq::FitContent(space))
            | (Arrange::Wrap, Axis::Horizontal, LenReq::FitContent(space)) => space,
            (Arrange::Tail { .. }, _, LenReq::MinContent | LenReq::MaxContent) => Length::ZERO,
            (Arrange::Wrap, Axis::Horizontal, LenReq::MinContent | LenReq::MaxContent) => {
                let context = LayoutSize::NONE;
                let gaps = self.gap * self.children.len().saturating_sub(1) as f64;
                let widths = self.children.iter_mut().map(|child| {
                    ctx.compute_length(child, len_req.into(), context, axis, None)
                        .get()
                });
                let length = match len_req {
                    LenReq::MinContent => widths.fold(0.0, f64::max),
                    _ => widths.sum::<f64>() + gaps,
                };
                Length::px(length)
            }
            (Arrange::Wrap, Axis::Vertical, _) => {
                Length::px(self.wrapped_height(ctx, cross_length.map(Length::get)))
            }
        }
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        if let Arrange::Tail { padding } = self.arrange {
            self.layout_tail(ctx, size, padding);
            return;
        }
        let width = size.width;
        let (mut x, mut y, mut line) = (0.0_f64, 0.0_f64, 0.0_f64);
        for child in &mut self.children {
            let child_size = natural_size!(ctx, child, Some(width));
            ctx.run_layout(child, child_size);
            if x > 0.0 && x + child_size.width > width {
                y += line + self.gap;
                (x, line) = (0.0, 0.0);
            }
            ctx.place_child(child, Point::new(x, y));
            x += child_size.width + self.gap;
            line = line.max(child_size.height);
        }
    }

    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, _: &mut Painter<'_>) {}

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        for child in &mut self.children {
            ctx.register_child(child);
        }
    }

    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }

    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, _: &mut Node) {}

    fn children_ids(&self) -> ChildrenIds {
        self.children.iter().map(WidgetPod::id).collect()
    }
}

/// `children` left to right, wrapping, `gap` apart both ways.
pub fn flow<State, Seq>(children: Seq, gap: f64) -> FlowView<Seq>
where
    Seq: ViewSequence<State, (), ViewCtx, FlowElement>,
{
    FlowView {
        children,
        gap,
        arrange: Arrange::Wrap,
    }
}

/// `children` one under another, `gap` apart and `padding` from the edges,
/// the last one at the bottom once they fill the height.
pub fn tail<State, Seq>(children: Seq, gap: f64, padding: f64) -> FlowView<Seq>
where
    Seq: ViewSequence<State, (), ViewCtx, FlowElement>,
{
    FlowView {
        children,
        gap,
        arrange: Arrange::Tail { padding },
    }
}

pub struct FlowView<Seq> {
    children: Seq,
    gap: f64,
    arrange: Arrange,
}

/// A child of a [`Flow`], as Xilem's sequences hand it over.
pub struct FlowElement(Pod<dyn Widget>);

/// A child of a [`Flow`] to change in place.
pub struct FlowElementMut<'w> {
    parent: WidgetMut<'w, Flow>,
    index: usize,
}

impl ViewElement for FlowElement {
    type Mut<'a> = FlowElementMut<'a>;
}

impl SuperElement<Self, ViewCtx> for FlowElement {
    fn upcast(_: &mut ViewCtx, child: Self) -> Self {
        child
    }

    fn with_downcast_val<R>(
        mut this: Mut<'_, Self>,
        f: impl FnOnce(Mut<'_, Self>) -> R,
    ) -> (Self::Mut<'_>, R) {
        let r = f(FlowElementMut {
            parent: this.parent.reborrow_mut(),
            index: this.index,
        });
        (this, r)
    }
}

impl<W: Widget + FromDynWidget + ?Sized> SuperElement<Pod<W>, ViewCtx> for FlowElement {
    fn upcast(_: &mut ViewCtx, child: Pod<W>) -> Self {
        Self(child.erased())
    }

    fn with_downcast_val<R>(
        mut this: Mut<'_, Self>,
        f: impl FnOnce(Mut<'_, Pod<W>>) -> R,
    ) -> (Self::Mut<'_>, R) {
        let r = f(Flow::child_mut(&mut this.parent, this.index).downcast());
        (this, r)
    }
}

/// Applies a sequence's changes to a [`Flow`]'s children.
struct FlowSplice<'w, 's> {
    index: usize,
    element: WidgetMut<'w, Flow>,
    scratch: &'s mut AppendVec<FlowElement>,
}

impl ElementSplice<FlowElement> for FlowSplice<'_, '_> {
    fn with_scratch<R>(&mut self, f: impl FnOnce(&mut AppendVec<FlowElement>) -> R) -> R {
        let r = f(self.scratch);
        for FlowElement(child) in self.scratch.drain() {
            Flow::insert(&mut self.element, self.index, child.new_widget);
            self.index += 1;
        }
        r
    }

    fn insert(&mut self, FlowElement(child): FlowElement) {
        Flow::insert(&mut self.element, self.index, child.new_widget);
        self.index += 1;
    }

    fn mutate<R>(&mut self, f: impl FnOnce(Mut<'_, FlowElement>) -> R) -> R {
        let r = f(FlowElementMut {
            parent: self.element.reborrow_mut(),
            index: self.index,
        });
        self.index += 1;
        r
    }

    fn skip(&mut self, n: usize) {
        self.index += n;
    }

    fn index(&self) -> usize {
        self.index
    }

    fn delete<R>(&mut self, f: impl FnOnce(Mut<'_, FlowElement>) -> R) -> R {
        let r = f(FlowElementMut {
            parent: self.element.reborrow_mut(),
            index: self.index,
        });
        Flow::remove(&mut self.element, self.index);
        r
    }
}

impl<Seq> ViewMarker for FlowView<Seq> {}
impl<State, Seq> View<State, (), ViewCtx> for FlowView<Seq>
where
    State: 'static,
    Seq: ViewSequence<State, (), ViewCtx, FlowElement>,
{
    type Element = Pod<Flow>;
    type ViewState = (Seq::SeqState, AppendVec<FlowElement>);

    fn build(&self, ctx: &mut ViewCtx, state: &mut State) -> (Self::Element, Self::ViewState) {
        let mut elements = AppendVec::default();
        let seq_state = self.children.seq_build(ctx, &mut elements, state);
        let children = elements
            .drain()
            .map(|FlowElement(child)| child.new_widget.to_pod())
            .collect();
        let widget = Flow {
            children,
            gap: self.gap,
            arrange: self.arrange,
            edges: Vec::new(),
        };
        (ctx.create_pod(widget), (seq_state, elements))
    }

    fn rebuild(
        &self,
        prev: &Self,
        (seq_state, scratch): &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        state: &mut State,
    ) {
        if self.gap != prev.gap || self.arrange != prev.arrange {
            element.widget.gap = self.gap;
            element.widget.arrange = self.arrange;
            element.ctx.request_layout();
        }
        let mut splice = FlowSplice {
            index: 0,
            element,
            scratch,
        };
        self.children
            .seq_rebuild(&prev.children, seq_state, ctx, &mut splice, state);
    }

    fn teardown(
        &self,
        (seq_state, scratch): &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
    ) {
        let mut splice = FlowSplice {
            index: 0,
            element,
            scratch,
        };
        self.children.seq_teardown(seq_state, ctx, &mut splice);
    }

    fn message(
        &self,
        (seq_state, scratch): &mut Self::ViewState,
        message: &mut MessageCtx,
        element: Mut<'_, Self::Element>,
        state: &mut State,
    ) -> MessageResult<()> {
        let mut splice = FlowSplice {
            index: 0,
            element,
            scratch,
        };
        self.children
            .seq_message(seq_state, message, &mut splice, state)
    }
}

// ---------------------------------------------------------------- drawings

/// What a [`Drawing`] paints.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Picture {
    /// A rounded track `width` wide (or as wide as it may be), filled to
    /// `share` in `fill`.
    Bar {
        width: Option<f64>,
        height: f64,
        share: f64,
        track: Color,
        fill: Color,
    },
    /// Avatar `index`, `side` wide and tall, cut to a circle.
    Avatar { index: usize, side: f64 },
    /// The patchwork's charts: `columns` by `rows` cells `width` by `height`
    /// points, `WALL_GAP` apart and from the edges, each with its line.
    Charts {
        columns: usize,
        rows: usize,
        width: f64,
        height: f64,
    },
    /// Frame `frame` of the chat's animated picture, `side` wide and tall.
    Gif { frame: usize, side: f64 },
    /// A card's 48-point line over a fading fill, on `frame`.
    Sparkline {
        card: usize,
        frame: u32,
        color: Color,
        height: f64,
        stroke: f64,
    },
}

/// The avatars, decoded once.
fn avatars() -> &'static [ImageBrush] {
    static AVATARS: OnceLock<Vec<ImageBrush>> = OnceLock::new();
    AVATARS.get_or_init(|| {
        (0..AVATAR_COUNT)
            .map(|index| {
                ImageBrush::new(ImageData {
                    data: Blob::from(avatar_rgba(index)),
                    format: ImageFormat::Rgba8,
                    alpha_type: ImageAlphaType::Alpha,
                    width: AVATAR_SIZE,
                    height: AVATAR_SIZE,
                })
            })
            .collect()
    })
}

/// The chat's animated picture: every frame as a bitmap, decoded once; none
/// when it does not decode.
pub fn gif_frames() -> &'static [ImageBrush] {
    static FRAMES: OnceLock<Vec<ImageBrush>> = OnceLock::new();
    FRAMES.get_or_init(|| {
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut frames = Vec::new();
        match options.read_info(CHAT_GIF) {
            Ok(mut decoder) => {
                let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
                while let Ok(Some(frame)) = decoder.read_next_frame() {
                    frames.push(ImageBrush::new(ImageData {
                        data: Blob::from(frame.buffer.to_vec()),
                        format: ImageFormat::Rgba8,
                        alpha_type: ImageAlphaType::Alpha,
                        width,
                        height,
                    }));
                }
            }
            Err(error) => log::warn!("chat picture: {error}"),
        }
        frames
    })
}

/// A widget that paints a [`Picture`].
pub struct Drawing {
    picture: Picture,
    // A sparkline's line and the area under it, kept from frame to frame:
    // each paint refills them and the painter's scene copies them.
    line: BezPath,
    area: BezPath,
}

impl Widget for Drawing {
    type Action = NoAction;

    fn measure(
        &mut self,
        _: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        _: Option<Length>,
    ) -> Length {
        let own = match (self.picture, axis) {
            (Picture::Bar { width, .. }, Axis::Horizontal) => width,
            (Picture::Bar { height, .. } | Picture::Sparkline { height, .. }, Axis::Vertical) => {
                Some(height)
            }
            (Picture::Avatar { side, .. } | Picture::Gif { side, .. }, _) => Some(side),
            (Picture::Sparkline { .. }, Axis::Horizontal) | (Picture::Charts { .. }, _) => None,
        };
        // Without a length of its own, a drawing takes the room it is given.
        match (own, len_req) {
            (Some(length), _) => Length::px(length),
            (None, LenReq::FitContent(space)) => space,
            (None, LenReq::MinContent | LenReq::MaxContent) => Length::ZERO,
        }
    }

    fn layout(&mut self, _: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, _: Size) {}

    fn paint(&mut self, ctx: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, painter: &mut Painter<'_>) {
        let size = ctx.content_box().size();
        match self.picture {
            Picture::Bar {
                height,
                share,
                track,
                fill,
                ..
            } => {
                let radius = height / 2.0;
                painter
                    .fill(RoundedRect::from_rect(size.to_rect(), radius), track)
                    .draw();
                let filled = Rect::new(0.0, 0.0, size.width * share.clamp(0.0, 1.0), size.height);
                painter
                    .fill(RoundedRect::from_rect(filled, radius), fill)
                    .draw();
            }
            Picture::Gif { frame, side } => {
                if let Some(picture) = gif_frames().get(frame) {
                    let scale = side / f64::from(picture.image.width);
                    painter.draw_image(picture, Affine::scale(scale));
                }
            }
            Picture::Avatar { index, side } => {
                if let Some(avatar) = avatars().get(index) {
                    let circle = Circle::new(size.to_rect().center(), side / 2.0);
                    painter.push_fill_clip(circle.to_path(0.1));
                    painter.draw_image(avatar, Affine::scale(side / f64::from(AVATAR_SIZE)));
                    painter.pop_clip();
                }
            }
            Picture::Charts {
                columns,
                rows,
                width,
                height,
            } => {
                let gap = f64::from(WALL_GAP);
                let step = width / (PATCHWORK_CHART_POINTS - 1) as f64;
                let stroke = Stroke::new(f64::from(PATCHWORK_CHART_STROKE));
                for index in 0..columns * rows {
                    let left = gap + (index % columns) as f64 * (width + gap);
                    let top = gap + (index / columns) as f64 * (height + gap);
                    let mut line = BezPath::new();
                    for point in 0..PATCHWORK_CHART_POINTS {
                        let at = Point::new(
                            left + point as f64 * step,
                            top + height * (1.0 - f64::from(patchwork_chart_value(index, point))),
                        );
                        if point == 0 {
                            line.move_to(at);
                        } else {
                            line.line_to(at);
                        }
                    }
                    let [red, green, blue] = patchwork_chart_rgb(index);
                    let color = Color::from_rgb8(red, green, blue);
                    painter.stroke(&line, &stroke, color).draw();
                }
            }
            Picture::Sparkline {
                card,
                frame,
                color,
                stroke,
                ..
            } => {
                let step = size.width / (GAUNTLET_SPARK_POINTS - 1) as f64;
                let point = |index: usize| {
                    Point::new(
                        index as f64 * step,
                        size.height * (1.0 - f64::from(spark_value(card, index, frame))),
                    )
                };
                let (line, area) = (&mut self.line, &mut self.area);
                line.truncate(0);
                area.truncate(0);
                area.move_to((0.0, size.height));
                for index in 0..GAUNTLET_SPARK_POINTS {
                    if index == 0 {
                        line.move_to(point(index));
                    } else {
                        line.line_to(point(index));
                    }
                    area.line_to(point(index));
                }
                area.line_to((size.width, size.height));
                area.close_path();
                let fade = Gradient::new_linear((0.0, 0.0), (0.0, size.height))
                    .with_stops([color.with_alpha(0.25), color.with_alpha(0.0)]);
                painter.fill(&*area, &fade).draw();
                painter.stroke(&*line, &Stroke::new(stroke), color).draw();
            }
        }
    }

    leaf!();
}

/// Paints `picture`.
pub fn drawing(picture: Picture) -> DrawingView {
    DrawingView { picture }
}

pub struct DrawingView {
    picture: Picture,
}

impl ViewMarker for DrawingView {}
impl<State: 'static> View<State, (), ViewCtx> for DrawingView {
    type Element = Pod<Drawing>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, Self::ViewState) {
        (
            ctx.create_pod(Drawing {
                picture: self.picture,
                line: BezPath::new(),
                area: BezPath::new(),
            }),
            (),
        )
    }

    fn rebuild(
        &self,
        prev: &Self,
        (): &mut (),
        _: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut State,
    ) {
        if self.picture != prev.picture {
            let resized = !matches!(
                (prev.picture, self.picture),
                (Picture::Bar { width: a, height: b, .. }, Picture::Bar { width: c, height: d, .. })
                    if a == c && b == d
            ) && !matches!(
                (prev.picture, self.picture),
                (Picture::Sparkline { height: a, .. }, Picture::Sparkline { height: b, .. }) if a == b
            ) && !matches!(
                (prev.picture, self.picture),
                (Picture::Avatar { side: a, .. }, Picture::Avatar { side: b, .. }) if a == b
            ) && !matches!(
                (prev.picture, self.picture),
                (Picture::Gif { side: a, .. }, Picture::Gif { side: b, .. }) if a == b
            );
            element.widget.picture = self.picture;
            if resized {
                element.ctx.request_layout();
            } else {
                element.ctx.request_paint_only();
            }
        }
    }

    fn teardown(&self, (): &mut (), _: &mut ViewCtx, _: Mut<'_, Self::Element>) {}

    fn message(
        &self,
        (): &mut (),
        _: &mut MessageCtx,
        _: Mut<'_, Self::Element>,
        _: &mut State,
    ) -> MessageResult<()> {
        MessageResult::Stale
    }
}

// ---------------------------------------------------------------- rich text

/// Text in one family and size whose stretches take their colors from
/// `brushes`, which may be gradients: Masonry's labels have one color.
#[derive(Clone, PartialEq)]
pub struct RichText {
    pub text: String,
    /// The byte ranges that take another brush, with its index in `brushes`;
    /// the rest takes brush 0.
    pub spans: Vec<(Range<usize>, usize)>,
    pub brushes: Vec<Brush>,
    pub size: f32,
    pub family: &'static str,
    pub bold: bool,
    /// Whether the text breaks into lines at the width it is given.
    pub wrap: bool,
}

impl RichText {
    /// Whether a change from `other` needs the text shaped again, rather
    /// than painted again.
    fn shape_differs(&self, other: &Self) -> bool {
        self.text != other.text
            || self.spans != other.spans
            || self.size != other.size
            || self.family != other.family
            || self.bold != other.bold
            || self.wrap != other.wrap
    }
}

/// A widget that shapes and paints a [`RichText`] with the lines 1.4 em tall
/// as the other apps set them.
pub struct Rich {
    content: RichText,
    layout: Layout<BrushIndex>,
    shaped: bool,
    /// The width the shaped text was last broken into lines at; none until
    /// it is broken after shaping.
    broken_at: Option<Option<f32>>,
}

impl Rich {
    /// Shapes the text when it changed, then breaks it into lines at
    /// `max_advance` when they differ from the last lines.
    fn lines(
        &mut self,
        (fonts, layouts): (&mut FontContext, &mut LayoutContext<BrushIndex>),
        max_advance: Option<f32>,
    ) {
        if !self.shaped {
            let content = &self.content;
            let mut builder = layouts.ranged_builder(fonts, &content.text, 1.0, true);
            builder.push_default(StyleProperty::FontSize(content.size));
            builder.push_default(StyleProperty::FontFamily(content.family.into()));
            builder.push_default(StyleProperty::FontWeight(if content.bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            }));
            builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(1.4)));
            builder.push_default(StyleProperty::Brush(BrushIndex(0)));
            for (range, brush) in &content.spans {
                builder.push(StyleProperty::Brush(BrushIndex(*brush)), range.clone());
            }
            builder.build_into(&mut self.layout, &content.text);
            self.shaped = true;
            self.broken_at = None;
        }
        if self.broken_at != Some(max_advance) {
            self.layout.break_all_lines(max_advance);
            self.layout
                .align(TextAlign::Start, TextAlignOptions::default());
            self.broken_at = Some(max_advance);
        }
    }
}

impl Widget for Rich {
    type Action = NoAction;

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _: &mut PropertiesMut<'_>, event: &Update) {
        if matches!(event, Update::FontsChanged) {
            self.shaped = false;
            ctx.request_layout();
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        let max_advance = match (self.content.wrap, axis, len_req) {
            (false, _, _) | (true, Axis::Horizontal, LenReq::MaxContent) => None,
            (true, Axis::Horizontal, LenReq::MinContent) => Some(Length::ZERO),
            (true, Axis::Horizontal, LenReq::FitContent(space)) => Some(space),
            (true, Axis::Vertical, _) => cross_length,
        };
        self.lines(
            ctx.text_contexts(),
            max_advance.map(|width| width.get() as f32),
        );
        Length::px(f64::from(match axis {
            Axis::Horizontal => self.layout.width(),
            Axis::Vertical => self.layout.height(),
        }))
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        let max_advance = self.content.wrap.then_some(size.width as f32);
        self.lines(ctx.text_contexts(), max_advance);
    }

    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, painter: &mut Painter<'_>) {
        render_text(
            painter,
            Affine::IDENTITY,
            &self.layout,
            &self.content.brushes,
            true,
        );
    }

    leaf!();
}

/// Shows `content`.
pub fn rich(content: RichText) -> RichView {
    RichView { content }
}

pub struct RichView {
    content: RichText,
}

impl ViewMarker for RichView {}
impl<State: 'static> View<State, (), ViewCtx> for RichView {
    type Element = Pod<Rich>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, Self::ViewState) {
        (
            ctx.create_pod(Rich {
                content: self.content.clone(),
                layout: Layout::new(),
                shaped: false,
                broken_at: None,
            }),
            (),
        )
    }

    fn rebuild(
        &self,
        prev: &Self,
        (): &mut (),
        _: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut State,
    ) {
        if self.content.shape_differs(&prev.content) {
            element.widget.content.clone_from(&self.content);
            element.widget.shaped = false;
            element.ctx.request_layout();
        } else if self.content.brushes != prev.content.brushes {
            element
                .widget
                .content
                .brushes
                .clone_from(&self.content.brushes);
            element.ctx.request_paint_only();
        }
    }

    fn teardown(&self, (): &mut (), _: &mut ViewCtx, _: Mut<'_, Self::Element>) {}

    fn message(
        &self,
        (): &mut (),
        _: &mut MessageCtx,
        _: Mut<'_, Self::Element>,
        _: &mut State,
    ) -> MessageResult<()> {
        MessageResult::Stale
    }
}

// ---------------------------------------------------------------- list anchor

/// A [`VirtualScroll`] view that scrolls to item `anchor` whenever `anchor`
/// changes: Xilem's view only scrolls to what the user's wheel reaches.
pub fn anchored<V>(list: V, anchor: usize) -> Anchored<V> {
    Anchored { list, anchor }
}

pub struct Anchored<V> {
    list: V,
    anchor: usize,
}

impl<V> ViewMarker for Anchored<V> {}
impl<State, Action, V> View<State, Action, ViewCtx> for Anchored<V>
where
    State: 'static,
    Action: 'static,
    V: View<State, Action, ViewCtx, Element = Pod<VirtualScroll>>,
{
    type Element = Pod<VirtualScroll>;
    /// The list's state and the anchor the widget was last set to.
    type ViewState = (V::ViewState, usize);

    fn build(&self, ctx: &mut ViewCtx, state: &mut State) -> (Self::Element, Self::ViewState) {
        let (element, list_state) = self.list.build(ctx, state);
        (element, (list_state, 0))
    }

    fn rebuild(
        &self,
        prev: &Self,
        (list_state, anchor): &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        state: &mut State,
    ) {
        self.list
            .rebuild(&prev.list, list_state, ctx, element.reborrow_mut(), state);
        if *anchor != self.anchor {
            VirtualScroll::scroll_to(&mut element, self.anchor);
            *anchor = self.anchor;
        }
    }

    fn teardown(
        &self,
        (list_state, _): &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
    ) {
        self.list.teardown(list_state, ctx, element);
    }

    fn message(
        &self,
        (list_state, _): &mut Self::ViewState,
        message: &mut MessageCtx,
        element: Mut<'_, Self::Element>,
        state: &mut State,
    ) -> MessageResult<Action> {
        self.list.message(list_state, message, element, state)
    }
}
