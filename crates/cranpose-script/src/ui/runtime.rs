use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, key};
use cranpose_foundation::text::{TextFieldState, TextRange};
use cranpose_ui::{Alignment, LinearArrangement, Modifier, ScrollState};
use cranpose_ui_graphics::{Color, DrawScope};

use super::{
    anim::{AnimSpec, AnimTrack, EasingKind},
    color::{eval_brush_method, eval_color_method, named_color},
    draw::{eval_draw_method, replay_draw_ops},
    modifier::apply_modifier,
    session::ScriptLimits,
    store::{
        FrameArena, NS_ALIGNMENT, NS_ARRANGEMENT, NS_BRUSH, NS_COLOR, NS_MODIFIER, NS_SHADER,
        PersistentStore, TAG_ANIM, TAG_COLOR, TAG_DRAW, TAG_MASK, TAG_MODIFIER, TAG_SCROLL,
        TAG_STATE, TAG_TEXT_STATE, tag_id, tag_index,
    },
    widgets::{build_text_style, compose_builtin_widget},
};
use crate::{
    control_pack::{ControlPack, ControlPackContext},
    error::ScriptError,
    host::ScriptHost,
    lang::{StepBudget, invoke_closure},
    shader::{DynamicShaderHandle, ShaderRegistry},
    value::{ScriptClosure, ScriptValue},
};

pub(crate) type DrawCallback = Rc<dyn Fn(&mut dyn DrawScope)>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EvalPhase {
    Compose,
    Event,
    Draw,
}

pub(crate) struct ComposeHost {
    pub(crate) store: Rc<RefCell<PersistentStore>>,
    pub(crate) arena: Rc<RefCell<FrameArena>>,
    pub(crate) shaders: Rc<RefCell<ShaderRegistry>>,
    pub(crate) packs: Rc<RefCell<Vec<Rc<dyn ControlPack>>>>,
    pub(crate) rev_state: MutableState<u64>,
    pub(crate) limits: ScriptLimits,
    pub(crate) budget: StepBudget,
    pub(crate) phase: EvalPhase,
}

impl ComposeHost {
    pub(crate) fn child_host(&self) -> Self {
        Self {
            store: Rc::clone(&self.store),
            arena: Rc::clone(&self.arena),
            shaders: Rc::clone(&self.shaders),
            packs: Rc::clone(&self.packs),
            rev_state: self.rev_state,
            limits: self.limits,
            budget: self.budget.clone(),
            phase: self.phase,
        }
    }

    pub(crate) fn bump_reactive_state(&self) {
        self.rev_state.set(self.rev_state.get().wrapping_add(1));
    }

    pub(crate) fn require_compose(&self, name: &str) -> Result<(), ScriptError> {
        if self.phase == EvalPhase::Compose {
            Ok(())
        } else {
            Err(ScriptError::ComposePhaseRequired {
                name: name.to_string(),
            })
        }
    }

    pub(crate) fn make_event_callback(&self, cl: ScriptClosure) -> Rc<dyn Fn(Vec<ScriptValue>)> {
        let store = Rc::clone(&self.store);
        let shaders = Rc::clone(&self.shaders);
        let packs = Rc::clone(&self.packs);
        let rev_state = self.rev_state;
        let limits = self.limits;
        Rc::new(move |args: Vec<ScriptValue>| {
            let arena = Rc::new(RefCell::new(FrameArena::default()));
            let budget = StepBudget::new(limits.event_steps);
            let mut host = Self {
                store: Rc::clone(&store),
                arena,
                shaders: Rc::clone(&shaders),
                packs: Rc::clone(&packs),
                rev_state,
                limits,
                budget: budget.clone(),
                phase: EvalPhase::Event,
            };
            if let Err(err) = invoke_closure(&cl, args, &budget, &mut host) {
                store.borrow_mut().last_error = Some(err);
                rev_state.set(rev_state.get().wrapping_add(1));
            }
        })
    }

