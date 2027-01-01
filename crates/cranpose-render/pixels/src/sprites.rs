//! The scene as sprites for a GPU compositor other than wgpu: SpriteKit on
//! watchOS, which gives an app no Metal of its own.
//!
//! Every item becomes one quad in device pixels, drawn in order, cut to the
//! whole pixels its clip leaves, as the rasterizer cuts it. The shapes the
//! compositor's shader covers -- filled and stroked rounded rects, arcs and
//! lines, painted with a solid colour or a two-colour gradient -- travel as
//! numbers. Everything else is drawn here, once, by the rasterizer into a
//! texture of its own, which is kept while the item stays the same: moving it
//! by whole pixels moves the quad and keeps the texture.
//!
//! A sprite is [`SPRITE_FLOATS`] numbers; [`field`] names where each part
//! starts. Positions are device pixels with the origin at the top left.

use std::{
    fmt::Write as _,
    hash::{Hash, Hasher},
};

use cranpose_render_common::{
    brush_sampling::color_to_rgba,
    graph_scene::RenderDiagnostics,
    layer_shadow::{ShadowHole, ShadowRRect},
    memory_budget::retained_texture_budget_bytes,
};
use cranpose_ui_graphics::{
    BlendMode, Brush, Color, FxHashMap, FxHasher, Point, Rect, RenderHash, StrokeCap, StrokeJoin,
    TileMode, whole,
};

use crate::{
    backdrop::{BackdropDraw, BackdropWork},
    draw::{
        ClipBounds, RenderItem, ShapeCoverage, Target, TextRaster, clear_outside,
        clip_rect_to_window, draw_item, place_shape, snap_delta_for_anchor,
    },
    rounded_box::RoundedBox,
    scene::{DrawShape, ImageDraw, RasterScene, TextDraw},
    shadow::{ShadowDraw, ShadowPart, ShadowShape},
};

/// How many numbers make one sprite.
pub const SPRITE_FLOATS: usize = 36;

/// Where each part of a sprite starts, and what it holds.
pub mod field {
    /// The quad: x, y, width, height.
    pub const FRAME: usize = 0;
    /// What the quad holds ([`super::SpriteKind`]), the texture it shows
    /// (0 for none), how it blends (0 source over, 1 destination out, 2 plus)
    /// and its brush (0 solid, 1 linear, 2 radial, 3 sweep).
    pub const KIND: usize = 4;
    /// The geometry, by kind. A texture: the rect the whole texture covers.
    /// A fill or a stroke: the rect. An arc: centre x and y, inner and outer
    /// radius. A line: start x and y, end x and y.
    pub const GEOMETRY: usize = 8;
    /// A fill or a stroke: the corner radii, top-left, top-right,
    /// bottom-right, bottom-left. An arc: start angle, sweep, cap (0 butt,
    /// 1 round, 2 square). A line: half width, cap.
    pub const DETAIL: usize = 12;
    /// A fill: whether its corners are rounded (1) or not (0). A stroke: half
    /// width and join (0 miter, 1 round, 2 bevel). Third: a gradient's tile
    /// mode (0 clamp, 1 repeated, 2 mirror, 3 decal).
    pub const STROKE: usize = 16;
    /// The brush's first colour, straight RGBA.
    pub const COLOR: usize = 20;
    /// A gradient's second colour, straight RGBA.
    pub const COLOR_END: usize = 24;
    /// A gradient's geometry: linear start x, y and end x, y; radial centre
    /// x, y and radius; sweep centre x, y.
    pub const GRADIENT: usize = 28;
    /// A gradient's two stops, then the origin its dither is measured from.
    pub const STOPS: usize = 32;
}

/// What one sprite holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SpriteKind {
    /// A texture that the rasterizer drew for the item.
    Texture = 0,
    /// A filled rounded rectangle.
    Fill = 1,
    /// A stroked rounded rectangle.
    Stroke = 2,
    /// A circular arc band.
    Arc = 3,
    /// A stroked line segment.
    Line = 4,
}

/// A texture the compositor has not seen yet: premultiplied RGBA8, row by
/// row from the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureUpload {
    /// Handle of the texture. Sprites name it, and `releases` lists it once it is dropped.
    pub id: u32,
    /// Texture width in pixels.
    pub width: u32,
    /// Texture height in pixels.
    pub height: u32,
    /// Premultiplied RGBA8 pixels, row by row from the top: `width` times `height` times four
    /// bytes.
    pub pixels: Vec<u8>,
}

