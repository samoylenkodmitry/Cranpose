// The uniform slots of `liquid_glass.wgsl` as float indices.

use crate::RuntimeShader;

/// Uniform slot containing the adaptive frost strength; its neighbourhood
/// reads the substrate the renderer packs beside the source.
pub const GLASS_ADAPTIVE_FROST_UNIFORM: usize = 91;
/// Uniform slot containing wcKSRD-owned backdrop blur reach in physical pixels.
pub const GLASS_BLUR_RADIUS_UNIFORM: usize = 93;
/// Uniform slot containing the normalized wcKSRD ray-return exponent.
pub const GLASS_REFRACTION_CURVE_UNIFORM: usize = 94;
/// Uniform slot containing normalized wcKSRD spectral dispersion strength.
pub const GLASS_DISPERSION_UNIFORM: usize = 95;
/// Uniform slot controlling displacement of the transmitted backdrop path.
/// Reflected meniscus rays remain independent.
pub const GLASS_TRANSMISSION_REFRACTION_UNIFORM: usize = 96;
/// Uniform slot containing an optional physical wcKSRD refraction depth in
/// dp.
pub const GLASS_PHYSICAL_REFRACTION_DEPTH_UNIFORM: usize = 98;
/// Uniform slot containing px-per-dp for cover-mode optical bands.
pub const GLASS_EFFECT_DENSITY_UNIFORM: usize = 99;
/// Uniform slot controlling energy absorbed by the meniscus transmission
/// path. Reflection and spectral return remain independent.
pub const GLASS_MENISCUS_ABSORPTION_UNIFORM: usize = 100;
/// Uniform slot selecting physical refraction depth from slot 98 instead of
/// the normalized inradius-relative depth from slot 9.
pub const GLASS_PHYSICAL_REFRACTION_DEPTH_ENABLED_UNIFORM: usize = 101;
/// Uniform slot containing the interactive rim-fold band depth in dp (the
/// shader resolves it against the live shape inradius; zero = fold off).
pub const GLASS_FOLD_DEPTH_UNIFORM: usize = 88;
/// Uniform slot containing the uniform face magnification ratio of a riding
/// lens (values <= 1 mean no zoom; its projection model controls the rim).
pub const GLASS_OPTICAL_ZOOM_UNIFORM: usize = 89;
/// Uniform slot (two floats) containing the optical-zoom axis offset from
/// the SDF center, in dp — a leaning lens magnifies about the content it
/// rides, not its shifted silhouette.
pub const GLASS_OPTICAL_ZOOM_ANCHOR_UNIFORM: usize = 128;
/// Uniform slot selecting radial (0), edge-normal surface (1), or outward edge lens (2) projection.
pub const GLASS_REFRACTION_MODE_UNIFORM: usize = 130;
/// Uniform slot containing ray reach in dp: inward for surface projection,
/// outward for the edge lens. The refraction mode selects the direction.
pub const GLASS_EDGE_REFRACTION_REACH_UNIFORM: usize = 131;
/// Uniform slot disabling diffuse face lighting when set to one; zero preserves it.
pub const GLASS_FACE_LIGHTING_OFF_UNIFORM: usize = 132;
/// Uniform slot containing the touch glow radius in dp; nonpositive values use 58 dp.
pub const GLASS_TOUCH_RADIUS_UNIFORM: usize = 133;
/// Whether the graphics layer supplies the active material silhouette coverage.
pub const GLASS_LAYER_CLIPPED_UNIFORM: usize = 134;
/// Seven consecutive floats for opposing edge lights: height in dp, linear falloff,
/// direction in radians, reflected chroma gain, luminance gain, additive offset,
/// and whether height follows the surface transform.
/// A zero height keeps the material's dome lighting.
pub const GLASS_KEY_FILL_UNIFORM: usize = 135;
/// Four consecutive floats for face response: attenuation, starting and ending
/// screen depths in dp, and illumination added after edge lighting.
pub const GLASS_FACE_RESPONSE_UNIFORM: usize = 142;
/// Primary capsule transition smoothing in dp; zero preserves the primary outline.
pub const GLASS_CAPSULE_SMOOTHING_UNIFORM: usize = 146;
/// Four uniform slots for a popover tail: its tip in dp, then the unit axis from its edge
/// toward the tip.
pub const GLASS_TAIL_TIP_UNIFORM: usize = 76;
/// Three uniform slots for a popover tail in dp: its height past the primary edge (zero for
/// no tail), its tip radius and the distance over which it curves into the edge.
pub const GLASS_TAIL_UNIFORM: usize = 84;
/// The waves on the outline: their height in dp and the radians of one dp.
pub const GLASS_RIPPLE_UNIFORM: usize = 12;
/// The phase of the waves on the outline, in radians.
pub const GLASS_RIPPLE_PHASE_UNIFORM: usize = 10;
/// How much a glass with waves takes the shape of a drop, from zero to one.
pub const GLASS_DROP_UNIFORM: usize = 87;
/// The number that gives a drop an outline of its own.
pub const GLASS_DROP_SEED_UNIFORM: usize = 217;
/// The water that runs inside a drop: how far it ran from the middle along x and y, then how fast
/// it runs along both.
pub const GLASS_SLOSH_UNIFORMS: [usize; 4] = [19, 25, 29, 92];
/// The curved edge of a drop: its width and its thickness, both in dp.
pub const GLASS_LENS_UNIFORM: usize = 34;
/// The curve of the face of a drop and the strength of the lamps on it.
pub const GLASS_LENS_FACE_UNIFORM: usize = 74;
/// How much the face of a drop dims what is bright behind it.
pub const GLASS_LENS_CALM_UNIFORM: usize = 218;
/// The place of a finger in the window, in dp.
pub const GLASS_LEAN_PLACE_UNIFORM: usize = 22;
/// How much a drop feels the finger and how hard it presses, from zero to one.
pub const GLASS_LEAN_UNIFORM: usize = 7;
/// Edge-lens image stage: zero requests the complete chain, one renders the outer warp,
/// two renders the inner warp, and three filters the resulting image and lights it.
pub const GLASS_OPTICAL_STAGE_UNIFORM: usize = 147;
/// Eight consecutive floats for a custom edge spectrum: angle, signed tap spacing
/// in dp, vertical scale, near and far opacity, fade depth and extent in dp, and enable flag.
pub const GLASS_EDGE_SPECTRUM_UNIFORM: usize = 148;

