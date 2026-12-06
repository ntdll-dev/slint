// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: the font size and the color of inline `code` in a `StyledText`
//! (`code-font-size`, `code-color`), as Telegram Desktop draws `code` entities: in the
//! monospace font at the size of the text, in the `monoFg` color of the palette.

use super::shaping::LayoutWithoutLineBreaksBuilder;
use super::tests::test_font_context;
use super::*;
use crate::item_rendering::InlineCodeStyle;
use crate::styled_text::StyledText;

const FONT_SIZE: f32 = 13.;
const MARKDOWN: &str = "plain `code` plain";

fn builder(style: InlineCodeStyle) -> LayoutWithoutLineBreaksBuilder {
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
        ScaleFactor::new(1.),
    )
    .with_inline_code_style(style)
}

fn layout_markdown(style: InlineCodeStyle) -> Layout {
    let mut font_ctx = test_font_context();
    let builder = builder(style);
    let paragraphs = create_text_paragraphs(
        &builder,
        &mut font_ctx,
        PlainOrStyledText::Styled(StyledText::from_markdown(MARKDOWN).unwrap()),
        Color::default(),
    );
    layout(&builder, &mut font_ctx, paragraphs, ScaleFactor::new(1.), Default::default(), None)
}

/// (is code, font size, color override, glyph count) of every glyph run. A code run is told by
/// its text range, which only works where code is shaped in a font of its own (another size).
fn runs(layout: &Layout) -> Vec<(bool, f32, Option<Color>, usize)> {
    let paragraph = &layout.paragraphs[0];
    paragraph
        .layout
        .lines()
        .flat_map(|line| line.items().collect::<Vec<_>>())
        .filter_map(|item| match item {
            parley::PositionedLayoutItem::GlyphRun(glyph_run) => {
                let run = glyph_run.run();
                let range = run.text_range();
                let is_code = paragraph
                    .code_ranges
                    .iter()
                    .any(|code| code.start <= range.start && range.end <= code.end);
                Some((
                    is_code,
                    run.font_size(),
                    glyph_run.style().brush.override_fill_color,
                    glyph_run.glyphs().count(),
                ))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn by_default_code_is_smaller_in_the_color_of_the_text() {
    let runs = runs(&layout_markdown(InlineCodeStyle::default()));
    assert!(runs.iter().any(|run| run.0), "no code run in {runs:?}");
    for (is_code, size, color, _) in runs {
        let expected = if is_code { FONT_SIZE * 0.85 } else { FONT_SIZE };
        assert!((size - expected).abs() < 0.01, "{size} != {expected} (code: {is_code})");
        assert_eq!(color, None);
    }
}

#[test]
fn code_takes_the_size_and_the_color_given() {
    let color = Color::from_rgb_u8(0x4e, 0x73, 0x91);
    let style =
        InlineCodeStyle { font_size: Some(LogicalLength::new(FONT_SIZE)), color: Some(color) };
    let runs = runs(&layout_markdown(style));
    // The test font context has no monospace font, so code falls back to the font around it,
    // at the same size: the code is the glyphs in the color given.
    for (_, size, _, _) in &runs {
        assert!((size - FONT_SIZE).abs() < 0.01, "{size}");
    }
    let colored: usize = runs.iter().filter(|run| run.2 == Some(color)).map(|run| run.3).sum();
    assert_eq!(colored, "code".len(), "{runs:?}");
    assert!(runs.iter().all(|run| run.2.is_none() || run.2 == Some(color)), "{runs:?}");
}

#[test]
fn a_bigger_code_font_widens_the_text() {
    let default = layout_markdown(InlineCodeStyle::default());
    let bigger = layout_markdown(InlineCodeStyle {
        font_size: Some(LogicalLength::new(FONT_SIZE * 1.5)),
        color: None,
    });
    assert!(
        bigger.max_width.get() > default.max_width.get() + 1.,
        "{} vs {}",
        bigger.max_width.get(),
        default.max_width.get()
    );
}

#[test]
fn property_values_map_to_the_defaults() {
    let transparent = Color::from_argb_u8(0, 255, 0, 0);
    assert_eq!(
        InlineCodeStyle::new(LogicalLength::new(0.), transparent),
        InlineCodeStyle::default()
    );
    assert_eq!(
        InlineCodeStyle::new(LogicalLength::new(-3.), Color::default()),
        InlineCodeStyle::default()
    );
    let red = Color::from_rgb_u8(255, 0, 0);
    assert_eq!(
        InlineCodeStyle::new(LogicalLength::new(13.), red),
        InlineCodeStyle { font_size: Some(LogicalLength::new(13.)), color: Some(red) }
    );
}
