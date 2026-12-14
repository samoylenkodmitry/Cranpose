use cranpose_foundation::text::TextFieldState;
use cranpose_text::TextStyle;
use cranpose_ui::{Alignment, LinearArrangement, Modifier, ScrollState};
use cranpose_ui_graphics::{Brush, Color, Size};
use web_time::Instant;

use super::{
    anim::{AnimSpec, AnimTrack},
    draw::ScriptDrawOp,
};
use crate::{
    error::ScriptError, lang::ScriptProgram, shader::DynamicShaderHandle, value::ScriptValue,
};

pub(crate) const NS_MODIFIER: u32 = 0xFFFF_0001;
pub(crate) const NS_COLOR: u32 = 0xFFFF_0002;
pub(crate) const NS_BRUSH: u32 = 0xFFFF_0003;
pub(crate) const NS_ARRANGEMENT: u32 = 0xFFFF_0004;
pub(crate) const NS_ALIGNMENT: u32 = 0xFFFF_0005;
pub(crate) const NS_SHADER: u32 = 0xFFFF_0006;

pub(crate) const TAG_MASK: u32 = 0xFF00_0000;
pub(crate) const IDX_MASK: u32 = 0x00FF_FFFF;
pub(crate) const TAG_STATE: u32 = 0x0100_0000;
pub(crate) const TAG_ANIM: u32 = 0x0200_0000;
pub(crate) const TAG_SCROLL: u32 = 0x0300_0000;
pub(crate) const TAG_TEXT_STATE: u32 = 0x0400_0000;
pub(crate) const TAG_MODIFIER: u32 = 0x1100_0000;
pub(crate) const TAG_COLOR: u32 = 0x1200_0000;
pub(crate) const TAG_BRUSH: u32 = 0x1300_0000;
pub(crate) const TAG_STYLE: u32 = 0x1400_0000;
pub(crate) const TAG_ARRANGEMENT: u32 = 0x1500_0000;
pub(crate) const TAG_ALIGNMENT: u32 = 0x1600_0000;
pub(crate) const TAG_SPEC: u32 = 0x1700_0000;
pub(crate) const TAG_DRAW: u32 = 0x1800_0000;
pub(crate) const TAG_SHADER: u32 = 0x1900_0000;

#[inline]
pub(crate) fn tag_id(tag: u32, idx: usize) -> ScriptValue {
    let masked = u32::try_from(idx).unwrap_or(IDX_MASK) & IDX_MASK;
    ScriptValue::Opaque(tag | masked)
}

#[inline]
pub(crate) const fn tag_index(raw: u32) -> usize {
    (raw & IDX_MASK) as usize
}

pub(crate) struct PersistentStore {
    pub(crate) revision: u64,
    pub(crate) program: Option<ScriptProgram>,
    pub(crate) last_error: Option<ScriptError>,
    start_instant: Instant,
    last_frame_instant: Instant,
    pub(crate) frame_time_s: f32,
    pub(crate) has_active_animations: bool,
    remembers: Vec<(String, ScriptValue)>,
    pub(crate) effects: Vec<(String, String)>,
    pub(crate) states: Vec<ScriptValue>,
    pub(crate) anims: Vec<AnimTrack>,
    pub(crate) color_anims: Vec<(String, [AnimTrack; 4])>,
    pub(crate) scrolls: Vec<ScrollState>,
    pub(crate) text_states: Vec<TextFieldState>,
}

impl PersistentStore {
    pub(crate) fn new() -> Self {
        let now = Instant::now();
        Self {
            revision: 0,
            program: None,
            last_error: None,
            start_instant: now,
            last_frame_instant: now,
            frame_time_s: 0.0,
            has_active_animations: false,
            remembers: Vec::new(),
            effects: Vec::new(),
            states: Vec::new(),
            anims: Vec::new(),
            color_anims: Vec::new(),
            scrolls: Vec::new(),
            text_states: Vec::new(),
        }
    }

    pub(crate) fn reset_with(&mut self, revision: u64, parsed: Result<ScriptProgram, ScriptError>) {
        self.revision = revision;
        self.remembers.clear();
        self.effects.clear();
        self.states.clear();
        self.anims.clear();
        self.color_anims.clear();
        self.scrolls.clear();
        self.text_states.clear();
        let now = Instant::now();
        self.start_instant = now;
        self.last_frame_instant = now;
        self.frame_time_s = 0.0;
        self.has_active_animations = false;
        match parsed {
            Ok(prog) => {
                self.program = Some(prog);
                self.last_error = None;
            }
            Err(err) => {
                self.program = None;
                self.last_error = Some(err);
            }
        }
    }

