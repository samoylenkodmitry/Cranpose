#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use std::{
    cell::{Cell, RefCell},
    fmt::Debug,
    rc::Rc,
    time::Instant,
};

use cranpose_app_shell::AppShell;
use cranpose_core::collections::map::{HashMap, HashSet};
use cranpose_render_common::Renderer;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSObjectProtocol, NSString};
use objc2_ui_kit::{
    UIAccessibilityAnnouncementNotification, UIAccessibilityCustomAction,
    UIAccessibilityDarkerSystemColorsEnabled, UIAccessibilityElement,
    UIAccessibilityIsBoldTextEnabled, UIAccessibilityIsInvertColorsEnabled,
    UIAccessibilityIsReduceMotionEnabled, UIAccessibilityIsReduceTransparencyEnabled,
    UIAccessibilityIsVoiceOverRunning, UIAccessibilityLayoutChangedNotification,
    UIAccessibilityPostNotification, UIAccessibilityScreenChangedNotification, UIApplication,
    UIContentSizeCategory, UIContentSizeCategoryAccessibilityExtraExtraExtraLarge,
    UIContentSizeCategoryAccessibilityExtraExtraLarge,
    UIContentSizeCategoryAccessibilityExtraLarge, UIContentSizeCategoryAccessibilityLarge,
    UIContentSizeCategoryAccessibilityMedium, UIContentSizeCategoryExtraExtraExtraLarge,
    UIContentSizeCategoryExtraExtraLarge, UIContentSizeCategoryExtraLarge,
    UIContentSizeCategoryExtraSmall, UIContentSizeCategoryLarge, UIContentSizeCategoryMedium,
    UIContentSizeCategorySmall,
};
use properties::{automation_identifier, update_native_element};
use winit::event_loop::EventLoopProxy;

use super::{element_host::ElementHost, file_picker::root_view_controller};
use crate::{
    accessibility::{self, AccessibilityElement},
    accessibility_publish_policy::AccessibilityPublishPolicy,
};

#[path = "accessibility_properties.rs"]
mod properties;

const SCROLL_RIGHT: isize = 1;
const SCROLL_LEFT: isize = 2;
const SCROLL_UP: isize = 3;
const SCROLL_DOWN: isize = 4;
const SCROLL_NEXT: isize = 5;
const SCROLL_PREVIOUS: isize = 6;

#[derive(Clone, Default)]
struct ReaderRequests {
    activations: Rc<RefCell<Vec<i32>>>,
    focus: Rc<RefCell<Vec<i32>>>,
    steps: Rc<RefCell<Vec<(i32, bool)>>>,
    scrolls: Rc<RefCell<Vec<(i32, bool)>>>,
    escapes: Rc<Cell<usize>>,
    dismissals: Rc<RefCell<Vec<i32>>>,
    custom_actions: Rc<RefCell<Vec<(i32, usize)>>>,
    /// Rows a VoiceOver user asked a list for: the element under the cursor,
    /// and whether the last row was asked for rather than the first.
    jumps: Rc<RefCell<Vec<(i32, bool)>>>,
    /// Elements a VoiceOver user made the magic tap on.
    magic_taps: Rc<RefCell<Vec<i32>>>,
    /// The first element of the screen that declares a magic tap, which the
    /// gesture reaches from a cursor on any other element.
    screen_action: Rc<Cell<Option<i32>>>,
    read: Rc<Cell<bool>>,
}

struct AccessibilityElementIvars {
    element_id: i32,
    actionable: Cell<bool>,
    dismissable: Cell<bool>,
    magic_tap: Cell<bool>,
    custom_action_labels: RefCell<Vec<String>>,
    requests: ReaderRequests,
    wake_proxy: EventLoopProxy,
}

