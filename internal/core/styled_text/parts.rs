// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: [`StyledText`] from a text and its styled ranges, without markdown.
//!
//! A chat message comes as text plus entities (bold, links, …) given as ranges of that text.
//! Going through markdown means escaping the text and rebuilding offsets that no longer match
//! it; here the ranges index the text as given, and the offsets of the result
//! ([`super::get_raw_text`], selections) are the text's own.

use super::{StyledText, StyledTextImage};
use crate::{Color, SharedString};
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;
use i_slint_common::styled_text::{FormattedSpan, InlineObject, Style, StyledTextParagraph};

/// A style of a range of a [`StyledText`] made with [`StyledText::from_parts`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StyledTextStyle {
    /// Italic.
    Italic,
    /// Bold.
    Bold,
    /// Struck through.
    Strikethrough,
    /// Inline code: monospace, slightly smaller, on a translucent capsule.
    Code,
    /// Underlined.
    Underline,
    /// Drawn in this color.
    Color(Color),
    /// Drawn as this image instead of its characters, which stay in the text (they are what
    /// copying the range gives). Images don't overlap: of overlapping image ranges, the first
    /// one given stays.
    Image(StyledTextImage),
}

impl From<&StyledTextStyle> for Style {
    fn from(style: &StyledTextStyle) -> Self {
        match style {
            StyledTextStyle::Italic => Style::Emphasis,
            StyledTextStyle::Bold => Style::Strong,
            StyledTextStyle::Strikethrough => Style::Strikethrough,
            StyledTextStyle::Code => Style::Code,
            StyledTextStyle::Underline => Style::Underline,
            StyledTextStyle::Color(color) => Style::Color(color.as_argb_encoded()),
            StyledTextStyle::Image(image) => Style::Inline(InlineObject::new(image.clone())),
        }
    }
}

impl StyledText {
    /// Creates styled text from `text` and styled byte ranges of it, without parsing markup.
    ///
    /// `styles` and `links` index `text` in UTF-8 bytes; ranges may overlap and cross lines.
    /// A range past the end of the text is cut at the end, and its ends are moved out to
    /// character boundaries. A link is drawn in the link color and reported by `link-clicked`.
    /// The text is split into paragraphs at `'\n'`, so that offsets into the result, such as
    /// the selection's, are offsets into `text`.
    pub fn from_parts<S: AsRef<str>>(
        text: &str,
        styles: &[(Range<usize>, StyledTextStyle)],
        links: &[(Range<usize>, S)],
    ) -> Self {
        let mut styles: Vec<(Range<usize>, Style)> = styles
            .iter()
            .map(|(range, style)| (clamp_range(text, range), style.into()))
            .filter(|(range, _)| !range.is_empty())
            .collect();
        drop_overlapping_images(&mut styles);
        let links: Vec<(Range<usize>, &str)> = links
            .iter()
            .map(|(range, link)| (clamp_range(text, range), link.as_ref()))
            .filter(|(range, _)| !range.is_empty())
            .collect();

        let mut paragraphs = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            let paragraph = start..start + line.len();
            let local = |range: &Range<usize>| {
                let from = range.start.max(paragraph.start);
                let to = range.end.min(paragraph.end);
                (from < to).then(|| from - paragraph.start..to - paragraph.start)
            };
            let mut formatting: Vec<FormattedSpan> = styles
                .iter()
                .filter_map(|(range, style)| {
                    local(range).map(|range| FormattedSpan { range, style: style.clone() })
                })
                .collect();
            let mut paragraph_links = Vec::new();
            for (range, link) in &links {
                if let Some(range) = local(range) {
                    formatting.push(FormattedSpan { range: range.clone(), style: Style::Link });
                    paragraph_links.push((range, String::from(*link)));
                }
            }
            paragraphs.push(StyledTextParagraph {
                text: line.into(),
                formatting,
                links: paragraph_links,
            });
            start = paragraph.end + 1;
        }
        Self { paragraphs: paragraphs.as_slice().into() }
    }

    /// The text without its styles: the paragraphs joined by `'\n'`. Offsets into it are the
    /// ones a selection of the text uses; for [`Self::from_parts`], it is the text given.
    pub fn raw_text(&self) -> SharedString {
        super::get_raw_text(self).as_ref().into()
    }
}

