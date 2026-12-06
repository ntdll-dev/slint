// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

// cSpell: ignore uncacheable unrepresentable

//! From text to shaped paragraphs.
//!
//! Everything that ends up in a cache entry is produced here, and [`shape_paragraphs`] is the
//! one function it happens through: measuring and drawing must register identical cache
//! dependencies, so neither may shape through anything narrower.

use super::*;

/// Font size of inline `code` runs, as a fraction of the surrounding body
/// text. Matches the convention used by GitHub-style markdown renderers — the
/// glyphs sit a little smaller than body text, inside a translucent capsule
/// that visually marks them as code.
const INLINE_CODE_FONT_SCALE: f32 = 0.85;

std::thread_local! {
    static LAYOUT_CONTEXT: RefCell<parley::LayoutContext<Brush>> = Default::default();
}

#[derive(Debug, Default, PartialEq, Clone, Copy)]
pub(super) struct Brush {
    /// When set, this overrides the fill/stroke to use this color.
    pub(super) override_fill_color: Option<Color>,
    pub(super) stroke: Option<TextStrokeStyle>,
    pub(super) link_color: Option<Color>,
}

pub(super) struct LayoutWithoutLineBreaksBuilder {
    font_request: Option<FontRequest>,
    /// See [`crate::item_rendering::RenderString::line_height_factor`].
    pub(super) line_height_factor: Option<f32>,
    /// Tetogram: the line height in logical pixels, which takes the place of the factor.
    /// See [`crate::item_rendering::RenderString::line_height`].
    pub(super) line_height: Option<LogicalLength>,
    pub(super) text_wrap: TextWrap,
    stroke: Option<TextStrokeStyle>,
    pub(super) scale_factor: ScaleFactor,
    pub(super) pixel_size: LogicalLength,
    /// When false, overlong words are not broken up. Only used to measure the
    /// min-content width (the longest word), never to lay text out for display.
    overflow_wrap_anywhere: bool,
    /// Tetogram: the room kept after the last character, in physical pixels.
    /// See [`super::trailing_box`].
    trailing_box: Option<PhysicalSize>,
    /// Tetogram: the font size and color of inline `code`.
    inline_code: crate::item_rendering::InlineCodeStyle,
}

impl LayoutWithoutLineBreaksBuilder {
    pub(super) fn new(
        font_request: Option<FontRequest>,
        line_height_factor: Option<f32>,
        text_wrap: TextWrap,
        stroke: Option<TextStrokeStyle>,
        scale_factor: ScaleFactor,
    ) -> Self {
        let pixel_size = font_request
            .as_ref()
            .and_then(|font_request| font_request.pixel_size)
            .unwrap_or(DEFAULT_FONT_SIZE);

        Self {
            font_request,
            line_height_factor,
            line_height: None,
            text_wrap,
            stroke,
            scale_factor,
            pixel_size,
            overflow_wrap_anywhere: true,
            trailing_box: None,
            inline_code: Default::default(),
        }
    }

    /// Tetogram: gives every line `line_height` (logical pixels) instead of the height the font
    /// and the line-height factor give it.
    pub(super) fn with_line_height(mut self, line_height: Option<LogicalLength>) -> Self {
        self.line_height = line_height;
        self
    }

    /// What the cache entry of the shaped paragraphs is keyed on for the line height: the line
    /// metrics parley computes depend on it.
    pub(super) fn line_height_key(&self) -> LineHeightKey {
        LineHeightKey { factor: self.line_height_factor, absolute: self.line_height }
    }

    /// The parley line height of the text around which every styled span is laid out, or `None`
    /// to leave parley's default.
    fn parley_line_height(&self, font_ctx: &mut FontContext) -> Option<parley::style::LineHeight> {
        // `FontSizeRelative` scales the line height with each styled span's font size, so a span
        // in a smaller font (inline code, the hidden characters of an inline image) gets a
        // smaller line box, centered on its own glyphs, which stays inside the line box of the
        // text around it rather than stretching the line. (An `Absolute` height would give every
        // span a box of the full height around its own ascent and descent, and their union is
        // taller.)
        if let Some(line_height) = self.line_height {
            let pixel_size = self.pixel_size.get() as f32;
            return (pixel_size > 0.).then(|| {
                parley::style::LineHeight::FontSizeRelative(line_height.get() as f32 / pixel_size)
            });
        }
        // Use the requested font's natural line-height ratio for every run so fallback fonts,
        // such as the symbol font used for password characters, don't enlarge the line box.
        let ratio = self
            .font_request
            .as_ref()
            .and_then(|fr| line_height_ratio(font_ctx, fr, self.line_height_factor))?;
        Some(parley::style::LineHeight::FontSizeRelative(ratio))
    }

