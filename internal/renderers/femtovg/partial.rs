// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Bookkeeping for repainting only the changed parts of the window.
//!
//! The window surface keeps its back buffers between frames. A back buffer of age `n` (as
//! EGL_EXT_buffer_age / GLX_EXT_buffer_age report it) holds the frame presented `n` frames ago,
//! so it misses the changes of the `n - 1` frames since, which [`DamageHistory`] remembers, and
//! of this frame. Everything else in it is up to date and is left alone.

use i_slint_core::graphics::euclid;
use i_slint_core::lengths::{LogicalRect, ScaleFactor};
use i_slint_core::partial_renderer::DirtyRegion;

/// The regions that changed in the last few presented frames, newest first.
#[derive(Default)]
pub struct DamageHistory {
    /// `None` marks a frame whose change isn't known, such as a full repaint after a resize.
    frames: [Option<DirtyRegion>; Self::LEN],
}

impl DamageHistory {
    /// Back buffers up to `LEN + 1` frames old can be repainted in part. Swap chains rarely
    /// have more than three buffers, a Wayland compositor holding on to one or two included.
    pub const LEN: usize = 4;

    /// What a back buffer of the given age misses besides this frame's changes, or `None` when
    /// it has to be repainted as a whole: its age is unknown (0), too old, or one of the frames
    /// since was a full repaint.
    pub fn region_for_age(&self, age: u32) -> Option<DirtyRegion> {
        let missed = (age as usize).checked_sub(1)?;
        if missed > Self::LEN {
            return None;
        }
        self.frames[..missed].iter().try_fold(DirtyRegion::default(), |acc, frame| {
            frame.as_ref().map(|region| acc.union(region))
        })
    }

    /// Records the change of the frame just presented; `None` for a full repaint.
    pub fn push(&mut self, change: Option<DirtyRegion>) {
        self.frames.rotate_right(1);
        self.frames[0] = change;
    }

    /// Forgets all frames, for example when the buffers were recreated.
    pub fn reset(&mut self) {
        self.frames = Default::default();
    }
}

/// How to show what's repainted, from `SLINT_DEBUG_PARTIAL`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DebugMode {
    None,
    /// `SLINT_DEBUG_PARTIAL=1`: outline each repainted rectangle, in a colour that changes from
    /// frame to frame. Outlines of earlier frames stay until their area is repainted.
    Outline,
    /// `SLINT_DEBUG_PARTIAL=log`: log the share of the window that each frame repaints.
    Log,
}

impl DebugMode {
    pub fn from_env() -> Self {
        match std::env::var("SLINT_DEBUG_PARTIAL").as_deref() {
            Ok("log") => Self::Log,
            Ok("") | Ok("0") | Err(_) => Self::None,
            Ok(_) => Self::Outline,
        }
    }
}

/// Whether partial repainting is on, from `SLINT_FEMTOVG_PARTIAL` (`0` turns it off).
pub fn enabled_from_env() -> bool {
    !matches!(std::env::var("SLINT_FEMTOVG_PARTIAL").as_deref(), Ok("0") | Ok("false") | Ok("off"))
}

/// A rectangle in device pixels of the window surface, origin at the top left.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DeviceRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DeviceRect {
    pub fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    fn union(&self, other: &Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self { x, y, width: right - x, height: bottom - y }
    }

    pub fn to_logical(self, scale_factor: ScaleFactor) -> LogicalRect {
        let scale = scale_factor.get();
        LogicalRect::new(
            euclid::point2(self.x as f32 / scale, self.y as f32 / scale),
            euclid::size2(self.width as f32 / scale, self.height as f32 / scale),
        )
    }
}

/// The device pixels that `region` touches, grown by one pixel for anti-aliased edges and
/// clamped to the surface. A rectangle that gets nothing of the surface is dropped.
#[allow(clippy::unnecessary_cast)] // `Coord` is an integer with `slint_int_coord`
pub fn device_rects(
    region: &DirtyRegion,
    scale_factor: ScaleFactor,
    surface_width: u32,
    surface_height: u32,
) -> Vec<DeviceRect> {
    let scale = scale_factor.get();
    region
        .iter()
        .filter_map(|b| {
            let left = ((b.min.x as f32 * scale).floor() - 1.).max(0.) as u32;
            let top = ((b.min.y as f32 * scale).floor() - 1.).max(0.) as u32;
            let right =
                ((b.max.x as f32 * scale).ceil() + 1.).clamp(0., surface_width as f32) as u32;
            let bottom =
                ((b.max.y as f32 * scale).ceil() + 1.).clamp(0., surface_height as f32) as u32;
            (right > left && bottom > top).then(|| DeviceRect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            })
        })
        .collect()
}