/// One frame of sprites, and the textures they use. It keeps its textures
/// from frame to frame: compose into the same one every frame.
#[derive(Default)]
pub struct SpriteFrame {
    /// The scene the last frame composed, whose storage the next one reuses.
    pub(crate) scene: RasterScene,
    sprites: Vec<f32>,
    uploads: Vec<TextureUpload>,
    releases: Vec<u32>,
    textures: FxHashMap<u64, CachedTexture>,
    texture_bytes: u64,
    max_texture_bytes: Option<u64>,
    next_texture: u32,
    generation: u64,
    corners: SpriteCorners,
}

// The round corners of layers, as the compositor meets them in the draw order.
#[derive(Default)]
struct SpriteCorners {
    // Those around the item.
    around: Vec<RoundedBox>,
    // Among them, those that cut the item.
    cutting: Vec<RoundedBox>,
}

impl SpriteCorners {
    // Takes the corners that `draw` opens or closes.
    fn pass(&mut self, draw: &BackdropDraw) {
        match draw.work {
            BackdropWork::Blur { .. } => {}
            BackdropWork::KeepOutside => self.around.push(draw.shape()),
            BackdropWork::PutBackOutside => {
                self.around.pop();
            }
        }
    }

    // Finds those that cut `item`.
    fn meet(&mut self, scene: &RasterScene, item: RenderItem) {
        self.cutting.clear();
        if !self.around.is_empty()
            && let Some(bounds) = scene.item_bounds(item, ClipBounds::EVERYWHERE)
        {
            let cutting = |shape: &&RoundedBox| !shape.holds_pixels(bounds);
            self.cutting.extend(self.around.iter().filter(cutting));
        }
    }
}

struct CachedTexture {
    id: u32,
    /// Where the texture sits for the item at its canonical place.
    placement: Rect,
    bytes: u64,
    last_used: u64,
}

/// Frames a texture outlives the last item that showed it, so an item that
/// blinks does not draw itself again each time it comes back.
const TEXTURE_RETENTION_FRAMES: u64 = 60;

impl SpriteFrame {
    /// The sprites, [`SPRITE_FLOATS`] numbers each, in drawing order.
    pub fn sprites(&self) -> &[f32] {
        &self.sprites
    }

    /// Number of sprites in the frame.
    pub fn sprite_count(&self) -> usize {
        self.sprites.len() / SPRITE_FLOATS
    }

    /// Textures first used this frame.
    pub fn uploads(&self) -> &[TextureUpload] {
        &self.uploads
    }

    /// Textures no sprite has used for a while; the compositor drops them.
    pub fn releases(&self) -> &[u32] {
        &self.releases
    }

    /// Sets the retained texture cache limit in bytes.
    ///
    /// Takes effect on the next composed frame after the previous release list
    /// clears so the compositor observes every evicted texture identifier.
    pub fn set_texture_budget_bytes(&mut self, max_bytes: u64) {
        self.max_texture_bytes = Some(max_bytes);
    }

    /// Derives the retained texture budget from a process memory limit in bytes.
    pub const fn budget_from_process_limit(limit_bytes: u64) -> u64 {
        retained_texture_budget_bytes(limit_bytes)
    }

    /// Total bytes of rasterized textures currently held in the cache.
    pub fn texture_bytes(&self) -> u64 {
        self.texture_bytes
    }

    pub(crate) fn compose(
        &mut self,
        scene: &RasterScene,
        width: u32,
        height: u32,
        diagnostics: &RenderDiagnostics,
        text: &TextRaster,
    ) {
        self.sprites.clear();
        self.uploads.clear();
        self.releases.clear();
        self.generation += 1;
        let screen = ClipBounds {
            min_x: 0,
            min_y: 0,
            max_x: width as i32,
            max_y: height as i32,
        };
        for &item in &scene.order {
            if let RenderItem::Backdrop(index) = item {
                self.corners.pass(&scene.backdrops[index]);
                continue;
            }
            self.corners.meet(scene, item);
            // The geometry of a sprite holds no corners of the layers around it.
            if self.corners.cutting.is_empty()
                && let RenderItem::Shape(index) = item
                && let Some(sprite) = shape_sprite(&scene.shapes[index], screen)
            {
                self.sprites.extend_from_slice(&sprite);
                continue;
            }
            self.texture_sprite(scene, item, screen, diagnostics, text);
        }
        let generation = self.generation;
        let releases = &mut self.releases;
        let texture_bytes = &mut self.texture_bytes;
        self.textures.retain(|_, texture| {
            let keep = generation - texture.last_used <= TEXTURE_RETENTION_FRAMES;
            if !keep {
                *texture_bytes = texture_bytes.saturating_sub(texture.bytes);
                releases.push(texture.id);
            }
            keep
        });
        self.evict_over_budget();
    }

