// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: the room a `StyledText` keeps after its last character for something drawn over
//! it, such as the time and the read ticks of a chat message (Telegram Desktop's
//! `Ui::Text::String::updateSkipBlock`).
//!
//! It is an in-flow parley [`parley::InlineBox`] at the end of the last paragraph: the text
//! wraps around it like around a word, so when the last line has no room for it, it moves to
//! a line of its own and the text grows by that line. Nothing is added to the text itself, so
//! selecting and copying stay clean; drawing skips inline boxes.

use super::*;

/// The `id` of the trailing box among a paragraph's inline boxes.
pub(super) const TRAILING_BOX_ID: u64 = u64::from_le_bytes(*b"trailing");

/// The trailing box of `text`, in logical pixels: `None` without one.
/// Reads the item's properties, so a cache entry shaped with it depends on them.
pub(super) fn trailing_box(
    text: Pin<&dyn crate::item_rendering::RenderString>,
) -> Option<LogicalSize> {
    text.trailing_box().filter(|size| size.width > 0. && size.width.is_finite())
}

/// The inline box that keeps `size` (in physical pixels) free after the last character of
/// `text`. Its bottom sits on the bottom of the line, so a box no taller than the line leaves
/// the line height alone; a zero height takes the height of a line of the default font, so a
/// box that wraps alone still gets a full line.
pub(super) fn inline_box(
    text: &str,
    size: PhysicalSize,
    default_line_height: Option<f32>,
) -> parley::InlineBox {
    let height = if size.height > 0. { size.height } else { default_line_height.unwrap_or(0.) };
    parley::InlineBox {
        id: TRAILING_BOX_ID,
        kind: parley::InlineBoxKind::InFlow,
        index: text.len(),
        width: size.width,
        height,
        baseline: None,
        vertical_align: parley::VerticalAlign::BOTTOM,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_font_context;
    use super::*;

    fn layout_with_box(text: &str, width: Option<f32>, size: Option<LogicalSize>) -> Layout {
        let mut font_ctx = test_font_context();
        // With a font request, as for an item: a zero box height is the height of its lines.
        let font_request = FontRequest {
            family: Some("Inter".into()),
            pixel_size: Some(LogicalLength::new(12.)),
            ..Default::default()
        };
        let builder = super::super::shaping::LayoutWithoutLineBreaksBuilder::new(
            Some(font_request),
            None,
            TextWrap::WordWrap,
            None,
            ScaleFactor::new(1.0),
        )
        .with_trailing_box(size);
        let paragraphs = create_text_paragraphs(
            &builder,
            &mut font_ctx,
            PlainOrStyledText::Plain(text.into()),
            Color::default(),
        );
        layout(
            &builder,
            &mut font_ctx,
            paragraphs,
            ScaleFactor::new(1.0),
            LayoutOptions { max_width: width.map(LogicalLength::new), ..Default::default() },
            None,
        )
    }

    fn line_count(layout: &Layout) -> usize {
        layout.paragraphs.iter().map(|p| p.layout.lines().len()).sum()
    }

    #[test]
    fn box_widens_the_preferred_width() {
        let plain = layout_with_box("Hello world", None, None);
        let boxed = layout_with_box("Hello world", None, Some(LogicalSize::new(40., 0.)));
        assert_eq!(line_count(&boxed), 1);
        assert!(
            (boxed.max_width.get() - plain.max_width.get() - 40.).abs() < 0.01,
            "{} vs {}",
            boxed.max_width.get(),
            plain.max_width.get()
        );
        assert_eq!(boxed.height, plain.height, "a box no taller than the line keeps its height");
    }

    #[test]
    fn box_wraps_to_a_line_of_its_own() {
        let plain = layout_with_box("Hello world", None, None);
        let width = plain.max_width.get() + 10.;
        // Fits next to the text.
        let fits = layout_with_box("Hello world", Some(width), Some(LogicalSize::new(8., 0.)));
        assert_eq!(line_count(&fits), 1);
        // Doesn't fit: the box goes to a new line, the text stays on one, and the height grows
        // by exactly one line.
        let wraps = layout_with_box("Hello world", Some(width), Some(LogicalSize::new(40., 0.)));
        assert_eq!(line_count(&wraps), 2);
        let first_line = wraps.paragraphs[0].layout.lines().next().unwrap();
        assert_eq!(first_line.text_range(), 0.."Hello world".len());
        assert!(
            (wraps.height.get() - 2. * plain.height.get()).abs() < 0.01,
            "{} vs {}",
            wraps.height.get(),
            plain.height.get()
        );
    }

    #[test]
    fn box_goes_after_the_last_paragraph_only() {
        let boxed = layout_with_box("Hello\nworld", None, Some(LogicalSize::new(40., 0.)));
        assert_eq!(boxed.paragraphs[0].layout.inline_boxes().len(), 0);
        assert_eq!(boxed.paragraphs[1].layout.inline_boxes().len(), 1);
    }

    #[test]
    fn selection_of_the_whole_text_leaves_the_box_out() {
        let text = "Hello world";
        let plain = layout_with_box(text, None, None);
        let boxed = layout_with_box(text, None, Some(LogicalSize::new(40., 0.)));
        let band = PhysicalLength::new(-1000.)..PhysicalLength::new(1000.);
        let right = |layout: &Layout| {
            layout
                .selection_geometry(0..text.len(), &band, |x| x)
                .backgrounds()
                .map(|rect| rect.max_x())
                .fold(0., f32::max)
        };
        assert!(right(&boxed) > 0.);
        assert!(
            (right(&boxed) - right(&plain)).abs() < 0.01,
            "{} vs {}",
            right(&boxed),
            right(&plain)
        );
    }

    #[test]
    fn hit_test_past_the_box_lands_on_the_text_end() {
        let text = "Hello world";
        let boxed = layout_with_box(text, None, Some(LogicalSize::new(40., 0.)));
        let end = boxed.max_width.get() - 1.;
        let (offset, _) = boxed.byte_offset_from_point(PhysicalPoint::new(end, 5.));
        assert_eq!(offset, text.len());
    }
}
