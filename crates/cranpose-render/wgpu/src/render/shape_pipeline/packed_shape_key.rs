use cranpose_ui_graphics::{BlendMode, FRAGMENT_KIND_FILL, FRAGMENT_KIND_TRAPEZOID};

use super::{
    RunTier, SegmentClip, ShapeDepth, ShapePipelineKey, ShapeTurns, ShapeVariant, ShapeVariantParts,
};
use crate::ablation::ShapeAblation;

// The key of the pipeline that draws a key's records in one word, which the
// table of pipelines hashes and compares and a later launch reads back, to
// build the pipeline ahead of its first frame. The program of rounded clips
// draws flat solid fills under a rect clip too, with the same pixels for
// less: it takes a fill's inside whole. On wasm, the dithered rounded
// path-slice program draws undithered rounded path slices too, with identical
// pixels, dropping a cold WebGL link; native keeps them apart so Mali-G31 and
// Mali-G76 do not pay extra fragment cycles when no WebGL link is saved.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PackedShapeKey(u64);

impl PackedShapeKey {
    pub(crate) const DISK_LAYOUT: [u8; 8] = *b"CPKEY003";

    pub(crate) fn bits(self) -> u64 {
        self.0
    }

    // The key packed into `packed`, or `None` for a number no key packs to.
    pub(crate) fn unpack(packed: u64) -> Option<ShapePipelineKey> {
        let mut bits = KeyReader(packed);
        let blend_mode = *BlendMode::ALL.get(usize::try_from(bits.take(5)).ok()?)?;
        let tier = match bits.take(2) {
            0 => RunTier::Store,
            1 => RunTier::Arena,
            2 => RunTier::Either,
            _ => return None,
        };
        let kinds = bits.take_kinds()?;
        let brush = bits.take_byte();
        let solid = bits.take_flag();
        let clip = match bits.take(2) {
            0 => SegmentClip::Untested,
            1 => SegmentClip::Tested,
            2 => SegmentClip::Rounded,
            _ => return None,
        };
        let interior = bits.take_flag();
        let dither = bits.take_flag();
        let ablation = ShapeAblation {
            material: bits.take_flag(),
            fill: bits.take_flag(),
        };
        let turns = match bits.take(2) {
            0 => ShapeTurns::None,
            1 => ShapeTurns::All,
            2 => ShapeTurns::Mixed,
            _ => return None,
        };
        let depth = match bits.take(2) {
            0 => ShapeDepth::Off,
            1 => ShapeDepth::Tested,
            2 => ShapeDepth::Interior,
            _ => return None,
        };
        (bits.0 == 0).then_some(ShapePipelineKey {
            blend_mode,
            tier,
            variant: ShapeVariant::from_parts(ShapeVariantParts {
                kinds,
                brush,
                solid,
                clip,
                interior,
                dither,
                ablation,
            }),
            turns,
            depth,
        })
    }
}

impl From<ShapePipelineKey> for PackedShapeKey {
    #[inline]
    fn from(key: ShapePipelineKey) -> Self {
        let mut bits = KeyWriter::default();
        bits.put(key.blend_mode as u64, 5);
        bits.put(key.tier as u64, 2);
        let variant = key.variant;
        let ablation = variant.ablation();
        bits.put(u64::from(variant.kinds()), KIND_BITS);
        bits.put_byte(variant.brush());
        bits.put(u64::from(variant.solid()), 1);
        bits.put(
            match variant.clip() {
                SegmentClip::Untested => 0,
                SegmentClip::Tested => 1,
                SegmentClip::Rounded => 2,
            },
            2,
        );
        bits.put(u64::from(variant.interior()), 1);
        bits.put(u64::from(variant.dither()), 1);
        bits.put(u64::from(ablation.material), 1);
        bits.put(u64::from(ablation.fill), 1);
        bits.put(
            match key.turns {
                ShapeTurns::None => 0,
                ShapeTurns::All => 1,
                ShapeTurns::Mixed => 2,
            },
            2,
        );
        bits.put(
            match key.depth {
                ShapeDepth::Off => 0,
                ShapeDepth::Tested => 1,
                ShapeDepth::Interior => 2,
            },
            2,
        );
        // Every draw looks its pipeline up, so widening happens in the word:
        // flat fills under a rect clip widen to rounded clips everywhere, and
        // on wasm undithered rounded path slices join the dithered rounded
        // path-slice program.
        let flat_fields = bits.bits & FLAT_FILL_FIELDS;
        let widens = flat_fields == CLIPPED_FLAT_FILL;
        let dithers = cfg!(target_arch = "wasm32") && flat_fields == UNDITHERED_ROUNDED_SLICE;
        Self(bits.bits + (u64::from(widens) << CLIP_AT) + (u64::from(dithers) << DITHER_AT))
    }
}

// Packs a key's fields into a number, low bit first.
#[derive(Default)]
struct KeyWriter {
    bits: u64,
    width: u32,
}

impl KeyWriter {
    fn put(&mut self, value: u64, width: u32) {
        self.bits |= value << self.width;
        self.width += width;
    }

    fn put_byte(&mut self, value: Option<u8>) {
        self.put(u64::from(value.is_some()), 1);
        self.put(u64::from(value.unwrap_or_default()), 8);
    }
}

// The bits a key's shape kinds take: one per fragment kind.
const KIND_BITS: u32 = FRAGMENT_KIND_TRAPEZOID + 1;

// Where the fields that tell a flat fill start: its kinds follow the blend mode
// and the tier, and its other fields follow the brush.
const KINDS_AT: u32 = 5 + 2;
const SOLID_AT: u32 = KINDS_AT + KIND_BITS + 9;
const CLIP_AT: u32 = SOLID_AT + 1;
const DITHER_AT: u32 = CLIP_AT + 3;
const TURNS_AT: u32 = DITHER_AT + 3;
const FLAT_FILL_FIELDS: u64 = (((1 << KIND_BITS) - 1) << KINDS_AT)
    | (1 << SOLID_AT)
    | (3 << CLIP_AT)
    | (1 << DITHER_AT)
    | (3 << TURNS_AT);
// A solid, undithered and unturned fill under a rect clip.
const CLIPPED_FLAT_FILL: u64 =
    (1 << (KINDS_AT + FRAGMENT_KIND_FILL)) | (1 << SOLID_AT) | (1 << CLIP_AT);
// A solid, undithered and unturned path fill under a rounded clip.
const UNDITHERED_ROUNDED_SLICE: u64 =
    (1 << (KINDS_AT + FRAGMENT_KIND_TRAPEZOID)) | (1 << SOLID_AT) | (2 << CLIP_AT);

// Unpacks what [`KeyWriter`] packed, low bit first.
struct KeyReader(u64);

impl KeyReader {
    fn take(&mut self, width: u32) -> u64 {
        let value = self.0 & ((1 << width) - 1);
        self.0 >>= width;
        value
    }

    fn take_flag(&mut self) -> bool {
        self.take(1) == 1
    }

    fn take_byte(&mut self) -> Option<u8> {
        let present = self.take_flag();
        let value = u8::try_from(self.take(8)).ok()?;
        present.then_some(value)
    }

    fn take_kinds(&mut self) -> Option<u8> {
        u8::try_from(self.take(KIND_BITS))
            .ok()
            .filter(|kinds| *kinds != 0)
    }
}
