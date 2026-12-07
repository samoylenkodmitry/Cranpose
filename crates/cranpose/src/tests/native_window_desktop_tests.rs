use std::sync::Arc;

use cranpose_core::MutableState;
use cranpose_ui::{Point, composable};

use super::*;

fn with_request_test_registry<R>(f: impl FnOnce(&Rc<NativeWindowRegistry>) -> R) -> R {
    let registry = Rc::new(NativeWindowRegistry::default());
    with_native_window_registry(&registry, || f(&registry))
}

fn request_count(registry: &NativeWindowRegistry) -> usize {
    native_window_requests(registry).len()
}

#[composable]
fn WindowBox(config: WindowConfig) -> cranpose_core::NodeId {
    cranpose_ui::Box(
        Modifier::empty().window(config),
        cranpose_ui::BoxSpec::default(),
        || {},
    )
}

#[test]
fn native_window_requests_are_isolated_by_registry() {
    let first_registry = Rc::new(NativeWindowRegistry::default());
    let second_registry = Rc::new(NativeWindowRegistry::default());
    let first_key = WindowId::from_static("first-registry-window");
    let second_key = WindowId::from_static("second-registry-window");
    let first_owner = Rc::new(());
    let second_owner = Rc::new(());
    let first_content = Rc::new(NativeWindowRoot::new(Size::new(1.0, 1.0)));
    let second_content = Rc::new(NativeWindowRoot::new(Size::new(1.0, 1.0)));

    with_native_window_registry(&first_registry, || {
        register_native_window(
            first_key,
            NativeWindowOptions::new("first", 80.0, 40.0),
            NativeWindowEvents::default(),
            None,
            first_content,
            first_owner,
        );
    });
    with_native_window_registry(&second_registry, || {
        register_native_window(
            second_key,
            NativeWindowOptions::new("second", 90.0, 45.0),
            NativeWindowEvents::default(),
            None,
            second_content,
            second_owner,
        );
    });

    let first_requests = native_window_requests(&first_registry);
    let second_requests = native_window_requests(&second_registry);

    assert_eq!(first_requests.len(), 1);
    assert_eq!(first_requests[0].key, first_key);
    assert_eq!(second_requests.len(), 1);
    assert_eq!(second_requests[0].key, second_key);
}

struct RequestTestComposition {
    _context: Rc<cranpose_ui::AppContext>,
    _scope: cranpose_ui::AppContextScope,
    runtime: cranpose_core::Runtime,
    composition: cranpose_core::Composition<cranpose_core::MemoryApplier>,
    registry: Rc<NativeWindowRegistry>,
}

impl RequestTestComposition {
    fn with_registry<R>(
        &mut self,
        f: impl FnOnce(&mut cranpose_core::Composition<cranpose_core::MemoryApplier>) -> R,
    ) -> R {
        let registry = Rc::clone(&self.registry);
        with_native_window_registry(&registry, || f(&mut self.composition))
    }
}

fn test_app_context_scope() -> (Rc<cranpose_ui::AppContext>, cranpose_ui::AppContextScope) {
    let context = cranpose_ui::AppContext::new();
    let scope = context.enter_scope();
    (context, scope)
}

fn request_test_composition() -> RequestTestComposition {
    let (context, scope) = test_app_context_scope();
    let runtime = cranpose_core::Runtime::new(Arc::new(cranpose_core::DefaultScheduler));
    let composition = cranpose_core::Composition::with_runtime(
        cranpose_core::MemoryApplier::new(),
        runtime.clone(),
    );
    RequestTestComposition {
        _context: context,
        _scope: scope,
        runtime,
        composition,
        registry: Rc::new(NativeWindowRegistry::default()),
    }
}

#[composable]
fn RequestCounterText(counter: MutableState<i32>) {
    cranpose_ui::Text(
        format!("Counter {}", counter.get()),
        Modifier::empty(),
        cranpose_ui::TextStyle::default(),
    );
}

#[composable]
fn PersistentRequestRoot(counter: MutableState<i32>) {
    RequestCounterText(counter);
    WindowBox(WindowConfig::new("Persistent request", 100.0, 50.0));
}