define_class!(
    #[unsafe(super(UIAccessibilityElement))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeAccessibilityElement"]
    #[ivars = AccessibilityElementIvars]
    struct NativeAccessibilityElement;

    // SAFETY: The class inherits NSObject protocol conformance from
    // UIAccessibilityElement and adds only Rust-owned ivars and one override.
    unsafe impl NSObjectProtocol for NativeAccessibilityElement {}

    impl NativeAccessibilityElement {
        #[unsafe(method(accessibilityActivate))]
        fn accessibility_activate(&self) -> Bool {
            if !self.ivars().actionable.get() {
                return Bool::NO;
            }
            self.ivars()
                .requests.activations
                .borrow_mut()
                .push(self.ivars().element_id);
            self.wake_for_reader();
            Bool::YES
        }

        #[unsafe(method(accessibilityIncrement))]
        fn accessibility_increment(&self) {
            self.ivars()
                .requests.steps
                .borrow_mut()
                .push((self.ivars().element_id, true));
            self.wake_for_reader();
        }

        #[unsafe(method(accessibilityDecrement))]
        fn accessibility_decrement(&self) {
            self.ivars()
                .requests.steps
                .borrow_mut()
                .push((self.ivars().element_id, false));
            self.wake_for_reader();
        }

        #[unsafe(method(accessibilityScroll:))]
        fn accessibility_scroll(&self, direction: isize) -> Bool {
            let forward = match direction {
                SCROLL_RIGHT | SCROLL_DOWN | SCROLL_NEXT => true,
                SCROLL_LEFT | SCROLL_UP | SCROLL_PREVIOUS => false,
                _ => return Bool::NO,
            };
            self.ivars()
                .requests.scrolls
                .borrow_mut()
                .push((self.ivars().element_id, forward));
            self.wake_for_reader();
            Bool::YES
        }

        #[unsafe(method(performAccessibilityCustomAction:))]
        fn perform_accessibility_custom_action(
            &self,
            action: &UIAccessibilityCustomAction,
        ) -> Bool {
            let name = action.name().to_string();
            let Some(index) = self
                .ivars()
                .custom_action_labels
                .borrow()
                .iter()
                .position(|label| *label == name)
            else {
                return Bool::NO;
            };
            self.ivars()
                .requests
                .custom_actions
                .borrow_mut()
                .push((self.ivars().element_id, index));
            self.wake_for_reader();
            Bool::YES
        }

        #[unsafe(method(cranposeJumpToFirstRow:))]
        fn cranpose_jump_to_first_row(&self, _action: &UIAccessibilityCustomAction) -> Bool {
            self.queue_jump(false)
        }

        #[unsafe(method(cranposeJumpToLastRow:))]
        fn cranpose_jump_to_last_row(&self, _action: &UIAccessibilityCustomAction) -> Bool {
            self.queue_jump(true)
        }

        #[unsafe(method(accessibilityPerformEscape))]
        fn accessibility_perform_escape(&self) -> Bool {
            if self.ivars().dismissable.get() {
                self.ivars()
                    .requests.dismissals
                    .borrow_mut()
                    .push(self.ivars().element_id);
                self.wake_for_reader();
                return Bool::YES;
            }
            if !accessibility::escape_has_a_taker() {
                return Bool::NO;
            }
            let escapes = &self.ivars().requests.escapes;
            escapes.set(escapes.get() + 1);
            self.wake_for_reader();
            Bool::YES
        }

        #[unsafe(method(accessibilityPerformMagicTap))]
        fn accessibility_perform_magic_tap(&self) -> Bool {
            let own = self
                .ivars()
                .magic_tap
                .get()
                .then_some(self.ivars().element_id);
            let Some(target) = own.or_else(|| self.ivars().requests.screen_action.get()) else {
                return Bool::NO;
            };
            self.ivars().requests.magic_taps.borrow_mut().push(target);
            self.wake_for_reader();
            Bool::YES
        }

        #[unsafe(method(accessibilityElementDidBecomeFocused))]
        fn accessibility_element_did_become_focused(&self) {
            self.ivars()
                .requests.focus
                .borrow_mut()
                .push(self.ivars().element_id);
            self.wake_for_reader();
        }
    }
);