    fn evict_over_budget(&mut self) {
        let Some(limit) = self.max_texture_bytes else {
            return;
        };
        while self.texture_bytes > limit {
            let victim = self
                .textures
                .iter()
                .filter(|(_, texture)| texture.last_used < self.generation)
                .min_by_key(|(_, texture)| (texture.last_used, texture.id))
                .map(|(&key, _)| key);
            let Some(key) = victim else {
                break;
            };
            if let Some(removed) = self.textures.remove(&key) {
                self.texture_bytes = self.texture_bytes.saturating_sub(removed.bytes);
                self.releases.push(removed.id);
            }
        }
    }

    /// Shows `item` from a texture the rasterizer drew it into, drawing it
    /// first if no texture holds it at its canonical place.
    fn texture_sprite(
        &mut self,
        scene: &RasterScene,
        item: RenderItem,
        screen: ClipBounds,
        diagnostics: &RenderDiagnostics,
        text: &TextRaster,
    ) {
        let Some((canonical, offset, clip)) = Canonical::of(scene, item) else {
            return;
        };
        for shape in &mut self.corners.cutting {
            *shape = shape.translated(-offset.x, -offset.y);
        }
        let key = canonical.key(&self.corners.cutting);
        let generation = self.generation;
        let (id, placement) = match self.textures.get_mut(&key) {
            Some(texture) => {
                texture.last_used = generation;
                (texture.id, texture.placement)
            }
            None => {
                let Some((placement, mut pixels)) = canonical.rasterize(diagnostics, text) else {
                    return;
                };
                cut_texture(placement, &mut pixels, &self.corners.cutting);
                self.next_texture = self.next_texture.wrapping_add(1).max(1);
                let id = self.next_texture;
                let width = placement.width as u32;
                let height = placement.height as u32;
                let bytes = texture_byte_size(width, height);
                self.uploads.push(TextureUpload {
                    id,
                    width,
                    height,
                    pixels,
                });
                if let Some(replaced) = self.textures.insert(
                    key,
                    CachedTexture {
                        id,
                        placement,
                        bytes,
                        last_used: generation,
                    },
                ) {
                    self.texture_bytes = self.texture_bytes.saturating_sub(replaced.bytes);
                }
                self.texture_bytes = self.texture_bytes.saturating_add(bytes);
                (id, placement)
            }
        };
        let placement = placement.translate(offset.x, offset.y);
        let Some(frame) = clip_rect_to_window(placement, clip, screen) else {
            return;
        };
        let mut sprite = [0.0; SPRITE_FLOATS];
        put_frame(&mut sprite, frame);
        sprite[field::KIND] = SpriteKind::Texture as u8 as f32;
        sprite[field::KIND + 1] = id as f32;
        put_rect(&mut sprite, field::GEOMETRY, placement);
        self.sprites.extend_from_slice(&sprite);
    }
}

fn texture_byte_size(width: u32, height: u32) -> u64 {
    u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4)
}

fn put_frame(sprite: &mut [f32; SPRITE_FLOATS], frame: ClipBounds) {
    sprite[field::FRAME] = frame.min_x as f32;
    sprite[field::FRAME + 1] = frame.min_y as f32;
    sprite[field::FRAME + 2] = (frame.max_x - frame.min_x) as f32;
    sprite[field::FRAME + 3] = (frame.max_y - frame.min_y) as f32;
}

fn put_rect(sprite: &mut [f32; SPRITE_FLOATS], at: usize, rect: Rect) {
    sprite[at..at + 4].copy_from_slice(&[rect.x, rect.y, rect.width, rect.height]);
}

