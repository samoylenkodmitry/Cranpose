//! Programs that draw several looks of one shader.
//!
//! Only a shader whose overrides are folds has such programs, so
//! [`RuntimeShader::set_specialization_exact`] links the code here: a page
//! without such a shader does not carry it.

use std::sync::OnceLock;

use crate::RuntimeShader;

type Share = fn(&[LookProgram], ProgramCode) -> Vec<RuntimeShader>;

static SHARE: OnceLock<Share> = OnceLock::new();

// A frame that comes during a build waits for it. So a shared program holds a
// twentieth more code at most than the largest program of the looks that wait,
// which links in the same time.
const SHARED_GROWTH: usize = 20;

/// How much code the program of a shader holds. `None` where nobody wrote it
/// ahead.
pub type ProgramCode = fn(&RuntimeShader) -> Option<usize>;

/// The program that draws `shader`, with the size of its code.
#[derive(Clone)]
pub struct LookProgram {
    /// The shader, with the overrides that the program folds.
    pub shader: RuntimeShader,
    /// How much code the program holds.
    pub code: usize,
}

/// The programs that each draw two of `looks` or more. They keep the features of
/// their looks and hold little more code than the largest of `looks`. None
/// before a shader declared its specialization exact.
pub fn shared_programs(looks: &[LookProgram], code: ProgramCode) -> Vec<RuntimeShader> {
    SHARE
        .get()
        .map_or_else(Vec::new, |share| share(looks, code))
}

pub(crate) fn enable_shared_programs() {
    SHARE.get_or_init(|| share);
}

// Each look, the largest first, joins the first program of its text that has
// room for it.
fn share(looks: &[LookProgram], code: ProgramCode) -> Vec<RuntimeShader> {
    let mut alone: Vec<_> = looks.iter().collect();
    let largest = |looks: &[&LookProgram]| (0..looks.len()).max_by_key(|&at| looks[at].code);
    let most = largest(&alone).map_or(0, |at| alone[at].code + alone[at].code / SHARED_GROWTH);
    let mut programs: Vec<(RuntimeShader, usize)> = Vec::new();
    while let Some(at) = largest(&alone) {
        let look = &alone.swap_remove(at).shader;
        let joined = programs.iter_mut().find_map(|program| {
            let joined = with_features_of(&program.0, look)?;
            (code(&joined)? <= most).then_some((program, joined))
        });
        match joined {
            Some((program, joined)) => *program = (joined, program.1 + 1),
            None => programs.push((look.clone(), 1)),
        }
    }
    programs.retain(|program| program.1 > 1);
    programs.into_iter().map(|program| program.0).collect()
}

// `program` without the folds that `look` does not have.
fn with_features_of(program: &RuntimeShader, look: &RuntimeShader) -> Option<RuntimeShader> {
    if look.source_hash() != program.source_hash() {
        return None;
    }
    let mut joined = program.clone();
    for &(name, value) in program.overrides() {
        let mut held = look.overrides().iter();
        if !held.any(|held| held.0 == name && held.1.to_bits() == value.to_bits()) {
            joined.clear_override(name);
        }
    }
    Some(joined)
}
