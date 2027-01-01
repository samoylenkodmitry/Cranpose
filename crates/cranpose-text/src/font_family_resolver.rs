#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::{cmp::Ordering, ops::Range};

use cranpose_ui_graphics::shared_sort;
use smallvec::SmallVec;

use crate::{
    font::{FontFamily, FontStyle, FontWeight},
    font_fallback::{ChainFace, FallbackChain, MissingGlyph, draws_plainly},
    han_forms::{HanForms, takes_han_forms},
    han_region::may_write_han,
    typeface::{FontFamilyKey, Typeface},
};

/// The family, weight and style text asks of a typeface.
#[derive(Clone, Copy, Debug)]
pub struct FontRequest<'a> {
    /// The family to draw with. `FontFamily::Default`, and a family no
    /// typeface belongs to, draw with the families in the order they were
    /// given.
    pub family: &'a FontFamily,
    /// The weight to draw with.
    pub weight: FontWeight,
    /// The style to draw with.
    pub style: FontStyle,
}

/// The typefaces text resolves against, grouped into families: Compose's
/// `FontFamily.Resolver`.
///
/// Typefaces registered under one `FontFamily`, or read from fonts that name
/// the same family, form one family. A request draws with the requested
/// family first, then with every other family in the order its first typeface
/// was given; within a family it takes the typefaces Compose's `FontMatcher`
/// picks for the weight and style. As in Android's text stack, each character
/// of a text goes to the first of these typefaces that maps it, the marks and
/// joiners of a cluster go with their base, and punctuation and spaces stay
/// in the typeface of the word before them when that typeface has them; emoji
/// go to color typefaces first, other text to plain ones. Han characters in a
/// language that writes them go to a typeface that draws the language's forms
/// before other families than the requested one: a font shows whose forms it
/// draws by the design languages of its `meta` table, a family name that ends
/// in a region, as in Noto Sans JP, or its one Han code page.
pub struct FontFamilyResolver {
    // Grouped by family, the families in the order their first typeface came.
    typefaces: Box<[Typeface]>,
    families: Box<[Family]>,
    // Monotonic id so short-ASCII caches distinguish resolvers cleanly even if
    // a new resolver is built at the same address without `forget_faces`.
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    id: usize,
    // Optional callback invoked when no typeface covers a non-ignorable character.
    missing_glyph: Option<fn(char, Option<&str>)>,
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
static NEXT_RESOLVER_ID: AtomicUsize = AtomicUsize::new(1);

struct Family {
    typefaces: Range<usize>,
    registered: Option<FontFamilyKey>,
    // The closest typeface to each weight of a whole hundred from 100 to
    // 900, upright then italic: what most text asks for, scored once.
    closest: [usize; 18],
}

// The weights `closest` keeps the typefaces of.
const HUNDREDS: [u16; 9] = [100, 200, 300, 400, 500, 600, 700, 800, 900];

// Where `closest` keeps the typeface of `weight` and `style`, when the
// weight is a whole hundred from 100 to 900.
fn closest_slot(weight: u16, style: FontStyle) -> Option<usize> {
    let hundreds = usize::from(weight / 100);
    (weight.is_multiple_of(100) && (1..=9).contains(&hundreds))
        .then(|| hundreds - 1 + 9 * usize::from(style == FontStyle::Italic))
}

// The index of the first of the numbered typefaces of a family closest to
// `weight` and `style`, each scored once.
fn closest<'a>(
    members: impl Iterator<Item = (usize, &'a Typeface)>,
    weight: u16,
    style: FontStyle,
) -> usize {
    let requested = f32::from(weight);
    members
        .map(|(index, typeface)| (MatchScore::of(typeface, requested, style), index))
        .min_by(|a, b| a.0.cmp(b.0))
        .map_or(0, |(_, index)| index)
}

impl FontFamilyResolver {
    /// Groups `typefaces` into families, keeping the order in which each
    /// family's first typeface comes.
    pub fn new(typefaces: impl IntoIterator<Item = Typeface>) -> Self {
        let mut numbered: Vec<(usize, Typeface)> = Vec::new();
        let mut first_of_family: Vec<usize> = Vec::new();
        for typeface in typefaces {
            let family = first_of_family
                .iter()
                .position(|&first| same_family(&numbered[first].1, &typeface))
                .unwrap_or_else(|| {
                    first_of_family.push(numbered.len());
                    first_of_family.len() - 1
                });
            numbered.push((family, typeface));
        }
        shared_sort::sort_by(&mut numbered, |a, b| a.0.cmp(&b.0));
        let mut families = Vec::with_capacity(first_of_family.len());
        let mut start = 0;
        for members in numbered.chunk_by(|a, b| a.0 == b.0) {
            let numbered = || (start..).zip(members.iter().map(|(_, typeface)| typeface));
            families.push(Family {
                typefaces: start..start + members.len(),
                registered: members[0].1.registered_family(),
                closest: std::array::from_fn(|slot| {
                    let style = if slot < 9 {
                        FontStyle::Normal
                    } else {
                        FontStyle::Italic
                    };
                    closest(numbered(), HUNDREDS[slot % 9], style)
                }),
            });
            start += members.len();
        }
        Self {
            typefaces: numbered.into_iter().map(|(_, typeface)| typeface).collect(),
            families: families.into_boxed_slice(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
            id: NEXT_RESOLVER_ID.fetch_add(1, AtomicOrdering::Relaxed),
            missing_glyph: None,
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn id(&self) -> usize {
        self.id
    }

    /// Registers a callback invoked whenever fallback resolution encounters a
    /// non-ignorable character that none of the loaded typefaces cover, with
    /// the character and the BCP 47 tag of the text's language, when it has one.
    ///
    /// Hosts can use this hook to lazily install platform fallback fonts on
    /// demand without loading unused scripts at startup.
    pub fn with_missing_glyph_handler(mut self, handler: fn(char, Option<&str>)) -> Self {
        self.missing_glyph = Some(handler);
        self
    }
    /// Every typeface, grouped by family.
    pub fn typefaces(&self) -> &[Typeface] {
        &self.typefaces
    }

    /// The typeface that draws text of `request` where it covers the text,
    /// and sets an empty line's height. `None` when the resolver has no
    /// typefaces.
    pub fn resolve(&self, request: FontRequest<'_>) -> Option<&Typeface> {
        self.primary(request).map(|index| &self.typefaces[index])
    }

    /// Splits `text`, in the language of the BCP 47 tag `language` when one
    /// is known, into runs that one typeface draws, in order, and passes each
    /// run's byte range and typeface to `visit`.
    pub fn runs<'a>(
        &'a self,
        text: &str,
        request: FontRequest<'_>,
        language: Option<&str>,
        mut visit: impl FnMut(Range<usize>, &'a Typeface),
    ) {
        self.typeface_runs(text, request, language, |range, typeface| {
            visit(range, &self.typefaces[typeface]);
        });
    }

    // `runs` with each typeface as its index in `typefaces`.
    pub(crate) fn typeface_runs(
        &self,
        text: &str,
        request: FontRequest<'_>,
        language: Option<&str>,
        mut visit: impl FnMut(Range<usize>, usize),
    ) {
        if self.primary(request).is_none() || text.is_empty() {
            return;
        }
        if let Some(primary) = self.single_run_typeface(text, request, language) {
            visit(0..text.len(), primary);
            return;
        }
        self.fallback_runs(text, request, language, &mut visit);
    }

    // Returns the resolved primary typeface when `text` renders in a single
    // non-fallback run without language-specific Han substitutions.
    #[inline]
    pub(crate) fn single_plain_typeface(
        &self,
        text: &str,
        request: FontRequest<'_>,
    ) -> Option<&Typeface> {
        self.single_run_typeface(text, request, None)
            .map(|primary| &self.typefaces[primary])
    }

    fn single_run_typeface(
        &self,
        text: &str,
        request: FontRequest<'_>,
        language: Option<&str>,
    ) -> Option<usize> {
        if text.is_empty() {
            return None;
        }
        let primary = self.primary(request)?;
        let primary_face = &self.typefaces[primary];
        ((self.typefaces.len() == 1 && self.missing_glyph.is_none())
            || (!primary_face.is_color()
                && draws_plainly(primary_face.coverage(), text)
                && language.is_none_or(|language| {
                    !may_write_han(language)
                        || text.is_ascii()
                        || !draws_other_forms(primary_face, text, request, language)
                })))
        .then_some(primary)
    }

    // `typeface_runs` of a text the primary typeface does not draw alone.
    // Out of line, as most text it does.
    #[inline(never)]
    fn fallback_runs(
        &self,
        text: &str,
        request: FontRequest<'_>,
        language: Option<&str>,
        visit: &mut dyn FnMut(Range<usize>, usize),
    ) {
        self.fallback_chain(request, language).split(text, visit);
    }

    fn primary(&self, request: FontRequest<'_>) -> Option<usize> {
        let wanted = Wanted::of(request.family);
        let family = self
            .families
            .iter()
            .find(|family| wanted.matches(self, family))
            .or_else(|| self.families.first())?;
        let weight = request.weight.value();
        Some(match closest_slot(weight, request.style) {
            Some(slot) => family.closest[slot],
            None => closest(
                family
                    .typefaces
                    .clone()
                    .map(|index| (index, &self.typefaces[index])),
                weight,
                request.style,
            ),
        })
    }

    // The typefaces of each family in fallback order, the closest first and the
    // requested families before the others.
    fn fallback_chain<'a>(
        &'a self,
        request: FontRequest<'_>,
        language: Option<&'a str>,
    ) -> FallbackChain<'a> {
        const REQUESTED: u8 = 3;
        let wanted = Wanted::of(request.family);
        let han = language.map_or(HanForms::NONE, HanForms::of_language);
        let han_rank = move |requested: bool, typeface: &Typeface| {
            if han.is_none() {
                0
            } else if requested && !matches!(wanted, Wanted::Any) {
                REQUESTED
            } else {
                typeface.han_forms().suits(han)
            }
        };
        FallbackChain::new(
            [true, false]
                .into_iter()
                .flat_map(move |requested| {
                    self.families
                        .iter()
                        .filter(move |family| wanted.matches(self, family) == requested)
                        .map(move |family| (requested, family))
                })
                .flat_map(move |(requested, family)| {
                    self.by_closeness(family, request).map(move |index| {
                        let typeface = &self.typefaces[index];
                        ChainFace {
                            index,
                            typeface,
                            han_rank: han_rank(requested, typeface),
                        }
                    })
                }),
            self.missing_glyph
                .map(|handler| MissingGlyph { handler, language }),
        )
    }

    // The typefaces of `family`, first the ones that Compose's `FontMatcher`
    // picks, in the order given: the requested style first, then the requested weight, else
    // lighter ones below 400, heavier ones above 500, and up to 500 before
    // lighter, then heavier ones between. Several typefaces tie when they
    // split one weight and style between them by the characters they cover,
    // as CSS faces with a `unicode-range` do. The others follow: a character
    // that the bold of a family lacks comes from its regular.
    fn by_closeness(
        &self,
        family: &Family,
        request: FontRequest<'_>,
    ) -> impl Iterator<Item = usize> {
        let requested = f32::from(request.weight.value());
        let score =
            move |index: usize| MatchScore::of(&self.typefaces[index], requested, request.style);
        let mut faces: SmallVec<[usize; 4]> = family.typefaces.clone().collect();
        shared_sort::sort_by(&mut faces, |&a, &b| score(a).cmp(score(b)));
        faces.into_iter()
    }
}

// Whether `text` holds Han characters that `primary`, which text of no
// certain family draws with, may draw in the forms of another language than
// its own. Out of line, as most text is in a language that writes none.
#[inline(never)]
fn draws_other_forms(
    primary: &Typeface,
    text: &str,
    request: FontRequest<'_>,
    language: &str,
) -> bool {
    let han = HanForms::of_language(language);
    !han.is_none()
        && matches!(request.family, FontFamily::Default)
        && text.chars().any(takes_han_forms)
        && primary.han_forms().suits(han) < 2
}

fn same_family(a: &Typeface, b: &Typeface) -> bool {
    match (a.registered_family(), b.registered_family()) {
        (Some(a), Some(b)) => a == b,
        (None, None) => a
            .family_names()
            .first()
            .zip(b.family_names().first())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b)),
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum Wanted<'a> {
    Any,
    Named { name: &'a str, key: FontFamilyKey },
    Registered(FontFamilyKey),
}

impl<'a> Wanted<'a> {
    fn of(family: &'a FontFamily) -> Self {
        match family {
            FontFamily::Default => Self::Any,
            FontFamily::Named(name) => Self::Named {
                name,
                key: FontFamilyKey::of(family),
            },
            _ => Self::Registered(FontFamilyKey::of(family)),
        }
    }