    /// The height of a line of the default font in physical pixels, if known without shaping.
    fn default_line_height(&self, font_ctx: &mut FontContext) -> Option<f32> {
        if let Some(line_height) = self.line_height {
            return Some((line_height * self.scale_factor).get() as f32);
        }
        let ratio = self.font_request.as_ref().and_then(|font_request| {
            line_height_ratio(font_ctx, font_request, self.line_height_factor)
        })?;
        Some(ratio * (self.pixel_size * self.scale_factor).get())
    }

    /// Tetogram: shapes inline `code` with `style` rather than at 0.85 of the font size in the
    /// color of the text around it.
    pub(super) fn with_inline_code_style(
        mut self,
        style: crate::item_rendering::InlineCodeStyle,
    ) -> Self {
        self.inline_code = style;
        self
    }

    /// Tetogram: keeps `size` (logical pixels) free after the last character of the text.
    pub(super) fn with_trailing_box(mut self, size: Option<LogicalSize>) -> Self {
        self.trailing_box = size.map(|size| size * self.scale_factor);
        self
    }

    fn ranged_builder<'a>(
        &self,
        layout_ctx: &'a mut parley::LayoutContext<Brush>,
        font_ctx: &'a mut FontContext,
        text: &'a str,
    ) -> parley::RangedBuilder<'a, Brush> {
        let line_height = self.parley_line_height(font_ctx);

        let mut builder =
            layout_ctx.ranged_builder(&mut font_ctx.inner, text, self.scale_factor.get(), false);

        if let Some(line_height) = line_height {
            builder.push_default(parley::StyleProperty::LineHeight(line_height));
        }

        if let Some(ref font_request) = self.font_request {
            let mut fallback_family_iter = sharedfontique::FALLBACK_FAMILIES
                .into_iter()
                .map(parley::style::FontFamilyName::Generic);

            let font_families: &[parley::style::FontFamilyName] = if let Some(family) =
                &font_request.family
            {
                let mut iter =
                    core::iter::once(parley::style::FontFamilyName::named(family.as_str()))
                        .chain(fallback_family_iter);
                &core::array::from_fn::<
                    _,
                    { sharedfontique::FALLBACK_FAMILIES.as_slice().len() + 1 },
                    _,
                >(|_| iter.next().unwrap())
            } else {
                &core::array::from_fn::<_, { sharedfontique::FALLBACK_FAMILIES.as_slice().len() }, _>(
                    |_| fallback_family_iter.next().unwrap(),
                )
            };

            builder.push_default(parley::style::FontFamily::List(std::borrow::Cow::Borrowed(
                font_families,
            )));

            if let Some(weight) = font_request.weight {
                builder.push_default(parley::StyleProperty::FontWeight(
                    parley::style::FontWeight::new(weight as f32),
                ));
            }
            if let Some(letter_spacing) = font_request.letter_spacing {
                builder.push_default(parley::StyleProperty::LetterSpacing(letter_spacing.get()));
            }
            builder.push_default(parley::StyleProperty::FontStyle(if font_request.italic {
                parley::style::FontStyle::Italic
            } else {
                parley::style::FontStyle::Normal
            }));
        }
        builder.push_default(parley::StyleProperty::FontSize(self.pixel_size.get()));
        builder.push_default(parley::StyleProperty::WordBreak(match self.text_wrap {
            TextWrap::NoWrap => parley::style::WordBreak::KeepAll,
            TextWrap::WordWrap => parley::style::WordBreak::Normal,
            TextWrap::CharWrap => parley::style::WordBreak::BreakAll,
        }));
        builder.push_default(parley::StyleProperty::OverflowWrap(
            match (self.text_wrap, self.overflow_wrap_anywhere) {
                (TextWrap::NoWrap, _) | (_, false) => parley::style::OverflowWrap::Normal,
                (TextWrap::WordWrap | TextWrap::CharWrap, true) => {
                    parley::style::OverflowWrap::Anywhere
                }
            },
        ));
        if self.text_wrap == TextWrap::NoWrap {
            // Parley 0.9 removed the width parameter from `Layout::align()` and instead
            // uses the `max_advance` set by `break_all_lines()` as the alignment container
            // width. To allow passing `max_physical_width` to `break_all_lines` for alignment
            // purposes without triggering actual line wrapping, we must set `TextWrapMode::NoWrap`.
            builder.push_default(parley::StyleProperty::TextWrapMode(
                parley::style::TextWrapMode::NoWrap,
            ));
        }

        builder.push_default(parley::StyleProperty::Brush(Brush {
            override_fill_color: None,
            stroke: self.stroke,
            link_color: None,
        }));

        builder
    }

    /// Note that the selection is deliberately absent here: it is a rendering concern, not a
    /// styling one, and baking it into the layout both makes the layout uncacheable across
    /// selection changes and makes sub-glyph selection boundaries unrepresentable. See
    /// [`SelectionSpan`].
    pub(super) fn build(
        &self,
        font_context: &mut FontContext,
        text: &str,
        formatting: impl IntoIterator<Item = i_slint_common::styled_text::FormattedSpan>,
        link_color: Option<Color>,
    ) -> parley::Layout<Brush> {
        self.build_paragraph(font_context, text, formatting, link_color, false, &[])
    }

    /// Like [`Self::build`]; `last` adds the trailing box (Tetogram) to the last paragraph, and
    /// `images` are drawn in place of their ranges (Tetogram, [`super::inline_images`]).
    fn build_paragraph(
        &self,
        font_context: &mut FontContext,
        text: &str,
        formatting: impl IntoIterator<Item = i_slint_common::styled_text::FormattedSpan>,
        link_color: Option<Color>,
        last: bool,
        images: &[super::inline_images::InlineImage],
    ) -> parley::Layout<Brush> {
        use i_slint_common::styled_text::Style;

        LAYOUT_CONTEXT.with_borrow_mut(|layout_ctx| {
            let trailing_box = self.trailing_box.filter(|_| last).map(|size| {
                let line_height = self.default_line_height(font_context);
                super::trailing_box::inline_box(text, size, line_height)
            });
            let mut builder = self.ranged_builder(layout_ctx, font_context, text);
            if let Some(trailing_box) = trailing_box {
                builder.push_inline_box(trailing_box);
            }

            // filter empty ranges otherwise parley will panic on assert
            for span in formatting.into_iter().filter(|s| !s.range.is_empty()) {
                match span.style {
                    Style::Emphasis => {
                        builder.push(
                            parley::StyleProperty::FontStyle(parley::style::FontStyle::Italic),
                            span.range,
                        );
                    }
                    Style::Strikethrough => {
                        builder.push(parley::StyleProperty::Strikethrough(true), span.range);
                    }
                    Style::Strong => {
                        builder.push(
                            parley::StyleProperty::FontWeight(parley::style::FontWeight::BOLD),
                            span.range,
                        );
                    }
                    Style::Code => {
                        builder.push(
                            parley::StyleProperty::FontFamily(parley::style::FontFamily::Single(
                                parley::style::FontFamilyName::Generic(
                                    parley::style::GenericFamily::Monospace,
                                ),
                            )),
                            span.range.clone(),
                        );
                        // Inline `code` reads as slightly smaller text on top of a
                        // translucent capsule (drawn separately in `TextParagraph::draw`),
                        // matching the convention used by common markdown renderers.
                        // Tetogram: unless the item gives it a size (and a color) of its own.
                        let font_size = self
                            .inline_code
                            .font_size
                            .map_or(self.pixel_size.get() * INLINE_CODE_FONT_SCALE, |size| {
                                size.get()
                            });
                        builder
                            .push(parley::StyleProperty::FontSize(font_size), span.range.clone());
                        if let Some(color) = self.inline_code.color {
                            builder.push(
                                parley::StyleProperty::Brush(Brush {
                                    override_fill_color: Some(color),
                                    stroke: self.stroke,
                                    link_color: None,
                                }),
                                span.range,
                            );
                        }
                    }
                    Style::Underline => {
                        builder.push(parley::StyleProperty::Underline(true), span.range);
                    }
                    // Tetogram: a link is not underlined at rest; `draw_text` underlines the
                    // link under the mouse only (`RenderText::hovered_link`).
                    Style::Link => {
                        builder.push(
                            parley::StyleProperty::Brush(Brush {
                                override_fill_color: None,
                                stroke: self.stroke,
                                link_color,
                            }),
                            span.range,
                        );
                    }
                    Style::Color(color) => {
                        builder.push(
                            parley::StyleProperty::Brush(Brush {
                                override_fill_color: Some(crate::Color::from_argb_encoded(color)),
                                stroke: self.stroke,
                                link_color: None,
                            }),
                            span.range,
                        );
                    }
                    // Tetogram: below, after the styles, so that its font size wins.
                    Style::Inline(_) => {}
                }
            }
            super::inline_images::push_images(&mut builder, images, self.scale_factor);

            builder.build(text)
        })
    }
}