impl NativeAccessibilityElement {
    fn new(
        container: &AnyObject,
        element_id: i32,
        requests: ReaderRequests,
        wake_proxy: EventLoopProxy,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(AccessibilityElementIvars {
            element_id,
            actionable: Cell::new(false),
            dismissable: Cell::new(false),
            magic_tap: Cell::new(false),
            custom_action_labels: RefCell::new(Vec::new()),
            requests,
            wake_proxy,
        });
        // SAFETY: `container` is the retained winit root UIView and implements
        // the UIAccessibilityContainer informal protocol.
        unsafe { msg_send![super(this), initWithAccessibilityContainer: container] }
    }

    fn wake_for_reader(&self) {
        self.ivars().requests.read.set(true);
        self.ivars().wake_proxy.wake_up();
    }

    fn set_actionable(&self, actionable: bool) {
        self.ivars().actionable.set(actionable);
    }

    fn set_dismissable(&self, dismissable: bool) {
        self.ivars().dismissable.set(dismissable);
    }

    fn set_magic_tap(&self, magic_tap: bool) {
        self.ivars().magic_tap.set(magic_tap);
    }

    fn set_custom_action_labels(&self, labels: &[String]) {
        *self.ivars().custom_action_labels.borrow_mut() = labels.to_vec();
    }

    /// Notes that a VoiceOver user picked one end of the list this element
    /// sits in, for the frame loop to run against the live tree.
    fn queue_jump(&self, last: bool) -> Bool {
        self.ivars()
            .requests
            .jumps
            .borrow_mut()
            .push((self.ivars().element_id, last));
        self.wake_for_reader();
        Bool::YES
    }
}

pub(crate) struct IosAccessibilityBridge {
    #[cfg(feature = "webview")]
    hosted_revision: u64,
    host: ElementHost,
    native_elements: HashMap<i32, Retained<NativeAccessibilityElement>>,
    snapshot: accessibility::AccessibilitySnapshot,
    watch: accessibility::TreeWatch,
    seen_input: bool,
    policy: AccessibilityPublishPolicy,
    requests: ReaderRequests,
    wake_proxy: EventLoopProxy,
    // Something read the screen, or may have: the app builds its elements.
    wanted: bool,
    published_once: bool,
    focused_element: Option<i32>,
    reader_cursor: Option<i32>,
    /// The text field that holds app focus, by virtual id, and the keyboard's
    /// text input view that stands in for it among the elements, so VoiceOver
    /// walks and edits the text through `UITextInput`.
    reader_view: Option<(i32, Retained<AnyObject>)>,
}