    pub(crate) fn advance_clock(&mut self) -> bool {
        let now = Instant::now();
        let dt_s = now
            .saturating_duration_since(self.last_frame_instant)
            .as_secs_f32()
            .clamp(0.0, 0.05);
        self.last_frame_instant = now;
        self.frame_time_s = now
            .saturating_duration_since(self.start_instant)
            .as_secs_f32();
        self.step_animations(dt_s)
    }

    pub(crate) fn step_animations(&mut self, dt_s: f32) -> bool {
        let clamped_dt = dt_s.clamp(0.0, 0.05);
        self.frame_time_s += clamped_dt;
        let mut any = false;
        for track in &mut self.anims {
            if track.step(clamped_dt) {
                any = true;
            }
        }
        for (_, channels) in &mut self.color_anims {
            for channel in channels.iter_mut() {
                if channel.step(clamped_dt) {
                    any = true;
                }
            }
        }
        self.has_active_animations = any;
        any
    }

    pub(crate) fn find_remember(&self, key: &str) -> Option<ScriptValue> {
        self.remembers
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    pub(crate) fn put_remember(&mut self, key: String, value: ScriptValue) {
        if let Some((_, slot)) = self.remembers.iter_mut().find(|(k, _)| k == &key) {
            *slot = value;
        } else {
            self.remembers.push((key, value));
        }
    }
}

#[derive(Default)]
pub(crate) struct FrameArena {
    modifiers: Vec<Modifier>,
    colors: Vec<Color>,
    brushes: Vec<Brush>,
    styles: Vec<TextStyle>,
    arrangements: Vec<LinearArrangement>,
    alignments: Vec<Alignment>,
    specs: Vec<AnimSpec>,
    shaders: Vec<DynamicShaderHandle>,
    pub(crate) draw_ops: Vec<ScriptDrawOp>,
    pub(crate) draw_size: Size,
    pub(crate) key_prefix: Vec<String>,
    slot_seq: u32,
    node_seq: u64,
    pub(crate) first_error: Option<ScriptError>,
}

impl FrameArena {
    pub(crate) fn for_draw(draw_size: Size, colors: Vec<Color>, brushes: Vec<Brush>) -> Self {
        Self {
            colors,
            brushes,
            draw_size,
            ..Self::default()
        }
    }

    pub(crate) fn colors_snapshot(&self) -> Vec<Color> {
        self.colors.clone()
    }

    pub(crate) fn brushes_snapshot(&self) -> Vec<Brush> {
        self.brushes.clone()
    }

    pub(crate) fn next_auto_key(&mut self, kind: &str) -> String {
        self.slot_seq = self.slot_seq.wrapping_add(1);
        if self.key_prefix.is_empty() {
            format!("{kind}#{}", self.slot_seq)
        } else {
            format!("{}/{kind}#{}", self.key_prefix.join("/"), self.slot_seq)
        }
    }

    pub(crate) fn scoped_key(&self, raw: &str) -> String {
        if self.key_prefix.is_empty() {
            raw.to_string()
        } else {
            format!("{}/{raw}", self.key_prefix.join("/"))
        }
    }

