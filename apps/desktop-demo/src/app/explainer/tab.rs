// The Explainer tab: a scrolling article whose sections are scenes drawn
// from live composables. A section is one or more window heights tall; a
// section's scene runs only while some of it shows.

use std::sync::Once;

use cranpose_core::{derivedStateOf, remember};
use cranpose_ui::{
    composable, request_scene_warm_ups, request_shader_warm_ups, space::Multisample, Alignment,
    Box, BoxSpec, BoxWithConstraints, BoxWithConstraintsScope, Brush, Button, ButtonSpec, Canvas,
    Color, Column, ColumnSpec, LinearArrangement, Modifier, Point, Row, RowSpec, RuntimeShader,
    SceneWarmUp, ScrollState, Size, Stroke, StrokeCap, Text, VerticalAlignment,
};

use super::{
    card, chocolate, cord, curtain, drawing_board, floor,
    how::{HowSection, HOW_PAGES},
    lamp::{LampSection, LAMP_PAGES},
    lettering::strong,
    melt::{MeltSection, MELT_PAGES},
    page::{self, PageSection, PAGE_PAGES},
    paint::{PaintSection, PAINT_PAGES},
    photo_print, plaster, plate,
    pool::{self, PoolSection, POOL_PAGES},
    silk::{self, SilkSection, SILK_PAGES},
    skirting,
    stage::STAGE_LIGHT,
    stamp,
    stamps::{self, StampsSection, STAMPS_PAGES},
    sweep,
};

// The sections, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Paint,
    Stamps,
    Silk,
    Melt,
    Lamp,
    How,
    Pool,
    Page,
}

impl Section {
    // How many window heights the section takes.
    fn pages(self) -> f32 {
        match self {
            Self::Paint => PAINT_PAGES,
            Self::Stamps => STAMPS_PAGES,
            Self::Silk => SILK_PAGES,
            Self::Melt => MELT_PAGES,
            Self::Lamp => LAMP_PAGES,
            Self::How => HOW_PAGES,
            Self::Pool => POOL_PAGES,
            Self::Page => PAGE_PAGES,
        }
    }
}

const SECTIONS: [Section; 8] = [
    Section::Paint,
    Section::Stamps,
    Section::Silk,
    Section::How,
    Section::Melt,
    Section::Lamp,
    Section::Pool,
    Section::Page,
];
const PILL: Color = Color(0.07, 0.08, 0.16, 0.92);

// Requests scene and effect pipelines for sections below the title page in
// scroll order so they compile and link outside frames before scrolling in.
fn warm_sections_ahead() {
    static WARM_UP: Once = Once::new();
    WARM_UP.call_once(|| {
        let soft = Some(STAGE_LIGHT);
        let stage = |light| SceneWarmUp::Stage {
            light,
            multisample: Multisample::X4,
        };
        let shaded = |shader, light, solid| SceneWarmUp::Shaded {
            shader,
            light,
            multisample: Multisample::X4,
            solid,
        };
        request_scene_warm_ups([
            stage(None),
            shaded(stamps::marigold_shader(), None, true),
            shaded(stamp::paper_shader(), None, true),
            stage(soft),
            shaded(card::paper_shader(), soft, true),
            shaded(curtain::brass_shader(), soft, true),
            shaded(curtain::silk_shader(), soft, true),
            shaded(stamps::marigold_shader(), soft, true),
            shaded(stamp::paper_shader(), soft, true),
            shaded(sweep::shader(), soft, true),
            shaded(drawing_board::shader(), soft, true),
            shaded(photo_print::shader(), soft, true),
            shaded(cord::shader(), soft, false),
            shaded(plaster::shader(), None, true),
            shaded(chocolate::poured_shader(), None, false),
            shaded(floor::shader(), None, true),
            shaded(skirting::shader(), None, true),
            shaded(pool::shader(), None, true),
            shaded(page::cotton_shader(), soft, true),
        ]);
        request_shader_warm_ups([
            RuntimeShader::from_shared_source(silk::halftone_source()),
            RuntimeShader::from_shared_source(chocolate::source()),
            RuntimeShader::from_shared_source(plate::source()),
        ]);
    });
}

#[composable]
pub(crate) fn ExplainerTab() {
    warm_sections_ahead();
    let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
    BoxWithConstraints(Modifier::empty().fill_max_size(), move |scope| {
        let constraints = scope.constraints();
        let finite = |extent: f32| if extent.is_finite() { extent } else { 800.0 };
        let size = Size::new(
            finite(constraints.max_width),
            finite(constraints.max_height),
        );
        Box(
            Modifier::empty().fill_max_size(),
            BoxSpec {
                content_alignment: Alignment::BOTTOM_CENTER,
                ..BoxSpec::default()
            },
            move || {
                Column(
                    Modifier::empty()
                        .fill_max_size()
                        .vertical_scroll(scroll, false),
                    ColumnSpec::default(),
                    move || {
                        let mut top = 0.0;
                        for section in SECTIONS {
                            SectionAt(section, size, scroll, top);
                            top += section.pages() * size.height;
                        }
                    },
                );
                ScrollPill(scroll, size.height);
            },
        );
    });
}

#[composable]
fn SectionAt(section: Section, size: Size, scroll: ScrollState, top: f32) {
    let height = section.pages() * size.height;
    let shows = match section {
        Section::Paint | Section::Stamps => false,
        _ => derivedStateOf(move || {
            let offset = scroll.value();
            offset > top - size.height && offset < top + height
        })
        .get(),
    };
    match section {
        Section::Paint => {
            PaintSection(size, scroll, (top, top + height));
        }
        Section::Stamps => StampsSection(size, scroll, top),
        Section::Silk => SilkSection(size, scroll, top, shows),
        Section::Melt => MeltSection(size, scroll, top, shows),
        Section::Lamp => LampSection(size, scroll, top, shows),
        Section::How => HowSection(size, scroll, top, shows),
        Section::Pool => PoolSection(size, shows),
        Section::Page => PageSection(size, shows),
    }
}

// The pill at the foot of the window that moves the article on a window
// height.
#[composable(no_skip)]
fn ScrollPill(scroll: ScrollState, page_height: f32) {
    Button(
        Modifier::empty()
            .padding_each(0.0, 0.0, 0.0, 18.0)
            .rounded_corners(18.0)
            .background(PILL)
            .padding_symmetric(16.0, 8.0),
        ButtonSpec::default(),
        move || {
            let page = (scroll.value_non_reactive() / page_height.max(1.0)).floor() + 1.0;
            scroll.animate_scroll_to(page * page_height);
        },
        || {
            Row(
                Modifier::empty(),
                RowSpec::new()
                    .horizontal_arrangement(LinearArrangement::SpacedBy(8.0))
                    .vertical_alignment(VerticalAlignment::CenterVertically),
                || {
                    Text("Scroll", Modifier::empty(), strong(15.0, Color::WHITE));
                    Canvas(Modifier::empty().size_points(12.0, 12.0), |scope| {
                        let stroke = Stroke::new(2.0).with_cap(StrokeCap::Round);
                        let brush = Brush::solid(Color::WHITE);
                        let (left, middle, right) = (
                            Point::new(2.0, 4.0),
                            Point::new(6.0, 8.5),
                            Point::new(10.0, 4.0),
                        );
                        scope.draw_line(brush.clone(), left, middle, stroke);
                        scope.draw_line(brush, middle, right, stroke);
                    });
                },
            );
        },
    );
}
