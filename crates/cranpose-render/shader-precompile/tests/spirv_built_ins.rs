//! What the drivers of shipped devices need from the words of packed SPIR-V.

use std::{collections::BTreeMap, path::PathBuf};

use cranpose_shader_precompile::{
    CompiledModule, PrecompileTarget, RuntimeShaderBundle, ShaderModuleBundle,
};

const OP_VARIABLE: u32 = 59;
const OP_DECORATE: u32 = 71;
const STORAGE_CLASS_INPUT: u32 = 1;
const DECORATION_BUILT_IN: u32 = 11;

// Two entry points of each stage, each with the built-ins of the other one.
const TWO_PROGRAMS_WGSL: &str = "
struct Varying { @builtin(position) clip: vec4<f32>, @location(0) shade: f32 }
@vertex fn left_vs(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Varying {
    return Varying(vec4<f32>(f32(v), f32(i), 0.0, 1.0), 0.5);
}
@vertex fn right_vs(@builtin(instance_index) i: u32, @builtin(vertex_index) v: u32) -> Varying {
    return Varying(vec4<f32>(f32(i), f32(v), 0.0, 1.0), 0.25);
}
@fragment fn left_fs(in: Varying, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return vec4<f32>(in.clip.x, in.shade, f32(front), 1.0);
}
@fragment fn right_fs(@builtin(position) clip: vec4<f32>, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return vec4<f32>(clip.y, f32(front), 0.0, 1.0);
}
@group(0) @binding(0) var<storage, read_write> cells: array<u32>;
@compute @workgroup_size(1) fn fill_cs(@builtin(global_invocation_id) id: vec3<u32>) {
    cells[id.x] = id.x;
}
@compute @workgroup_size(1) fn clear_cs(@builtin(global_invocation_id) id: vec3<u32>) {
    cells[id.y] = 0u;
}
";

fn output_folder(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("spirv_built_ins_{name}_{}", std::process::id()))
}

fn words(module: &CompiledModule) -> Vec<u32> {
    let spirv = module.spirv.as_deref().expect("a module carries SPIR-V");
    let (words, rest) = spirv.as_chunks::<4>();
    assert!(rest.is_empty(), "`{}` ends inside a word", module.name);
    words.iter().map(|&word| u32::from_le_bytes(word)).collect()
}

// How many input variables of the module in `words` carry each built-in.
fn input_built_ins(words: &[u32]) -> BTreeMap<u32, usize> {
    let mut inputs = Vec::new();
    let mut built_ins = Vec::new();
    let mut rest = &words[5..];
    while let [head, ..] = rest {
        let (instruction, tail) = rest.split_at((head >> 16) as usize);
        match (head & 0xffff, &instruction[1..]) {
            (OP_VARIABLE, [_, id, STORAGE_CLASS_INPUT, ..]) => inputs.push(*id),
            (OP_DECORATE, [id, DECORATION_BUILT_IN, built_in]) => built_ins.push((*id, *built_in)),
            _ => {}
        }
        rest = tail;
    }
    let mut counts = BTreeMap::new();
    for (id, built_in) in built_ins {
        if inputs.contains(&id) {
            *counts.entry(built_in).or_default() += 1;
        }
    }
    counts
}

// The driver of the Adreno 650 fails to link a stage whose module holds two
// input variables of one built-in, and the app loses its device.
fn assert_one_input_for_each_built_in(name: &str, words: &[u32]) {
    let doubled: Vec<u32> = input_built_ins(words)
        .into_iter()
        .filter_map(|(built_in, count)| (count > 1).then_some(built_in))
        .collect();
    assert!(
        doubled.is_empty(),
        "`{name}` holds several input variables of the built-ins {doubled:?}"
    );
}

#[test]
fn a_packed_module_holds_one_input_variable_for_each_built_in() {
    let out = output_folder("modules");
    let mut bundle =
        ShaderModuleBundle::new("built_ins").with_target(PrecompileTarget::VulkanSpirV);
    bundle.add_framework_fixed_core_shaders();
    bundle.add("TWO_PROGRAMS", TWO_PROGRAMS_WGSL);
    let modules = bundle
        .compile_in_memory(&out)
        .expect("the modules compile to SPIR-V");
    drop(std::fs::remove_dir_all(&out));

    for module in &modules {
        assert_one_input_for_each_built_in(&module.name, &words(module));
    }
    let own = modules.last().expect("the module of the test");
    assert_eq!(
        input_built_ins(&words(own)).len(),
        5,
        "the entry points of the test read five built-ins"
    );
}

#[test]
fn a_packed_effect_holds_one_input_variable_for_each_built_in() {
    let out = output_folder("effects");
    let mut bundle =
        RuntimeShaderBundle::new("built_ins").with_target(PrecompileTarget::VulkanSpirV);
    bundle.add_framework_runtime_shaders();
    bundle.add("glass", cranpose_ui_graphics::LIQUID_GLASS_WGSL);
    let effects = bundle
        .compile_in_memory_bundle(&out)
        .expect("the effects compile to SPIR-V");
    drop(std::fs::remove_dir_all(&out));

    for (name, _, _, effect) in &effects.variants {
        if let Some(spirv) = &effect.spirv {
            assert_one_input_for_each_built_in(name, &spirv.to_words());
        }
    }
}