#[composable]
fn ConditionalRequestRoot(show: MutableState<bool>) {
    if show.get() {
        WindowBox(WindowConfig::new("Conditional request", 100.0, 50.0));
    }
}

#[composable]
fn KeyedReplacementRequestRoot(show: MutableState<bool>) {
    let active = show.get();
    cranpose_core::with_key(&active, || {
        if active {
            WindowBox(WindowConfig::new("Keyed replacement request", 100.0, 50.0));
        } else {
            cranpose_ui::Text(
                "Inactive branch",
                Modifier::empty(),
                cranpose_ui::TextStyle::default(),
            );
        }
    });
}

#[test]
fn native_window_request_survives_unrelated_scoped_recompose() {
    let mut test = request_test_composition();
    clear_native_window_requests(&test.registry);
    let counter = MutableState::with_runtime(0i32, test.runtime.handle());
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    test.with_registry(|composition| {
        composition
            .render_stable(root_key, || PersistentRequestRoot(counter))
            .expect("initial persistent native-window request render");
    });
    assert_eq!(request_count(&test.registry), 1);

    counter.set(1);
    test.with_registry(|composition| {
        composition
            .reconcile(root_key, || PersistentRequestRoot(counter))
            .expect("persistent native-window request reconcile");
    });

    assert_eq!(
        request_count(&test.registry),
        1,
        "unchanged native-window declarations must stay registered when only a sibling scope recomposes"
    );
    clear_native_window_requests(&test.registry);
}

#[test]
fn native_window_request_unregisters_when_conditional_declaration_is_removed() {
    let mut test = request_test_composition();
    clear_native_window_requests(&test.registry);
    let show = MutableState::with_runtime(true, test.runtime.handle());
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    test.with_registry(|composition| {
        composition
            .render_stable(root_key, || ConditionalRequestRoot(show))
            .expect("initial conditional native-window request render");
    });
    assert_eq!(request_count(&test.registry), 1);

    show.set(false);
    test.with_registry(|composition| {
        composition
            .reconcile(root_key, || ConditionalRequestRoot(show))
            .expect("conditional native-window request reconcile");
    });

    assert_eq!(
        request_count(&test.registry),
        0,
        "a window modifier that left the composition withdraws its request"
    );
    clear_native_window_requests(&test.registry);
}

#[test]
fn native_window_request_unregisters_when_keyed_branch_is_replaced() {
    let mut test = request_test_composition();
    clear_native_window_requests(&test.registry);
    let show = MutableState::with_runtime(true, test.runtime.handle());
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    test.with_registry(|composition| {
        composition
            .render_stable(root_key, || KeyedReplacementRequestRoot(show))
            .expect("initial keyed native-window request render");
    });
    assert_eq!(request_count(&test.registry), 1);

    show.set(false);
    test.with_registry(|composition| {
        composition
            .reconcile(root_key, || KeyedReplacementRequestRoot(show))
            .expect("keyed native-window request reconcile");
    });

    assert_eq!(
        request_count(&test.registry),
        0,
        "keyed branch replacement must unregister native-window declarations from the inactive branch"
    );
    clear_native_window_requests(&test.registry);
}

#[test]
fn drag_request_uses_handler_result() {
    let resize_handler: NativeWindowResizeHandler = Rc::new(|_| {});

    with_native_window_drag_handler(Rc::new(|| true), Rc::clone(&resize_handler), || {
        assert!(request_native_window_drag());
    });
    with_native_window_drag_handler(Rc::new(|| false), resize_handler, || {
        assert!(!request_native_window_drag());
    });

    assert!(!request_native_window_drag());
}

