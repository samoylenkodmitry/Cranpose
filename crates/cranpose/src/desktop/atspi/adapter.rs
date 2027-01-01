use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};

use accesskit::{ActionHandler, ActivationHandler, DeactivationHandler, Rect, TreeUpdate};
use accesskit_atspi_common::{
    ActionHandlerNoMut, ActionHandlerWrapper, Adapter, AppContext, WindowBounds, next_adapter_id,
};
use winit::{event::WindowEvent, window::Window};

use super::bus::{AccessibilityBus, News};
use crate::dbus::{BusAddress, BusError, Connection, Destination};

pub(in crate::desktop) struct PlatformAdapter(Arc<Served>);

impl PlatformAdapter {
    pub(in crate::desktop) fn new(
        _window: &dyn Window,
        activation: impl 'static + ActivationHandler + Send,
        actions: impl 'static + ActionHandler + Send,
        deactivation: impl 'static + DeactivationHandler + Send,
    ) -> Self {
        let served = Arc::new(Served {
            id: next_adapter_id(),
            tree: Mutex::new(WindowTree {
                focused: false,
                bounds: WindowBounds::default(),
                actions: Arc::new(ActionHandlerWrapper::new(actions)),
                phase: Phase::Unwanted,
            }),
            reader: Mutex::new(Reader {
                activation: Box::new(activation),
                deactivation: Box::new(deactivation),
            }),
        });
        Bridge::of_app().open(&served);
        Self(served)
    }

    pub(in crate::desktop) fn process_event(&mut self, window: &dyn Window, event: &WindowEvent) {
        match event {
            WindowEvent::Moved(_) | WindowEvent::SurfaceResized(_) => {
                let Ok(outer_origin) = window.outer_position() else {
                    return;
                };
                let surface_origin = window.surface_position();
                let outer_position = (f64::from(outer_origin.x), f64::from(outer_origin.y));
                let outer_size: (_, _) = window.outer_size().cast::<f64>().into();
                let inner_position = (
                    f64::from(outer_origin.x + surface_origin.x),
                    f64::from(outer_origin.y + surface_origin.y),
                );
                let inner_size: (_, _) = window.surface_size().cast::<f64>().into();
                self.0.tree().set_bounds(WindowBounds::new(
                    Rect::from_origin_size(outer_position, outer_size),
                    Rect::from_origin_size(inner_position, inner_size),
                ));
            }
            WindowEvent::Focused(focused) => self.0.tree().set_focused(*focused),
            _ => {}
        }
    }

    pub(in crate::desktop) fn update_if_active(&mut self, update: impl FnOnce() -> TreeUpdate) {
        self.0.tree().update(self.0.id, update);
    }
}

impl Drop for PlatformAdapter {
    fn drop(&mut self) {
        Bridge::of_app().close(self.0.id);
    }
}

// A window with who is told when a reader wants its tree. The handlers have a
// lock of their own because they wake the event loop, which takes the tree.
struct Served {
    id: usize,
    tree: Mutex<WindowTree>,
    reader: Mutex<Reader>,
}

struct Reader {
    activation: Box<dyn ActivationHandler + Send>,
    deactivation: Box<dyn DeactivationHandler + Send>,
}

impl Served {
    fn tree(&self) -> MutexGuard<'_, WindowTree> {
        lock(&self.tree)
    }

    // Brings the window to what the app's bus is now. It looks at the bus with
    // its own tree locked, so of two calls at once the later one sees the
    // newer bus.
    fn follow(&self, bridge: &Bridge) {
        let before = {
            let mut tree = self.tree();
            let phase = match (&tree.phase, bridge.news()) {
                (Phase::Unwanted, Some(news)) => Phase::Wanted(news),
                (Phase::Wanted(_) | Phase::Shown(_), None) => Phase::Unwanted,
                _ => return,
            };
            std::mem::replace(&mut tree.phase, phase)
        };
        if !matches!(before, Phase::Unwanted) {
            lock(&self.reader).deactivation.deactivate_accessibility();
        } else {
            let update = lock(&self.reader).activation.request_initial_tree();
            if let Some(update) = update {
                self.tree().update(self.id, || update);
            }
        }
    }
}

