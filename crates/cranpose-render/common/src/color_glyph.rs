// Glyphs drawn in colors of their font: the layered outlines and the paint
// graphs of `COLR`, and the pictures of `CBDT` and `sbix`.

use std::sync::Arc;

use cranpose_text::{GlyphId, GlyphOutline, OutlineTransform, Typeface};
use cranpose_ui_graphics::whole;
use read_fonts::{
    model::{
        glyph::{
            bitmap::{BitmapGlyph, Pixels},
            color::{Brush, Color as PaletteColor, ColorStop, PaintSink},
        },
        metrics::GlyphExtents,
    },
    tables::colr::{CompositeMode, Extend},
    types::{BoundingBox, GlyphId as FontGlyphId, Matrix, Point as FontPoint},
};
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, IntRect, IntSize, LinearGradient,
    Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, PremultipliedColorU8,
    RadialGradient, Rect, Shader, SpreadMode, SweepGradient, Transform,
};

use crate::glyph_mask::{GlyphInk, GlyphMask, KeptGlyph, outline_path};

// The palette entry that stands for the color of the text.
const TEXT_COLOR: u16 = 0xFFFF;
// The widest and tallest box a glyph draws, in ems: the numbers of a font can
// ask for a far larger one.
const MOST_EMS: f32 = 16.0;

// A glyph drawn in the colors of its font.
pub(crate) struct ColorGlyph {
    // The alpha of the pixels, and where their box sits.
    pub(crate) mask: GlyphMask,
    // The color of each pixel, not multiplied by its alpha.
    pub(crate) colors: Box<[[u8; 3]]>,
    // The color of the text, where the font draws a part in it.
    text_color: Option<[u8; 3]>,
}

impl ColorGlyph {
    // `glyph` of `typeface` at `size` pixels an em, slanted by `skew`, with
    // the parts that take the color of the text in `text_color`. `None` for a
    // glyph to which the font gives no colors.
    pub(crate) fn of(
        typeface: &Typeface,
        glyph: GlyphId,
        (size, skew): (f32, f32),
        text_color: [u8; 3],
    ) -> Option<Self> {
        let font = typeface.font_model();
        let glyph = FontGlyphId::new(glyph.0);
        let scale = size / f32::from(typeface.units_per_em());
        // From the units of the font, y up, to pixels, y down.
        let to_pixels = Transform::from_row(scale, 0.0, skew * scale, -scale, 0.0, 0.0);
        if let Some(painted) = font.color_glyphs().get(glyph) {
            let area = pixel_area(&painted.extents().ok()?, to_pixels, size)?;
            let palettes = font.palettes();
            let palette = palettes.get(0)?;
            let mut painter = Painter {
                typeface,
                palette: palette.colors(),
                text_color,
                takes_text_color: false,
                transforms: vec![moved_into(area, to_pixels)],
                clips: vec![None],
                layers: vec![Pixmap::new(area.width(), area.height())?],
            };
            painted.paint(&mut painter).ok()?;
            let text_color = painter.takes_text_color.then_some(text_color);
            return Some(Self::new(area, &painter.layers.pop()?, text_color));
        }
        let bitmap = font.bitmap_strikes().select_bitmap(glyph, Some(size))?;
        let area = pixel_area(&bitmap.extents(), to_pixels, size)?;
        let pixmap = scaled_picture(&bitmap, area, to_pixels)?;
        Some(Self::new(area, &pixmap, None))
    }

    // Whether the glyph shows a color of the text other than `text_color`.
    pub(crate) fn shows_other(&self, text_color: [u8; 3]) -> bool {
        self.text_color.is_some_and(|shown| shown != text_color)
    }

    fn new(area: IntRect, pixmap: &Pixmap, text_color: Option<[u8; 3]>) -> Self {
        let pixels = pixmap.pixels();
        let alpha: Arc<[u8]> = pixels.iter().map(|pixel| pixel.alpha()).collect();
        let (width, height) = (area.width() as usize, area.height() as usize);
        Self {
            mask: GlyphMask {
                ink: GlyphInk::of(&alpha, width),
                alpha,
                width,
                height,
                left: area.x(),
                top: area.y(),
            },
            colors: pixels
                .iter()
                .map(|pixel| {
                    let color = pixel.demultiply();
                    [color.red(), color.green(), color.blue()]
                })
                .collect(),
            text_color,
        }
    }
}

