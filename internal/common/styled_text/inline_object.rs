// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: something drawn in place of a span of styled text, such as the picture of an emoji
//! instead of its characters. The characters stay in the text, so selecting and copying give
//! them. This crate doesn't know what is drawn (`i_slint_core` puts an image there); it only
//! carries it along with the spans.

use alloc::rc::Rc;
use core::any::Any;

/// What an [`InlineObject`] holds: compared by value, so that equal styled texts stay equal.
pub trait InlineObjectData: Any + core::fmt::Debug {
    /// Whether `other` is the same kind of object with the same value.
    fn eq_data(&self, other: &dyn Any) -> bool;
    /// For downcasting.
    fn as_any(&self) -> &dyn Any;
}

/// See the module documentation; the variant [`super::Style::Inline`].
#[derive(Clone, Debug)]
pub struct InlineObject(pub Rc<dyn InlineObjectData>);

impl InlineObject {
    /// Wraps `data`.
    pub fn new(data: impl InlineObjectData) -> Self {
        Self(Rc::new(data))
    }

    /// The data, if it is a `T`.
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        self.0.as_any().downcast_ref()
    }
}

impl PartialEq for InlineObject {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0.eq_data(other.0.as_any())
    }
}