fn put_color(sprite: &mut [f32; SPRITE_FLOATS], at: usize, color: Color) {
    sprite[at..at + 4].copy_from_slice(&color_to_rgba(color));
}

fn cap_code(cap: StrokeCap) -> f32 {
    match cap {
        StrokeCap::Butt => 0.0,
        StrokeCap::Round => 1.0,
        StrokeCap::Square => 2.0,
    }
}

fn join_code(join: StrokeJoin) -> f32 {
    match join {
        StrokeJoin::Miter => 0.0,
        StrokeJoin::Round => 1.0,
        StrokeJoin::Bevel => 2.0,
    }
}

fn tile_code(tile_mode: TileMode) -> f32 {
    match tile_mode {
        TileMode::Clamp => 0.0,
        TileMode::Repeated => 1.0,
        TileMode::Mirror => 2.0,
        TileMode::Decal => 3.0,
    }
}

/// The sprite the compositor's shader draws `draw` with, or `None` when the
/// shader does not cover it and a texture must.
fn shape_sprite(draw: &DrawShape, screen: ClipBounds) -> Option<[f32; SPRITE_FLOATS]> {
    let blend = match draw.blend_mode {
        BlendMode::DstOut => 1.0,
        BlendMode::Plus => 2.0,
        _ => 0.0,
    };
    let placed = place_shape(draw)?;
    let mut sprite = [0.0; SPRITE_FLOATS];
    match placed.coverage {
        ShapeCoverage::Fill { rect, radii } => {
            sprite[field::KIND] = SpriteKind::Fill as u8 as f32;
            put_rect(&mut sprite, field::GEOMETRY, rect);
            if let Some(radii) = radii {
                sprite[field::DETAIL..field::DETAIL + 4].copy_from_slice(&[
                    radii.top_left,
                    radii.top_right,
                    radii.bottom_right,
                    radii.bottom_left,
                ]);
                sprite[field::STROKE] = 1.0;
            }
        }
        ShapeCoverage::Stroke {
            rect,
            radii,
            half_width,
            join,
        } => {
            sprite[field::KIND] = SpriteKind::Stroke as u8 as f32;
            put_rect(&mut sprite, field::GEOMETRY, rect);
            let radii = radii.unwrap_or_default();
            sprite[field::DETAIL..field::DETAIL + 4].copy_from_slice(&[
                radii.top_left,
                radii.top_right,
                radii.bottom_right,
                radii.bottom_left,
            ]);
            sprite[field::STROKE] = half_width;
            sprite[field::STROKE + 1] = join_code(join);
        }
        ShapeCoverage::Arc(arc) => {
            sprite[field::KIND] = SpriteKind::Arc as u8 as f32;
            sprite[field::GEOMETRY..field::GEOMETRY + 4].copy_from_slice(&[
                arc.center.x,
                arc.center.y,
                arc.inner_radius,
                arc.outer_radius,
            ]);
            sprite[field::DETAIL..field::DETAIL + 3].copy_from_slice(&[
                arc.start_angle,
                arc.sweep_angle,
                cap_code(arc.cap),
            ]);
        }
        ShapeCoverage::Line(line) => {
            sprite[field::KIND] = SpriteKind::Line as u8 as f32;
            sprite[field::GEOMETRY..field::GEOMETRY + 4].copy_from_slice(&[
                line.start.x,
                line.start.y,
                line.end.x,
                line.end.y,
            ]);
            sprite[field::DETAIL] = line.half_width;
            sprite[field::DETAIL + 1] = cap_code(line.cap);
        }
        ShapeCoverage::Trapezoid(_) => return None,
    }
    put_brush(&mut sprite, &draw.brush, placed.rect)?;
    sprite[field::KIND + 2] = blend;
    let frame = clip_rect_to_window(placed.coverage.reach(placed.rect), draw.clip, screen)?;
    put_frame(&mut sprite, frame);
    // The dither's origin, which the shader measures pixels from.
    sprite[field::STOPS + 2] = placed.dither_origin.x;
    sprite[field::STOPS + 3] = placed.dither_origin.y;
    Some(sprite)
}