/// Keeps the first of image ranges that overlap: one place can't show two images.
fn drop_overlapping_images(styles: &mut Vec<(Range<usize>, Style)>) {
    let mut taken: Vec<Range<usize>> = Vec::new();
    styles.retain(|(range, style)| {
        if !matches!(style, Style::Inline(_)) {
            return true;
        }
        if taken.iter().any(|other| other.start < range.end && range.start < other.end) {
            return false;
        }
        taken.push(range.clone());
        true
    });
}

/// `range` cut to `text` and widened to character boundaries.
fn clamp_range(text: &str, range: &Range<usize>) -> Range<usize> {
    let end = text.ceil_char_boundary(range.end.min(text.len()));
    let start = text.floor_char_boundary(range.start.min(end));
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_parts_match_plain_text() {
        let empty: &[(Range<usize>, &str)] = &[];
        assert_eq!(
            StyledText::from_parts("Hello", &[], empty),
            StyledText::from_plain_text("Hello")
        );
        assert_eq!(StyledText::from_parts("a\nb", &[], empty).raw_text(), "a\nb");
        assert_eq!(StyledText::from_parts("", &[], empty).raw_text(), "");
    }

    #[test]
    fn markup_characters_stay_text() {
        let empty: &[(Range<usize>, &str)] = &[];
        let text = "2 * 3 = [6](x) <b>_a_</b>";
        assert_eq!(StyledText::from_parts(text, &[], empty).raw_text(), text);
    }

    #[test]
    fn ranges_split_across_paragraphs() {
        // "жирный" crosses the line break: each paragraph gets its own part, local to it.
        let text = "один жир\nный два";
        let bold = text.find('ж').unwrap()..text.find(" два").unwrap();
        let link = text.find("два").unwrap()..text.len();
        let styled = StyledText::from_parts(
            text,
            &[(bold, StyledTextStyle::Bold)],
            &[(link, "https://example.com")],
        );
        assert_eq!(styled.raw_text(), text);
        let [first, second] = styled.paragraphs.as_slice() else { panic!("two paragraphs") };
        assert_eq!(first.text, "один жир");
        assert_eq!(
            first.formatting,
            [FormattedSpan {
                range: "один ".len().."один жир".len(), style: Style::Strong
            }]
        );
        assert!(first.links.is_empty());
        assert_eq!(second.text, "ный два");
        let link = "ный ".len().."ный два".len();
        assert_eq!(
            second.formatting,
            [
                FormattedSpan { range: 0.."ный".len(), style: Style::Strong },
                FormattedSpan { range: link.clone(), style: Style::Link },
            ]
        );
        assert_eq!(second.links, [(link, String::from("https://example.com"))]);
    }

    #[test]
    fn ranges_are_clamped_to_characters_and_the_text() {
        let empty: &[(Range<usize>, &str)] = &[];
        // Byte 1 is inside "ж", 100 past the end.
        let styled = StyledText::from_parts(
            "жук",
            &[(1..100, StyledTextStyle::Italic), (50..60, StyledTextStyle::Bold)],
            empty,
        );
        let [paragraph] = styled.paragraphs.as_slice() else { panic!("one paragraph") };
        assert_eq!(
            paragraph.formatting,
            [FormattedSpan { range: 0.."жук".len(), style: Style::Emphasis }]
        );
    }

    #[test]
    fn colors_are_kept() {
        let empty: &[(Range<usize>, &str)] = &[];
        let red = Color::from_rgb_u8(255, 0, 0);
        let styled = StyledText::from_parts("ab", &[(0..1, StyledTextStyle::Color(red))], empty);
        assert_eq!(
            styled.paragraphs[0].formatting,
            [FormattedSpan { range: 0..1, style: Style::Color(red.as_argb_encoded()) }]
        );
    }
}