/// The inputs of the line height that shaped paragraphs bake into their line metrics.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) struct LineHeightKey {
    factor: Option<f32>,
    absolute: Option<LogicalLength>,
}

/// The line-height ratio, relative to the font size, that every shaped line gets.
pub(super) fn line_height_ratio(
    font_ctx: &mut FontContext,
    font_request: &FontRequest,
    line_height_factor: Option<f32>,
) -> Option<f32> {
    let natural_ratio = font_ctx.query_font(font_request)?.natural_line_height_ratio?;
    Some(natural_ratio * line_height_factor.unwrap_or(1.0))
}

/// Splits plain text into paragraph byte ranges at `'\n'`. The `'\n'` and any preceding `'\r'`
/// are excluded from the range: parley treats a lone CR as a mandatory line break, so a CRLF
/// left in the paragraph would render an extra empty line.
pub(super) fn paragraph_ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut start = 0;
    text.split('\n').map(move |paragraph| {
        let end = start + paragraph.len();
        let range = if paragraph.ends_with('\r') { start..end - 1 } else { start..end };
        start = end + 1;
        range
    })
}

pub(super) fn create_text_paragraphs(
    layout_builder: &LayoutWithoutLineBreaksBuilder,
    font_context: &mut FontContext,
    text: PlainOrStyledText,
    link_color: Color,
) -> Vec<TextParagraph> {
    let paragraph_from_text = |font_context: &mut FontContext,
                               text: &str,
                               range: std::ops::Range<usize>,
                               formatting: Vec<i_slint_common::styled_text::FormattedSpan>,
                               links: Vec<(std::ops::Range<usize>, std::string::String)>,
                               last: bool| {
        let code_ranges: alloc::vec::Vec<Range<usize>> = formatting
            .iter()
            .filter(|s| matches!(s.style, i_slint_common::styled_text::Style::Code))
            .map(|s| s.range.clone())
            .collect();

        let control_characters =
            text.char_indices().filter_map(|(index, c)| c.is_control().then_some(index)).collect();

        let inline_images = super::inline_images::images_of(&formatting);
        let layout = layout_builder.build_paragraph(
            font_context,
            text,
            formatting,
            Some(link_color),
            last,
            &inline_images,
        );

        TextParagraph {
            range,
            y: PhysicalLength::default(),
            layout,
            links,
            code_ranges,
            control_characters,
            inline_images,
        }
    };

    let mut paragraphs = Vec::with_capacity(1);

    match text {
        PlainOrStyledText::Plain(ref text) => {
            let mut ranges = paragraph_ranges(text).peekable();
            while let Some(range) = ranges.next() {
                let last = ranges.peek().is_none();
                paragraphs.push(paragraph_from_text(
                    font_context,
                    &text[range.clone()],
                    range,
                    Default::default(),
                    Default::default(),
                    last,
                ));
            }
        }
        PlainOrStyledText::Styled(rich_text) => {
            // Offsets into the text as `styled_text::get_raw_text` joins it, which a selection's
            // offsets index.
            let ranges: Vec<_> = crate::styled_text::raw_text_ranges(&rich_text).collect();
            let count = ranges.len();
            for (index, (paragraph, range)) in
                rich_text.paragraphs.into_iter().zip(ranges).enumerate()
            {
                paragraphs.push(paragraph_from_text(
                    font_context,
                    &paragraph.text,
                    range,
                    paragraph.formatting,
                    paragraph.links,
                    index + 1 == count,
                ));
            }
        }
    };

    paragraphs
}