/// Writes the brush the shader paints with, resolved against `rect` as the
/// rasterizer resolves it; `None` for a gradient of more than two colours.
fn put_brush(sprite: &mut [f32; SPRITE_FLOATS], brush: &Brush, rect: Rect) -> Option<()> {
    let two_colours = |colors: &[Color], stops: Option<&[f32]>| match (colors, stops) {
        ([only], _) => Some((*only, *only, [0.0, 1.0])),
        ([start, end], Some([from, to])) => Some((*start, *end, [*from, *to])),
        ([start, end], _) => Some((*start, *end, [0.0, 1.0])),
        _ => None,
    };
    let resolve = |origin: f32, extent: f32, value: f32| {
        if value.is_finite() {
            origin + value
        } else if value.is_sign_positive() {
            origin + extent
        } else {
            origin
        }
    };
    let (code, (start, end, stops), gradient, tile) = match brush {
        Brush::Solid(color) => (0.0, (*color, *color, [0.0, 1.0]), [0.0; 4], TileMode::Clamp),
        Brush::LinearGradient {
            colors,
            stops,
            start,
            end,
            tile_mode,
        } => (
            1.0,
            two_colours(colors, stops.as_deref())?,
            [
                resolve(rect.x, rect.width, start.x),
                resolve(rect.y, rect.height, start.y),
                resolve(rect.x, rect.width, end.x),
                resolve(rect.y, rect.height, end.y),
            ],
            *tile_mode,
        ),
        Brush::RadialGradient {
            colors,
            stops,
            center,
            radius,
            tile_mode,
        } => (
            2.0,
            two_colours(colors, stops.as_deref())?,
            [
                rect.x + center.x,
                rect.y + center.y,
                radius.max(f32::EPSILON),
                0.0,
            ],
            *tile_mode,
        ),
        Brush::SweepGradient {
            colors,
            stops,
            center,
        } => (
            3.0,
            two_colours(colors, stops.as_deref())?,
            [rect.x + center.x, rect.y + center.y, 0.0, 0.0],
            TileMode::Clamp,
        ),
    };
    sprite[field::KIND + 3] = code;
    put_color(sprite, field::COLOR, start);
    put_color(sprite, field::COLOR_END, end);
    sprite[field::GRADIENT..field::GRADIENT + 4].copy_from_slice(&gradient);
    sprite[field::STOPS] = stops[0];
    sprite[field::STOPS + 1] = stops[1];
    sprite[field::STROKE + 2] = tile_code(tile);
    Some(())
}

/// An item moved to its canonical place: shifted by whole pixels so its own
/// rect starts within the first pixel, with no clip. Two frames that show the
/// same item at whole-pixel distances share one canonical item.
enum Canonical {
    Shape(DrawShape),
    Image(ImageDraw),
    Text(TextDraw),
    Shadow(ShadowDraw),
}

impl Canonical {
    /// The canonical item, the whole-pixel shift back to where `item` is,
    /// and its clip.
    fn of(scene: &RasterScene, item: RenderItem) -> Option<(Self, Point, Option<Rect>)> {
        let (origin, clip) = match item {
            RenderItem::Shape(index) => {
                let draw = &scene.shapes[index];
                (Point::new(draw.rect.x, draw.rect.y), draw.clip)
            }
            RenderItem::Image(index) => {
                let draw = &scene.images[index];
                (Point::new(draw.rect.x, draw.rect.y), draw.clip)
            }
            RenderItem::Text(index) => {
                let draw = &scene.texts[index];
                (Point::new(draw.rect.x, draw.rect.y), draw.clip)
            }
            RenderItem::Shadow(index) => {
                let draw = &scene.shadows[index];
                let snap = draw.snap_anchor.map_or_default(snap_delta_for_anchor);
                (
                    {
                        let bounds = draw.shape.bounds();
                        Point::new(bounds.x, bounds.y)
                    },
                    draw.clip.map(|clip| clip.translate(snap.x, snap.y)),
                )
            }
            RenderItem::Backdrop(_) => return None,
        };
        if !(origin.x.is_finite() && origin.y.is_finite()) {
            return None;
        }
        let shift = Point::new(whole::floor(origin.x), whole::floor(origin.y));
        let (dx, dy) = (-shift.x, -shift.y);
        let canonical = match item {
            RenderItem::Shape(index) => Self::Shape(scene.shapes[index].translated(dx, dy)),
            RenderItem::Image(index) => Self::Image(scene.images[index].translated(dx, dy)),
            RenderItem::Text(index) => Self::Text(scene.texts[index].translated(dx, dy)),
            RenderItem::Shadow(index) => Self::Shadow(scene.shadows[index].translated(dx, dy)),
            RenderItem::Backdrop(_) => return None,
        };
        Some((canonical, shift, clip))
    }

