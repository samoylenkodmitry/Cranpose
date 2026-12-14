use std::rc::Rc;

use cranpose_text::TextStyle;
use cranpose_ui::Modifier;
use cranpose_ui_graphics::{Brush, Color};

use crate::{
    error::ScriptError,
    ui::runtime::ComposeHost,
    value::{ScriptClosure, ScriptValue},
};

/// Callable handle wrapping a script event closure (such as `on_click` or
/// `on_change`), safe to clone into Cranpose widget callbacks.
#[derive(Clone)]
pub struct ScriptCallback {
    inner: Rc<dyn Fn(Vec<ScriptValue>)>,
}

impl ScriptCallback {
    pub(crate) fn new(inner: Rc<dyn Fn(Vec<ScriptValue>)>) -> Self {
        Self { inner }
    }

    /// Invokes the underlying script closure with `args` under the session's
    /// event step budget.
    pub fn invoke(&self, args: Vec<ScriptValue>) {
        (self.inner)(args);
    }
}

/// Callable handle wrapping a script content closure so a [`ControlPack`] can
/// compose scripted child trees inside native Cranpose containers.
#[derive(Clone)]
pub struct ScriptContent {
    inner: Rc<dyn Fn()>,
}

impl ScriptContent {
    pub(crate) fn new(inner: Rc<dyn Fn()>) -> Self {
        Self { inner }
    }

    /// Evaluates the script child closure inside the active Cranpose composition.
    pub fn compose(&self) {
        (self.inner)();
    }
}

/// Invocation context handed to [`ControlPack::invoke`] during script composition.
pub struct ControlPackContext<'a> {
    host: &'a ComposeHost,
    args: &'a [ScriptValue],
}

impl<'a> ControlPackContext<'a> {
    pub(crate) const fn new(host: &'a ComposeHost, args: &'a [ScriptValue]) -> Self {
        Self { host, args }
    }

    /// Returns the raw arguments passed by the script to this control.
    pub const fn args(&self) -> &'a [ScriptValue] {
        self.args
    }

    /// Resolves `value` as a Cranpose [`Modifier`] when it is a modifier handle.
    pub fn modifier(&self, value: &ScriptValue) -> Option<Modifier> {
        self.host.arena.borrow().modifier(value)
    }

    /// Resolves `value` as a Cranpose [`Color`] when it is a color handle.
    pub fn color(&self, value: &ScriptValue) -> Option<Color> {
        self.host.arena.borrow().color(value)
    }

    /// Resolves `value` as a Cranpose [`Brush`] (or solid-color brush).
    pub fn brush(&self, value: &ScriptValue) -> Option<Brush> {
        self.host.arena.borrow().brush(value)
    }

    /// Resolves `value` as a Cranpose [`TextStyle`] when it is a style handle.
    pub fn text_style(&self, value: &ScriptValue) -> Option<TextStyle> {
        self.host.arena.borrow().style(value)
    }

    /// Allocates the next deterministic Cranpose slot key for this composition node.
    pub fn next_node_key(&self) -> u64 {
        self.host.arena.borrow_mut().next_node_key()
    }

    /// Wraps a script event closure into a cloneable [`ScriptCallback`].
    pub fn event_callback(&self, closure: ScriptClosure) -> ScriptCallback {
        ScriptCallback::new(self.host.make_event_callback(closure))
    }

    /// Wraps a script child-content closure into a cloneable [`ScriptContent`].
    pub fn content_composer(&self, closure: ScriptClosure) -> ScriptContent {
        let child = self.host.child_host();
        ScriptContent::new(Rc::new(move || {
            child.invoke_content_closure(closure.clone());
        }))
    }
}

/// Precompiled native Cranpose control pack exposed to CranScript programs.
///
/// Hosts register one or more packs on a [`crate::ScriptSession`] so scripts
/// can compose precompiled native widgets (such as `cranpose-liquid` controls
/// or domain-specific components) with static constructor checking before run.
pub trait ControlPack {
    /// Returns the PascalCase control names provided by this pack.
    fn control_names(&self) -> &[&str];

    /// Composes control `name` using arguments and host services in `ctx`.
    fn invoke(&self, name: &str, ctx: &ControlPackContext<'_>) -> Result<ScriptValue, ScriptError>;
}