#[test]
fn native_window_drag_handler_restores_outer_scope_after_nested_scope() {
    let outer_resize_calls = Rc::new(Cell::new(0));
    let inner_resize_calls = Rc::new(Cell::new(0));
    let outer_resize_handler: NativeWindowResizeHandler = {
        let outer_resize_calls = Rc::clone(&outer_resize_calls);
        Rc::new(move |_| outer_resize_calls.set(outer_resize_calls.get() + 1))
    };
    let inner_resize_handler: NativeWindowResizeHandler = {
        let inner_resize_calls = Rc::clone(&inner_resize_calls);
        Rc::new(move |_| inner_resize_calls.set(inner_resize_calls.get() + 1))
    };

    with_native_window_drag_handler(Rc::new(|| true), outer_resize_handler, || {
        assert!(request_native_window_drag());
        assert!(request_native_window_resize(
            WindowResizeDirection::SouthEast
        ));

        with_native_window_drag_handler(Rc::new(|| false), inner_resize_handler, || {
            assert!(!request_native_window_drag());
            assert!(request_native_window_resize(
                WindowResizeDirection::NorthWest
            ));
        });

        assert!(request_native_window_drag());
        assert!(request_native_window_resize(
            WindowResizeDirection::SouthEast
        ));
    });

    assert!(!request_native_window_drag());
    assert_eq!(outer_resize_calls.get(), 2);
    assert_eq!(inner_resize_calls.get(), 1);
}

#[test]
fn drag_area_callbacks_follow_accepted_native_drag_lifecycle() {
    use std::cell::Cell;

    use cranpose_ui::{PointerEvent, collect_slices_from_modifier};

    let (_app_context, _app_context_scope) = test_app_context_scope();
    let started = Rc::new(Cell::new(0));
    let finished = Rc::new(Cell::new(0));
    let modifier = Modifier::empty().window_drag_area(
        {
            let started = Rc::clone(&started);
            move || started.set(started.get() + 1)
        },
        {
            let finished = Rc::clone(&finished);
            move || finished.set(finished.get() + 1)
        },
    );
    let slices = collect_slices_from_modifier(&modifier);
    let handler = Rc::clone(
        slices
            .pointer_inputs()
            .first()
            .expect("window drag pointer handler"),
    );
    let resize_handler: NativeWindowResizeHandler = Rc::new(|_| {});

    with_native_window_drag_handler(Rc::new(|| true), resize_handler, || {
        let down = PointerEvent::new(
            PointerEventKind::Down,
            Point::new(4.0, 5.0),
            Point::new(4.0, 5.0),
        );
        handler(down.clone());
        assert!(
            !down.is_consumed(),
            "a press on a drag area must reach whatever is under it, or a title bar could never answer a click"
        );

        handler(PointerEvent::new(
            PointerEventKind::Up,
            Point::new(4.0, 5.0),
            Point::new(4.0, 5.0),
        ));
    });

    assert_eq!(started.get(), 1);
    assert_eq!(finished.get(), 1);
}

#[test]
fn static_keys_are_stable() {
    assert_eq!(
        NativeWindowKey::from_static("stable"),
        NativeWindowKey::from_static("stable")
    );
    assert_ne!(
        NativeWindowKey::from_static("stable"),
        NativeWindowKey::from_static("other")
    );
}

#[test]
fn window_config_hands_its_title_and_parts_to_the_window() {
    let config = WindowConfig::borderless("Panel", 100.0, 50.0)
        .with_focus(WindowFocus::Never)
        .on_close_requested(|| {});
    assert_eq!(config.title(), "Panel");
    let expected_options = config.options.clone();

    let NativeWindowParts {
        options,
        events,
        state,
    } = config.into_parts();
    assert_eq!(options, expected_options);
    assert!(events.on_close_requested.is_some());
    assert!(events.on_moved.is_none());
    assert!(state.is_none());
}

fn test_owner() -> NativeWindowOwner {
    Rc::new(())
}

fn test_root() -> NativeWindowRootHandle {
    Rc::new(NativeWindowRoot::new(Size::new(1.0, 1.0)))
}

fn register_panel(key: NativeWindowKey, content: NativeWindowRootHandle, owner: NativeWindowOwner) {
    register_native_window(
        key,
        NativeWindowOptions::new("Panel", 100.0, 50.0),
        NativeWindowEvents::new(),
        None,
        content,
        owner,
    );
}

fn register_visible_panel(
    key: NativeWindowKey,
    visible: bool,
    content: NativeWindowRootHandle,
    owner: NativeWindowOwner,
) {
    register_native_window(
        key,
        NativeWindowOptions::new("Panel", 100.0, 50.0).with_visible(visible),
        NativeWindowEvents::new(),
        None,
        content,
        owner,
    );
}

