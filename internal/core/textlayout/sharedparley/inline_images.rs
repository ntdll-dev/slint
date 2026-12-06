// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: images in place of ranges of a `StyledText` ([`crate::styled_text::StyledTextImage`]),
//! such as the pictures of emoji, drawn the way Telegram Desktop draws them in messages.
//!
//! The range (the image's alternative text, the emoji itself) stays in the text: offsets,
//! selections and copies are those of the text. In the layout, an in-flow parley
//! [`parley::InlineBox`] of the image's size goes before the range, on the baseline, and the
//! characters of the range get a font size so small that they take no room and are not drawn.
//! The text wraps around the box like around a character. Then:
//!
//! - drawing draws the image in the box (`GlyphRenderer::draw_inline_image`) and skips the
//!   characters;
//! - a point on the image hits the start of its range on its left half, the end on its right;
//! - parley's selection geometry counts a box with the character after it, here the first of
//!   the range, so a selection of the range covers the image; but not when the box starts a
//!   line, which [`add_selected_images`] makes up for.

use super::selection::SelectionSpan;
use super::shaping::{Brush, TextParagraph};
use super::*;
use crate::styled_text::StyledTextImage;
use i_slint_common::styled_text::{FormattedSpan, Style};

/// The font size, in logical pixels, of the characters that an image replaces.
const HIDDEN_FONT_SIZE: f32 = 0.001;
/// Runs in a smaller font (physical pixels) are the characters of an image; whatever the scale
/// factor, no visible text is that small.
const HIDDEN_RUN_MAX_FONT_SIZE: f32 = 0.01;
/// Inline boxes with an `id` below this are images, the index in
/// [`TextParagraph::inline_images`]; other boxes are something else (the trailing box).
const IMAGE_BOX_ID_LIMIT: u64 = 1 << 32;

/// An image in place of `range` of a paragraph's text.
#[derive(Clone, Debug)]
pub(super) struct InlineImage {
    pub(super) range: Range<usize>,
    pub(super) image: StyledTextImage,
}

/// The images of a paragraph's spans, in the order that [`push_images`] gives their boxes ids.
pub(super) fn images_of(formatting: &[FormattedSpan]) -> Vec<InlineImage> {
    formatting
        .iter()
        .filter(|span| !span.range.is_empty())
        .filter_map(|span| match &span.style {
            Style::Inline(object) => object
                .downcast_ref::<StyledTextImage>()
                .map(|image| InlineImage { range: span.range.clone(), image: image.clone() }),
            _ => None,
        })
        .collect()
}

/// Adds the box of each image and hides its characters. `scale_factor` turns logical pixels into
/// the physical ones of the layout.
pub(super) fn push_images(
    builder: &mut parley::RangedBuilder<'_, Brush>,
    images: &[InlineImage],
    scale_factor: ScaleFactor,
) {
    for (index, InlineImage { range, image }) in images.iter().enumerate() {
        let scale = scale_factor.get();
        let width = image.width.max(0.) * scale;
        let height = image.height.max(0.) * scale;
        builder.push_inline_box(parley::InlineBox {
            id: index as u64,
            kind: parley::InlineBoxKind::InFlow,
            index: range.start,
            width,
            height,
            // The baseline of the line goes through the image `descent` above its bottom.
            baseline: Some(height - image.descent * scale),
            vertical_align: parley::VerticalAlign::BASELINE,
        });
        builder.push(parley::StyleProperty::FontSize(HIDDEN_FONT_SIZE), range.clone());
    }
}

/// Whether `run` is the characters of an image, which aren't drawn.
pub(super) fn is_hidden_run(run: &parley::layout::Run<'_, Brush>) -> bool {
    run.font_size() < HIDDEN_RUN_MAX_FONT_SIZE
}

/// Whether the inline box with `id` is an image (rather than the trailing box).
pub(super) fn is_image_box(id: u64) -> bool {
    id < IMAGE_BOX_ID_LIMIT
}