struct WindowTree {
    focused: bool,
    bounds: WindowBounds,
    actions: Arc<dyn ActionHandlerNoMut + Send + Sync>,
    phase: Phase,
}

enum Phase {
    Unwanted,
    // A reader wants the tree, and the window has not given it yet.
    Wanted(News),
    Shown(Adapter),
}

impl WindowTree {
    fn update(&mut self, id: usize, update: impl FnOnce() -> TreeUpdate) {
        match &mut self.phase {
            Phase::Unwanted => {}
            Phase::Shown(adapter) => adapter.update(update()),
            Phase::Wanted(news) => {
                self.phase = Phase::Shown(Adapter::with_wrapped_action_handler(
                    id,
                    &Bridge::of_app().app,
                    news.clone(),
                    update(),
                    self.focused,
                    self.bounds,
                    Arc::clone(&self.actions),
                ));
            }
        }
    }

    fn set_bounds(&mut self, bounds: WindowBounds) {
        self.bounds = bounds;
        if let Phase::Shown(adapter) = &mut self.phase {
            adapter.set_root_window_bounds(bounds);
        }
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if let Phase::Shown(adapter) = &mut self.phase {
            adapter.update_window_focus_state(focused);
        }
    }
}

// Whether a reader runs, as the session says.
const STATUS: Destination<'_> = Destination {
    name: "org.a11y.Bus",
    path: "/org/a11y/bus",
    interface: "org.a11y.Status",
};

// The app's windows and the accessibility bus.
struct Bridge {
    app: Arc<RwLock<AppContext>>,
    windows: Mutex<Windows>,
}

#[derive(Default)]
struct Windows {
    open: Vec<Arc<Served>>,
    bus: Option<AccessibilityBus>,
}

impl Bridge {
    fn of_app() -> &'static Self {
        static BRIDGE: OnceLock<Bridge> = OnceLock::new();
        BRIDGE.get_or_init(|| {
            let watcher = std::thread::Builder::new().name("cranpose-a11y".to_owned());
            let started = watcher.spawn(|| {
                if let Err(error) = Self::of_app().watch() {
                    log::info!("accessibility: the session bus does not answer: {error}");
                }
            });
            if let Err(error) = started {
                log::warn!("accessibility: could not start its thread: {error}");
            }
            Self {
                app: AppContext::new(app_name()),
                windows: Mutex::default(),
            }
        })
    }

    fn open(&self, window: &Arc<Served>) {
        lock(&self.windows).open.push(Arc::clone(window));
        window.follow(self);
    }

    fn news(&self) -> Option<News> {
        lock(&self.windows).bus.as_ref().map(AccessibilityBus::news)
    }

    fn close(&self, id: usize) {
        lock(&self.windows).open.retain(|window| window.id != id);
    }

    // Follows the session's word until its bus ends.
    fn watch(&self) -> Result<(), BusError> {
        let mut session = Connection::open(&BusAddress::session())?;
        session.watch_properties(STATUS)?;
        loop {
            let wanted = match session.property(STATUS, "IsEnabled") {
                Ok(wanted) => wanted,
                // A session without the accessibility service has no reader.
                Err(BusError::Refused { .. }) => false,
                Err(error) => return Err(error),
            };
            self.follow(wanted, &mut session);
            session.wait_for_change()?;
        }
    }

    fn follow(&self, wanted: bool, session: &mut Connection) {
        if wanted == lock(&self.windows).bus.is_some() {
            return;
        }
        // Joining waits for other processes, so no window waits for it.
        let bus = wanted
            .then(|| AccessibilityBus::join(session, &self.app))
            .and_then(|joined| {
                joined
                    .map_err(|error| log::warn!("accessibility: no bus to join: {error}"))
                    .ok()
            });
        let open = {
            let mut windows = lock(&self.windows);
            windows.bus = bus;
            windows.open.clone()
        };
        for window in open {
            window.follow(self);
        }
    }
}

fn app_name() -> Option<String> {
    let path = std::env::current_exe().ok()?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}