    fn matches(self, resolver: &FontFamilyResolver, family: &Family) -> bool {
        match self {
            Self::Any => true,
            Self::Named { name, key } => {
                family.registered == Some(key)
                    || resolver.typefaces[family.typefaces.clone()]
                        .iter()
                        .flat_map(Typeface::family_names)
                        .any(|family| family.eq_ignore_ascii_case(name))
            }
            Self::Registered(key) => family.registered == Some(key),
        }
    }
}

// How far a typeface is from a requested weight and style; less is closer.
#[derive(Clone, Copy)]
struct MatchScore {
    style_differs: bool,
    weight_group: u8,
    weight_distance: f32,
}

impl MatchScore {
    fn of(typeface: &Typeface, requested: f32, style: FontStyle) -> Self {
        let (lightest, heaviest) = typeface.weights();
        let weight = requested.clamp(lightest, heaviest);
        let weight_group = if requested < 400.0 {
            u8::from(weight > requested)
        } else if requested > 500.0 {
            u8::from(weight < requested)
        } else if weight < requested {
            1
        } else if weight <= 500.0 {
            0
        } else {
            2
        };
        Self {
            style_differs: !typeface.draws(style),
            weight_group,
            weight_distance: (weight - requested).abs(),
        }
    }

    fn cmp(self, other: Self) -> Ordering {
        (self.style_differs, self.weight_group)
            .cmp(&(other.style_differs, other.weight_group))
            .then(self.weight_distance.total_cmp(&other.weight_distance))
    }
}
