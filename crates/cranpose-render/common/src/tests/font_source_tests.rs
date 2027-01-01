use std::io::Cursor;

use cranpose_text::{FontFamilyKey, FontFamilyResolver, FontRequest};

use super::*;
use crate::font_file::FontContents;

const REGULAR: &[u8] = include_bytes!("../../assets/NotoSansMerged.ttf");
const BOLD: &[u8] = include_bytes!("../../assets/NotoSansBold.ttf");

fn request(family: &FontFamily, weight: FontWeight) -> FontRequest<'_> {
    FontRequest {
        family,
        weight,
        style: FontStyle::Normal,
    }
}

// What text lays out with: the registry's faces, then `fallbacks`.
fn fonts_of(registry: FontRegistry, fallbacks: &[&'static [u8]]) -> FontFamilyResolver {
    FontFamilyResolver::new(registry.into_typefaces(fallbacks))
}

fn has_registered(fonts: &FontFamilyResolver, family: &FontFamily) -> bool {
    let key = FontFamilyKey::of(family);
    fonts
        .typefaces()
        .iter()
        .any(|face| face.registered_family() == Some(key))
}

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/test-output/cranpose-font-source")
            .join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch directory");
        Self(path)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).expect("scratch font file");
        path
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn register_family_picks_the_face_matching_the_requested_weight() {
    let dir = ScratchDir::new("weights");
    let regular = dir.write("Test-Regular.ttf", REGULAR);
    let bold = dir.write("Test-Bold.ttf", BOLD);
    let family = FontFamily::file_backed(vec![
        FontFile::new(regular.to_string_lossy().into_owned()),
        FontFile::new(bold.to_string_lossy().into_owned()).with_weight(FontWeight::BOLD),
    ])
    .expect("file-backed family");

    let mut registry = FontRegistry::new();
    registry.register_family(&family).expect("family loads");
    let fonts = fonts_of(registry, &[]);

    let resolved_regular = fonts
        .resolve(request(&family, FontWeight::NORMAL))
        .expect("regular face");
    let resolved_bold = fonts
        .resolve(request(&family, FontWeight::BOLD))
        .expect("bold face");

    assert_eq!(resolved_regular.weight(), FontWeight::NORMAL);
    assert_eq!(resolved_bold.weight(), FontWeight::BOLD);
    assert_ne!(
        resolved_regular.content_hash(),
        resolved_bold.content_hash(),
        "distinct faces must key the glyph atlas distinctly"
    );
}

#[test]
fn register_family_honours_a_declared_weight_over_the_face_header() {
    let dir = ScratchDir::new("declared");
    let path = dir.write("Test-Regular.ttf", REGULAR);
    let family = FontFamily::file_backed(vec![
        FontFile::new(path.to_string_lossy().into_owned()).with_weight(FontWeight::MEDIUM),
    ])
    .expect("file-backed family");

    let mut registry = FontRegistry::new();
    registry.register_family(&family).expect("family loads");
    let fonts = fonts_of(registry, &[]);

    let resolved = fonts
        .resolve(request(&family, FontWeight::MEDIUM))
        .expect("declared face");
    assert_eq!(resolved.weight(), FontWeight::MEDIUM);
}

#[test]
fn register_family_reports_a_missing_file_without_panicking() {
    let dir = ScratchDir::new("missing");
    let family = FontFamily::file_backed(vec![FontFile::new(
        dir.path().join("Absent.ttf").to_string_lossy().into_owned(),
    )])
    .expect("file-backed family");

    let mut registry = FontRegistry::new();
    let error = registry
        .register_family(&family)
        .expect_err("a missing file cannot register");
    assert!(matches!(error, FontLoadError::Read { .. }), "{error}");
    assert!(registry.is_empty());
}

#[test]
fn register_family_reports_a_corrupt_file_without_panicking() {
    let dir = ScratchDir::new("corrupt");
    let path = dir.write("Corrupt.ttf", b"this is not a font");
    let family = FontFamily::file_backed(vec![FontFile::new(path.to_string_lossy().into_owned())])
        .expect("file-backed family");

    let mut registry = FontRegistry::new();
    let error = registry
        .register_family(&family)
        .expect_err("a corrupt file cannot register");
    assert!(matches!(error, FontLoadError::Parse { .. }), "{error}");
    assert!(registry.is_empty());
}