/// The rectangles to repaint one after another. Each pass clears its rectangle and draws all
/// that's in it, so an overlap of two passes is just drawn twice to the same result. Passes
/// cost a walk over the item tree each, so rectangles that leave little uncovered in their
/// bounding box are merged into it.
pub fn plan_passes(rects: &[DeviceRect]) -> Vec<DeviceRect> {
    let Some(bounding) = rects.iter().copied().reduce(|a, b| a.union(&b)) else {
        return Vec::new();
    };
    let total: u64 = rects.iter().map(DeviceRect::area).sum();
    if rects.len() == 1 || bounding.area() * 2 <= total * 3 {
        vec![bounding]
    } else {
        rects.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_core::lengths::{LogicalPoint, LogicalSize};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> DirtyRegion {
        LogicalRect::new(LogicalPoint::new(x, y), LogicalSize::new(w, h)).into()
    }

    fn rects(region: &DirtyRegion) -> Vec<(f32, f32, f32, f32)> {
        let mut v: Vec<_> =
            region.iter().map(|b| (b.min.x, b.min.y, b.width(), b.height())).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v
    }

    #[test]
    fn unknown_age_repaints_all() {
        let mut history = DamageHistory::default();
        history.push(Some(rect(0., 0., 10., 10.)));
        assert!(history.region_for_age(0).is_none());
    }

    #[test]
    fn age_one_misses_nothing_but_this_frame() {
        let mut history = DamageHistory::default();
        history.push(Some(rect(0., 0., 10., 10.)));
        let region = history.region_for_age(1).unwrap();
        assert_eq!(region.iter().count(), 0);
    }

    #[test]
    fn age_accumulates_the_frames_since() {
        let mut history = DamageHistory::default();
        history.push(Some(rect(0., 0., 10., 10.))); // three frames ago
        history.push(Some(rect(100., 0., 10., 10.))); // two frames ago
        history.push(Some(rect(200., 0., 10., 10.))); // last frame

        assert_eq!(rects(&history.region_for_age(2).unwrap()), vec![(200., 0., 10., 10.)]);
        assert_eq!(
            rects(&history.region_for_age(3).unwrap()),
            vec![(100., 0., 10., 10.), (200., 0., 10., 10.)]
        );
        assert_eq!(
            rects(&history.region_for_age(4).unwrap()),
            vec![(0., 0., 10., 10.), (100., 0., 10., 10.), (200., 0., 10., 10.)]
        );
        // The fourth frame back was never recorded: a full repaint, as at start-up.
        assert!(history.region_for_age(5).is_none());
    }

    #[test]
    fn a_full_repaint_in_between_repaints_all() {
        let mut history = DamageHistory::default();
        for _ in 0..DamageHistory::LEN {
            history.push(Some(rect(0., 0., 10., 10.)));
        }
        assert!(history.region_for_age(DamageHistory::LEN as u32 + 1).is_some());
        history.push(None);
        history.push(Some(rect(0., 0., 10., 10.)));
        assert!(history.region_for_age(2).is_some());
        assert!(history.region_for_age(3).is_none());
    }

    #[test]
    fn too_old_buffers_repaint_all() {
        let mut history = DamageHistory::default();
        for _ in 0..10 {
            history.push(Some(rect(0., 0., 10., 10.)));
        }
        assert!(history.region_for_age(DamageHistory::LEN as u32 + 1).is_some());
        assert!(history.region_for_age(DamageHistory::LEN as u32 + 2).is_none());
    }

    #[test]
    fn reset_forgets() {
        let mut history = DamageHistory::default();
        history.push(Some(rect(0., 0., 10., 10.)));
        history.push(Some(rect(0., 0., 10., 10.)));
        history.reset();
        assert!(history.region_for_age(2).is_none());
        assert!(history.region_for_age(1).is_some());
    }

    #[test]
    fn device_rects_grow_and_clamp() {
        let r = device_rects(&rect(10.25, 0., 5., 5.), ScaleFactor::new(2.), 100, 100);
        assert_eq!(r, vec![DeviceRect { x: 19, y: 0, width: 13, height: 11 }]);
        let r = device_rects(&rect(45., 45., 20., 20.), ScaleFactor::new(2.), 100, 100);
        assert_eq!(r, vec![DeviceRect { x: 89, y: 89, width: 11, height: 11 }]);
        assert!(device_rects(&rect(200., 200., 5., 5.), ScaleFactor::new(1.), 100, 100).is_empty());
    }

    #[test]
    fn passes_merge_close_rects_only() {
        let a = DeviceRect { x: 0, y: 0, width: 10, height: 10 };
        let b = DeviceRect { x: 10, y: 0, width: 10, height: 10 };
        assert_eq!(plan_passes(&[a, b]), vec![DeviceRect { x: 0, y: 0, width: 20, height: 10 }]);
        let far = DeviceRect { x: 500, y: 500, width: 10, height: 10 };
        assert_eq!(plan_passes(&[a, far]), vec![a, far]);
        assert!(plan_passes(&[]).is_empty());
    }
}