    pub(crate) fn make_draw_callback(&self, cl: ScriptClosure) -> DrawCallback {
        let store = Rc::clone(&self.store);
        let shaders = Rc::clone(&self.shaders);
        let packs = Rc::clone(&self.packs);
        let rev_state = self.rev_state;
        let limits = self.limits;
        let (captured_colors, captured_brushes) = {
            let arena = self.arena.borrow();
            (arena.colors_snapshot(), arena.brushes_snapshot())
        };
        Rc::new(move |scope: &mut dyn DrawScope| {
            let arena = Rc::new(RefCell::new(FrameArena::for_draw(
                scope.size(),
                captured_colors.clone(),
                captured_brushes.clone(),
            )));
            let budget = StepBudget::new(limits.draw_steps);
            let mut host = Self {
                store: Rc::clone(&store),
                arena: Rc::clone(&arena),
                shaders: Rc::clone(&shaders),
                packs: Rc::clone(&packs),
                rev_state,
                limits,
                budget: budget.clone(),
                phase: EvalPhase::Draw,
            };
            let _res = invoke_closure(&cl, vec![tag_id(TAG_DRAW, 0)], &budget, &mut host);
            let ops = std::mem::take(&mut arena.borrow_mut().draw_ops);
            replay_draw_ops(&ops, scope);
        })
    }

    pub(crate) fn invoke_content_closure(&self, cl: ScriptClosure) {
        let mut child = self.child_host();
        if let Err(err) = invoke_closure(&cl, Vec::new(), &self.budget, &mut child) {
            self.arena.borrow_mut().record_error(err);
        }
    }

    pub(crate) fn invoke_indexed_closure(&self, cl: ScriptClosure, index: usize) {
        let mut child = self.child_host();
        child.arena.borrow_mut().key_prefix.push(index.to_string());
        let item_val = ScriptValue::Int(i64::try_from(index).unwrap_or(i64::MAX));
        if let Err(err) = invoke_closure(&cl, vec![item_val], &self.budget, &mut child) {
            child.arena.borrow_mut().record_error(err);
        }
        child.arena.borrow_mut().key_prefix.pop();
    }

    fn eval_state_or_anim_call(
        &mut self,
        name: &str,
        args: &[ScriptValue],
        budget: &StepBudget,
    ) -> Option<Result<ScriptValue, ScriptError>> {
        let res = match name {
            "remember" => self.call_remember(args, budget),
            "mutable_state" => Ok(self.call_mutable_state(args)),
            "derived_state" => self.call_derived_state(args, budget),
            "launched_effect" => self.call_launched_effect(args, budget),
            "remember_scroll_state" => Ok(self.call_remember_scroll(args)),
            "remember_text_state" => Ok(self.call_remember_text(args)),
            "frame_time_secs" => Ok(ScriptValue::Float(f64::from(
                self.store.borrow().frame_time_s,
            ))),
            "spring" => Ok(self.call_spring(args)),
            "tween" => Ok(self.call_tween(args)),
            "animatable" => Ok(self.call_animatable(args)),
            "animate_float" => self.call_animate_float(args),
            "animate_color" => self.call_animate_color(args),
            "key" => self.call_key(args),
            _ => return None,
        };
        Some(res)
    }

    fn call_remember(
        &mut self,
        args: &[ScriptValue],
        budget: &StepBudget,
    ) -> Result<ScriptValue, ScriptError> {
        let (slot_key, init) = if let Some(raw_key) = args.first().and_then(ScriptValue::as_str) {
            (
                self.arena.borrow().scoped_key(raw_key),
                args.get(1).and_then(ScriptValue::as_closure),
            )
        } else {
            (
                self.arena.borrow_mut().next_auto_key("rem"),
                args.first().and_then(ScriptValue::as_closure),
            )
        };
        if let Some(existing) = self.store.borrow().find_remember(&slot_key) {
            return Ok(existing);
        }
        let val = if let Some(cl) = init {
            invoke_closure(&cl, Vec::new(), budget, self)?
        } else {
            args.last().cloned().unwrap_or(ScriptValue::Null)
        };
        self.store.borrow_mut().put_remember(slot_key, val.clone());
        Ok(val)
    }

    fn call_mutable_state(&self, args: &[ScriptValue]) -> ScriptValue {
        let initial = args.first().cloned().unwrap_or(ScriptValue::Null);
        let mut st = self.store.borrow_mut();
        let idx = st.states.len();
        st.states.push(initial);
        tag_id(TAG_STATE, idx)
    }

    fn call_derived_state(
        &mut self,
        args: &[ScriptValue],
        budget: &StepBudget,
    ) -> Result<ScriptValue, ScriptError> {
        let cl = args
            .first()
            .and_then(ScriptValue::as_closure)
            .ok_or_else(|| ScriptError::Runtime("derived_state(|| expr)".to_string()))?;
        invoke_closure(&cl, Vec::new(), budget, self)
    }