#[test]
fn a_family_that_failed_to_load_falls_back_to_another_app_face() {
    let dir = ScratchDir::new("fallback");
    let family = FontFamily::file_backed(vec![FontFile::new(
        dir.path().join("Absent.ttf").to_string_lossy().into_owned(),
    )])
    .expect("file-backed family");

    let mut registry = FontRegistry::new();
    let _ = registry.register_family(&family);
    let fonts = fonts_of(registry, &[REGULAR]);

    let resolved = fonts
        .resolve(request(&family, FontWeight::NORMAL))
        .expect("fallback face");
    assert_eq!(
        resolved.content_hash(),
        fonts
            .typefaces()
            .first()
            .expect("default face")
            .content_hash()
    );
}

#[test]
fn a_partly_loadable_family_keeps_the_faces_that_did_load() {
    let dir = ScratchDir::new("partial");
    let regular = dir.write("Test-Regular.ttf", REGULAR);
    let family = FontFamily::file_backed(vec![
        FontFile::new(regular.to_string_lossy().into_owned()),
        FontFile::new(dir.path().join("Absent.ttf").to_string_lossy().into_owned())
            .with_weight(FontWeight::BOLD),
    ])
    .expect("file-backed family");

    let mut registry = FontRegistry::new();
    registry
        .register_family(&family)
        .expect("one readable face is enough");
    assert_eq!(registry.faces().len(), 1);
}

#[test]
fn register_face_reader_accepts_a_font_that_is_not_a_file() {
    let family = FontFamily::named("Bundled");
    let mut registry = FontRegistry::new();
    registry
        .register_face_reader(
            &family,
            FontWeight::NORMAL,
            FontStyle::Normal,
            &mut Cursor::new(REGULAR.to_vec()),
        )
        .expect("streamed face loads");

    let fonts = fonts_of(registry, &[]);
    let resolved = fonts
        .resolve(request(&family, FontWeight::NORMAL))
        .expect("streamed face");
    assert_eq!(resolved.registered_family(), {
        let mut expected = FontRegistry::new();
        expected
            .register_face_bytes(
                &family,
                FontWeight::NORMAL,
                FontStyle::Normal,
                REGULAR.to_vec(),
            )
            .expect("face loads");
        expected.faces()[0].registered_family()
    });
}

#[test]
fn an_empty_registry_leaves_the_embedded_face_to_the_launcher() {
    let fonts = fonts_of(FontRegistry::new(), &[]);
    assert!(
        fonts.typefaces().is_empty(),
        "a registry must not reference the embedded face, or no binary can drop it"
    );
    assert!(
        fonts
            .resolve(request(&FontFamily::Default, FontWeight::NORMAL))
            .is_none()
    );
}

#[test]
fn system_sans_resolves_the_apple_variable_face() {
    let directory = ScratchDir::new("apple-system-sans");
    let core = directory.path().join("Core");
    std::fs::create_dir(&core).expect("Core directory");
    let path = core.join("SFUI.ttf");
    std::fs::write(&path, []).expect("system font");
    for weight in [FontWeight::NORMAL, FontWeight::MEDIUM, FontWeight::BOLD] {
        assert_eq!(
            system_font_file(directory.path(), &FontFamily::SansSerif, weight),
            Some(path.clone())
        );
    }
    assert_eq!(
        system_font_file(directory.path(), &FontFamily::Serif, FontWeight::NORMAL),
        None
    );
}

#[test]
fn system_font_file_prefers_a_weight_specific_static_face() {
    let dir = ScratchDir::new("system-static");
    dir.write("Roboto-Regular.ttf", REGULAR);
    let medium = dir.write("Roboto-Medium.ttf", BOLD);

    assert_eq!(
        system_font_file(dir.path(), &FontFamily::SansSerif, FontWeight::MEDIUM),
        Some(medium)
    );
}

