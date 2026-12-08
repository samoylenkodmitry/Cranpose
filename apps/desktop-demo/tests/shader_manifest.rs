// Integration test verifying the opt-in build.rs shader manifest enumerates
// every WGSL asset and inline RuntimeShader module in `apps/desktop-demo`.

use std::{collections::BTreeSet, path::Path};

use desktop_app::{DemoShaderKind, DEMO_SHADER_MANIFEST};

#[test]
fn shader_manifest_covers_wgsl_files_and_inline_modules() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut seen = BTreeSet::new();
    let mut wgsl_count = 0usize;
    let mut inline_count = 0usize;

    for entry in DEMO_SHADER_MANIFEST {
        assert!(
            seen.insert(entry.path),
            "duplicate shader manifest entry: {}",
            entry.path
        );
        let full = manifest_dir.join(entry.path);
        assert!(
            full.is_file(),
            "missing shader manifest file: {}",
            full.display()
        );
        match entry.kind {
            DemoShaderKind::WgslFile => {
                assert!(entry.path.ends_with(".wgsl"));
                wgsl_count += 1;
            }
            DemoShaderKind::InlineRuntimeShader => {
                assert!(entry.path.ends_with(".rs"));
                inline_count += 1;
            }
        }
    }

    assert_eq!(wgsl_count, 29, "expected all 29 demo .wgsl files");
    assert_eq!(
        inline_count, 12,
        "expected all 12 inline RuntimeShader app modules"
    );
}