impl TextParagraph {
    /// The image drawn in the inline box with `id`.
    fn inline_image(&self, id: u64) -> Option<&InlineImage> {
        is_image_box(id).then(|| self.inline_images.get(id as usize)).flatten()
    }

    /// Draws the image of `inline_box`, if it is one. `keep` tells whether the elision of the
    /// line keeps the box (left and right edges).
    pub(super) fn draw_inline_image<R: GlyphRenderer>(
        &self,
        inline_box: &parley::layout::PositionedInlineBox,
        para_y: PhysicalLength,
        visible_x_range: Option<&Range<PhysicalLength>>,
        keep: impl FnOnce(f32, f32) -> bool,
        item_renderer: &mut R,
    ) {
        let Some(image) = self.inline_image(inline_box.id) else { return };
        let (left, right) = (inline_box.x, inline_box.x + inline_box.width);
        if visible_x_range.is_some_and(|range| right < range.start.get() || left > range.end.get())
            || !keep(left, right)
        {
            return;
        }
        // On whole pixels, like an `Image` element, so that small images stay sharp.
        let x = item_renderer.snap_selection_x(left);
        let y = item_renderer.snap_y((para_y + PhysicalLength::new(inline_box.y)).get());
        let rect = PhysicalRect::new(
            PhysicalPoint::new(x, y),
            PhysicalSize::new(inline_box.width.round(), inline_box.height.round()),
        );
        item_renderer.draw_inline_image(&image.image.image, rect);
    }

    /// The offset in the paragraph and its affinity for a point on one of its images (paragraph
    /// coordinates): the start of its range on its left half, the end on its right half.
    /// `None` elsewhere.
    pub(super) fn inline_image_hit(
        &self,
        x: f32,
        y: f32,
    ) -> Option<(usize, crate::items::TextCursorAffinity)> {
        if self.inline_images.is_empty() {
            return None;
        }
        let line = self.layout.lines().find(|line| {
            let metrics = line.metrics();
            y >= metrics.block_min_coord && y < metrics.block_max_coord
        })?;
        line.items().find_map(|item| {
            let parley::PositionedLayoutItem::InlineBox(inline_box) = item else { return None };
            let image = self.inline_image(inline_box.id)?;
            (x >= inline_box.x && x < inline_box.x + inline_box.width).then(|| {
                if x < inline_box.x + inline_box.width / 2. {
                    (image.range.start, crate::items::TextCursorAffinity::NextCharacter)
                } else {
                    (image.range.end, crate::items::TextCursorAffinity::PreviousCharacter)
                }
            })
        })
    }
}

