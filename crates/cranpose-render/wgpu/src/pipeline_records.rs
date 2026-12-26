//! The pipelines recent launches drew with, as the pipeline cache file keeps
//! them: the next launch builds the last first screen's ahead of its first
//! frame, and after an update every recent one once that frame is drawn.

/// One runtime shader pipeline as its draw named it: the shader's source and
/// override set, and the overrides it compiled with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShaderPipelineRecord {
    pub(crate) source: u64,
    pub(crate) overrides: u64,
    pub(crate) constants: Vec<(String, f64)>,
}

/// A recorded pipeline: how many launches since one drew with it, and
/// whether the last launch drew its first screen with it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Recorded<T> {
    pub(crate) entry: T,
    pub(crate) age: u8,
    pub(crate) first_screen: bool,
}

impl<T> Recorded<T> {
    pub(crate) fn as_ref(&self) -> Recorded<&T> {
        Recorded {
            entry: &self.entry,
            age: self.age,
            first_screen: self.first_screen,
        }
    }

    pub(crate) fn map<U>(self, f: impl FnOnce(T) -> U) -> Recorded<U> {
        Recorded {
            entry: f(self.entry),
            age: self.age,
            first_screen: self.first_screen,
        }
    }
}

/// Recorded pipelines: shapes by their keys' bits, runtime shader
/// pipelines, and fixed pipelines by their labels, as `F`.
#[derive(Default)]
pub(crate) struct RecordedPipelines<F> {
    pub(crate) shapes: Vec<Recorded<u64>>,
    pub(crate) shaders: Vec<Recorded<ShaderPipelineRecord>>,
    pub(crate) fixed: Vec<Recorded<F>>,
    // What `DrawCosts` learned from the heavy draws of the app's shaders.
    pub(crate) draw_costs: Vec<u8>,
    // True when loaded from another build's cache file whose compiled driver
    // blob was discarded, so uncompiled shader records are not re-emitted as
    // trusted hits under this build's cache key.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) from_other_build: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl<F> RecordedPipelines<F> {
    // Whether no launch recorded anything: the first screen is unknown, which
    // is not an empty one.
    pub(crate) fn is_empty(&self) -> bool {
        self.shapes.is_empty() && self.shaders.is_empty() && self.fixed.is_empty()
    }

    pub(crate) fn has_first_screen(&self) -> bool {
        self.shapes.iter().any(|shape| shape.first_screen)
            || self.shaders.iter().any(|shader| shader.first_screen)
            || self.fixed.iter().any(|fixed| fixed.first_screen)
    }
}

/// The recorded pipelines besides the last first screen's shapes, which the
/// file keeps ahead of this section.
pub(crate) type PipelineRecords = RecordedPipelines<String>;

/// Opens the records' section of the cache file.
const SECTION: &[u8; 4] = b"RSP5";

/// Opens a first screen's pipelines, written by one launch for another to
/// build before its first frame: the layout of the shape keys they name,
/// the backend that drew them, which picks the keys, the width and height
/// of the target the first frame drew to in logical pixels, then a records
/// section of the first screen's entries.
const FIRST_SCREEN: &[u8; 4] = b"CPF3";

// Opens pipelines drawn after the first screen on one backend.
const VISITED: &[u8; 4] = b"CPV1";

// Caps distinct viewport sets kept per browser build in IndexedDB.
pub(crate) const MAX_FIRST_SCREEN_VIEWPORTS: usize = 4;

// Opens the draw costs behind the lists of a section that has some.
const DRAW_COSTS: &[u8; 4] = b"GDC1";

// Caps distinct visited-screen pipelines kept per kind in IndexedDB.
const MAX_VISITED_PER_KIND: usize = 128;

type SectionKey = (u8, (u32, u32));

struct FirstScreenSection<'a> {
    layout: [u8; 8],
    backend: u8,
    viewport: (u32, u32),
    raw: &'a [u8],
    records: PipelineRecords,
}

fn parse_first_screen_section(bytes: &[u8]) -> Option<(FirstScreenSection<'_>, &[u8])> {
    let (layout, section) = bytes
        .strip_prefix(FIRST_SCREEN.as_slice())
        .and_then(<[u8]>::split_first_chunk::<8>)?;
    let (&backend, section) = section.split_first()?;
    let (width, section) = section.split_first_chunk::<4>()?;
    let (height, section) = section.split_first_chunk::<4>()?;
    let (records, rest) = decode(section)?;
    let consumed = bytes.len() - rest.len();
    Some((
        FirstScreenSection {
            layout: *layout,
            backend,
            viewport: (u32::from_le_bytes(*width), u32::from_le_bytes(*height)),
            raw: &bytes[..consumed],
            records,
        },
        rest,
    ))
}