fn latest_revision(registry: &NativeWindowRegistry) -> u64 {
    native_window_requests(registry)
        .into_iter()
        .next()
        .expect("native window request")
        .revision
}

#[test]
fn registry_replaces_native_window_declarations_by_key() {
    with_request_test_registry(|registry| {
        clear_native_window_requests(registry);

        let key = NativeWindowKey::from_static("visibility-update");
        let owner = test_owner();
        let content = test_root();

        register_visible_panel(key, true, Rc::clone(&content), Rc::clone(&owner));
        let initial_revision = latest_revision(registry);

        register_visible_panel(key, false, content, owner);

        let requests = native_window_requests(registry);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].key, key);
        assert_ne!(requests[0].revision, initial_revision);
        assert!(!requests[0].options.visible);

        clear_native_window_requests(registry);
        assert!(native_window_requests(registry).is_empty());
    });
}

#[test]
fn registry_revisions_change_on_each_declaration() {
    let (first_revision, second_revision) = revisions_of_two_declarations("content-update", false);
    assert_ne!(first_revision, second_revision);
}

fn revisions_of_two_declarations(key: &'static str, same_root: bool) -> (u64, u64) {
    with_request_test_registry(|registry| {
        clear_native_window_requests(registry);
        let key = NativeWindowKey::from_static(key);
        let owner = test_owner();
        let content = test_root();
        register_panel(key, Rc::clone(&content), Rc::clone(&owner));
        let first_revision = latest_revision(registry);
        let second_root = if same_root { content } else { test_root() };
        register_panel(key, second_root, owner);
        let second_revision = latest_revision(registry);
        clear_native_window_requests(registry);
        (first_revision, second_revision)
    })
}

#[test]
fn registry_revisions_change_when_same_content_is_updated() {
    let (first_revision, second_revision) =
        revisions_of_two_declarations("same-content-update", true);
    assert_ne!(first_revision, second_revision);
}

#[test]
fn unregister_ignores_stale_owner_after_redeclaration() {
    with_request_test_registry(|registry| {
        clear_native_window_requests(registry);

        let key = NativeWindowKey::from_static("reattach-window");
        let stale_owner = test_owner();
        let current_owner = test_owner();
        let second_content = test_root();

        register_panel(key, test_root(), Rc::clone(&stale_owner));
        register_panel(key, Rc::clone(&second_content), Rc::clone(&current_owner));
        unregister_native_window(key, stale_owner);

        let requests = native_window_requests(registry);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].key, key);
        assert!(Rc::ptr_eq(&requests[0].root, &second_content));

        unregister_native_window(key, current_owner);
        assert!(native_window_requests(registry).is_empty());

        clear_native_window_requests(registry);
    });
}

#[test]
fn clear_does_not_reuse_same_content_revision() {
    with_request_test_registry(|registry| {
        clear_native_window_requests(registry);

        let key = NativeWindowKey::from_static("remove-window");
        let owner = test_owner();
        let content = test_root();

        register_panel(key, Rc::clone(&content), Rc::clone(&owner));
        let first_revision = latest_revision(registry);

        clear_native_window_requests(registry);
        assert!(native_window_requests(registry).is_empty());

        register_panel(key, content, owner);
        let second_revision = latest_revision(registry);

        assert_ne!(first_revision, second_revision);

        clear_native_window_requests(registry);
    });
}

#[composable(no_skip)]
fn TornPageRoot(
    torn: MutableState<bool>,
    title: MutableState<&'static str>,
    node: Rc<Cell<Option<cranpose_core::NodeId>>>,
) {
    cranpose_ui::Box(
        Modifier::empty(),
        cranpose_ui::BoxSpec::default(),
        move || {
            let modifier = if torn.get() {
                Modifier::empty().window(WindowConfig::new(title.get(), 100.0, 50.0))
            } else {
                Modifier::empty()
            };
            let id = cranpose_ui::Box(modifier, cranpose_ui::BoxSpec::default(), || {});
            node.set(Some(id));
        },
    );
}

struct TornPage {
    test: RequestTestComposition,
    torn: MutableState<bool>,
    title: MutableState<&'static str>,
    node: Rc<Cell<Option<cranpose_core::NodeId>>>,
    root_key: cranpose_core::Key,
}

