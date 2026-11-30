use cranpose_app_shell::{default_root_key, AppShell};
use cranpose_core::collections::map::HashSet;
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer};
use desktop_app::{fonts::DEMO_FONTS, test_screens::accessibility_robot::AccessibilityRobotScreen};
use sha2::{Digest, Sha256};

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;
const SCALE: f32 = 1.0;

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        write!(&mut out, "{byte:02x}").expect("writing to a String cannot fail");
    }
    out
}

fn render_accessibility_robot_rgba() -> (Vec<u8>, Vec<u8>) {
    let renderer = PixelsRenderer::with_fonts(DEMO_FONTS);
    let mut app = AppShell::new_with_size_and_density(
        renderer,
        default_root_key(),
        AccessibilityRobotScreen,
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
        SCALE,
    );
    app.update();
    app.update();

    let pixels = app.renderer();
    let mut picture = Picture::default();
    let mut changed = Vec::<PixelRect>::new();
    pixels.update_picture(&mut picture, WIDTH, HEIGHT, SCALE, &mut changed);
    assert!(
        !changed.is_empty(),
        "first update_picture must report damaged area for the full frame"
    );

    let mut tiled = vec![0u8; (WIDTH as usize) * (HEIGHT as usize) * 4];
    for rect in changed {
        let mut patch = vec![0u8; (rect.width as usize) * (rect.height as usize) * 4];
        pixels.draw_picture_area(&picture, rect, &mut patch);
        for row in 0..rect.height as usize {
            let dst_start = ((rect.y as usize + row) * WIDTH as usize + rect.x as usize) * 4;
            let src_start = row * rect.width as usize * 4;
            let row_bytes = rect.width as usize * 4;
            tiled[dst_start..dst_start + row_bytes]
                .copy_from_slice(&patch[src_start..src_start + row_bytes]);
        }
    }

    let mut whole = vec![0u8; (WIDTH as usize) * (HEIGHT as usize) * 4];
    pixels.draw_scaled(&mut whole, WIDTH, HEIGHT, SCALE);
    (tiled, whole)
}

const EXPECTED_SHA256: &str = include_str!("accessibility_robot_pixels_sha256.txt");

#[test]
fn accessibility_robot_pixels_frame_hash_matches_browser_canvas() {
    let (tiled, whole) = render_accessibility_robot_rgba();
    let tiled_hash = sha256_hex(&tiled);
    let whole_hash = sha256_hex(&whole);
    assert_eq!(
        tiled_hash, whole_hash,
        "damaged-rect draw_picture_area must match draw_scaled byte-for-byte"
    );

    let distinct: HashSet<[u8; 4]> = tiled.as_chunks::<4>().0.iter().copied().collect();
    assert!(
        distinct.len() >= 8,
        "AccessibilityRobotScreen should draw visible content, got {} colors",
        distinct.len()
    );
    assert_eq!(
        tiled_hash,
        EXPECTED_SHA256.trim(),
        "native PixelsRenderer frame hash drifted from apps/desktop-demo/tests/accessibility_robot_pixels_sha256.txt (verified against browser 2D canvas in scripts/a11y/tests/boot-messages.mjs)"
    );
}