    fn call_launched_effect(
        &mut self,
        args: &[ScriptValue],
        budget: &StepBudget,
    ) -> Result<ScriptValue, ScriptError> {
        let (effect_key, dep, cl) = if args.len() >= 3
            && let Some(raw_key) = args.first().and_then(ScriptValue::as_str)
        {
            (
                self.arena.borrow().scoped_key(raw_key),
                args[1].to_display(),
                args[2].as_closure(),
            )
        } else {
            (
                self.arena.borrow_mut().next_auto_key("eff"),
                args.first().map_or_default(ScriptValue::to_display),
                args.get(1).and_then(ScriptValue::as_closure),
            )
        };
        let cl =
            cl.ok_or_else(|| ScriptError::Runtime("launched_effect(dep, || { ... })".to_string()))?;
        let changed = {
            let mut st = self.store.borrow_mut();
            if let Some((_, prev)) = st.effects.iter_mut().find(|(k, _)| k == &effect_key) {
                if *prev != dep {
                    *prev = dep;
                    true
                } else {
                    false
                }
            } else {
                st.effects.push((effect_key, dep));
                true
            }
        };
        if changed {
            let _ = invoke_closure(&cl, Vec::new(), budget, self)?;
        }
        Ok(ScriptValue::Null)
    }

    fn call_remember_scroll(&self, args: &[ScriptValue]) -> ScriptValue {
        let key_str = if let Some(raw_key) = args.first().and_then(ScriptValue::as_str) {
            self.arena.borrow().scoped_key(raw_key)
        } else {
            self.arena.borrow_mut().next_auto_key("scr")
        };
        let mut st = self.store.borrow_mut();
        if let Some(existing) = st.find_remember(&key_str) {
            return existing;
        }
        let idx = st.scrolls.len();
        st.scrolls.push(ScrollState::new(0.0));
        let handle = tag_id(TAG_SCROLL, idx);
        st.put_remember(key_str, handle.clone());
        handle
    }

    fn call_remember_text(&self, args: &[ScriptValue]) -> ScriptValue {
        let (key_str, initial) = if args.len() >= 2
            && let Some(raw_key) = args.first().and_then(ScriptValue::as_str)
        {
            (
                self.arena.borrow().scoped_key(raw_key),
                args[1].to_display(),
            )
        } else {
            (
                self.arena.borrow_mut().next_auto_key("txt"),
                args.first().map_or_default(ScriptValue::to_display),
            )
        };
        let mut st = self.store.borrow_mut();
        if let Some(existing) = st.find_remember(&key_str) {
            return existing;
        }
        let idx = st.text_states.len();
        st.text_states.push(TextFieldState::new(initial));
        let handle = tag_id(TAG_TEXT_STATE, idx);
        st.put_remember(key_str, handle.clone());
        handle
    }

    fn call_spring(&self, args: &[ScriptValue]) -> ScriptValue {
        let damping_ratio = args.first().and_then(|v| v.as_f32().ok()).unwrap_or(0.75);
        let stiffness = args.get(1).and_then(|v| v.as_f32().ok()).unwrap_or(400.0);
        self.arena.borrow_mut().push_spec(AnimSpec::Spring {
            damping_ratio,
            stiffness,
        })
    }

    fn call_tween(&self, args: &[ScriptValue]) -> ScriptValue {
        let duration_ms = args.first().and_then(|v| v.as_f32().ok()).unwrap_or(300.0);
        let easing = args
            .get(1)
            .and_then(ScriptValue::as_str)
            .map_or(EasingKind::FastOutSlowIn, EasingKind::parse);
        self.arena.borrow_mut().push_spec(AnimSpec::Tween {
            duration_s: (duration_ms * 0.001).clamp(0.0, 60.0),
            easing,
        })
    }

    fn call_animatable(&self, args: &[ScriptValue]) -> ScriptValue {
        let initial = args.first().and_then(|v| v.as_f32().ok()).unwrap_or(0.0);
        let mut st = self.store.borrow_mut();
        let idx = st.anims.len();
        st.anims.push(AnimTrack::new(initial));
        tag_id(TAG_ANIM, idx)
    }

