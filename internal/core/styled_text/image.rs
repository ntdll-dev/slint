// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: images inside a [`StyledText`](super::StyledText), in place of ranges of its text.
//!
//! The image takes the place of the characters of its range (an emoji's picture instead of the
//! emoji): the text is laid out around an inline box of the image's size, and the characters
//! aren't drawn and take no room, but stay in the text, so that selecting and copying give them
//! (the range is the image's alternative text). See `textlayout/sharedparley/inline_images.rs`.

use crate::graphics::Image;
use i_slint_common::styled_text::InlineObjectData;

/// An image drawn in place of a range of a [`StyledText`](super::StyledText) made with
/// [`StyledText::from_parts`](super::StyledText::from_parts) (a
/// [`StyledTextStyle::Image`](super::StyledTextStyle::Image) range).
///
/// It sits on the baseline of the text, its bottom `descent` below it: an 18 px emoji in 14 px
/// text, like Telegram Desktop's, goes about 4 px below the baseline.
#[derive(Clone, Debug, PartialEq)]
pub struct StyledTextImage {
    /// What is drawn, scaled to the size.
    pub image: Image,
    /// The size, in logical pixels.
    pub width: f32,
    pub height: f32,
    /// How far the bottom of the image goes below the baseline of the line, in logical pixels.
    pub descent: f32,
}

impl StyledTextImage {
    /// `image` at `width` × `height` logical pixels, its bottom on the baseline.
    pub fn new(image: Image, width: f32, height: f32) -> Self {
        Self { image, width, height, descent: 0. }
    }

    /// The bottom of the image `descent` logical pixels below the baseline.
    pub fn with_descent(mut self, descent: f32) -> Self {
        self.descent = descent;
        self
    }
}

impl InlineObjectData for StyledTextImage {
    fn eq_data(&self, other: &dyn core::any::Any) -> bool {
        other.downcast_ref::<Self>() == Some(self)
    }
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
}
