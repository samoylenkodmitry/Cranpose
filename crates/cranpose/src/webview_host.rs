use std::sync::mpsc::{self, Receiver, Sender};

use cranpose_ui::{LayoutTree, Point, Rect};

use crate::native_view::NativeViewHost;

pub(crate) type Events = Sender<(u64, String)>;

pub(crate) trait BrowserView {
    fn navigate(&mut self, url: &str) -> Result<(), String>;
    fn place(&mut self, bounds: Rect) -> Result<(), String>;
    fn eval_js(&mut self, script: &str) -> Result<(), String>;
}

struct Child<V> {
    id: u64,
    url: String,
    bounds: Rect,
    view: Option<V>,
    seen: bool,
}

pub(crate) struct WebViews<V> {
    children: Vec<Child<V>>,
    revision: u64,
    pub(crate) events: Events,
    incoming: Receiver<(u64, String)>,
}

impl<V> Default for WebViews<V> {
    fn default() -> Self {
        let (events, incoming) = mpsc::channel();
        Self {
            children: Vec::new(),
            revision: 0,
            events,
            incoming,
        }
    }
}

impl<V: BrowserView> WebViews<V> {
    #[cfg(target_os = "ios")]
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    #[cfg(any(target_os = "ios", target_os = "linux"))]
    pub(crate) fn views(&self) -> impl Iterator<Item = &V> {
        self.children.iter().filter_map(|child| child.view.as_ref())
    }
    pub(crate) fn dispatch(&self, host: &NativeViewHost) {
        for (id, event) in self.incoming.try_iter() {
            host.dispatch(id, &event);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    // `corner` is the point of the app at the corner of the window, from which
    // a view counts its place.
    pub(crate) fn sync(
        &mut self,
        host: &NativeViewHost,
        tree: Option<&LayoutTree>,
        corner: Point,
        mut create: impl FnMut(u64, &str, Option<&str>, Rect, &Events) -> Result<V, String>,
    ) {
        if host.is_empty() && self.is_empty() {
            return;
        }
        for child in &mut self.children {
            child.seen = false;
        }
        let mut mounted_ids = Vec::new();
        host.for_each_layout(tree, |id, kind, url, bounds| {
            if kind != "web" {
                return;
            }
            mounted_ids.push(id);
            let bounds = bounds.translate(-corner.x, -corner.y);
            if let Some(child) = self.children.iter_mut().find(|child| child.id == id) {
                update_child(child, url, bounds, &self.events);
                return;
            }
            let init_script = host.init_script(id);
            let view = match create(id, url, init_script.as_deref(), bounds, &self.events) {
                Ok(view) => Some(view),
                Err(error) => {
                    drop(self.events.send((id, format!("error:{error}"))));
                    None
                }
            };
            self.children.push(Child {
                id,
                url: url.to_owned(),
                bounds,
                view,
                seen: true,
            });
            self.revision = self.revision.wrapping_add(1);
        });
        self.flush_commands(host, &mounted_ids);
        let before = self.children.len();
        self.children.retain(|child| child.seen);
        if before != self.children.len() {
            self.revision = self.revision.wrapping_add(1);
        }
        self.dispatch(host);
    }

    fn flush_commands(&mut self, host: &NativeViewHost, mounted_ids: &[u64]) {
        for &id in mounted_ids {
            let Some(child) = self.children.iter_mut().find(|child| child.id == id) else {
                continue;
            };
            let Some(view) = &mut child.view else {
                continue;
            };
            let events = &self.events;
            host.drain_commands(id, |script| {
                if let Err(error) = view.eval_js(script) {
                    drop(events.send((id, format!("error:{error}"))));
                }
            });
        }
    }
}

fn update_child<V: BrowserView>(child: &mut Child<V>, url: &str, bounds: Rect, events: &Events) {
    child.seen = true;
    let Some(view) = &mut child.view else {
        return;
    };
    if child.url != url {
        if let Err(error) = view.navigate(url) {
            drop(events.send((child.id, format!("error:{error}"))));
        }
        url.clone_into(&mut child.url);
    }
    if child.bounds != bounds {
        if let Err(error) = view.place(bounds) {
            drop(events.send((child.id, format!("error:{error}"))));
        }
        child.bounds = bounds;
    }
}