    pub(crate) fn next_node_key(&mut self) -> u64 {
        self.node_seq = self.node_seq.wrapping_add(1);
        let mut hash = 0xCBF2_9CE4_8422_2325_u64 ^ self.node_seq;
        for seg in &self.key_prefix {
            for &byte in seg.as_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01B3);
            }
        }
        hash
    }

    pub(crate) fn push_modifier(&mut self, m: Modifier) -> ScriptValue {
        let idx = self.modifiers.len();
        self.modifiers.push(m);
        tag_id(TAG_MODIFIER, idx)
    }

    pub(crate) fn push_color(&mut self, c: Color) -> ScriptValue {
        let idx = self.colors.len();
        self.colors.push(c);
        tag_id(TAG_COLOR, idx)
    }

    pub(crate) fn push_brush(&mut self, b: Brush) -> ScriptValue {
        let idx = self.brushes.len();
        self.brushes.push(b);
        tag_id(TAG_BRUSH, idx)
    }

    pub(crate) fn push_style(&mut self, s: TextStyle) -> ScriptValue {
        let idx = self.styles.len();
        self.styles.push(s);
        tag_id(TAG_STYLE, idx)
    }

    pub(crate) fn push_arrangement(&mut self, a: LinearArrangement) -> ScriptValue {
        let idx = self.arrangements.len();
        self.arrangements.push(a);
        tag_id(TAG_ARRANGEMENT, idx)
    }

    pub(crate) fn push_alignment(&mut self, a: Alignment) -> ScriptValue {
        let idx = self.alignments.len();
        self.alignments.push(a);
        tag_id(TAG_ALIGNMENT, idx)
    }

    pub(crate) fn push_spec(&mut self, s: AnimSpec) -> ScriptValue {
        let idx = self.specs.len();
        self.specs.push(s);
        tag_id(TAG_SPEC, idx)
    }

    pub(crate) fn push_shader(&mut self, handle: DynamicShaderHandle) -> ScriptValue {
        let idx = self.shaders.len();
        self.shaders.push(handle);
        tag_id(TAG_SHADER, idx)
    }

    pub(crate) fn modifier(&self, v: &ScriptValue) -> Option<Modifier> {
        let id = v.as_opaque()?;
        ((id & TAG_MASK) == TAG_MODIFIER)
            .then(|| self.modifiers.get(tag_index(id)).cloned())
            .flatten()
    }

    pub(crate) fn color(&self, v: &ScriptValue) -> Option<Color> {
        let id = v.as_opaque()?;
        ((id & TAG_MASK) == TAG_COLOR)
            .then(|| self.colors.get(tag_index(id)).copied())
            .flatten()
    }

    pub(crate) fn brush(&self, v: &ScriptValue) -> Option<Brush> {
        let id = v.as_opaque()?;
        if (id & TAG_MASK) == TAG_BRUSH {
            self.brushes.get(tag_index(id)).cloned()
        } else if (id & TAG_MASK) == TAG_COLOR {
            self.colors.get(tag_index(id)).copied().map(Brush::solid)
        } else {
            None
        }
    }

    pub(crate) fn style(&self, v: &ScriptValue) -> Option<TextStyle> {
        let id = v.as_opaque()?;
        ((id & TAG_MASK) == TAG_STYLE)
            .then(|| self.styles.get(tag_index(id)).cloned())
            .flatten()
    }

    pub(crate) fn arrangement(&self, v: &ScriptValue) -> Option<LinearArrangement> {
        let id = v.as_opaque()?;
        ((id & TAG_MASK) == TAG_ARRANGEMENT)
            .then(|| self.arrangements.get(tag_index(id)).copied())
            .flatten()
    }

    pub(crate) fn alignment(&self, v: &ScriptValue) -> Option<Alignment> {
        let id = v.as_opaque()?;
        ((id & TAG_MASK) == TAG_ALIGNMENT)
            .then(|| self.alignments.get(tag_index(id)).copied())
            .flatten()
    }

    pub(crate) fn spec(&self, v: &ScriptValue) -> Option<AnimSpec> {
        let id = v.as_opaque()?;
        ((id & TAG_MASK) == TAG_SPEC)
            .then(|| self.specs.get(tag_index(id)).copied())
            .flatten()
    }

    pub(crate) fn shader(&self, v: &ScriptValue) -> Option<DynamicShaderHandle> {
        let id = v.as_opaque()?;
        ((id & TAG_MASK) == TAG_SHADER)
            .then(|| self.shaders.get(tag_index(id)).copied())
            .flatten()
    }

    pub(crate) fn color_list(&self, v: &ScriptValue) -> Result<Vec<Color>, ScriptError> {
        let ScriptValue::List(items) = v else {
            return Err(ScriptError::Runtime(
                "expected list of Color values".to_string(),
            ));
        };
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let color = self
                .color(item)
                .ok_or_else(|| ScriptError::Runtime("list entry is not a Color".to_string()))?;
            out.push(color);
        }
        if out.is_empty() {
            return Err(ScriptError::Runtime(
                "gradient color list cannot be empty".to_string(),
            ));
        }
        Ok(out)
    }

    pub(crate) fn record_error(&mut self, err: ScriptError) {
        if self.first_error.is_none() {
            self.first_error = Some(err);
        }
    }
}
