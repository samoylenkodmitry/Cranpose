use crate::framework_shaders::{
    RUNTIME_MODULE_IDENTITIES, RUNTIME_MODULES, runtime_module_identity, runtime_module_name,
};

#[test]
fn runtime_module_identities_match_runtime_modules() {
    assert_eq!(RUNTIME_MODULE_IDENTITIES.len(), RUNTIME_MODULES.len());
    for ((id_name, hash, len), (mod_name, wgsl)) in
        RUNTIME_MODULE_IDENTITIES.iter().zip(RUNTIME_MODULES.iter())
    {
        assert_eq!(id_name, mod_name);
        assert_eq!(*hash, crate::runtime_shader_source_hash(wgsl));
        assert_eq!(*len, wgsl.len());
        assert_eq!(runtime_module_identity(mod_name), (*hash, *len));
        assert_eq!(runtime_module_name(*hash, Some(*len)), Some(*mod_name));
        assert_eq!(runtime_module_name(*hash, None), Some(*mod_name));
    }
}
