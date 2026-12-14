use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, remember, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{Modifier, Text};
use cranpose_ui_graphics::{Color, RuntimeShader};

use super::{
    runtime::{ComposeHost, EvalPhase},
    store::{FrameArena, PersistentStore},
    widgets::{BUILTIN_CONTROLS, default_text_style},
};
use crate::{
    control_pack::ControlPack,
    error::ScriptError,
    lang::{ScriptProgram, StepBudget, exec_program, parse_program},
    shader::{DynamicShaderHandle, ShaderRegistry},
};

/// Default VM step limit for a single composition pass.
pub const DEFAULT_FRAME_STEP_LIMIT: usize = 100_000;

/// Default VM step limit for an interactive event callback (`clickable`, `Slider`, etc.).
pub const DEFAULT_EVENT_STEP_LIMIT: usize = 50_000;

/// Default VM step limit for a `Canvas` / `draw_behind` callback.
pub const DEFAULT_DRAW_STEP_LIMIT: usize = 40_000;

/// Execution budget limits applied to a [`ScriptSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptLimits {
    /// Maximum VM steps per composition frame.
    pub frame_steps: usize,
    /// Maximum VM steps per event callback.
    pub event_steps: usize,
    /// Maximum VM steps per custom canvas draw callback.
    pub draw_steps: usize,
}

impl Default for ScriptLimits {
    fn default() -> Self {
        Self {
            frame_steps: DEFAULT_FRAME_STEP_LIMIT,
            event_steps: DEFAULT_EVENT_STEP_LIMIT,
            draw_steps: DEFAULT_DRAW_STEP_LIMIT,
        }
    }
}

struct SessionInner {
    limits: ScriptLimits,
    source: String,
    revision: u64,
    shaders: Rc<RefCell<ShaderRegistry>>,
    packs: Rc<RefCell<Vec<Rc<dyn ControlPack>>>>,
    last_error: RefCell<Option<ScriptError>>,
    has_active_animations: RefCell<bool>,
    mounted_rev: RefCell<Option<MutableState<u64>>>,
}

/// Caller-owned live CranScript UI session holding script source, dynamic
/// shader handles, precompiled [`ControlPack`] registrations, and step budgets.
///
/// Every session is isolated with zero global mutable state, so multiple
/// scripted apps can coexist in desktop tests or run in separate OS processes.
#[derive(Clone)]
pub struct ScriptSession {
    inner: Rc<RefCell<SessionInner>>,
}

impl PartialEq for ScriptSession {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for ScriptSession {}

impl Default for ScriptSession {
    fn default() -> Self {
        Self::new(ScriptLimits::default())
    }
}

impl ScriptSession {
    /// Creates an empty session with the given step `limits`.
    pub fn new(limits: ScriptLimits) -> Self {
        Self {
            inner: Rc::new(RefCell::new(SessionInner {
                limits,
                source: String::new(),
                revision: 0,
                shaders: Rc::new(RefCell::new(ShaderRegistry::new())),
                packs: Rc::new(RefCell::new(Vec::new())),
                last_error: RefCell::new(None),
                has_active_animations: RefCell::new(false),
                mounted_rev: RefCell::new(None),
            })),
        }
    }

    /// Registers a precompiled native [`ControlPack`] so scripts in this
    /// session pass static control checks and invoke its controls directly.
    pub fn register_control_pack(&self, pack: impl ControlPack + 'static) {
        self.inner.borrow().packs.borrow_mut().push(Rc::new(pack));
    }

    /// Registers a dynamic [`RuntimeShader`] under `name`, returning an opaque
    /// [`DynamicShaderHandle`] usable from scripts via `Shader.find(name)`.
    pub fn register_shader(
        &self,
        name: impl Into<String>,
        shader: RuntimeShader,
    ) -> DynamicShaderHandle {
        self.inner
            .borrow()
            .shaders
            .borrow_mut()
            .register(name, shader)
    }

    /// Removes a previously registered dynamic shader handle from this session.
    pub fn remove_shader(&self, handle: DynamicShaderHandle) -> bool {
        self.inner.borrow().shaders.borrow_mut().remove(handle)
    }