    /// A hash of everything that decides the canonical item's pixels, which
    /// the corners of `cutting` cut.
    fn key(&self, cutting: &[RoundedBox]) -> u64 {
        let mut hasher = HashWriter(FxHasher::default());
        // A text's and a shadow's fields are hashed as numbers. A shape's and
        // an image's `Debug` forms name every field, positions included; an
        // image's pixels are named by the bitmap's id instead of printed.
        match self {
            Self::Text(draw) => hash_text(&mut hasher.0, draw),
            Self::Shadow(draw) => hash_shadow(&mut hasher.0, draw),
            Self::Shape(draw) => hasher.print(format_args!("shape {draw:?}")),
            Self::Image(draw) => hasher.print(format_args!(
                "image {} {:?} {:?} {} {:?} {:?} {:?} {:?} {:?} {:?}",
                draw.image.id(),
                draw.rect,
                draw.snap_anchor,
                draw.alpha,
                draw.color_filter,
                draw.sampling,
                draw.blend_mode,
                draw.src_rect,
                draw.place,
                draw.clip,
            )),
        }
        for shape in cutting {
            hash_rounded_box(&mut hasher.0, shape);
        }
        hasher.0.finish()
    }

    /// Draws the canonical item into a texture of the whole pixels it
    /// reaches: where the texture sits and its premultiplied pixels.
    fn rasterize(
        self,
        diagnostics: &RenderDiagnostics,
        text: &TextRaster,
    ) -> Option<(Rect, Vec<u8>)> {
        let mut scene = RasterScene::new();
        let item = match self {
            Self::Text(draw) => return rasterize_text(&draw, text),
            Self::Shape(draw) => {
                scene.shapes.push(draw);
                RenderItem::Shape(0)
            }
            Self::Image(draw) => {
                scene.images.push(draw);
                RenderItem::Image(0)
            }
            Self::Shadow(draw) => {
                scene.shadows.push(draw);
                RenderItem::Shadow(0)
            }
        };
        let reach = scene.item_reach(item)?;
        // The clip that an image on a mesh keeps in its canonical place.
        let clip = scene.images.first().and_then(|draw| draw.clip);
        let window = clip_rect_to_window(reach, clip, ClipBounds::EVERYWHERE)?;
        let width = (window.max_x - window.min_x) as u32;
        let height = (window.max_y - window.min_y) as u32;
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let mut target = Target {
            pixels: pixels.as_chunks_mut::<4>().0,
            left: window.min_x,
            top: window.min_y,
            width,
            height,
            stride: width,
        };
        draw_item(&mut target, &scene, item, diagnostics, text);
        Some((
            Rect {
                x: window.min_x as f32,
                y: window.min_y as f32,
                width: width as f32,
                height: height as f32,
            },
            pixels,
        ))
    }
}

// Clears what the corners of `cutting` leave out of the texture that sits at
// `placement`, a rect of whole pixels.
fn cut_texture(placement: Rect, pixels: &mut [u8], cutting: &[RoundedBox]) {
    let pixel = whole::to_i32;
    let (width, height) = (
        pixel(placement.width).cast_unsigned(),
        pixel(placement.height).cast_unsigned(),
    );
    let mut target = Target {
        pixels: pixels.as_chunks_mut::<4>().0,
        left: pixel(placement.x),
        top: pixel(placement.y),
        width,
        height,
        stride: width,
    };
    for shape in cutting {
        clear_outside(&mut target, shape, [0; 4]);
    }
}

/// Text drawn as the rasterizer draws it, into its own premultiplied image.
fn rasterize_text(draw: &TextDraw, text: &TextRaster) -> Option<(Rect, Vec<u8>)> {
    let (text, rect) = crate::draw::rasterize_text(draw, text)?;
    let mut pixels = text.pixels;
    // `(c * a + 127) / 255` for each channel, in 16-bit lanes with no
    // division and no branch, so that a vector unit takes several pixels at
    // once: for every `x` up to 65,152, `x / 255` is
    // `(x + 1 + (x >> 8)) >> 8`.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            let x = u16::from(*channel) * alpha + 127;
            *channel = ((x + 1 + (x >> 8)) >> 8) as u8;
        }
    }
    Some((rect, pixels))
}