/// Eight uniform slots for inset shadow RGBA, radius, vertical offset, spread, and presence.
pub const GLASS_INNER_SHADOW_UNIFORM: usize = 156;

/// Two uniform slots for an independent inner return depth in dp and its presence.
pub const GLASS_EDGE_RETURN_DEPTH_UNIFORM: usize = 164;

/// Two slots for the scale of the complete optical field about its primary center, across
/// and along: the inverse of each scale less one. Zero keeps the field.
pub const GLASS_OPTICAL_PROJECTION_UNIFORM: usize = 168;

/// Scales the complete optical field of a glass `shader` about its primary center. A scale of
/// one keeps the field.
pub fn set_glass_optical_projection(shader: &mut RuntimeShader, scale: (f32, f32)) {
    let spread = (1.0 / scale.0 - 1.0, 1.0 / scale.1 - 1.0);
    shader.set_float2(GLASS_OPTICAL_PROJECTION_UNIFORM, spread.0, spread.1);
}

/// Enables the mean-backdrop face transfer curve; zero preserves the material's fixed tone.
pub const GLASS_ADAPTIVE_TONE_UNIFORM: usize = 166;
/// Pane blur radius in pixels and normal-blend tint fraction in the following slot.
pub const GLASS_PANE_BLEND_UNIFORM: usize = 170;
/// Holds the pane's wide blur in place under the surface; zero lets it follow the refraction.
pub const GLASS_PANE_STILL_UNIFORM: usize = 167;
/// Radius in physical pixels and opacity of the blurred backdrop mixed with the outer edge warp.
pub const GLASS_BACKDROP_BLUR_UNIFORM: usize = 172;
/// Enables foreground insertion between the inner warp and chromatic pass. The inner
/// warp applies the face's tone before content; the final pass disperses and lights it.
pub const GLASS_FOREGROUND_CONTENT_UNIFORM: usize = 174;
/// Resting edge sharpness: zero keeps the eight-dp fade, one uses pixel antialiasing.
pub const GLASS_RESTING_EDGE_SHARPNESS_UNIFORM: usize = 175;
/// Five fixed face-transfer slots: black, white, saturation, maximum luminance and presence.
pub const GLASS_FACE_TONE_UNIFORM: usize = 176;
/// Inward amplitude and falloff depth in dp for a fused layered-surface projection.
pub const GLASS_LAYERED_RETURN_UNIFORM: usize = 181;
/// Minimum tinted transmission luminance followed by a presence flag.
pub const GLASS_TINT_TRANSMISSION_UNIFORM: usize = 202;

/// Tint crossfade: zero disables it, otherwise one plus the interpolation fraction.
/// The next four uniforms hold the plain source tint's RGBA components.
pub const GLASS_TINT_CROSSFADE_UNIFORM: usize = 215;
/// The strength of the white light at the finger; above zero it replaces the standard touch glow.
pub const GLASS_CONTACT_LIGHT_UNIFORM: usize = 204;
/// Ten slots for specular height, angle, spread, curvature, diffuse amount, height, spread,
/// reflected chroma gain, luminance gain and color bias.
pub const GLASS_SPECULAR_HIGHLIGHT_UNIFORM: usize = 205;
/// RGB of the surface shadow; its alpha is stored in the shadow strength slot.
pub const GLASS_SHADOW_COLOR_UNIFORM: usize = 183;
/// RGBA, Gaussian radius, vertical offset, stroke width, presence and spread of a ring shadow.
pub const GLASS_RING_SHADOW_UNIFORM: usize = 187;
/// Height, offset, amount, color bias, angle and angular spread of contour reflection.
pub const GLASS_CONTOUR_HIGHLIGHT_UNIFORM: usize = 196;

/// Uniform slot selecting the rim style: 0 is the regular surface rim, 1
/// the lens rim whose meniscus reflects, transmits with loss and carries
/// the long-edge specular.
pub const GLASS_RIM_STYLE_UNIFORM: usize = 28;
/// Uniform slot containing continuous optical activity (identity at zero).
pub const GLASS_ACTIVITY_UNIFORM: usize = 111;
/// Uniform slot containing the base surface tint that remains when optical
/// activity reaches zero. The four consecutive floats are RGBA.
pub const GLASS_RESTING_TINT_UNIFORM: usize = 113;
/// Uniform slot of the ambient light return direction (x at 122, y at 123).
pub const GLASS_LIGHT_DIRECTION_UNIFORM: usize = 122;

/// In cover mode the layer supplies its own center and size. Those four slots
/// hold the corner radii in pixels, clockwise from the top left. All zeroes
/// preserve the single radius in slot 6. A positioned glass uses slots 2..6
/// for its center and size instead.
pub const GLASS_COVER_CORNERS_UNIFORM: usize = 2;