    /// Parses and statically validates `source` against built-in controls plus
    /// every registered [`ControlPack`] without executing any script statements.
    pub fn check_source(&self, source: &str) -> Result<ScriptProgram, ScriptError> {
        let program = parse_program(source)?;
        let packs = Rc::clone(&self.inner.borrow().packs);
        let packs_ref = packs.borrow();
        let mut known: Vec<&str> = BUILTIN_CONTROLS.to_vec();
        for pack in packs_ref.iter() {
            known.extend_from_slice(pack.control_names());
        }
        program.check_controls(&known)?;
        Ok(program)
    }

    /// Validates and activates `source`, bumping the session revision so
    /// [`ScriptView`] resets script state cleanly on its next composition.
    pub fn set_source(&self, source: impl Into<String>) -> Result<u64, ScriptError> {
        let code = source.into();
        let _program = self.check_source(&code)?;
        let (rev, mounted) = {
            let mut inner = self.inner.borrow_mut();
            inner.revision = inner.revision.wrapping_add(1);
            inner.source = code;
            *inner.last_error.borrow_mut() = None;
            (inner.revision, *inner.mounted_rev.borrow())
        };
        if let Some(state) = mounted {
            state.set(state.get().wrapping_add(1));
        }
        Ok(rev)
    }

    /// Returns the active source revision counter.
    pub fn revision(&self) -> u64 {
        self.inner.borrow().revision
    }

    /// Returns the most recent runtime or parse error captured during
    /// composition or event execution, if any.
    pub fn last_error(&self) -> Option<ScriptError> {
        self.inner.borrow().last_error.borrow().clone()
    }

    /// Returns `true` when the active script has running spring or tween tracks.
    pub fn has_active_animations(&self) -> bool {
        *self.inner.borrow().has_active_animations.borrow()
    }
}

/// Composes the active CranScript program owned by `session` directly inside
/// Cranpose's reactive composition tree.
#[composable]
pub fn ScriptView(session: ScriptSession) {
    let store = remember(|| Rc::new(RefCell::new(PersistentStore::new()))).with(Rc::clone);
    let rev_state = rememberMutableStateOf(|| 0_u64);
    let _tick = rev_state.get();
    *session.inner.borrow().mounted_rev.borrow_mut() = Some(rev_state);

    let (limits, revision, source, shaders, packs) = {
        let inner = session.inner.borrow();
        (
            inner.limits,
            inner.revision,
            inner.source.clone(),
            Rc::clone(&inner.shaders),
            Rc::clone(&inner.packs),
        )
    };

    let (program, parse_err, running_anims) = {
        let mut st = store.borrow_mut();
        if st.revision != revision {
            let parsed = if source.is_empty() {
                Ok(parse_program("").expect("empty program parses"))
            } else {
                session.check_source(&source)
            };
            st.reset_with(revision, parsed);
        }
        let running = st.advance_clock();
        (st.program.clone(), st.last_error.clone(), running)
    };
    *session.inner.borrow().has_active_animations.borrow_mut() = running_anims;

    if let Some(err) = parse_err {
        *session.inner.borrow().last_error.borrow_mut() = Some(err.clone());
        Text(
            format!("Script error: {err}"),
            Modifier::empty().padding(8.0),
            default_text_style(Color::from_rgb_u8(248, 113, 113), 13.0),
        );
        return;
    }

    let Some(program) = program else {
        return;
    };
    let arena = Rc::new(RefCell::new(FrameArena::default()));
    let budget = StepBudget::new(limits.frame_steps);
    let mut host = ComposeHost {
        store: Rc::clone(&store),
        arena: Rc::clone(&arena),
        shaders,
        packs,
        rev_state,
        limits,
        budget: budget.clone(),
        phase: EvalPhase::Compose,
    };

    let eval_err = exec_program(&program, &budget, &mut host).err();
    let recorded_err = arena.borrow().first_error.clone();
    let final_err = eval_err.or(recorded_err);
    let active_after = store.borrow().has_active_animations;
    {
        let inner = session.inner.borrow();
        inner.last_error.borrow_mut().clone_from(&final_err);
        *inner.has_active_animations.borrow_mut() = active_after;
    }
    if let Some(err) = final_err {
        Text(
            format!("Script error: {err}"),
            Modifier::empty().padding(8.0),
            default_text_style(Color::from_rgb_u8(248, 113, 113), 13.0),
        );
    }
}