#[test]
fn system_font_file_falls_back_to_the_regular_face_for_other_weights() {
    let dir = ScratchDir::new("system-regular");
    let regular = dir.write("Roboto-Regular.ttf", REGULAR);

    assert_eq!(
        system_font_file(dir.path(), &FontFamily::SansSerif, FontWeight::MEDIUM),
        Some(regular)
    );
}

#[test]
fn system_font_file_reports_nothing_when_the_directory_is_empty() {
    let dir = ScratchDir::new("system-empty");
    assert_eq!(
        system_font_file(dir.path(), &FontFamily::SansSerif, FontWeight::NORMAL),
        None
    );
    assert_eq!(
        system_font_file(dir.path(), &FontFamily::named("Roboto"), FontWeight::NORMAL),
        None
    );
}

#[test]
fn register_system_family_binds_the_generic_alias_to_the_platform_face() {
    let dir = ScratchDir::new("system-family");
    dir.write("Roboto-Regular.ttf", REGULAR);
    dir.write("Roboto-Bold.ttf", BOLD);

    let mut registry = FontRegistry::new();
    registry
        .register_system_family(
            dir.path(),
            &FontFamily::SansSerif,
            DEFAULT_SYSTEM_FAMILY_WEIGHTS,
        )
        .expect("system family loads");
    let fonts = fonts_of(registry, &[]);

    assert!(has_registered(&fonts, &FontFamily::SansSerif));
    let bold = fonts
        .resolve(request(&FontFamily::SansSerif, FontWeight::BOLD))
        .expect("bold system face");
    assert_eq!(bold.weight(), FontWeight::BOLD);
    assert_eq!(bold.registered_family(), {
        fonts
            .resolve(request(&FontFamily::SansSerif, FontWeight::NORMAL))
            .expect("regular system face")
            .registered_family()
    });
}

#[test]
fn register_system_family_reports_an_absent_font_directory() {
    let mut registry = FontRegistry::new();
    let error = registry
        .register_system_family(
            Path::new("/definitely/not/a/font/directory"),
            &FontFamily::SansSerif,
            DEFAULT_SYSTEM_FAMILY_WEIGHTS,
        )
        .expect_err("an absent directory cannot register");
    assert!(
        matches!(error, FontLoadError::NoSystemFontFile { .. }),
        "{error}"
    );
    assert!(registry.is_empty());
}

#[test]
fn a_system_weight_the_font_config_does_not_declare_resolves_to_the_declared_one() {
    for (requested, expected) in [(450u16, 400u16), (550, 500), (401, 400), (599, 500)] {
        assert_eq!(
            system_declared_weight(&FontFamily::SansSerif, FontWeight(requested)),
            FontWeight(expected),
            "sans-serif {requested}"
        );
    }
    for weight in DECLARED_HUNDREDS {
        assert_eq!(
            system_declared_weight(&FontFamily::SansSerif, FontWeight(*weight)),
            FontWeight(*weight)
        );
    }
    assert_eq!(
        system_declared_weight(&FontFamily::SansSerif, FontWeight(50)),
        FontWeight(100)
    );
    assert_eq!(
        system_declared_weight(&FontFamily::SansSerif, FontWeight(1000)),
        FontWeight(900)
    );
}

#[test]
fn a_sparse_system_family_resolves_by_distance_and_keeps_the_lighter_face_on_a_tie() {
    for (requested, expected) in [(500u16, 400u16), (550, 400), (600, 700), (650, 700)] {
        assert_eq!(
            system_declared_weight(&FontFamily::Serif, FontWeight(requested)),
            FontWeight(expected),
            "serif {requested}"
        );
    }
    assert_eq!(
        closest_declared_weight(&[300, 500], FontWeight(400)),
        Some(FontWeight(300))
    );
    assert_eq!(
        closest_declared_weight(&[500, 300], FontWeight(400)),
        Some(FontWeight(500)),
        "declaration order, not magnitude, is what breaks the tie"
    );
}

