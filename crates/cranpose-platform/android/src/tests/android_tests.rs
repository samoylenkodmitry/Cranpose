use super::{AndroidPlatform, SurfaceBorder};

#[test]
fn default_platform_uses_mdpi_and_zero_input_offset() {
    let platform = AndroidPlatform::new();

    assert_eq!(platform.scale_factor(), 1.0);
    assert_eq!(platform.input_surface_offset_px(), (0.0, 0.0));
    assert_eq!(platform.pointer_position(12.0, 34.0).x, 12.0);
    assert_eq!(platform.pointer_position(12.0, 34.0).y, 34.0);
}

#[test]
fn pointer_position_applies_density() {
    let mut platform = AndroidPlatform::new();
    platform.set_scale_factor(2.0);

    let logical = platform.pointer_position(80.0, 120.0);

    assert_eq!(platform.scale_factor(), 2.0);
    assert_eq!(logical.x, 40.0);
    assert_eq!(logical.y, 60.0);
}

#[test]
fn pointer_position_applies_surface_offset_before_density() {
    let mut platform = AndroidPlatform::new();
    platform.set_scale_factor(1.5);
    platform.set_input_surface_offset_px(39.0, 21.0);

    let logical = platform.pointer_position(111.0, 129.0);

    assert_eq!(platform.input_surface_offset_px(), (39.0, 21.0));
    assert_eq!(logical.x, 100.0);
    assert_eq!(logical.y, 100.0);
}

#[test]
fn physical_rect_inverts_pointer_position_and_covers_whole_pixels() {
    let mut platform = AndroidPlatform::new();
    platform.set_scale_factor(2.75);
    platform.set_input_surface_offset_px(10.0, 4.0);
    let rect = cranpose_ui_graphics::Rect {
        x: 20.1,
        y: 30.0,
        width: 100.0,
        height: 40.3,
    };

    let [left, top, width, height] = platform.physical_rect(rect);

    let top_left = platform.pointer_position(f64::from(left), f64::from(top));
    let bottom_right = platform.pointer_position(f64::from(left + width), f64::from(top + height));
    assert!(top_left.x <= rect.x && top_left.y <= rect.y);
    assert!(bottom_right.x >= rect.x + rect.width && bottom_right.y >= rect.y + rect.height);
    assert!(rect.x - top_left.x < 1.0 / 2.75);
    assert!(bottom_right.y - (rect.y + rect.height) < 1.0 / 2.75);
}

// Where a touch at `touch` lands in the surface, at a density of one.
fn touched(border: SurfaceBorder, surface: (i32, i32), touch: (f64, f64)) -> (f32, f32) {
    let mut platform = AndroidPlatform::new();
    let (x_px, y_px) = border.offset_px(surface.0, surface.1);
    platform.set_input_surface_offset_px(x_px, y_px);
    let point = platform.pointer_position(touch.0, touch.1);
    (point.x, point.y)
}

#[test]
fn a_touch_in_a_window_that_fills_the_screen_stays_in_its_place() {
    let screen = (2800, 1752);
    for border in [
        SurfaceBorder::Exact { left: 0, top: 0 },
        SurfaceBorder::Frame {
            width: screen.0,
            height: screen.1,
        },
    ] {
        assert_eq!(
            touched(border, screen, (1740.0, 441.0)),
            (1740.0, 441.0),
            "{border:?}"
        );
    }
}

#[test]
fn a_touch_in_a_freeform_window_moves_by_the_border() {
    for border in [
        SurfaceBorder::Exact { left: 39, top: 39 },
        SurfaceBorder::Frame {
            width: 447,
            height: 801,
        },
    ] {
        assert_eq!(
            touched(border, (525, 879), (100.0, 200.0)),
            (139.0, 239.0),
            "{border:?}"
        );
    }
}

#[test]
fn an_exact_border_holds_while_the_surface_grows_before_the_frame() {
    let border = SurfaceBorder::Exact { left: 39, top: 39 };

    assert_eq!(
        touched(border, (725, 979), (100.0, 200.0)),
        (139.0, 239.0),
        "the size of the surface has no part in it"
    );
}