impl KeptGlyph for ColorGlyph {
    fn bytes(&self) -> usize {
        self.mask.bytes() + size_of_val(&*self.colors)
    }
}

// The whole pixels under `extents`, in the units of the font, once
// `to_pixels` places them; `None` for none, or for more than a glyph draws at
// `size` pixels an em.
fn pixel_area(extents: &GlyphExtents<f32>, to_pixels: Transform, size: f32) -> Option<IntRect> {
    let (left, top) = (extents.x_bearing, extents.y_bearing);
    let ink = Rect::from_ltrb(left, top - extents.height, left + extents.width, top)?
        .transform(to_pixels)?;
    let most = size * MOST_EMS;
    if ink.width() <= 0.0 || ink.height() <= 0.0 || ink.width() > most || ink.height() > most {
        return None;
    }
    IntRect::from_ltrb(
        whole::to_i32(whole::floor(ink.left())),
        whole::to_i32(whole::floor(ink.top())),
        whole::to_i32(whole::ceil(ink.right())),
        whole::to_i32(whole::ceil(ink.bottom())),
    )
}

// `to_pixels` with the corner of `area` at the first pixel.
fn moved_into(area: IntRect, to_pixels: Transform) -> Transform {
    to_pixels.post_translate(-(area.x() as f32), -(area.y() as f32))
}

// The picture of `bitmap` on the pixels of `area`.
fn scaled_picture(bitmap: &BitmapGlyph<'_>, area: IntRect, to_pixels: Transform) -> Option<Pixmap> {
    let mut picture = match bitmap.pixels() {
        Pixels::Png(data) => Pixmap::decode_png(data).ok()?,
        Pixels::Bgra(pixels) => {
            let rgba = pixels.data().as_chunks::<4>().0.iter();
            let rgba = rgba.flat_map(|&[blue, green, red, alpha]| [red, green, blue, alpha]);
            let size = IntSize::from_wh(pixels.width(), pixels.height())?;
            Pixmap::from_vec(rgba.collect(), size)?
        }
        Pixels::Mask(_) => return None,
    };
    let extents = bitmap.extents();
    // The units of the font a pixel of the picture covers.
    let mut across = extents.width / picture.width() as f32;
    let mut down = extents.height / picture.height() as f32;
    // A strike is often several times the size of the text. A filter between
    // four pixels would leave most of its pixels out.
    while across.max(down) * to_pixels.sx <= 0.5 {
        picture = halved(&picture)?;
        across *= 2.0;
        down *= 2.0;
    }
    let place = Transform::from_row(
        across,
        0.0,
        0.0,
        -down,
        extents.x_bearing,
        extents.y_bearing,
    );
    let mut pixmap = Pixmap::new(area.width(), area.height())?;
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    let place = moved_into(area, to_pixels).pre_concat(place);
    pixmap.draw_pixmap(0, 0, picture.as_ref(), &paint, place, None);
    Some(pixmap)
}

// `picture` at half its size, each pixel the mean of four.
fn halved(picture: &Pixmap) -> Option<Pixmap> {
    let (width, height) = (picture.width(), picture.height());
    let mut half = Pixmap::new(width.div_ceil(2), height.div_ceil(2))?;
    let half_width = half.width() as usize;
    for (index, pixel) in half.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (index % half_width * 2, index / half_width * 2);
        let mut sum = [2_u16; 4];
        for (right, below) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let x = (x as u32 + right).min(width - 1);
            let y = (y as u32 + below).min(height - 1);
            let Some(source) = picture.pixel(x, y) else {
                continue;
            };
            let source = [source.red(), source.green(), source.blue(), source.alpha()];
            for (sum, channel) in sum.iter_mut().zip(source) {
                *sum += u16::from(channel);
            }
        }
        let [red, green, blue, alpha] = sum.map(|sum| (sum / 4) as u8);
        if let Some(mean) = PremultipliedColorU8::from_rgba(red, green, blue, alpha) {
            *pixel = mean;
        }
    }
    Some(half)
}