/// Highlights the images of `paragraph` whose range starts in `selection` (offsets in the
/// paragraph) that parley's geometry leaves out: a box at the start of a line. `spans` are the
/// spans of the paragraph's lines (and others); a span next to the image grows over it.
/// `keep_line` tells whether a line is drawn (not past an elision cut).
pub(super) fn add_selected_images(
    paragraph: &TextParagraph,
    paragraph_index: usize,
    selection: Range<usize>,
    paragraph_top: PhysicalLength,
    snap_x: &impl Fn(f32) -> f32,
    keep_line: impl Fn(usize) -> bool,
    spans: &mut Vec<SelectionSpan>,
) {
    if paragraph.inline_images.is_empty() {
        return;
    }
    for (line_index, line) in paragraph.layout.lines().enumerate() {
        if !keep_line(line_index) {
            continue;
        }
        let metrics = line.metrics();
        let top = metrics.block_min_coord.min(metrics.content_block_min_coord);
        let bottom = metrics.block_max_coord.max(metrics.content_block_max_coord);
        for item in line.items() {
            let parley::PositionedLayoutItem::InlineBox(inline_box) = item else { continue };
            let Some(image) = paragraph.inline_image(inline_box.id) else { continue };
            if !selection.contains(&image.range.start) {
                continue;
            }
            let x = snap_x(inline_box.x)..snap_x(inline_box.x + inline_box.width);
            if x.end <= x.start {
                continue;
            }
            let on_line = |span: &&mut SelectionSpan| {
                span.paragraph == paragraph_index && span.line == line_index
            };
            let mut line_spans = spans.iter_mut().filter(on_line);
            if let Some(span) = line_spans.find(|span| {
                let span_x = span.x();
                span_x.start <= x.end && span_x.end >= x.start
            }) {
                // Touching or overlapping: one highlight over both.
                let span_x = span.x();
                let (start, end) = (span_x.start.min(x.start), span_x.end.max(x.end));
                span.background.origin.x = start;
                span.background.size.width = end - start;
                continue;
            }
            spans.push(SelectionSpan {
                paragraph: paragraph_index,
                line: line_index,
                background: PhysicalRect::new(
                    PhysicalPoint::from_lengths(
                        PhysicalLength::new(x.start),
                        paragraph_top + PhysicalLength::new(top),
                    ),
                    PhysicalSize::new(x.end - x.start, bottom - top),
                ),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_font_context;
    use super::*;
    use crate::graphics::{Image, Rgba8Pixel, SharedPixelBuffer};
    use crate::styled_text::{StyledText, StyledTextStyle};

    fn emoji(width: f32, height: f32, descent: f32) -> StyledTextStyle {
        let image = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(4, 4));
        StyledTextStyle::Image(StyledTextImage::new(image, width, height).with_descent(descent))
    }

    fn layout_parts(
        text: &str,
        styles: &[(Range<usize>, StyledTextStyle)],
        width: Option<f32>,
    ) -> Layout {
        layout_parts_with(
            text,
            styles,
            TextWrap::WordWrap,
            LayoutOptions { max_width: width.map(LogicalLength::new), ..Default::default() },
        )
    }

    fn layout_parts_with(
        text: &str,
        styles: &[(Range<usize>, StyledTextStyle)],
        wrap: TextWrap,
        options: LayoutOptions,
    ) -> Layout {
        let mut font_ctx = test_font_context();
        let font_request = FontRequest {
            family: Some("Inter".into()),
            pixel_size: Some(LogicalLength::new(14.)),
            ..Default::default()
        };
        let builder = super::super::shaping::LayoutWithoutLineBreaksBuilder::new(
            Some(font_request),
            None,
            wrap,
            None,
            ScaleFactor::new(1.0),
        );
        let empty: &[(Range<usize>, &str)] = &[];
        let paragraphs = create_text_paragraphs(
            &builder,
            &mut font_ctx,
            PlainOrStyledText::Styled(StyledText::from_parts(text, styles, empty)),
            Color::default(),
        );
        layout(&builder, &mut font_ctx, paragraphs, ScaleFactor::new(1.0), options, None)
    }

    /// The image boxes of the layout: (paragraph, line, box).
    fn boxes(layout: &Layout) -> Vec<(usize, usize, parley::layout::PositionedInlineBox)> {
        let mut result = Vec::new();
        for (paragraph_index, paragraph) in layout.paragraphs.iter().enumerate() {
            for (line_index, line) in paragraph.layout.lines().enumerate() {
                for item in line.items() {
                    if let parley::PositionedLayoutItem::InlineBox(inline_box) = item
                        && is_image_box(inline_box.id)
                    {
                        result.push((paragraph_index, line_index, inline_box));
                    }
                }
            }
        }
        result
    }

    fn line_count(layout: &Layout) -> usize {
        layout.paragraphs.iter().map(|p| p.layout.lines().len()).sum()
    }

    fn range_of(text: &str, part: &str) -> Range<usize> {
        let start = text.find(part).unwrap();
        start..start + part.len()
    }

    #[test]
    fn an_image_takes_the_place_of_its_characters() {
        let text = "ab 😀 cd";
        let plain = layout_parts("ab  cd", &[], None);
        let with_image = layout_parts(text, &[(range_of(text, "😀"), emoji(18., 18., 4.))], None);
        let boxes = boxes(&with_image);
        assert_eq!(boxes.len(), 1);
        let (_, _, image) = &boxes[0];
        assert_eq!((image.width, image.height), (18., 18.));
        // The emoji itself takes no room: the line is the text without it plus the image.
        assert!(
            (with_image.max_width.get() - plain.max_width.get() - 18.).abs() < 0.05,
            "{} vs {}",
            with_image.max_width.get(),
            plain.max_width.get()
        );
        // The characters of the range are in a run of their own, not drawn.
        let paragraph = &with_image.paragraphs[0];
        let line = paragraph.layout.lines().next().unwrap();
        let hidden: Vec<_> =
            line.runs().filter(|run| is_hidden_run(run)).map(|run| run.text_range()).collect();
        assert_eq!(hidden, [range_of(text, "😀")]);
    }

    #[test]
    fn an_image_sits_on_the_baseline_with_its_descent() {
        let text = "ab 😀 cd";
        let layout = layout_parts(text, &[(range_of(text, "😀"), emoji(18., 18., 4.))], None);
        let (_, _, image) = boxes(&layout).remove(0);
        let line = layout.paragraphs[0].layout.lines().next().unwrap();
        let baseline = line.metrics().baseline;
        assert!((image.y + 18. - 4. - baseline).abs() < 0.05, "{} vs {}", image.y, baseline);
    }

    #[test]
    fn a_line_with_images_wraps_around_them() {
        // Ten emoji of 18 px in 100 px: they wrap like characters, five on each line
        // (a space after each).
        let text = "😀 😀 😀 😀 😀 😀 😀 😀 😀 😀";
        let styles: Vec<_> = text
            .match_indices('😀')
            .map(|(start, emoji_text)| (start..start + emoji_text.len(), emoji(18., 18., 4.)))
            .collect();
        let layout = layout_parts(text, &styles, Some(100.));
        assert!(line_count(&layout) >= 2);
        let boxes = boxes(&layout);
        assert_eq!(boxes.len(), 10);
        for (_, _, inline_box) in &boxes {
            assert!(inline_box.x + inline_box.width <= 100.5, "{inline_box:?}");
        }
        // Each image is on the same line as its characters.
        let paragraph = &layout.paragraphs[0];
        for (_, line_index, inline_box) in &boxes {
            let range = &paragraph.inline_images[inline_box.id as usize].range;
            let line = paragraph.layout.lines().nth(*line_index).unwrap();
            assert!(line.text_range().contains(&range.start), "{line_index} {range:?}");
        }
        // And the lines are as high as those of text, give or take the image going above.
        let one_line = layout_parts("ab", &[], None).height.get();
        assert!(layout.height.get() < one_line * line_count(&layout) as f32 + 4. * 2.);
    }

    #[test]
    fn hit_testing_an_image_gives_the_ends_of_its_range() {
        let text = "ab 😀 cd";
        let emoji_range = range_of(text, "😀");
        let layout = layout_parts(text, &[(emoji_range.clone(), emoji(18., 18., 4.))], None);
        let (_, _, image) = boxes(&layout).remove(0);
        let y = image.y + 9.;
        let (left, _) = layout.byte_offset_from_point(PhysicalPoint::new(image.x + 2., y));
        let (right, _) = layout.byte_offset_from_point(PhysicalPoint::new(image.x + 16., y));
        assert_eq!(left, emoji_range.start);
        assert_eq!(right, emoji_range.end);
    }

    #[test]
    fn selecting_an_image_highlights_it() {
        let band = PhysicalLength::new(-1000.)..PhysicalLength::new(1000.);
        let covered = |layout: &Layout, range: Range<usize>, image: (f32, f32)| {
            let spans = layout.selection_geometry(range, &band, |x| x);
            spans.backgrounds().any(|rect| rect.min_x() <= image.0 && rect.max_x() >= image.1)
        };
        // In the middle of a line.
        let text = "ab 😀 cd";
        let emoji_range = range_of(text, "😀");
        let layout = layout_parts(text, &[(emoji_range.clone(), emoji(18., 18., 4.))], None);
        let (_, _, image) = boxes(&layout).remove(0);
        assert!(covered(&layout, emoji_range.clone(), (image.x, image.x + 18.)));
        assert!(covered(&layout, 0..text.len(), (image.x, image.x + 18.)));
        // Not selected after it.
        let after = emoji_range.end..text.len();
        assert!(!covered(&layout, after, (image.x, image.x + 18.)));

        // At the start of a line, where parley leaves boxes out.
        let text = "😀 cd";
        let emoji_range = range_of(text, "😀");
        let layout = layout_parts(text, &[(emoji_range.clone(), emoji(18., 18., 4.))], None);
        let (_, _, image) = boxes(&layout).remove(0);
        assert!(covered(&layout, emoji_range, (image.x, image.x + 18.)));
        let spans = layout.selection_geometry(0..text.len(), &band, |x| x);
        // One highlight over the image and the text.
        assert_eq!(spans.backgrounds().count(), 1);
        assert!(covered(&layout, 0..text.len(), (image.x, image.x + 18.)));
    }

    #[test]
    fn an_elided_line_cuts_before_an_image() {
        let text = "ab 😀😀😀😀😀";
        let styles: Vec<_> = text
            .match_indices('😀')
            .map(|(start, emoji_text)| (start..start + emoji_text.len(), emoji(18., 18., 4.)))
            .collect();
        let width = 70.;
        let layout = layout_parts_with(
            text,
            &styles,
            TextWrap::NoWrap,
            LayoutOptions {
                max_width: Some(LogicalLength::new(width)),
                text_overflow: TextOverflow::Elide,
                ..Default::default()
            },
        );
        let paragraph = &layout.paragraphs[0];
        let line = paragraph.layout.lines().next().unwrap();
        let elision = layout.line_elision(&line, false, false).expect("elided");
        let runs: Vec<_> = line
            .items()
            .filter_map(|item| match item {
                parley::PositionedLayoutItem::GlyphRun(run) => Some(run),
                _ => None,
            })
            .collect();
        let (index, (ellipsis, _, font_size)) = runs
            .iter()
            .enumerate()
            .find_map(|(index, _)| elision.ellipsis_for_run(index).map(|e| (index, e)))
            .expect("an ellipsis");
        // Drawn in a visible run's font, not in the hidden one of an image.
        assert!(!is_hidden_run(&runs[index].run()));
        assert!(font_size.get() > 10., "{font_size:?}");
        assert!(ellipsis.x + ellipsis.advance <= width + 0.01);
        // The images that are drawn end before the ellipsis, the others aren't drawn.
        let boxes = boxes(&layout);
        let kept: Vec<_> =
            boxes.iter().filter(|(_, _, b)| elision.keeps_box(b.x, b.x + b.width)).collect();
        assert!(!kept.is_empty() && kept.len() < boxes.len(), "{}", kept.len());
        for (_, _, inline_box) in kept {
            assert!(inline_box.x + inline_box.width <= ellipsis.x + 0.01);
        }
        let first_cut = boxes.iter().find(|(_, _, b)| !elision.keeps_box(b.x, b.x + b.width));
        assert!((first_cut.unwrap().2.x - ellipsis.x).abs() < 0.01);
    }

    fn emoji_styles(text: &str) -> Vec<(Range<usize>, StyledTextStyle)> {
        text.match_indices('😀')
            .map(|(start, emoji_text)| (start..start + emoji_text.len(), emoji(18., 18., 4.)))
            .collect()
    }

    fn limited_to(width: f32, overflow: TextOverflow) -> LayoutOptions {
        LayoutOptions {
            max_width: Some(LogicalLength::new(width)),
            text_overflow: overflow,
            ..Default::default()
        }
    }

    #[test]
    fn no_wrap_keeps_a_line_with_images_whole() {
        // Images at the start (where parley has no wrap mode yet), in the middle, at the end,
        // and only images, all wider than the width.
        for text in [
            "😀 partial repaint of a big tree of items",
            "😀😀 partial repaint of a big tree of items",
            "partial 😀 repaint of a big tree 😀 of items",
            "partial repaint of a big tree of items 😀😀😀😀",
            "😀😀😀😀😀😀😀😀😀😀😀😀",
        ] {
            for overflow in [TextOverflow::Clip, TextOverflow::Elide] {
                let layout = layout_parts_with(
                    text,
                    &emoji_styles(text),
                    TextWrap::NoWrap,
                    limited_to(60., overflow),
                );
                assert_eq!(line_count(&layout), 1, "{text:?} {overflow:?}");
            }
        }
        // A newline still breaks.
        let text = "😀 partial repaint\n😀 of a big tree of items";
        let layout = layout_parts_with(
            text,
            &emoji_styles(text),
            TextWrap::NoWrap,
            limited_to(60., TextOverflow::Clip),
        );
        assert_eq!(line_count(&layout), 2);
        // And word wrap still wraps.
        let text = "😀 partial repaint of a big tree of items";
        let layout = layout_parts_with(
            text,
            &emoji_styles(text),
            TextWrap::WordWrap,
            limited_to(60., TextOverflow::Clip),
        );
        assert!(line_count(&layout) > 1);
    }

    #[test]
    fn an_elided_line_that_starts_with_images_shows_the_ellipsis() {
        // The cut falls among the images (no text before it), behind them in the text, or the
        // line is only images.
        for (text, width) in [
            ("😀😀😀😀😀😀 partial repaint", 70.),
            ("😀😀 partial repaint of a big tree of items", 90.),
            ("😀😀😀😀😀😀😀😀😀😀😀😀", 70.),
        ] {
            let layout = layout_parts_with(
                text,
                &emoji_styles(text),
                TextWrap::NoWrap,
                limited_to(width, TextOverflow::Elide),
            );
            let paragraph = &layout.paragraphs[0];
            let line = paragraph.layout.lines().next().unwrap();
            let elision = layout.line_elision(&line, false, false).expect("elided");
            let run_count = line
                .items()
                .filter(|item| matches!(item, parley::PositionedLayoutItem::GlyphRun(_)))
                .count();
            let (ellipsis, _, font_size) = (0..run_count)
                .find_map(|index| elision.ellipsis_for_run(index))
                .expect("an ellipsis");
            // In the size of the text, not the hidden one of an image's characters.
            assert!((font_size.get() - 14.).abs() < 0.01, "{text:?}: {font_size:?}");
            assert!(ellipsis.x + ellipsis.advance <= width + 0.01, "{text:?}");
            for (_, _, inline_box) in boxes(&layout) {
                if elision.keeps_box(inline_box.x, inline_box.x + inline_box.width) {
                    assert!(inline_box.x + inline_box.width <= ellipsis.x + 0.01, "{text:?}");
                }
            }
        }
    }

    #[test]
    fn copying_gives_the_characters_of_the_image() {
        let text = "ab 😀 cd";
        let empty: &[(Range<usize>, &str)] = &[];
        let styled =
            StyledText::from_parts(text, &[(range_of(text, "😀"), emoji(18., 18., 4.))], empty);
        assert_eq!(styled.raw_text(), text);
    }

    #[test]
    fn overlapping_images_keep_the_first() {
        let text = "😀😁";
        let empty: &[(Range<usize>, &str)] = &[];
        let styled = StyledText::from_parts(
            text,
            &[(0..text.len(), emoji(18., 18., 4.)), (0..4, emoji(20., 20., 4.))],
            empty,
        );
        assert_eq!(images_of(&styled.paragraphs[0].formatting).len(), 1);
    }
}