    fn call_animate_float(&self, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
        let (key_str, rest) = if let Some(raw_key) = args.first().and_then(ScriptValue::as_str) {
            (self.arena.borrow().scoped_key(raw_key), &args[1..])
        } else {
            (self.arena.borrow_mut().next_auto_key("af"), args)
        };
        let target = rest
            .first()
            .ok_or_else(|| ScriptError::Runtime("animate_float(target, spec?)".to_string()))?
            .as_f32()?;
        let spec = rest
            .get(1)
            .and_then(|v| self.arena.borrow().spec(v))
            .unwrap_or_default();
        let mut st = self.store.borrow_mut();
        let handle = if let Some(existing) = st.find_remember(&key_str) {
            existing
        } else {
            let idx = st.anims.len();
            st.anims.push(AnimTrack::new(target));
            let h = tag_id(TAG_ANIM, idx);
            st.put_remember(key_str, h.clone());
            h
        };
        let idx = tag_index(handle.as_opaque().unwrap_or(0));
        let track = &mut st.anims[idx];
        track.animate_to(target, spec);
        let value = track.value;
        if track.running {
            st.has_active_animations = true;
        }
        Ok(ScriptValue::Float(f64::from(value)))
    }

    fn call_animate_color(&self, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
        let (key_str, rest) = if let Some(raw_key) = args.first().and_then(ScriptValue::as_str) {
            (self.arena.borrow().scoped_key(raw_key), &args[1..])
        } else {
            (self.arena.borrow_mut().next_auto_key("ac"), args)
        };
        let target = rest
            .first()
            .and_then(|v| self.arena.borrow().color(v))
            .ok_or_else(|| ScriptError::Runtime("animate_color(color, spec?)".to_string()))?;
        let spec = rest
            .get(1)
            .and_then(|v| self.arena.borrow().spec(v))
            .unwrap_or(AnimSpec::Tween {
                duration_s: 0.28,
                easing: EasingKind::FastOutSlowIn,
            });
        let channels = [target.r(), target.g(), target.b(), target.a()];
        let current = {
            let mut st = self.store.borrow_mut();
            let pos = if let Some(found) = st.color_anims.iter().position(|(k, _)| k == &key_str) {
                found
            } else {
                st.color_anims.push((
                    key_str,
                    [
                        AnimTrack::new(channels[0]),
                        AnimTrack::new(channels[1]),
                        AnimTrack::new(channels[2]),
                        AnimTrack::new(channels[3]),
                    ],
                ));
                st.color_anims.len() - 1
            };
            let mut running = false;
            for (track, &goal) in st.color_anims[pos].1.iter_mut().zip(&channels) {
                track.animate_to(goal, spec);
                if track.running {
                    running = true;
                }
            }
            if running {
                st.has_active_animations = true;
            }
            let entry = &st.color_anims[pos].1;
            Color::rgba(
                entry[0].value.clamp(0.0, 1.0),
                entry[1].value.clamp(0.0, 1.0),
                entry[2].value.clamp(0.0, 1.0),
                entry[3].value.clamp(0.0, 1.0),
            )
        };
        Ok(self.arena.borrow_mut().push_color(current))
    }

    fn call_key(&self, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
        self.require_compose("key")?;
        let seg = args.first().map_or_default(ScriptValue::to_display);
        let cl = args
            .get(1)
            .and_then(ScriptValue::as_closure)
            .ok_or_else(|| ScriptError::Runtime("key(id, || { ... })".to_string()))?;
        self.arena.borrow_mut().key_prefix.push(seg);
        let node_key = self.arena.borrow_mut().next_node_key();
        let child = self.child_host();
        key(node_key, move || {
            child.invoke_content_closure(cl);
        });
        self.arena.borrow_mut().key_prefix.pop();
        Ok(ScriptValue::Null)
    }

    fn dispatch_control_packs(
        &self,
        name: &str,
        args: &[ScriptValue],
    ) -> Option<Result<ScriptValue, ScriptError>> {
        let matched = {
            let packs = self.packs.borrow();
            packs
                .iter()
                .find(|pack| pack.control_names().contains(&name))
                .cloned()
        };
        let pack = matched?;
        if let Err(err) = self.require_compose(name) {
            return Some(Err(err));
        }
        let ctx = ControlPackContext::new(self, args);
        Some(pack.invoke(name, &ctx))
    }