/// The first screen's entries of `drawn`, drawn on `backend` to a target of
/// `viewport` logical pixels, as [`decode_first_screen`] reads them; `None`
/// when one does not fit the layout.
pub(crate) fn encode_first_screen(
    drawn: &RecordedPipelines<&'static str>,
    backend: wgpu::Backend,
    viewport: (u32, u32),
) -> Option<Vec<u8>> {
    let mut bytes = FIRST_SCREEN.to_vec();
    bytes.extend_from_slice(&crate::render::PackedShapeKey::DISK_LAYOUT);
    bytes.push(backend as u8);
    bytes.extend_from_slice(&viewport.0.to_le_bytes());
    bytes.extend_from_slice(&viewport.1.to_le_bytes());
    let shapes: Vec<_> = drawn
        .shapes
        .iter()
        .filter(|shape| shape.first_screen)
        .copied()
        .collect();
    let shaders: Vec<_> = drawn
        .shaders
        .iter()
        .filter(|shader| shader.first_screen)
        .map(Recorded::as_ref)
        .collect();
    let fixed: Vec<_> = drawn
        .fixed
        .iter()
        .filter(|fixed| fixed.first_screen)
        .map(|fixed| fixed.as_ref().map(|label| *label))
        .collect();
    encode(&shapes, &shaders, &fixed, &[], &mut bytes)?;
    Some(bytes)
}

/// The pipelines of the first screen in `bytes` drawn on `backend` to the
/// target nearest `viewport` logical pixels in size, of the sets
/// [`encode_first_screen`] wrote one after another; the last such set of
/// two as near. A set another backend drew, or whose shape keys this build
/// lays out otherwise, is passed over, and reading stops at bytes that open
/// no set.
pub(crate) fn decode_first_screen(
    mut bytes: &[u8],
    backend: wgpu::Backend,
    viewport: (u32, u32),
) -> PipelineRecords {
    let mut nearest: Option<(f64, PipelineRecords)> = None;
    while let Some((section, rest)) = parse_first_screen_section(bytes) {
        if section.layout == crate::render::PackedShapeKey::DISK_LAYOUT
            && section.backend == backend as u8
        {
            let distance = size_distance(section.viewport, viewport);
            if nearest.as_ref().is_none_or(|(best, _)| distance <= *best) {
                nearest = Some((distance, section.records));
            }
        }
        bytes = rest;
    }
    nearest.map_or_default(|(_, set)| set)
}

// Whether `embedded` already covers every first-screen pipeline recorded in
// `recorded` for `backend` and `viewport`, accounting for universal stand-ins
// on web backends so launches with no missing pipelines skip redundant cache writes.
pub(crate) fn first_screen_covered(
    embedded: &[u8],
    recorded: &[u8],
    backend: wgpu::Backend,
    viewport: (u32, u32),
) -> bool {
    let target = decode_first_screen(recorded, backend, viewport);
    if target.shapes.is_empty() && target.shaders.is_empty() && target.fixed.is_empty() {
        return true;
    }
    let have = decode_first_screen(embedded, backend, viewport);
    let stands_in = crate::shape_pipelines::backend_uses_stand_ins(backend);
    let reuses_clip_superset = crate::shape_pipelines::backend_reuses_clip_superset(backend);
    let normalize_shape = |bits: u64| {
        crate::render::PackedShapeKey::unpack(bits).map_or(bits, |key| {
            if stands_in {
                crate::render::PackedShapeKey::from(key.universal()).bits()
            } else {
                crate::render::PackedShapeKey::from(key.drawn_with()).bits()
            }
        })
    };
    let shapes_ok = target.shapes.iter().all(|need| {
        let need_key = normalize_shape(need.entry);
        if have
            .shapes
            .iter()
            .any(|got| normalize_shape(got.entry) == need_key)
        {
            return true;
        }
        reuses_clip_superset
            && crate::render::PackedShapeKey::unpack(need_key).is_some_and(|key| {
                key.clip_supersets().into_iter().flatten().any(|superset| {
                    let bits = crate::render::PackedShapeKey::from(superset).bits();
                    have.shapes.iter().any(|got| got.entry == bits)
                })
            })
    });
    let shaders_ok = target
        .shaders
        .iter()
        .all(|need| have.shaders.iter().any(|got| got.entry == need.entry));
    let fixed_ok = target
        .fixed
        .iter()
        .all(|need| have.fixed.iter().any(|got| got.entry == need.entry));
    shapes_ok && shaders_ok && fixed_ok
}