impl IosAccessibilityBridge {
    pub(crate) fn new(event_proxy: EventLoopProxy) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let view = root_view_controller(mtm)?.view()?;
        let requests = ReaderRequests::default();
        let read = Rc::clone(&requests.read);
        let wake = event_proxy.clone();
        let host = ElementHost::new(
            view,
            move || {
                if !read.replace(true) {
                    wake.wake_up();
                }
            },
            mtm,
        );
        let mut policy = AccessibilityPublishPolicy::new();
        policy.update_enabled(true);
        Some(Self {
            #[cfg(feature = "webview")]
            hosted_revision: 0,
            wanted: !host.reports_reads(),
            host,
            native_elements: HashMap::default(),
            snapshot: accessibility::AccessibilitySnapshot::default(),
            watch: accessibility::TreeWatch::default(),
            seen_input: false,
            policy,
            requests,
            wake_proxy: event_proxy,
            published_once: false,
            focused_element: None,
            reader_cursor: None,
            reader_view: None,
        })
    }

    pub(crate) fn sync<R>(
        &mut self,
        shell: &mut AppShell<R>,
        #[cfg(feature = "webview")] hosted: &crate::webview_host::WebViews<wry::WebView>,
    ) where
        R: Renderer,
        R::Error: Debug,
    {
        let reader_on = cranpose_services::AccessibilityState {
            screen_reader_on: UIAccessibilityIsVoiceOverRunning(),
        };
        if cranpose_services::set_platform_accessibility_state(reader_on) {
            shell.request_root_render();
        }
        let mtm = MainThreadMarker::new().expect("accessibility sync runs on UIKit's main thread");
        let options = system_options(mtm);
        if accessibility::apply_accessibility_options(shell, options) {
            shell.set_font_scale(options.font_scale);
        }
        let now = Instant::now();
        let read = self.requests.read.take();
        if read {
            self.policy.note_read(now);
        }
        // A screen reader reads at its next move. Another one, such as Voice
        // Control, is known by its first read, which finds no element: the
        // news of the first screen makes it read again.
        self.wanted |= read || reader_on.screen_reader_on;
        shell.set_semantics_enabled(self.wanted);
        if !self.wanted {
            speak(accessibility::drain_app_announcements());
            return;
        }
        #[cfg(feature = "webview")]
        let hosted_changed = self.hosted_revision != hosted.revision();
        #[cfg(not(feature = "webview"))]
        let hosted_changed = false;
        let input_active = super::keyboard::reader_input_active();
        let input_moved = input_active != self.seen_input;
        // The hosted views and the text input view sit among the elements
        // without a semantics revision of their own.
        if hosted_changed || input_moved {
            self.watch.forget();
        }
        if input_moved {
            self.watch.look_at_once();
        }
        let next = self
            .watch
            .elements_due(shell, &mut self.policy, now, &mut self.snapshot);
        if next.is_some() {
            self.seen_input = input_active;
            #[cfg(feature = "webview")]
            {
                self.hosted_revision = hosted.revision();
            }
        }
        let mut announcements = accessibility::drain_app_announcements();
        if let Some(next) = &next {
            announcements.extend(accessibility::live_region_announcements(
                &self.snapshot.elements,
                next,
            ));
            announcements.extend(accessibility::pane_title_announcements(
                &self.snapshot.elements,
                next,
            ));
        }
        speak(announcements);
        if let Some(next) = next {
            self.publish_elements(
                next,
                hosted_changed,
                mtm,
                #[cfg(feature = "webview")]
                hosted,
            );
        }
    }

    fn publish_elements(
        &mut self,
        next: Vec<AccessibilityElement>,
        hosted_changed: bool,
        mtm: MainThreadMarker,
        #[cfg(feature = "webview")] hosted: &crate::webview_host::WebViews<wry::WebView>,
    ) {
        let input_changed = (self.seen_input && reader_field(&next).is_some())
            != self.reader_view.is_some()
            || hosted_changed;
        let Some(next) = self.snapshot.changed(next, input_changed) else {
            return;
        };
        accessibility::log_spoken_tree(&next);
        let structure_changed = input_changed
            || !accessibility::voiceover_same_structure(&self.snapshot.elements, &next);
        let opened = accessibility::opened_dialog(&self.snapshot.elements, &next);
        let mut next_snapshot = std::mem::take(&mut self.snapshot);
        let replaced = match next_snapshot.update(next) {
            Ok(replaced) => replaced,
            Err(error) => {
                self.snapshot = next_snapshot;
                log::error!("Could not publish accessibility tree: {error}");
                return;
            }
        };
        let changed = accessibility::spoken_changes(
            &replaced.elements,
            &next_snapshot.elements,
            &replaced.was,
        );
        next_snapshot.recycle(replaced.elements);
        let next = &next_snapshot.elements;
        let next_ids = &next_snapshot.ids;
        self.requests.screen_action.set(
            next.iter()
                .zip(next_ids)
                .find(|(element, _)| element.details().magic_tap_label.is_some())
                .map(|(_, id)| *id),
        );

        let current_ids: HashSet<i32> = next_ids.iter().copied().collect();
        self.native_elements
            .retain(|element_id, _| current_ids.contains(element_id));

        for (element_id, element) in next_ids.iter().zip(next) {
            if !self.native_elements.contains_key(element_id) {
                let native = self.create_element(*element_id, mtm);
                self.native_elements.insert(*element_id, native);
            }
            let native = self
                .native_elements
                .get(element_id)
                .expect("accessibility element inserted above");
            update_native_element(native, element, *element_id, next, mtm);
        }
        let reader_view_changed = self.update_reader_view(next, next_ids);

        if structure_changed {
            let opened_dialog = next
                .iter()
                .zip(next_ids)
                .find(|(element, _)| Some(element.node_id) == opened)
                .map(|(_, id)| *id);
            self.publish_container(
                next,
                next_ids,
                opened_dialog,
                reader_view_changed,
                mtm,
                #[cfg(feature = "webview")]
                hosted,
            );
        }
        self.snapshot = next_snapshot;
        // VoiceOver reads only when the person moves, so the wait never grows
        // while it runs.
        self.policy.published(
            self.host.reports_reads()
                && !cranpose_services::platform_accessibility_state().screen_reader_on,
        );
        if !self.follow_app_focus() {
            self.respeak_under_cursor(&changed);
        }
    }

    pub(crate) fn wake_deadline(&self) -> Option<Instant> {
        self.policy.wake_deadline()
    }

    /// Moves the VoiceOver cursor onto the control the app focused, so a
    /// focus move from the keyboard or from the app reaches the reader.
    fn follow_app_focus(&mut self) -> bool {
        let focused = self
            .snapshot
            .ids
            .iter()
            .zip(&self.snapshot.elements)
            .find(|(_, element)| element.focused)
            .map(|(id, _)| *id);
        if focused == self.focused_element {
            return false;
        }
        self.focused_element = focused;
        if focused == self.reader_cursor {
            return false;
        }
        let Some(element_id) = focused else {
            return false;
        };
        self.name_to_reader(element_id)
    }

    /// Speaks the control under the VoiceOver cursor again when its words
    /// changed: a toggle that flipped, a counter that moved on. VoiceOver
    /// reads an element again when a layout change names it.
    fn respeak_under_cursor(&self, changed: &[bool]) {
        let Some(element_id) = self.reader_cursor else {
            return;
        };
        let index = self.snapshot.ids.iter().position(|id| *id == element_id);
        if index.is_some_and(|index| changed.get(index).copied().unwrap_or(false)) {
            self.name_to_reader(element_id);
        }
    }

    fn reader_element(&self, element_id: i32) -> Option<&AnyObject> {
        self.reader_view
            .as_ref()
            .filter(|(reader_id, _)| *reader_id == element_id)
            .map(|(_, view)| &**view)
            .or_else(|| {
                self.native_elements
                    .get(&element_id)
                    .map(|native| -> &AnyObject { native.as_ref() })
            })
    }

    fn name_to_reader(&self, element_id: i32) -> bool {
        let Some(argument) = self.reader_element(element_id) else {
            return false;
        };
        // SAFETY: the notification takes the element to move the cursor to,
        // and `native` is a retained accessibility element of this container.
        unsafe {
            UIAccessibilityPostNotification(
                UIAccessibilityLayoutChangedNotification,
                Some(argument),
            );
        }
        true
    }

    /// The element a virtual id stands for in the snapshot last published.
    fn element_for(&self, element_id: i32) -> Option<&AccessibilityElement> {
        self.snapshot.element(element_id)
    }

    pub(crate) fn drain_focus<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let pending = self.requests.focus.take();
        let mut moved = false;
        for element_id in pending {
            let Some(node_id) = self.element_for(element_id).map(|element| element.node_id) else {
                continue;
            };
            self.reader_cursor = Some(element_id);
            moved |= shell.accessibility_reveal(node_id);
        }
        moved
    }

    pub(crate) fn drain_activations<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let pending = self.requests.activations.take();
        let mut changed = false;
        for element_id in pending {
            let Some(element) = self.element_for(element_id) else {
                continue;
            };
            changed |= shell.accessibility_activate(element.node_id, element.canvas_key());
        }
        changed
    }

    /// Moves the value of an adjustable control after a VoiceOver swipe up or
    /// down. Answers whether a control took the new value.
    pub(crate) fn drain_value_steps<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let pending = self.requests.steps.take();
        if pending.is_empty() {
            return false;
        }
        let mut moved = false;
        for (element_id, up) in pending {
            let Some((node_id, progress)) = self
                .element_for(element_id)
                .map(|element| (element.node_id, element.details().progress))
            else {
                continue;
            };
            let Some(progress) = progress else {
                continue;
            };
            let next = accessibility::stepped_value(&progress, up);
            moved |= accessibility::run_reader_action(shell, |root| {
                accessibility::set_progress(root, node_id, next)
            });
        }
        moved
    }

    /// Pages the scroll container around the element VoiceOver holds after a
    /// three-finger swipe. Answers whether a container moved.
    pub(crate) fn drain_scrolls<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let pending = self.requests.scrolls.take();
        if pending.is_empty() {
            return false;
        }
        let mut moved = false;
        for (element_id, forward) in pending {
            let Some((node_id, dx, dy)) = self
                .element_for(element_id)
                .and_then(|element| {
                    accessibility::scroll_container_for(&self.snapshot.elements, element)
                })
                .map(|container| {
                    let (dx, dy) = accessibility::page_delta(container, forward);
                    (container.node_id, dx, dy)
                })
            else {
                continue;
            };
            moved |= accessibility::run_reader_action(shell, |root| {
                accessibility::scroll_by(root, node_id, dx, dy)
            });
        }
        moved
    }

    /// Puts the first or the last row of a list in view after a VoiceOver user
    /// picked one of them from the actions rotor. Answers whether a list moved.
    pub(crate) fn drain_jumps<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let pending = self.requests.jumps.take();
        let mut moved = false;
        for (element_id, last) in pending {
            let Some((node_id, index)) = self
                .element_for(element_id)
                .and_then(|element| {
                    accessibility::scroll_container_for(&self.snapshot.elements, element)
                })
                .and_then(|container| {
                    let rows = container.details().row_count();
                    (rows > 0).then(|| (container.node_id, if last { rows - 1 } else { 0 }))
                })
            else {
                continue;
            };
            moved |= accessibility::run_reader_action(shell, |root| {
                accessibility::scroll_to_index(root, node_id, index)
            });
        }
        moved
    }

    /// Runs the custom action a VoiceOver user picked from the actions rotor,
    /// on the live tree. Answers whether a handler took it.
    pub(crate) fn drain_custom_actions<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let pending = self.requests.custom_actions.take();
        let mut ran = false;
        for (element_id, index) in pending {
            let Some((node_id, canvas_key)) = self
                .element_for(element_id)
                .map(|element| (element.node_id, element.canvas_key()))
            else {
                continue;
            };
            ran |= accessibility::run_reader_action(shell, |root| {
                accessibility::perform_custom_action(root, node_id, canvas_key, index)
            });
        }
        ran
    }

    /// Runs the magic tap a VoiceOver user made, on the control under the
    /// cursor or on the screen's own, against the live tree. Answers whether
    /// a control took it.
    pub(crate) fn drain_magic_taps<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let pending = self.requests.magic_taps.take();
        let mut ran = false;
        for element_id in pending {
            let Some(node_id) = self.element_for(element_id).map(|element| element.node_id) else {
                continue;
            };
            ran |= accessibility::run_reader_action(shell, |root| {
                accessibility::magic_tap(root, node_id)
            });
        }
        ran
    }

    /// Sends away the control a VoiceOver user scrubbed on with two fingers,
    /// on the live tree. Answers whether a control took it.
    pub(crate) fn drain_dismissals<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let pending = self.requests.dismissals.take();
        let mut ran = false;
        for element_id in pending {
            let Some(node_id) = self.element_for(element_id).map(|element| element.node_id) else {
                continue;
            };
            ran |= accessibility::run_reader_action(shell, |root| {
                accessibility::dismiss(root, node_id)
            });
        }
        ran
    }

    /// Closes the dialog on top, or asks the app to go back, after a VoiceOver
    /// two-finger scrub on a control with no way out of its own. Answers
    /// whether anything took the request.
    pub(crate) fn drain_escapes<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let count = self.requests.escapes.replace(0);
        let mut taken = false;
        for _ in 0..count {
            taken |= shell.dismiss_top_modal() || accessibility::request_back();
        }
        taken
    }

    fn create_element(
        &self,
        element_id: i32,
        mtm: MainThreadMarker,
    ) -> Retained<NativeAccessibilityElement> {
        let container: &AnyObject = self.host.view().as_ref();
        let native = NativeAccessibilityElement::new(
            container,
            element_id,
            self.requests.clone(),
            self.wake_proxy.clone(),
            mtm,
        );
        native.setIsAccessibilityElement(true);
        native
    }

    fn update_reader_view(&mut self, next: &[AccessibilityElement], next_ids: &[i32]) -> bool {
        let previous = self.reader_view.as_ref().map(|(id, _)| *id);
        self.reader_view = reader_field(next).and_then(|(index, element)| {
            let id = next_ids[index];
            let frame = CGRect::new(
                CGPoint::new(element.bounds.x as f64, element.bounds.y as f64),
                CGSize::new(element.bounds.width as f64, element.bounds.height as f64),
            );
            super::keyboard::describe_for_reader(
                &element.label,
                element.details().click_label.as_deref(),
                element
                    .details()
                    .value
                    .as_deref()
                    .filter(|_| !element.details().password),
                frame,
                self.host.view(),
                &automation_identifier(element, id),
            )
            .map(|view| (id, view))
        });
        if self.reader_view.is_none() {
            super::keyboard::hide_from_reader();
        }
        previous != self.reader_view.as_ref().map(|(id, _)| *id)
    }

    fn publish_container(
        &mut self,
        next: &[AccessibilityElement],
        next_ids: &[i32],
        opened_dialog: Option<i32>,
        reader_view_changed: bool,
        mtm: MainThreadMarker,
        #[cfg(feature = "webview")] hosted: &crate::webview_host::WebViews<wry::WebView>,
    ) {
        let ordered = next_ids.iter().filter_map(|element_id| {
            if let Some((reader_id, view)) = &self.reader_view
                && reader_id == element_id
            {
                return Some(view.clone());
            }
            self.native_elements
                .get(element_id)
                .map(|element| element.retain().into())
        });
        #[cfg(feature = "webview")]
        let ordered = ordered.chain(hosted.views().map(|view| {
            use wry::WebViewExtIOS;
            view.webview().into()
        }));
        let ordered: Vec<Retained<AnyObject>> = ordered.collect();
        self.host.hold(NSArray::from_retained_slice(&ordered), mtm);

        let cursor = self.reader_cursor.and_then(|id| self.reader_element(id));
        if self.published_once
            && opened_dialog.is_none()
            && !reader_view_changed
            && cursor.is_some()
        {
            return;
        }
        let replacement =
            accessibility::voiceover_replacement_focus(next, next_ids, self.reader_cursor);
        let landing = opened_dialog
            .or(replacement)
            .and_then(|element_id| self.reader_element(element_id));
        let landing = landing.or(if reader_view_changed { cursor } else { None });
        // SAFETY: UIKit owns both immutable notification constants; a null
        // argument asks the accessibility service to retain its current focus,
        // and a dialog that just opened is the element it moves to.
        unsafe {
            let notification =
                if self.published_once && opened_dialog.is_none() && replacement.is_none() {
                    UIAccessibilityLayoutChangedNotification
                } else {
                    UIAccessibilityScreenChangedNotification
                };
            UIAccessibilityPostNotification(notification, landing);
        }
        self.published_once = true;
    }
}