impl TornPage {
    fn composed() -> Self {
        let test = request_test_composition();
        let torn = MutableState::with_runtime(true, test.runtime.handle());
        let title = MutableState::with_runtime("Torn page", test.runtime.handle());
        let node = Rc::new(Cell::new(None));
        let root_key = cranpose_core::location_key(file!(), line!(), column!());
        let mut page = Self {
            test,
            torn,
            title,
            node,
            root_key,
        };
        let content = page.content();
        page.test.with_registry(|composition| {
            composition
                .render_stable(root_key, content)
                .expect("the torn page renders");
        });
        page
    }

    /// The page's root content. A host passes the same content to every
    /// render, so the root's groups keep their call sites.
    fn content(&self) -> impl FnMut() + 'static {
        let (torn, title, node) = (self.torn, self.title, Rc::clone(&self.node));
        move || TornPageRoot(torn, title, Rc::clone(&node))
    }

    fn recompose(&mut self) {
        let content = self.content();
        let root_key = self.root_key;
        self.test.with_registry(|composition| {
            composition
                .reconcile(root_key, content)
                .expect("the torn page recomposes");
        });
    }

    fn node(&self) -> cranpose_core::NodeId {
        self.node.get().expect("the page composed")
    }

    fn only_request(&self) -> NativeWindowRequest {
        let requests = native_window_requests(&self.test.registry);
        assert_eq!(requests.len(), 1, "one window request");
        requests.into_iter().next().expect("one window request")
    }
}

#[test]
fn the_window_modifier_requests_a_window_for_its_own_node() {
    let page = TornPage::composed();
    let request = page.only_request();
    assert_eq!(
        request.key.node(),
        page.node(),
        "the request's key is the node, which names the window's surface root"
    );
    assert_eq!(request.options.title, "Torn page");
    let roots = cranpose_ui::window_roots();
    assert_eq!(roots.len(), 1, "the node is a window root");
    assert_eq!(roots[0].node, page.node());
}

#[test]
fn dropping_the_window_modifier_keeps_the_node_and_withdraws_the_request() {
    let mut page = TornPage::composed();
    let node = page.node();
    page.torn.set(false);
    page.recompose();
    assert_eq!(page.node(), node, "the subtree keeps its node inline");
    assert_eq!(request_count(&page.test.registry), 0);
    assert!(cranpose_ui::window_roots().is_empty());

    page.torn.set(true);
    page.recompose();
    assert_eq!(page.node(), node, "the subtree keeps its node in a window");
    assert_eq!(page.only_request().key, WindowId::from_node(node));
}

#[test]
fn a_changed_config_reaches_the_request_with_a_new_revision() {
    let mut page = TornPage::composed();
    let first = page.only_request();
    page.title.set("Renamed page");
    page.recompose();
    let second = page.only_request();
    assert_eq!(second.options.title, "Renamed page");
    assert_ne!(second.revision, first.revision);
}

#[composable(no_skip)]
fn LocalWindowStateRoot(
    torn: MutableState<bool>,
    declared: Rc<Cell<Option<WindowState>>>,
    inside: Rc<Cell<Option<WindowState>>>,
    beside: Rc<Cell<Option<WindowState>>>,
) {
    let state = rememberWindowStateAt(12.0, 34.0, 100.0, 50.0);
    declared.set(Some(state));
    let modifier = if torn.get() {
        Modifier::empty().window(WindowConfig::borderless_for_state("Local window", state))
    } else {
        Modifier::empty()
    };
    cranpose_ui::Box(modifier, cranpose_ui::BoxSpec::default(), move || {
        inside.set(crate::LocalWindowState::current());
    });
    cranpose_ui::Box(
        Modifier::empty(),
        cranpose_ui::BoxSpec::default(),
        move || {
            beside.set(crate::LocalWindowState::current());
        },
    );
}

struct LocalWindowStatePage {
    test: RequestTestComposition,
    torn: MutableState<bool>,
    declared: Rc<Cell<Option<WindowState>>>,
    inside: Rc<Cell<Option<WindowState>>>,
    beside: Rc<Cell<Option<WindowState>>>,
    root_key: cranpose_core::Key,
}