    fn eval_shader_method(
        &self,
        name: &str,
        args: &[ScriptValue],
    ) -> Result<ScriptValue, ScriptError> {
        match name {
            "find" => {
                let shader_name = args
                    .first()
                    .and_then(ScriptValue::as_str)
                    .ok_or_else(|| ScriptError::Runtime("Shader.find(name)".to_string()))?;
                let handle = self
                    .shaders
                    .borrow()
                    .resolve_name(shader_name)
                    .ok_or_else(|| ScriptError::ShaderNotFound(shader_name.to_string()))?;
                Ok(self.arena.borrow_mut().push_shader(handle))
            }
            "handle" => {
                let raw = args
                    .first()
                    .ok_or_else(|| ScriptError::Runtime("Shader.handle(id)".to_string()))?
                    .as_i64()?;
                let id = u64::try_from(raw)
                    .map_err(|_| ScriptError::ShaderNotFound(format!("handle:{raw}")))?;
                let handle = DynamicShaderHandle(id);
                if self.shaders.borrow().shader_source_hash(handle).is_none() {
                    return Err(ScriptError::ShaderNotFound(format!("handle:{id}")));
                }
                Ok(self.arena.borrow_mut().push_shader(handle))
            }
            _ => Err(ScriptError::Runtime(format!("unknown Shader.{name}()"))),
        }
    }

    fn eval_tagged_method(
        &self,
        raw: u32,
        name: &str,
        args: &[ScriptValue],
    ) -> Result<ScriptValue, ScriptError> {
        let tag = raw & TAG_MASK;
        let idx = tag_index(raw);
        match tag {
            TAG_MODIFIER => {
                let base = self
                    .arena
                    .borrow()
                    .modifier(&ScriptValue::Opaque(raw))
                    .ok_or_else(|| ScriptError::Runtime("invalid Modifier handle".to_string()))?;
                apply_modifier(self, base, name, args)
            }
            TAG_COLOR => {
                let base = self
                    .arena
                    .borrow()
                    .color(&ScriptValue::Opaque(raw))
                    .ok_or_else(|| ScriptError::Runtime("invalid Color handle".to_string()))?;
                if name == "alpha" {
                    let a = args
                        .first()
                        .ok_or_else(|| ScriptError::Runtime("color.alpha(a)".to_string()))?
                        .as_f32()?
                        .clamp(0.0, 1.0);
                    Ok(self.arena.borrow_mut().push_color(base.with_alpha(a)))
                } else {
                    Err(ScriptError::Runtime(format!("unknown Color.{name}()")))
                }
            }
            TAG_STATE => self.eval_state_method(idx, name, args),
            TAG_ANIM => self.eval_anim_method(idx, name, args),
            TAG_SCROLL => self.eval_scroll_method(idx, name, args),
            TAG_TEXT_STATE => self.eval_text_state_method(idx, name, args),
            TAG_DRAW => eval_draw_method(&mut self.arena.borrow_mut(), name, args),
            _ => Err(ScriptError::Runtime(format!("unknown method '.{name}()'"))),
        }
    }

    fn eval_state_method(
        &self,
        idx: usize,
        name: &str,
        args: &[ScriptValue],
    ) -> Result<ScriptValue, ScriptError> {
        match name {
            "get" => self
                .store
                .borrow()
                .states
                .get(idx)
                .cloned()
                .ok_or_else(|| ScriptError::Runtime("invalid state handle".to_string())),
            "set" => {
                let val = args.first().cloned().unwrap_or(ScriptValue::Null);
                {
                    let mut st = self.store.borrow_mut();
                    let slot = st
                        .states
                        .get_mut(idx)
                        .ok_or_else(|| ScriptError::Runtime("invalid state handle".to_string()))?;
                    *slot = val;
                }
                self.bump_reactive_state();
                Ok(ScriptValue::Null)
            }
            _ => Err(ScriptError::Runtime(format!("unknown state.{name}()"))),
        }
    }

    fn eval_anim_method(
        &self,
        idx: usize,
        name: &str,
        args: &[ScriptValue],
    ) -> Result<ScriptValue, ScriptError> {
        match name {
            "value" | "target" | "is_running" => self.read_anim_field(idx, name),
            "snap_to" => self.anim_snap_to(idx, args),
            "animate_to" => self.anim_animate_to(idx, args),
            _ => Err(ScriptError::Runtime(format!("unknown animatable.{name}()"))),
        }
    }