// iOS has no live region of its own, so a live region change is read as an
// announcement.
fn speak(announcements: Vec<cranpose_ui::Announcement>) {
    for announcement in announcements {
        let text = NSString::from_str(&announcement.text);
        let argument: &AnyObject = text.as_ref();
        // SAFETY: the announcement notification takes the string to read,
        // and `text` lives until the call returns.
        unsafe {
            UIAccessibilityPostNotification(
                UIAccessibilityAnnouncementNotification,
                Some(argument),
            );
        }
    }
}

/// The text field that holds app focus and publishes its caret, with its
/// virtual id: the one VoiceOver edits through the keyboard's text input
/// view rather than through a plain element.
fn reader_field(elements: &[AccessibilityElement]) -> Option<(usize, &AccessibilityElement)> {
    elements.iter().enumerate().find(|(_, element)| {
        element.role.is_text_field()
            && element.focused
            && element.details().text_selection.is_some()
    })
}

// What the person set under Settings, Accessibility and Display: the
// Dynamic Type size as a multiplier of the default body size, and the five
// switches the framework acts on.
pub(super) fn initial_display_scale(density: f32) -> cranpose_app_shell::DisplayScale {
    let options = MainThreadMarker::new().map_or_else(
        cranpose_services::AccessibilityOptions::default,
        system_options,
    );
    cranpose_services::set_platform_accessibility_options(options);
    cranpose_app_shell::DisplayScale::linear(density, options.font_scale)
}