impl LocalWindowStatePage {
    fn composed(torn_at_first: bool) -> Self {
        let test = request_test_composition();
        let torn = MutableState::with_runtime(torn_at_first, test.runtime.handle());
        let mut page = Self {
            test,
            torn,
            declared: Rc::new(Cell::new(None)),
            inside: Rc::new(Cell::new(None)),
            beside: Rc::new(Cell::new(None)),
            root_key: cranpose_core::location_key(file!(), line!(), column!()),
        };
        let root_key = page.root_key;
        let content = page.content();
        page.test.with_registry(|composition| {
            composition
                .render_stable(root_key, content)
                .expect("the window content renders");
        });
        page
    }

    fn content(&self) -> impl FnMut() + 'static {
        let torn = self.torn;
        let declared = Rc::clone(&self.declared);
        let inside = Rc::clone(&self.inside);
        let beside = Rc::clone(&self.beside);
        move || {
            LocalWindowStateRoot(
                torn,
                Rc::clone(&declared),
                Rc::clone(&inside),
                Rc::clone(&beside),
            );
        }
    }

    fn recompose(&mut self) {
        let root_key = self.root_key;
        let content = self.content();
        self.test.with_registry(|composition| {
            composition
                .reconcile(root_key, content)
                .expect("the window content recomposes");
        });
    }
}

#[test]
fn window_content_reads_its_own_window_from_the_composition_local() {
    let page = LocalWindowStatePage::composed(true);
    assert_eq!(
        page.inside.get(),
        page.declared.get(),
        "content inside the window reads the state the window was declared with"
    );
    assert_eq!(
        page.beside.get(),
        None,
        "a sibling outside the window is in no window of its own"
    );
}

#[test]
fn content_put_back_inline_stops_reading_a_window() {
    let mut page = LocalWindowStatePage::composed(true);
    assert!(page.inside.get().is_some(), "the content starts torn out");
    page.torn.set(false);
    page.recompose();
    assert_eq!(
        page.inside.get(),
        None,
        "the same node put back inline has no window to read"
    );
}

#[test]
fn content_torn_out_starts_reading_the_window_it_moved_into() {
    let mut page = LocalWindowStatePage::composed(false);
    assert_eq!(page.inside.get(), None, "the content starts inline");
    page.torn.set(true);
    page.recompose();
    assert_eq!(
        page.inside.get(),
        page.declared.get(),
        "the node that grew a window reads the window it grew"
    );
}

type ViewportSeen = Rc<Cell<Option<MutableState<Size>>>>;

#[composable(no_skip)]
fn PopupViewportRoot(inside: ViewportSeen, beside: ViewportSeen) {
    cranpose_ui::widgets::PopupHost(move || {
        let inside = Rc::clone(&inside);
        cranpose_ui::Box(
            Modifier::empty().window(WindowConfig::new("Popups", 100.0, 50.0)),
            cranpose_ui::BoxSpec::default(),
            move || {
                inside.set(Some(
                    cranpose_ui::widgets::local_popup_viewport()
                        .current()
                        .handle(),
                ));
            },
        );
        let beside = Rc::clone(&beside);
        cranpose_ui::Box(
            Modifier::empty(),
            cranpose_ui::BoxSpec::default(),
            move || {
                beside.set(Some(
                    cranpose_ui::widgets::local_popup_viewport()
                        .current()
                        .handle(),
                ));
            },
        );
    });
}

#[test]
fn a_window_gives_its_content_a_popup_host_of_its_own() {
    let mut test = request_test_composition();
    let inside: ViewportSeen = Rc::new(Cell::new(None));
    let beside: ViewportSeen = Rc::new(Cell::new(None));
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    test.with_registry(|composition| {
        let (inside, beside) = (Rc::clone(&inside), Rc::clone(&beside));
        composition
            .render_stable(root_key, move || {
                PopupViewportRoot(Rc::clone(&inside), Rc::clone(&beside));
            })
            .expect("the window renders");
    });
    let (inside, beside) = (inside.get(), beside.get());
    assert!(inside.is_some() && beside.is_some(), "both boxes composed");
    assert_ne!(
        inside, beside,
        "popups in the window go to the window's own host"
    );
    clear_native_window_requests(&test.registry);
}
