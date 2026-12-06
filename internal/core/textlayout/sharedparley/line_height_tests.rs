// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: `line-height` of a `StyledText`, the height of every line in logical pixels
//! (Telegram Desktop's `style::TextStyle::lineHeight`), for layout, hit-testing, selection,
//! inline images and the trailing box.

use super::shaping::LayoutWithoutLineBreaksBuilder;
use super::tests::test_font_context;
use super::*;
use crate::graphics::{Image, Rgba8Pixel, SharedPixelBuffer};
use crate::styled_text::{StyledText, StyledTextImage, StyledTextStyle};

const FONT_SIZE: f32 = 13.;

fn builder(line_height: Option<f32>, scale_factor: f32) -> LayoutWithoutLineBreaksBuilder {
    let font_request = FontRequest {
        family: Some("Inter".into()),
        pixel_size: Some(LogicalLength::new(FONT_SIZE)),
        ..Default::default()
    };
    LayoutWithoutLineBreaksBuilder::new(
        Some(font_request),
        None,
        TextWrap::WordWrap,
        None,
        ScaleFactor::new(scale_factor),
    )
    .with_line_height(line_height.map(LogicalLength::new))
}

fn layout_with(
    builder: LayoutWithoutLineBreaksBuilder,
    text: PlainOrStyledText,
    width: Option<f32>,
) -> Layout {
    let mut font_ctx = test_font_context();
    let scale_factor = builder.scale_factor;
    let paragraphs = create_text_paragraphs(&builder, &mut font_ctx, text, Color::default());
    layout(
        &builder,
        &mut font_ctx,
        paragraphs,
        scale_factor,
        LayoutOptions { max_width: width.map(LogicalLength::new), ..Default::default() },
        None,
    )
}

fn layout_plain(text: &str, line_height: Option<f32>, width: Option<f32>) -> Layout {
    layout_with(builder(line_height, 1.), PlainOrStyledText::Plain(text.into()), width)
}

/// Every line of the layout: (top of its paragraph, its metrics).
fn lines(layout: &Layout) -> Vec<(f32, parley::layout::LineMetrics)> {
    layout
        .paragraphs
        .iter()
        .flat_map(|paragraph| {
            paragraph.layout.lines().map(|line| (paragraph.y.get(), *line.metrics()))
        })
        .collect()
}

fn assert_near(actual: f32, expected: f32, what: &str) {
    assert!((actual - expected).abs() < 0.01, "{what}: {actual} != {expected}");
}

const WRAPPING: &str = "The quick brown fox jumps over the lazy dog\nand the second paragraph";

#[test]
fn every_line_gets_the_line_height() {
    let layout = layout_plain(WRAPPING, Some(18.), Some(120.));
    let lines = lines(&layout);
    assert!(lines.len() >= 4, "the text should wrap: {} lines", lines.len());
    for (index, (paragraph_top, metrics)) in lines.iter().enumerate() {
        assert_near(metrics.line_height, 18., "line height");
        // Lines follow each other 18 px apart, across paragraphs as well.
        assert_near(paragraph_top + metrics.block_min_coord, 18. * index as f32, "line top");
    }
    assert_near(layout.height.get(), 18. * lines.len() as f32, "layout height");
}

#[test]
fn the_leading_is_split_above_and_below_the_glyphs() {
    let natural = layout_plain("Hello", None, None);
    let natural_line = lines(&natural)[0].1;
    let natural_height = natural_line.line_height;
    assert_near(natural.height.get(), natural_height, "natural height");

    for line_height in [natural_height + 4., natural_height - 2.] {
        let layout = layout_plain("Hello", Some(line_height), None);
        let line = lines(&layout)[0].1;
        assert_near(line.line_height, line_height, "line height");
        let half_leading = (line_height - natural_height) / 2.;
        assert_near(line.baseline, natural_line.baseline + half_leading, "baseline");
    }
}

#[test]
fn without_a_line_height_nothing_changes() {
    let with_none = layout_plain(WRAPPING, None, Some(120.));
    let with_factor = layout_with(
        LayoutWithoutLineBreaksBuilder::new(
            Some(FontRequest {
                family: Some("Inter".into()),
                pixel_size: Some(LogicalLength::new(FONT_SIZE)),
                ..Default::default()
            }),
            None,
            TextWrap::WordWrap,
            None,
            ScaleFactor::new(1.),
        ),
        PlainOrStyledText::Plain(WRAPPING.into()),
        Some(120.),
    );
    assert_eq!(with_none.height, with_factor.height);
    let (a, b) = (lines(&with_none), lines(&with_factor));
    assert_eq!(a.len(), b.len());
    for ((_, a), (_, b)) in a.iter().zip(&b) {
        assert_eq!(a.line_height, b.line_height);
        assert_eq!(a.baseline, b.baseline);
    }
}