// Replaces any stored section matching `updated`'s backend and viewport while
// keeping up to `max_sets` valid sections for the current shape key layout.
pub(crate) fn upsert_first_screen(existing: &[u8], updated: &[u8], max_sets: usize) -> Vec<u8> {
    if max_sets == 0 {
        return Vec::new();
    }
    let layout = crate::render::PackedShapeKey::DISK_LAYOUT;
    let replacement = parse_first_screen_section(updated)
        .filter(|(section, rest)| rest.is_empty() && section.layout == layout)
        .map(|(section, _)| ((section.backend, section.viewport), section.raw));
    let mut kept: Vec<(SectionKey, &[u8])> = Vec::new();
    let mut cursor = existing;
    while let Some((section, rest)) = parse_first_screen_section(cursor) {
        if section.layout == layout {
            let key = (section.backend, section.viewport);
            if replacement.is_none_or(|(target, _)| target != key) {
                kept.retain(|(seen, _)| *seen != key);
                kept.push((key, section.raw));
            }
        }
        cursor = rest;
    }
    let keep_prior = if replacement.is_some() {
        max_sets - 1
    } else {
        max_sets
    };
    if kept.len() > keep_prior {
        kept.drain(..kept.len() - keep_prior);
    }
    let mut merged = Vec::new();
    for (_, raw) in kept {
        merged.extend_from_slice(raw);
    }
    if let Some((_, raw)) = replacement {
        merged.extend_from_slice(raw);
    }
    merged
}

// Decodes visited-screen records written by `merge_visited` for `backend`.
pub(crate) fn decode_visited(bytes: &[u8], backend: wgpu::Backend) -> PipelineRecords {
    let Some((layout, section)) = bytes
        .strip_prefix(VISITED.as_slice())
        .and_then(<[u8]>::split_first_chunk::<8>)
    else {
        return PipelineRecords::default();
    };
    let Some((&drawn_on, section)) = section.split_first() else {
        return PipelineRecords::default();
    };
    if *layout != crate::render::PackedShapeKey::DISK_LAYOUT || drawn_on != backend as u8 {
        return PipelineRecords::default();
    }
    decode(section)
        .filter(|(_, rest)| rest.is_empty())
        .map_or_default(|(records, _)| records)
}

// Merges `drawn` pipelines seen after the first screen onto `existing`.
pub(crate) fn merge_visited(
    existing: &[u8],
    drawn: &RecordedPipelines<&'static str>,
    backend: wgpu::Backend,
) -> Option<Vec<u8>> {
    let mut merged = decode_visited(existing, backend);
    extend_unique(
        &mut merged.shapes,
        drawn.shapes.iter().filter(|shape| !shape.first_screen),
        |entry| *entry,
    );
    extend_unique(
        &mut merged.shaders,
        drawn.shaders.iter().filter(|shader| !shader.first_screen),
        Clone::clone,
    );
    extend_unique(
        &mut merged.fixed,
        drawn.fixed.iter().filter(|fixed| !fixed.first_screen),
        |label| (*label).to_owned(),
    );
    if merged.shapes.is_empty() && merged.shaders.is_empty() && merged.fixed.is_empty() {
        return None;
    }
    let mut bytes = VISITED.to_vec();
    bytes.extend_from_slice(&crate::render::PackedShapeKey::DISK_LAYOUT);
    bytes.push(backend as u8);
    let shaders: Vec<_> = merged.shaders.iter().map(Recorded::as_ref).collect();
    let fixed: Vec<_> = merged
        .fixed
        .iter()
        .map(|fixed| fixed.as_ref().map(String::as_str))
        .collect();
    let draw_costs = last_learned(&drawn.draw_costs, &merged.draw_costs);
    encode(&merged.shapes, &shaders, &fixed, draw_costs, &mut bytes)?;
    Some(bytes)
}

// What a launch leaves to the next one: all that it knows, which holds what it
// started with, or the `earlier` knowledge where it has none.
pub(crate) fn last_learned<'a>(own: &'a [u8], earlier: &'a [u8]) -> &'a [u8] {
    if own.is_empty() { earlier } else { own }
}

fn extend_unique<'a, T, U: 'a>(
    dst: &mut Vec<Recorded<T>>,
    src: impl Iterator<Item = &'a Recorded<U>>,
    mut convert: impl FnMut(&U) -> T,
) where
    T: PartialEq<U>,
{
    for record in src {
        if !dst.iter().any(|seen| seen.entry == record.entry) {
            dst.push(Recorded {
                entry: convert(&record.entry),
                age: 0,
                first_screen: false,
            });
        }
    }
    if dst.len() > MAX_VISITED_PER_KIND {
        dst.drain(..dst.len() - MAX_VISITED_PER_KIND);
    }
}