/// The builder the shaped paragraphs of `text` must be produced with. Measuring and drawing share
/// cache entries, so they have to agree on every input baked into the shaping -- which is why this
/// lives in one place rather than at each call site.
pub(super) fn shaping_builder(
    text: Pin<&dyn crate::item_rendering::RenderString>,
    item_rc: Option<&crate::item_tree::ItemRc>,
    text_wrap: TextWrap,
    scale_factor: ScaleFactor,
) -> LayoutWithoutLineBreaksBuilder {
    let (stroke_brush, _, stroke_style) = text.stroke();
    LayoutWithoutLineBreaksBuilder::new(
        item_rc.map(|irc| text.font_request(irc)),
        text.line_height_factor(),
        text_wrap,
        (!stroke_brush.is_transparent()).then_some(stroke_style),
        scale_factor,
    )
    .with_line_height(text.line_height())
    .with_trailing_box(super::trailing_box::trailing_box(text))
    .with_inline_code_style(text.inline_code_style())
}

/// The builder for measuring content widths, without an item to derive one from.
///
/// `WordWrap` gives `WordBreak::Normal`, so the min-content width becomes the longest word.
/// Content widths are intrinsic to the text, so they don't depend on the item's actual wrap mode.
/// `overflow_wrap_anywhere` is off because parley may otherwise break anywhere to keep overlong
/// words from overflowing, which would make the min-content width a single character instead of
/// the longest word.
pub(super) fn content_widths_builder(
    font_request: FontRequest,
    scale_factor: ScaleFactor,
) -> LayoutWithoutLineBreaksBuilder {
    let mut builder = LayoutWithoutLineBreaksBuilder::new(
        Some(font_request),
        None,
        TextWrap::WordWrap,
        None,
        scale_factor,
    );
    builder.overflow_wrap_anywhere = false;
    builder
}