#[test]
fn a_family_with_no_system_files_keeps_the_weight_it_was_given() {
    assert_eq!(
        system_declared_weight(&FontFamily::named("Roboto"), FontWeight(450)),
        FontWeight(450)
    );
}

#[test]
fn explicit_system_axes_reject_invalid_registration_without_poisoning_retry() {
    let dir = ScratchDir::new("system-explicit-axes");
    dir.write("Roboto-Regular.ttf", REGULAR);
    let mut registry = FontRegistry::new();
    assert!(matches!(
        registry.register_system_face_with_variations(
            dir.path(),
            &FontFamily::SansSerif,
            FontWeight::NORMAL,
            FontStyle::Normal,
            &[(*b"opsz", 17.0)],
        ),
        Err(FontLoadError::Parse {
            source: TypefaceError::InvalidVariation { .. },
            ..
        })
    ));
    assert!(registry.is_empty());
    registry
        .register_system_face_with_variations(
            dir.path(),
            &FontFamily::SansSerif,
            FontWeight::NORMAL,
            FontStyle::Normal,
            &[],
        )
        .unwrap();
    assert_eq!(registry.faces().len(), 1);
}

#[test]
fn explicit_byte_axes_reject_unknown_axis_without_registering() {
    let mut registry = FontRegistry::new();
    assert!(
        registry
            .register_face_bytes_with_variations(
                &FontFamily::SansSerif,
                FontWeight::NORMAL,
                FontStyle::Normal,
                REGULAR,
                &[(*b"opsz", 17.0)],
            )
            .is_err()
    );
    assert!(registry.is_empty());
    registry
        .register_face_bytes_with_variations(
            &FontFamily::SansSerif,
            FontWeight::NORMAL,
            FontStyle::Normal,
            REGULAR,
            &[],
        )
        .unwrap();
    assert_eq!(registry.faces().len(), 1);
}

#[test]
fn register_system_face_registers_the_declared_weight_not_the_requested_one() {
    let dir = ScratchDir::new("system-undeclared-weight");
    dir.write("Roboto-Regular.ttf", REGULAR);

    let mut registry = FontRegistry::new();
    registry
        .register_system_face(
            dir.path(),
            &FontFamily::SansSerif,
            FontWeight(450),
            FontStyle::Normal,
        )
        .expect("system face loads");
    let fonts = fonts_of(registry, &[]);

    let resolved = fonts
        .resolve(request(&FontFamily::SansSerif, FontWeight(450)))
        .expect("a face for the off-grid request");
    assert_eq!(
        resolved.weight(),
        FontWeight::NORMAL,
        "450 must land on the 400 entry Android's matcher returns"
    );

    let mut declared = FontRegistry::new();
    declared
        .register_system_face(
            dir.path(),
            &FontFamily::SansSerif,
            FontWeight::NORMAL,
            FontStyle::Normal,
        )
        .expect("system face loads");
    let declared = fonts_of(declared, &[]);
    assert_eq!(
        resolved.content_hash(),
        declared
            .resolve(request(&FontFamily::SansSerif, FontWeight::NORMAL))
            .expect("the 400 face")
            .content_hash(),
        "the off-grid request must produce the very same face, glyph masks included"
    );
}

#[test]
fn system_requests_that_resolve_alike_register_one_face() {
    let dir = ScratchDir::new("system-dedupe");
    dir.write("Roboto-Regular.ttf", REGULAR);

    let mut registry = FontRegistry::new();
    for weight in [400u16, 450, 499] {
        registry
            .register_system_face(
                dir.path(),
                &FontFamily::SansSerif,
                FontWeight(weight),
                FontStyle::Normal,
            )
            .expect("system face loads");
    }

    assert_eq!(
        registry.faces().len(),
        1,
        "three requests for one declared entry are one face"
    );
}

#[test]
fn an_app_registered_face_keeps_the_weight_it_declares() {
    let dir = ScratchDir::new("app-off-grid");
    let path = dir.write("Test-Regular.ttf", REGULAR);
    let family = FontFamily::file_backed(vec![
        FontFile::new(path.to_string_lossy().into_owned()).with_weight(FontWeight(450)),
    ])
    .expect("file-backed family");

    let mut registry = FontRegistry::new();
    registry.register_family(&family).expect("family loads");
    let fonts = fonts_of(registry, &[]);

    assert_eq!(
        fonts
            .resolve(request(&family, FontWeight(450)))
            .expect("app face")
            .weight(),
        FontWeight(450)
    );
}