/// How far apart two target sizes are: by how many times wider and how many
/// times taller one is than the other.
fn size_distance(drawn: (u32, u32), viewport: (u32, u32)) -> f64 {
    let times = |a: u32, b: u32| (f64::from(a.max(1)) / f64::from(b.max(1))).ln().abs();
    times(drawn.0, viewport.0) + times(drawn.1, viewport.1)
}

// Appends a section holding the records to `bytes`, or `None` when one of
// them does not fit the layout.
#[inline(never)]
pub(crate) fn encode(
    shapes: &[Recorded<u64>],
    shaders: &[Recorded<&ShaderPipelineRecord>],
    fixed: &[Recorded<&str>],
    draw_costs: &[u8],
    bytes: &mut Vec<u8>,
) -> Option<()> {
    bytes.extend_from_slice(SECTION);
    put_list(bytes, shapes, |bytes, &key| {
        bytes.extend_from_slice(&key.to_le_bytes());
        Some(())
    })?;
    put_list(bytes, shaders, |bytes, &record| {
        bytes.extend_from_slice(&record.source.to_le_bytes());
        bytes.extend_from_slice(&record.overrides.to_le_bytes());
        bytes.extend_from_slice(&u16::try_from(record.constants.len()).ok()?.to_le_bytes());
        for (name, value) in &record.constants {
            put_name(bytes, name)?;
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        Some(())
    })?;
    put_list(bytes, fixed, |bytes, &label| put_name(bytes, label))?;
    if !draw_costs.is_empty() {
        bytes.extend_from_slice(DRAW_COSTS);
        bytes.extend_from_slice(&u32::try_from(draw_costs.len()).ok()?.to_le_bytes());
        bytes.extend_from_slice(draw_costs);
    }
    Some(())
}

// Appends the count of `records`, then each entry `put` writes followed by
// its age and first-screen flag in one byte.
fn put_list<T>(
    bytes: &mut Vec<u8>,
    records: &[Recorded<T>],
    mut put: impl FnMut(&mut Vec<u8>, &T) -> Option<()>,
) -> Option<()> {
    let count_at = bytes.len();
    bytes.extend_from_slice(&[0; 4]);
    let mut count = 0_u32;
    for record in records {
        put(bytes, &record.entry)?;
        let age = (record.age < 0x80).then_some(record.age)?;
        bytes.push(age << 1 | u8::from(record.first_screen));
        count = count.checked_add(1)?;
    }
    bytes
        .get_mut(count_at..count_at + 4)?
        .copy_from_slice(&count.to_le_bytes());
    Some(())
}

fn put_name(bytes: &mut Vec<u8>, name: &str) -> Option<()> {
    bytes.push(u8::try_from(name.len()).ok()?);
    bytes.extend_from_slice(name.as_bytes());
    Some(())
}

/// The records the section at the start of `bytes` holds and the bytes
/// after it, or `None` when `bytes` opens no section.
pub(crate) fn decode(bytes: &[u8]) -> Option<(PipelineRecords, &[u8])> {
    let mut reader = Reader(bytes.strip_prefix(SECTION.as_slice())?);
    let shapes = reader.list(Reader::u64)?;
    let shaders = reader.list(|reader| {
        let source = reader.u64()?;
        let overrides = reader.u64()?;
        let constants = (0..reader.u16()?)
            .map(|_| Some((reader.name()?, f64::from_le_bytes(reader.take()?))))
            .collect::<Option<Vec<_>>>()?;
        Some(ShaderPipelineRecord {
            source,
            overrides,
            constants,
        })
    })?;
    let fixed = reader.list(Reader::name)?;
    let mut draw_costs = Vec::new();
    if let Some(rest) = reader.0.strip_prefix(DRAW_COSTS.as_slice()) {
        reader.0 = rest;
        let len = reader.u32()? as usize;
        let (known, rest) = reader.0.split_at_checked(len)?;
        draw_costs.extend_from_slice(known);
        reader.0 = rest;
    }
    Some((
        PipelineRecords {
            shapes,
            shaders,
            fixed,
            draw_costs,
            #[cfg(not(target_arch = "wasm32"))]
            from_other_build: false,
        },
        reader.0,
    ))
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }

    /// A count, then that many entries each followed by its mark.
    fn list<T>(
        &mut self,
        mut entry: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<Recorded<T>>> {
        (0..self.u32()?)
            .map(|_| {
                let entry = entry(self)?;
                let [mark] = self.take()?;
                Some(Recorded {
                    entry,
                    age: mark >> 1,
                    first_screen: mark & 1 == 1,
                })
            })
            .collect()
    }

    fn name(&mut self) -> Option<String> {
        let [len] = self.take()?;
        let (name, rest) = self.0.split_at_checked(usize::from(len))?;
        self.0 = rest;
        String::from_utf8(name.to_vec()).ok()
    }
}