/// A builder for tests, which have no item to derive one from. Everything else obtains its
/// builder through [`shaping_builder`] or [`content_widths_builder`], so that it cannot disagree
/// with what the item's cache entry was shaped with.
#[cfg(test)]
pub(super) fn plain_builder_for_tests() -> LayoutWithoutLineBreaksBuilder {
    LayoutWithoutLineBreaksBuilder::new(None, None, TextWrap::NoWrap, None, ScaleFactor::new(1.0))
}

#[cfg(test)]
pub(super) fn wrap_builder_for_tests() -> LayoutWithoutLineBreaksBuilder {
    LayoutWithoutLineBreaksBuilder::new(None, None, TextWrap::WordWrap, None, ScaleFactor::new(1.0))
}

/// Shapes `text` the way both the drawing and the measuring paths need it, so that they can share
/// one cache entry.
///
/// Reads the item's properties before borrowing `font_context`,
/// because their bindings may measure other text, which borrows it too.
pub(super) fn shape_paragraphs(
    text: Pin<&dyn crate::item_rendering::RenderString>,
    item_rc: Option<&crate::item_tree::ItemRc>,
    text_wrap: TextWrap,
    scale_factor: ScaleFactor,
    font_context: &RefCell<FontContext>,
) -> Vec<TextParagraph> {
    let builder = shaping_builder(text, item_rc, text_wrap, scale_factor);
    let plain_or_styled_text = text.text();
    let link_color = text.link_color();
    create_text_paragraphs(
        &builder,
        &mut font_context.borrow_mut(),
        plain_or_styled_text,
        link_color,
    )
}

pub(super) struct TextParagraph {
    pub(super) range: Range<usize>,
    pub(super) y: PhysicalLength,
    pub(super) layout: parley::Layout<Brush>,
    pub(super) links: std::vec::Vec<(Range<usize>, std::string::String)>,
    /// Byte ranges within the paragraph's text that carry `Style::Code`. Drawn with a
    /// translucent rounded background by `draw` for visual parity with common markdown
    /// renderers.
    pub(super) code_ranges: std::vec::Vec<Range<usize>>,
    /// Ascending byte offsets of the control characters in the paragraph's text.
    pub(super) control_characters: std::vec::Vec<usize>,
    /// Tetogram: the images in place of ranges of the text; an image's inline box has its index
    /// as `id`.
    pub(super) inline_images: std::vec::Vec<super::inline_images::InlineImage>,
}