// A text's draw: its numbers, the id of its layout, which its glyphs go by, and
// the render hashes of its string and style, which hash every setting that
// changes how the text looks, as the renderers' text caches key on them.
// Formatting the draw for its `Debug` form took about half of a watch frame's
// instructions. Every field is named, so a new one does not build until it is
// hashed here too.
fn hash_text(hasher: &mut FxHasher, draw: &TextDraw) {
    let TextDraw {
        rect,
        snap_anchor,
        text,
        layout,
        ink,
        color,
        layer_paint: _,
        text_style,
        spread: _,
        scale,
        clip,
    } = draw;
    hasher.write_u8(b't');
    hash_rect(hasher, *rect);
    hash_floats(hasher, &[layout.width(), layout.height()]);
    hasher.write_u32(layout.id());
    hasher.write_u8(u8::from(
        *ink == cranpose_render_common::text_raster::GlyphInk::Hidden,
    ));
    hash_point(hasher, *snap_anchor);
    hasher.write_u64(text.render_hash());
    hash_color(hasher, *color);
    draw.layer_paint().hash(hasher);
    hasher.write_u64(text_style.render_hash());
    hash_floats(hasher, &[*scale]);
    hash_clip(hasher, *clip);
}

// A shadow's draw, every field of it as numbers.
fn hash_shadow(hasher: &mut FxHasher, draw: &ShadowDraw) {
    let ShadowDraw {
        shape:
            ShadowShape {
                blurred:
                    ShadowRRect {
                        bounds,
                        radii,
                        umbra_inset,
                        distance_correction,
                        hole,
                        turn,
                    },
                ramp,
                part,
            },
        brush,
        brush_area,
        blend_mode,
        snap_anchor,
        clip,
    } = draw;
    hasher.write_u8(b's');
    hash_rect(hasher, *bounds);
    hash_floats(hasher, radii);
    hash_floats(
        hasher,
        &[*umbra_inset, *distance_correction, turn.cos, turn.sin],
    );
    match hole {
        Some(ShadowHole { inset, radius }) => {
            hasher.write_u8(1);
            hash_floats(hasher, &[*inset, *radius]);
        }
        None => hasher.write_u8(0),
    }
    ramp.hash(hasher);
    std::mem::discriminant(part).hash(hasher);
    if let ShadowPart::Outside(shape) | ShadowPart::LeftOf(shape) = part {
        hash_rounded_box(hasher, shape);
    }
    blend_mode.hash(hasher);
    hash_point(hasher, *snap_anchor);
    hash_clip(hasher, *clip);
    hash_rect(hasher, *brush_area);
    hasher.write_u64(brush.render_hash());
}

fn hash_floats(hasher: &mut FxHasher, values: &[f32]) {
    for value in values {
        hasher.write_u32(value.to_bits());
    }
}

fn hash_color(hasher: &mut FxHasher, color: Color) {
    hash_floats(hasher, &[color.0, color.1, color.2, color.3]);
}

fn hash_clip(hasher: &mut FxHasher, clip: Option<Rect>) {
    match clip {
        Some(clip) => {
            hasher.write_u8(1);
            hash_rect(hasher, clip);
        }
        None => hasher.write_u8(0),
    }
}

fn hash_rounded_box(hasher: &mut FxHasher, shape: &RoundedBox) {
    hash_rect(hasher, shape.rect);
    let radii = &shape.radii;
    hash_floats(
        hasher,
        &[
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        ],
    );
}

fn hash_rect(hasher: &mut FxHasher, rect: Rect) {
    hash_floats(hasher, &[rect.x, rect.y, rect.width, rect.height]);
}

fn hash_point(hasher: &mut FxHasher, point: Option<Point>) {
    match point {
        Some(point) => {
            hasher.write_u8(1);
            hash_floats(hasher, &[point.x, point.y]);
        }
        None => hasher.write_u8(0),
    }
}

struct HashWriter(FxHasher);

impl HashWriter {
    fn print(&mut self, text: std::fmt::Arguments<'_>) {
        // The hasher takes every text.
        self.write_fmt(text).unwrap_or_default();
    }
}

impl std::fmt::Write for HashWriter {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.write(text.as_bytes());
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/sprites_tests.rs"]
mod tests;