// Paints the graph of a `COLR` glyph on the pixels of its box.
struct Painter<'a> {
    typeface: &'a Typeface,
    palette: &'a [PaletteColor],
    text_color: [u8; 3],
    takes_text_color: bool,
    // From the units of the paints to pixels, the current one last.
    transforms: Vec<Transform>,
    // What cuts the paints, the current one last; `None` for nothing.
    clips: Vec<Option<Mask>>,
    // The pixels painted, those of the innermost layer last.
    layers: Vec<Pixmap>,
}

impl Painter<'_> {
    fn transform(&self) -> Transform {
        self.transforms.last().copied().unwrap_or_default()
    }

    // The outline of `glyph` in pixels.
    fn outline(&self, glyph: FontGlyphId) -> Option<Path> {
        let units = OutlineTransform {
            size: f32::from(self.typeface.units_per_em()),
            ..OutlineTransform::default()
        };
        let outline = GlyphOutline::of(self.typeface, GlyphId(glyph.to_u32()), units)?;
        let corner = (outline.left() as f32, outline.top() as f32);
        // An outline has y down.
        outline_path(&outline, corner)?.transform(self.transform().pre_scale(1.0, -1.0))
    }

    // Cuts the next paints to `path`, in pixels, within what cuts them now.
    fn push_clip(&mut self, path: Option<Path>) {
        let current = self.clips.last().and_then(Option::as_ref);
        let empty = || {
            let layer = self.layers.last()?;
            Mask::new(layer.width(), layer.height())
        };
        let clip = match (current, path) {
            (Some(current), Some(path)) => {
                let mut clip = current.clone();
                clip.intersect_path(&path, FillRule::Winding, true, Transform::identity());
                Some(clip)
            }
            (None, Some(path)) => empty().map(|mut clip| {
                clip.fill_path(&path, FillRule::Winding, true, Transform::identity());
                clip
            }),
            (_, None) => empty(),
        };
        self.clips.push(clip);
    }

    fn color(&mut self, entry: u16, alpha: f32) -> Color {
        let ([red, green, blue], own) = if entry == TEXT_COLOR {
            self.takes_text_color = true;
            (self.text_color, u8::MAX)
        } else {
            let color = self.palette.get(usize::from(entry));
            color.map_or(([0; 3], 0), |color| {
                ([color.red, color.green, color.blue], color.alpha)
            })
        };
        let mut color = Color::from_rgba8(red, green, blue, own);
        color.apply_opacity(alpha);
        color
    }

    fn stops(&mut self, stops: &[ColorStop]) -> Vec<GradientStop> {
        let stop = |stop: &ColorStop| {
            GradientStop::new(stop.offset, self.color(stop.palette_index, stop.alpha))
        };
        stops.iter().map(stop).collect()
    }

    // What `brush` fills with, in pixels; `None` for a gradient that paints
    // nothing.
    fn shader(&mut self, brush: Brush<'_>, to_pixels: Transform) -> Option<Shader<'static>> {
        let point = |point: FontPoint<f32>| Point::from_xy(point.x, point.y);
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Some(Shader::SolidColor(self.color(palette_index, alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => LinearGradient::new(
                point(p0),
                point(p1),
                self.stops(color_stops),
                spread(extend),
                to_pixels,
            ),
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => RadialGradient::new(
                point(c0),
                r0,
                point(c1),
                r1,
                self.stops(color_stops),
                spread(extend),
                to_pixels,
            ),
            // The angles go clockwise, as they do with y down.
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => SweepGradient::new(
                Point::from_xy(c0.x, -c0.y),
                start_angle,
                end_angle,
                self.stops(color_stops),
                spread(extend),
                to_pixels.pre_scale(1.0, -1.0),
            ),
        }
    }

    // Fills `path`, in pixels, or the whole box without one.
    fn fill_path(&mut self, path: Option<&Path>, shader: Shader<'_>) {
        let clip = self.clips.last().and_then(Option::as_ref);
        let Some(layer) = self.layers.last_mut() else {
            return;
        };
        let paint = Paint {
            shader,
            anti_alias: path.is_some(),
            ..Paint::default()
        };
        if let Some(path) = path {
            layer.fill_path(path, &paint, FillRule::Winding, Transform::identity(), clip);
        } else if let Some(all) =
            Rect::from_xywh(0.0, 0.0, layer.width() as f32, layer.height() as f32)
        {
            layer.fill_rect(all, &paint, Transform::identity(), clip);
        }
    }
}

impl PaintSink for Painter<'_> {
    fn push_transform(&mut self, transform: Matrix<f32>) {
        self.transforms
            .push(self.transform().pre_concat(transform_of(transform)));
    }

    fn pop_transform(&mut self) {
        self.transforms.pop();
    }

    fn push_clip_glyph(&mut self, glyph: FontGlyphId) {
        self.push_clip(self.outline(glyph));
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        let BoundingBox {
            x_min,
            y_min,
            x_max,
            y_max,
        } = clip_box;
        self.push_clip(
            Rect::from_ltrb(x_min, y_min, x_max, y_max)
                .and_then(|area| PathBuilder::from_rect(area).transform(self.transform())),
        );
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        if let Some(shader) = self.shader(brush, self.transform()) {
            self.fill_path(None, shader);
        }
    }

    fn fill_glyph(
        &mut self,
        glyph: FontGlyphId,
        brush_transform: Option<Matrix<f32>>,
        brush: Brush<'_>,
    ) {
        let to_pixels = self
            .transform()
            .pre_concat(brush_transform.map_or_else(Transform::identity, transform_of));
        if let Some(path) = self.outline(glyph)
            && let Some(shader) = self.shader(brush, to_pixels)
        {
            self.fill_path(Some(&path), shader);
        }
    }

    // What cuts a layer cuts it once, as it goes over the one below.
    fn push_layer(&mut self, _composite_mode: CompositeMode) {
        let layer = self
            .layers
            .last()
            .and_then(|below| Pixmap::new(below.width(), below.height()));
        self.layers.extend(layer);
        self.clips.push(None);
    }

    fn pop_layer_with_mode(&mut self, composite_mode: CompositeMode) {
        self.clips.pop();
        let layer = self.layers.pop();
        let clip = self.clips.last().and_then(Option::as_ref);
        if let Some(layer) = layer
            && let Some(below) = self.layers.last_mut()
        {
            let paint = PixmapPaint {
                blend_mode: blend_mode(composite_mode),
                ..PixmapPaint::default()
            };
            below.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), clip);
        }
    }
}

fn transform_of(matrix: Matrix<f32>) -> Transform {
    Transform::from_row(
        matrix.xx, matrix.yx, matrix.xy, matrix.yy, matrix.dx, matrix.dy,
    )
}

fn spread(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        _ => SpreadMode::Pad,
    }
}

// The blend of each composite mode, in the order the modes are numbered in.
const BLEND_MODES: [BlendMode; 28] = [
    BlendMode::Clear,
    BlendMode::Source,
    BlendMode::Destination,
    BlendMode::SourceOver,
    BlendMode::DestinationOver,
    BlendMode::SourceIn,
    BlendMode::DestinationIn,
    BlendMode::SourceOut,
    BlendMode::DestinationOut,
    BlendMode::SourceAtop,
    BlendMode::DestinationAtop,
    BlendMode::Xor,
    BlendMode::Plus,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::HardLight,
    BlendMode::SoftLight,
    BlendMode::Difference,
    BlendMode::Exclusion,
    BlendMode::Multiply,
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
];

fn blend_mode(mode: CompositeMode) -> BlendMode {
    let mode = BLEND_MODES.get(mode as usize).copied();
    mode.unwrap_or(BlendMode::SourceOver)
}