#[test]
fn the_line_height_scales_with_the_scale_factor() {
    let layout =
        layout_with(builder(Some(18.), 2.), PlainOrStyledText::Plain("Hello".into()), None);
    assert_near(lines(&layout)[0].1.line_height, 36., "physical line height");
    assert_near(layout.height.get(), 36., "physical layout height");
}

#[test]
fn styled_spans_keep_the_line_height() {
    // Bold, italic and a link sit on lines of the same height. (A span in a font of other
    // proportions, such as inline code, can still stretch a line, as in CSS: its own line box
    // is centered on its own glyphs.)
    let text =
        StyledText::from_markdown("Hello **bold** *italic* [link](https://example.com)").unwrap();
    let layout = layout_with(builder(Some(18.), 1.), PlainOrStyledText::Styled(text), Some(60.));
    let lines = lines(&layout);
    assert!(lines.len() >= 2);
    for (_, metrics) in &lines {
        assert_near(metrics.line_height, 18., "line height");
    }
    assert_near(layout.height.get(), 18. * lines.len() as f32, "layout height");
}

#[test]
fn hit_testing_follows_the_line_height() {
    let text = "first\nsecond\nthird";
    let layout = layout_plain(text, Some(30.), None);
    for (y, expected) in [(5., 0), (29., 0), (31., 6), (59., 6), (61., 13)] {
        let (offset, _) = layout.byte_offset_from_point(PhysicalPoint::new(0., y));
        assert_eq!(offset, expected, "at y {y}");
    }
}

#[test]
fn the_selection_covers_whole_lines() {
    let text = "first\nsecond";
    let layout = layout_plain(text, Some(30.), None);
    let band = PhysicalLength::new(-1000.)..PhysicalLength::new(1000.);
    let geometry = layout.selection_geometry(0..text.len(), &band, |x| x);
    let rects: Vec<_> = geometry.backgrounds().collect();
    assert_eq!(rects.len(), 2);
    for (index, rect) in rects.iter().enumerate() {
        assert_near(rect.min_y(), 30. * index as f32, "selection top");
        assert_near(rect.height(), 30., "selection height");
    }
}

#[test]
fn the_cursor_spans_the_line() {
    let layout = layout_plain("first\nsecond", Some(30.), None);
    let cursor = layout.cursor_rect_for_byte_offset(
        8,
        crate::items::TextCursorAffinity::NextCharacter,
        PhysicalLength::new(1.),
    );
    assert!(cursor.min_y() >= 30. - 0.01 && cursor.max_y() <= 60. + 0.01, "{cursor:?}");
}

fn emoji(size: f32, descent: f32) -> StyledTextStyle {
    let image = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(4, 4));
    StyledTextStyle::Image(StyledTextImage::new(image, size, size).with_descent(descent))
}

fn layout_with_image(size: f32, line_height: f32) -> Layout {
    let text = "ab 😀 cd";
    let start = text.find('😀').unwrap();
    let styles = [(start..start + '😀'.len_utf8(), emoji(size, 4.))];
    let empty: &[(Range<usize>, &str)] = &[];
    layout_with(
        builder(Some(line_height), 1.),
        PlainOrStyledText::Styled(StyledText::from_parts(text, &styles, empty)),
        None,
    )
}

#[test]
fn an_image_within_the_line_keeps_its_height() {
    let layout = layout_with_image(16., 22.);
    let line = lines(&layout)[0].1;
    assert_near(line.line_height, 22., "line height");
    assert_near(layout.height.get(), 22., "layout height");
    // The image sits on the baseline with its descent, as without a line height.
    let image = layout.paragraphs[0]
        .layout
        .lines()
        .next()
        .unwrap()
        .items()
        .find_map(|item| match item {
            parley::PositionedLayoutItem::InlineBox(inline_box) => Some(inline_box),
            _ => None,
        })
        .unwrap();
    assert_near(image.y + 16. - 4., line.baseline, "image baseline");
}

#[test]
fn an_image_taller_than_the_line_makes_it_taller() {
    let layout = layout_with_image(40., 18.);
    assert!(layout.height.get() >= 40., "{}", layout.height.get());
}

#[test]
fn a_trailing_box_on_a_line_of_its_own_adds_one_line_height() {
    let plain = layout_plain("Hello world", Some(18.), None);
    let width = plain.max_width.get() + 10.;
    let builder = builder(Some(18.), 1.).with_trailing_box(Some(LogicalSize::new(40., 0.)));
    let wraps = layout_with(builder, PlainOrStyledText::Plain("Hello world".into()), Some(width));
    assert_eq!(lines(&wraps).len(), 2);
    assert_near(wraps.height.get(), 36., "height with the box on its own line");
}

#[test]
fn the_cache_key_tells_line_heights_apart() {
    assert_ne!(builder(Some(18.), 1.).line_height_key(), builder(None, 1.).line_height_key());
    assert_ne!(builder(Some(18.), 1.).line_height_key(), builder(Some(20.), 1.).line_height_key());
    assert_eq!(builder(Some(18.), 1.).line_height_key(), builder(Some(18.), 1.).line_height_key());
}
