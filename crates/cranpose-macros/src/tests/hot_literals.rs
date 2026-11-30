use super::wrap;
use quote::quote;
use syn::{Block, ItemFn};

fn wrap_body(source: &str) -> String {
    let path = quote!(::cranpose);
    let mut block: Block = syn::parse_str(source).expect("a valid block");
    wrap(&path, &mut block);
    quote!(#block).to_string()
}

#[test]
fn a_supported_literal_gets_a_source_position_key() {
    let tokens = wrap_body(r#"{ Text("Hello"); }"#);
    assert!(tokens.contains("hot_patch :: literal"), "got: {tokens}");
    assert!(tokens.contains("concat ! (file ! ()"), "got: {tokens}");
    assert!(tokens.contains("stringify ! (\"Hello\")"), "got: {tokens}");
}

#[test]
fn byte_and_c_string_literals_stay_unwrapped() {
    let tokens = wrap_body(r#"{ let a = b"raw"; let b = c"wide"; }"#);
    assert!(!tokens.contains("hot_patch"), "got: {tokens}");
}

#[test]
fn release_expansion_has_no_hot_patch_call() {
    let mut func: ItemFn = syn::parse2(quote! {
        fn Counter() {
            let label = "Count";
        }
    })
    .expect("a valid function");
    crate::wrap_hot_literals(&mut func, Some(quote!(::cranpose)));
    let output = quote!(#func).to_string();
    if cfg!(feature = "hot-reload") {
        assert!(output.contains("hot_patch"), "got: {output}");
    } else {
        assert!(!output.contains("hot_patch"), "got: {output}");
        assert!(
            output.contains("\"Count\""),
            "release literal changed: {output}"
        );
    }
}