    fn read_anim_field(&self, idx: usize, name: &str) -> Result<ScriptValue, ScriptError> {
        let store = self.store.borrow();
        let track = store
            .anims
            .get(idx)
            .ok_or_else(|| ScriptError::Runtime("invalid animatable handle".to_string()))?;
        match name {
            "value" => Ok(ScriptValue::Float(f64::from(track.value))),
            "target" => Ok(ScriptValue::Float(f64::from(track.target))),
            _ => Ok(ScriptValue::Bool(track.running)),
        }
    }

    fn anim_snap_to(&self, idx: usize, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
        let val = args
            .first()
            .ok_or_else(|| ScriptError::Runtime("snap_to(v)".to_string()))?
            .as_f32()?;
        self.store
            .borrow_mut()
            .anims
            .get_mut(idx)
            .ok_or_else(|| ScriptError::Runtime("invalid animatable handle".to_string()))?
            .snap_to(val);
        self.bump_reactive_state();
        Ok(ScriptValue::Null)
    }

    fn anim_animate_to(
        &self,
        idx: usize,
        args: &[ScriptValue],
    ) -> Result<ScriptValue, ScriptError> {
        let target = args
            .first()
            .ok_or_else(|| ScriptError::Runtime("animate_to(target, spec?)".to_string()))?
            .as_f32()?;
        let spec = args
            .get(1)
            .and_then(|v| self.arena.borrow().spec(v))
            .unwrap_or_default();
        {
            let mut st = self.store.borrow_mut();
            let track = st
                .anims
                .get_mut(idx)
                .ok_or_else(|| ScriptError::Runtime("invalid animatable handle".to_string()))?;
            track.animate_to(target, spec);
            if track.running {
                st.has_active_animations = true;
            }
        }
        self.bump_reactive_state();
        Ok(ScriptValue::Null)
    }

    fn eval_scroll_method(
        &self,
        idx: usize,
        name: &str,
        args: &[ScriptValue],
    ) -> Result<ScriptValue, ScriptError> {
        let scroll = self
            .store
            .borrow()
            .scrolls
            .get(idx)
            .copied()
            .ok_or_else(|| ScriptError::Runtime("invalid scroll handle".to_string()))?;
        match name {
            "value" => Ok(ScriptValue::Float(f64::from(scroll.value()))),
            "scroll_to" => {
                let px = args
                    .first()
                    .ok_or_else(|| ScriptError::Runtime("scroll_to(px)".to_string()))?
                    .as_f32()?;
                scroll.scroll_to(px);
                self.bump_reactive_state();
                Ok(ScriptValue::Null)
            }
            _ => Err(ScriptError::Runtime(format!("unknown scroll.{name}()"))),
        }
    }

    fn eval_text_state_method(
        &self,
        idx: usize,
        name: &str,
        args: &[ScriptValue],
    ) -> Result<ScriptValue, ScriptError> {
        let state = self
            .store
            .borrow()
            .text_states
            .get(idx)
            .copied()
            .ok_or_else(|| ScriptError::Runtime("invalid text state handle".to_string()))?;
        match name {
            "text" => Ok(ScriptValue::Str(state.text())),
            "set" => {
                let next = args.first().map_or_default(ScriptValue::to_display);
                state.edit(|buf| {
                    let len = buf.len();
                    buf.replace(TextRange::new(0, len), &next);
                });
                self.bump_reactive_state();
                Ok(ScriptValue::Null)
            }
            _ => Err(ScriptError::Runtime(format!("unknown text_state.{name}()"))),
        }
    }
}

impl ScriptHost for ComposeHost {
    fn resolve_global(&mut self, name: &str) -> Option<ScriptValue> {
        match name {
            "Modifier" => Some(ScriptValue::Opaque(NS_MODIFIER)),
            "Color" => Some(ScriptValue::Opaque(NS_COLOR)),
            "Brush" => Some(ScriptValue::Opaque(NS_BRUSH)),
            "Arrangement" => Some(ScriptValue::Opaque(NS_ARRANGEMENT)),
            "Alignment" => Some(ScriptValue::Opaque(NS_ALIGNMENT)),
            "Shader" => Some(ScriptValue::Opaque(NS_SHADER)),
            _ => None,
        }
    }