#[test]
fn register_family_rejects_a_family_that_names_no_files() {
    let mut registry = FontRegistry::new();
    let error = registry
        .register_family(&FontFamily::named("Roboto"))
        .expect_err("a named family has nothing to read");
    assert!(matches!(error, FontLoadError::NotFileBacked), "{error}");
}

#[test]
fn loaded_typeface_families_register_their_single_file() {
    let dir = ScratchDir::new("typeface");
    let path = dir.write("Test-Regular.ttf", REGULAR);
    let family = FontFamily::loaded_typeface_path(path.to_string_lossy().into_owned());

    let mut registry = FontRegistry::new();
    registry.register_family(&family).expect("typeface loads");
    let fonts = fonts_of(registry, &[]);

    assert!(has_registered(&fonts, &family));
    assert!(
        fonts
            .resolve(request(&family, FontWeight::NORMAL))
            .is_some_and(|font| font.registered_family().is_some())
    );
}

fn contents_of(path: &Path) -> &'static [u8] {
    match font_file(path).expect("the font file reads") {
        FontContents::InMemory(bytes) | FontContents::Mapped(bytes) => bytes,
    }
}

#[test]
fn reads_of_an_unchanged_font_file_share_its_bytes() {
    let directory = ScratchDir::new("read-once");
    let path = directory.write("Face.ttf", REGULAR);
    let first = contents_of(&path);
    let again = contents_of(&path);
    assert_eq!(first, REGULAR);
    assert_eq!(
        first.as_ptr(),
        again.as_ptr(),
        "every face of one file shares its bytes"
    );
    let rewritten = directory.write("Face.ttf", BOLD);
    assert_eq!(contents_of(&rewritten), BOLD);
}

#[test]
fn a_font_file_rewritten_at_the_same_length_is_read_again() {
    let directory = ScratchDir::new("same-length");
    let path = directory.write("Face.ttf", REGULAR);
    assert_eq!(contents_of(&path), REGULAR);
    let mut changed = REGULAR.to_vec();
    changed[REGULAR.len() - 1] ^= 1;
    let read_at = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .expect("the file system says when a file changed");
    directory.write("Face.ttf", &changed);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_modified(read_at + std::time::Duration::from_secs(1)))
        .expect("the change is a second later");
    assert_eq!(contents_of(&path), changed);
}

// A font package update puts a new file in the place of the old one.
#[cfg(unix)]
#[test]
fn a_system_font_replaced_while_it_is_in_use_draws_old_text_as_before() {
    use std::os::unix::fs::PermissionsExt;

    let directory = ScratchDir::new("replaced");
    let write_protected = |name, bytes| {
        let path = directory.write(name, bytes);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444))
            .expect("the file takes its mode");
        path
    };
    let advances = |face: &Typeface| {
        "Hamburgefons"
            .chars()
            .map(|ch| {
                face.glyph(ch)
                    .map(|glyph| face.advance(glyph))
                    .expect("the font has Latin letters")
            })
            .collect::<Vec<_>>()
    };
    let drawn = |path: &Path| {
        Typeface::from_bytes(font_file(path).expect("the font file reads")).expect("a font")
    };
    let [regular, bold] =
        [REGULAR, BOLD].map(|bytes| advances(&Typeface::from_bytes(bytes).expect("a font")));

    let path = write_protected("Face.ttf", REGULAR);
    let old = drawn(&path);
    assert_eq!(advances(&old), regular);
    let update = write_protected("Update.ttf", BOLD);
    std::fs::rename(&update, &path).expect("the update takes the file's place");

    let new = drawn(&path);
    assert_eq!(advances(&new), bold, "the new file");
    assert_eq!(
        advances(&old),
        regular,
        "the file that text already draws with"
    );
    assert_ne!(new, old);
}