fn system_options(mtm: MainThreadMarker) -> cranpose_services::AccessibilityOptions {
    let category = UIApplication::sharedApplication(mtm).preferredContentSizeCategory();
    cranpose_services::AccessibilityOptions {
        font_scale: dynamic_type_scale(&category),
        reduce_motion: UIAccessibilityIsReduceMotionEnabled(),
        reduce_transparency: UIAccessibilityIsReduceTransparencyEnabled(),
        increase_contrast: UIAccessibilityDarkerSystemColorsEnabled(),
        bold_text: UIAccessibilityIsBoldTextEnabled(),
        invert_colors: UIAccessibilityIsInvertColorsEnabled(),
    }
}

/// The body size of each Dynamic Type step over the 17 points of the
/// default step, from Apple's Human Interface Guidelines table.
fn dynamic_type_scale(category: &UIContentSizeCategory) -> f32 {
    // SAFETY: the names are UIKit's constant strings, valid for the whole
    // life of the process.
    let steps: [(&UIContentSizeCategory, f32); 12] = unsafe {
        [
            (UIContentSizeCategoryExtraSmall, 14.0),
            (UIContentSizeCategorySmall, 15.0),
            (UIContentSizeCategoryMedium, 16.0),
            (UIContentSizeCategoryLarge, 17.0),
            (UIContentSizeCategoryExtraLarge, 19.0),
            (UIContentSizeCategoryExtraExtraLarge, 21.0),
            (UIContentSizeCategoryExtraExtraExtraLarge, 23.0),
            (UIContentSizeCategoryAccessibilityMedium, 28.0),
            (UIContentSizeCategoryAccessibilityLarge, 33.0),
            (UIContentSizeCategoryAccessibilityExtraLarge, 40.0),
            (UIContentSizeCategoryAccessibilityExtraExtraLarge, 47.0),
            (UIContentSizeCategoryAccessibilityExtraExtraExtraLarge, 53.0),
        ]
    };
    steps
        .iter()
        .find(|(name, _)| category.isEqualToString(name))
        .map_or(1.0, |(_, body_points)| body_points / 17.0)
}
