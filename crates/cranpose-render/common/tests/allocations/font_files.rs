// What a font file costs the process that draws with it.

use std::{fs, path::Path};

use cranpose_render_common::font_source::FontRegistry;
use cranpose_ui::text::{FontFamily, FontFile};
use stats_alloc::Region;

use crate::GLOBAL;

const FONT: &[u8] = include_bytes!("../../assets/NotoSansMerged.ttf");

pub(crate) fn a_font_that_the_app_may_not_write_stays_in_its_file() {
    let folder =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/test-output/font-files");
    let path = folder.join("System.ttf");
    fs::create_dir_all(&folder).expect("the test's folder");
    if path.exists() {
        fs::remove_file(&path).expect("the file of an earlier run goes");
    }
    fs::write(&path, FONT).expect("the font file");
    let mut permissions = fs::metadata(&path).expect("the file").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).expect("the file takes its mode");
    if fs::File::options().write(true).open(&path).is_ok() {
        // The superuser may write every file.
        return;
    }
    let family = FontFamily::file_backed(vec![FontFile::new(path.to_string_lossy().into_owned())])
        .expect("a family of one file");

    let region = Region::new(GLOBAL);
    let mut registry = FontRegistry::new();
    registry
        .register_family(&family)
        .expect("the family registers");
    let drawn = registry.faces()[0].glyph('ж').is_some();
    let allocated = region.change().bytes_allocated;

    assert!(drawn, "the font draws Cyrillic");
    assert!(
        allocated < FONT.len() / 8,
        "{allocated} bytes allocated for a font file of {}",
        FONT.len()
    );
}