    fn call(
        &mut self,
        name: &str,
        args: Vec<ScriptValue>,
        budget: &StepBudget,
    ) -> Option<Result<ScriptValue, ScriptError>> {
        if name == "Modifier" {
            return Some(Ok(self.arena.borrow_mut().push_modifier(Modifier::empty())));
        }
        if name == "TextStyle" {
            return Some(build_text_style(self, &args));
        }
        if let Some(res) = self.eval_state_or_anim_call(name, &args, budget) {
            return Some(res);
        }
        if let Some(res) = compose_builtin_widget(self, name, &args) {
            return Some(res);
        }
        self.dispatch_control_packs(name, &args)
    }

    fn method(
        &mut self,
        receiver: ScriptValue,
        name: &str,
        args: Vec<ScriptValue>,
    ) -> Result<ScriptValue, ScriptError> {
        let Some(raw) = receiver.as_opaque() else {
            return Err(ScriptError::Runtime(format!(
                "cannot call '.{name}()' on {}",
                receiver.to_display()
            )));
        };
        match raw {
            NS_MODIFIER => apply_modifier(self, Modifier::empty(), name, &args),
            NS_COLOR => eval_color_method(&mut self.arena.borrow_mut(), name, &args),
            NS_BRUSH => eval_brush_method(&mut self.arena.borrow_mut(), name, &args),
            NS_SHADER => self.eval_shader_method(name, &args),
            NS_ARRANGEMENT if name == "spaced_by" => {
                let dp = args
                    .first()
                    .ok_or_else(|| ScriptError::Runtime("Arrangement.spaced_by(dp)".to_string()))?
                    .as_f32()?;
                Ok(self
                    .arena
                    .borrow_mut()
                    .push_arrangement(LinearArrangement::SpacedBy(dp)))
            }
            _ => self.eval_tagged_method(raw, name, &args),
        }
    }

    fn field(&mut self, receiver: ScriptValue, name: &str) -> Result<ScriptValue, ScriptError> {
        let Some(raw) = receiver.as_opaque() else {
            return Err(ScriptError::Runtime(format!(
                "cannot read '.{name}' on {}",
                receiver.to_display()
            )));
        };
        match raw {
            NS_COLOR => {
                let color = named_color(name)?;
                Ok(self.arena.borrow_mut().push_color(color))
            }
            NS_ARRANGEMENT => {
                let arr = resolve_arrangement(name)?;
                Ok(self.arena.borrow_mut().push_arrangement(arr))
            }
            NS_ALIGNMENT => {
                let align = resolve_alignment(name)?;
                Ok(self.arena.borrow_mut().push_alignment(align))
            }
            _ if (raw & TAG_MASK) == TAG_STATE && name == "value" => self
                .store
                .borrow()
                .states
                .get(tag_index(raw))
                .cloned()
                .ok_or_else(|| ScriptError::Runtime("invalid state handle".to_string())),
            _ => Err(ScriptError::Runtime(format!("unknown field '.{name}'"))),
        }
    }
}

fn resolve_arrangement(name: &str) -> Result<LinearArrangement, ScriptError> {
    match name {
        "start" => Ok(LinearArrangement::Start),
        "end" => Ok(LinearArrangement::End),
        "center" => Ok(LinearArrangement::Center),
        "space_between" => Ok(LinearArrangement::SpaceBetween),
        "space_around" => Ok(LinearArrangement::SpaceAround),
        "space_evenly" => Ok(LinearArrangement::SpaceEvenly),
        _ => Err(ScriptError::Runtime(format!("unknown Arrangement.{name}"))),
    }
}

fn resolve_alignment(name: &str) -> Result<Alignment, ScriptError> {
    match name {
        "top_start" => Ok(Alignment::TOP_START),
        "top_center" | "top" => Ok(Alignment::TOP_CENTER),
        "top_end" => Ok(Alignment::TOP_END),
        "center_start" | "start" => Ok(Alignment::CENTER_START),
        "center" | "center_horizontally" | "center_vertically" => Ok(Alignment::CENTER),
        "center_end" | "end" => Ok(Alignment::CENTER_END),
        "bottom_start" => Ok(Alignment::BOTTOM_START),
        "bottom_center" | "bottom" => Ok(Alignment::BOTTOM_CENTER),
        "bottom_end" => Ok(Alignment::BOTTOM_END),
        _ => Err(ScriptError::Runtime(format!("unknown Alignment.{name}"))),
    }
}
